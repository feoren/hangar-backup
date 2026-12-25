//! `open-export`: makes the ZIP again out of the encrypted file a backup was taken along in. It needs
//! neither a server nor a connection of this computer.

use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, Write as _};
use std::path::{Path, PathBuf};

use hangar_backup_export::{Export, OpenError, EXTENSION};
use zeroize::Zeroizing;

use crate::hidden;
use crate::place::move_new;
use crate::undone::{undo, undone, Stop};

#[derive(Debug, thiserror::Error)]
pub enum OpenExportError {
    #[error("{0} cannot be read: {1}")]
    File(PathBuf, io::Error),
    #[error("{0} is no folder")]
    Folder(PathBuf),
    #[error("{0} is there already and is never replaced; move it away or choose another folder")]
    There(PathBuf),
    #[error("the password cannot be read: {0}")]
    Password(io::Error),
    #[error("{0} cannot be written: {1}")]
    Write(PathBuf, io::Error),
    #[error("{0}; nothing was written")]
    Open(OpenError),
    #[error("stopped; what was not finished is deleted")]
    Stopped,
    #[error("the system does not let this program start: {0}")]
    Start(io::Error),
}

// Not the source of the error: its own words have it already, and the end of the program says both.
impl From<OpenError> for OpenExportError {
    fn from(error: OpenError) -> Self {
        Self::Open(error)
    }
}

/// [`open_export`] at a terminal: asks for the password there, and Ctrl+C leaves neither a file that
/// is not whole nor a terminal that hides what is typed. The program has to end after it.
pub fn open_export_by_hand(
    file: &Path,
    folder: &Path,
    question: &'static str,
) -> Result<PathBuf, OpenExportError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(OpenExportError::Start)?;
    runtime.block_on(async {
        let mut stop = Stop::listen().map_err(OpenExportError::Start)?;
        let (done, ended) = tokio::sync::oneshot::channel();
        let (file, folder) = (file.to_owned(), folder.to_owned());
        // Not one of the runtime, which would wait for it at the end.
        std::thread::Builder::new()
            .spawn(move || {
                let _ = done.send(open_export(&file, &folder, || hidden::ask(question)));
            })
            .map_err(OpenExportError::Start)?;
        tokio::select! {
            biased;
            // It ends without a word only in a panic, which has said what is wrong.
            ended = ended => ended.unwrap_or(Err(OpenExportError::Stopped)),
            () = stop.asked() => {
                undo();
                Err(OpenExportError::Stopped)
            }
        }
    })
}

/// Writes the ZIP into `folder` and tells where. It has its name only once all of it is genuine, and
/// never replaces anything. The password is asked for when nothing else is in the way.
pub fn open_export(
    file: &Path,
    folder: &Path,
    password: impl FnOnce() -> io::Result<Zeroizing<String>>,
) -> Result<PathBuf, OpenExportError> {
    let source = File::open(file).map_err(|error| OpenExportError::File(file.into(), error))?;
    let export = Export::read(BufReader::new(source))?;
    if !folder.is_dir() {
        return Err(OpenExportError::Folder(folder.into()));
    }
    let target = folder.join(zip_name(file));
    // Said early; what counts is that the last step replaces nothing.
    if target.symlink_metadata().is_ok() {
        return Err(OpenExportError::There(target));
    }
    let password = password().map_err(OpenExportError::Password)?;

    let unwritten = |error| OpenExportError::Write(target.clone(), error);
    let mut part = Part::make(&target).map_err(unwritten)?;
    export
        .open(&password, &mut part.file)
        .map_err(|error| match error {
            OpenError::Write(error) => unwritten(error),
            error => error.into(),
        })?;
    part.place(&target).map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => OpenExportError::There(target.clone()),
        _ => unwritten(error),
    })?;
    Ok(target)
}

/// The name of the file with the ending of what is in it.
fn zip_name(file: &Path) -> PathBuf {
    let is_export = file
        .extension()
        .is_some_and(|ending| ending.eq_ignore_ascii_case(EXTENSION));
    let name = match is_export {
        true => file.file_stem(),
        false => file.file_name(),
    };
    let mut name = name.unwrap_or("export".as_ref()).to_owned();
    name.push(".zip");
    name.into()
}

/// What is written beside its place. Goes when it is dropped before it got its name.
struct Part {
    file: File,
    path: PathBuf,
    is_placed: bool,
}

impl Part {
    fn make(target: &Path) -> io::Result<Self> {
        let mut name = target.file_name().unwrap_or_default().to_owned();
        name.push(format!(".{}.part", std::process::id()));
        let path = target.with_file_name(name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        // It was encrypted for a reason.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut undone = undone();
        let file = options.open(&path)?;
        undone.parts.push(path.clone());
        Ok(Self {
            file,
            path,
            is_placed: false,
        })
    }

    fn place(&mut self, target: &Path) -> io::Result<()> {
        self.file.flush()?;
        self.file.sync_all()?;
        let mut undone = undone();
        move_new(&self.path, target)?;
        self.is_placed = true;
        undone.parts.retain(|part| *part != self.path);
        Ok(())
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        if !self.is_placed {
            // Opened with the sharing the standard library asks for, so Windows lets it go as well.
            let _ = std::fs::remove_file(&self.path);
            undone().parts.retain(|part| *part != self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use hangar_backup_export::Sealer;

    use super::*;
    use crate::testutil::TempDir;

    const PASSWORD: &str = "a good password";

    fn right() -> io::Result<Zeroizing<String>> {
        Ok(Zeroizing::new(PASSWORD.to_owned()))
    }

    fn names(folder: &Path) -> Vec<String> {
        let names = std::fs::read_dir(folder).unwrap();
        let mut names: Vec<_> = names
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn export(content: &[u8]) -> Vec<u8> {
        let mut sealer = Sealer::new(PASSWORD).unwrap();
        let begin = sealer.seal(content).unwrap();
        [begin, sealer.finish().unwrap()].concat()
    }

    #[test]
    fn only_a_whole_file_gets_a_name_and_nothing_is_replaced() {
        let temp = TempDir::new("open-export");
        let folder = temp.path();
        let file = folder.join("Documents.hbexport");
        let content: Vec<u8> = (0..200_000_u32).map(|at| at as u8).collect();
        let whole = export(&content);

        // Damaged at the end, after most of it was written.
        for damaged in [&whole[..whole.len() - 1], &[&whole[..], b"x"].concat()] {
            std::fs::write(&file, damaged).unwrap();
            let refused = open_export(&file, folder, right);
            assert!(matches!(
                refused,
                Err(OpenExportError::Open(OpenError::Damaged))
            ));
            assert_eq!(names(folder), ["Documents.hbexport"]);
        }
        std::fs::write(&file, &whole).unwrap();
        let wrong = || Ok(Zeroizing::new("another password".to_owned()));
        let refused = open_export(&file, folder, wrong);
        assert!(matches!(
            refused,
            Err(OpenExportError::Open(OpenError::Password))
        ));
        assert_eq!(names(folder), ["Documents.hbexport"]);

        let zip = open_export(&file, folder, right).unwrap();
        assert_eq!(zip, folder.join("Documents.zip"));
        assert_eq!(std::fs::read(&zip).unwrap(), content);
        assert_eq!(names(folder), ["Documents.hbexport", "Documents.zip"]);

        // Before anybody types a password.
        std::fs::write(&zip, "something else").unwrap();
        let refused = open_export(&file, folder, || unreachable!());
        assert!(matches!(refused, Err(OpenExportError::There(_))));
        std::fs::remove_file(&zip).unwrap();
        // And when it came while the file was opened.
        let late = || {
            std::fs::write(&zip, "something else").unwrap();
            right()
        };
        let refused = open_export(&file, folder, late);
        assert!(matches!(refused, Err(OpenExportError::There(_))));
        assert_eq!(std::fs::read(&zip).unwrap(), b"something else");
        assert_eq!(names(folder), ["Documents.hbexport", "Documents.zip"]);
    }

    #[test]
    fn what_is_wrong_is_said_once() {
        let error = OpenExportError::from(OpenError::Password);
        let said = format!("{:#}", anyhow::Error::from(error));
        assert_eq!(
            said,
            format!("{}; nothing was written", OpenError::Password)
        );
    }

    #[test]
    fn what_is_in_the_way_is_said_before_the_password() {
        let temp = TempDir::new("open-export-early");
        let folder = temp.path();
        let ask = || -> io::Result<Zeroizing<String>> { unreachable!() };
        let file = folder.join("a.zip");
        let refused = open_export(&file, folder, ask);
        assert!(matches!(refused, Err(OpenExportError::File(..))));
        std::fs::write(&file, vec![b'x'; 1000]).unwrap();
        let refused = open_export(&file, folder, ask);
        assert!(matches!(
            refused,
            Err(OpenExportError::Open(OpenError::NotAnExport))
        ));
        std::fs::write(&file, export(b"")).unwrap();
        for none in [folder.join("none"), file.clone()] {
            let refused = open_export(&file, &none, ask);
            assert!(matches!(refused, Err(OpenExportError::Folder(_))));
        }
    }

    #[test]
    fn the_zip_is_called_like_the_export() {
        for (file, zip) in [
            ("a/Documents.hbexport", "Documents.zip"),
            ("Documents.2026.HBEXPORT", "Documents.2026.zip"),
            ("Documents.hbexport (1)", "Documents.hbexport (1).zip"),
            ("Documents", "Documents.zip"),
        ] {
            assert_eq!(zip_name(file.as_ref()), PathBuf::from(zip));
        }
    }
}
