//! A trial restore (ADR 0007): a few files of a snapshot are restored into a folder of the agent's
//! own, read back, compared with the file list and removed again. Nothing else is touched.
//!
//! Before that the originals are read once, to show the server that this device has them: it gives out
//! no other file (`hangar_backup_protocol::proof`). One that has changed since is passed over. What
//! came back is compared with the file list and never with the original.
//!
//! The folder lies in the agent's data, which no other restore may write to. That this one may is
//! decided here and by nothing the server says: it names the files, never the place.

use hangar_backup_protocol::reason;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use hangar_backup_protocol::agent::{
    CommandResult, Existing, Platform, RestoreOrder, RestoreTarget,
};
use hangar_backup_protocol::ease::{MAX_TRIAL_BYTES, MAX_TRIAL_CANDIDATES, MAX_TRIAL_FILE_BYTES};
use hangar_backup_protocol::proof::{
    FileProof, FileToProve, Nonce, Proof, ProofState, Prover, ReadTicket, Taken,
};
use hangar_backup_protocol::{
    compare_paths, validate_path, ChunkId, ChunkRef, Entry, EntryKind, Warning,
};

use crate::api::{Api, ApiError};
use crate::control::Control;
use crate::log::log;
#[cfg(windows)]
use crate::read;
use crate::read::modified_ns;
use crate::restore::{self, Listing, Written};
use crate::shared::Said;
use crate::within::Within;
use crate::{access, paths, place};

/// The folder of the trials, in the agent's data.
const FOLDER: &str = "trial";
/// Left free beyond what the files take.
const SPARE: u64 = 64 * 1024 * 1024;
/// Folders inside each other that a path may have; each costs something to make and to remove.
const DEEPEST: usize = 128;
/// What the system takes of a path, in bytes; a restored file has to be read back by its path.
const LONGEST_PATH: usize = if cfg!(target_os = "macos") {
    1023
} else if cfg!(unix) {
    4095
} else {
    32_000
};

/// Removes what a trial that was cut off left behind.
pub fn sweep(dir: &Path) {
    if let Err(error) = wipe(&dir.join(FOLDER)) {
        log(format!(
            "what a trial restore left cannot be removed: {error}"
        ));
    }
}

/// What the order names.
pub struct Trial {
    pub snapshot_id: i64,
    pub paths: Vec<String>,
    /// The platform of the snapshot, see [`RestoreOrder::platform`].
    pub platform: Platform,
}

/// The folder of one trial, which goes with what is in it however the trial ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(dir: &Path) -> io::Result<Self> {
        let path = dir.join(FOLDER);
        wipe(&path)?;
        access::make_folder(&path)?;
        Ok(Self(path))
    }

    /// Waits a moment for what a virus scanner still has open. For a thread that may wait.
    fn remove(self) {
        for _ in 0..20 {
            if wipe(&self.0).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Once, without waiting; what stays goes with the next trial or at the next start.
        if wipe(&self.0).is_err() {
            log("the files of a trial restore cannot be removed yet".into());
        }
    }
}

/// Removes `path` with everything in it, also what was restored as read-only. No link is followed.
/// However deep the tree: nothing here calls itself, or holds something open for every level.
fn wipe(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => remove_tree(path, &meta),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// One folder is open at a time: down by name and up again by `..`, so that the paths may be longer
/// than the system takes and the tree deeper than a process may hold folders open.
#[cfg(unix)]
fn remove_tree(path: &Path, meta: &fs::Metadata) -> io::Result<()> {
    use std::ffi::{CStr, CString};

    use rustix::fd::{AsFd, OwnedFd};
    use rustix::fs::{
        chmodat, fstat, openat, statat, unlinkat, AtFlags, Dir, FileType, Mode, OFlags, CWD,
    };

    const FOLDER_FLAGS: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);

    /// A folder that is being emptied: its name above, and the folders in it that are still there.
    struct Level {
        name: CString,
        left: Vec<CString>,
    }

    /// Removes all but the folders, whose names it returns.
    fn empty(folder: &OwnedFd) -> io::Result<Vec<CString>> {
        let mut names = Vec::new();
        for entry in Dir::read_from(folder)? {
            let name = entry?.file_name().to_owned();
            if name.as_bytes() != b"." && name.as_bytes() != b".." {
                names.push(name);
            }
        }
        let mut folders = Vec::new();
        for name in names {
            let found = statat(folder, &name, AtFlags::SYMLINK_NOFOLLOW)?;
            match FileType::from_raw_mode(found.st_mode) == FileType::Directory {
                true => folders.push(name),
                false => unlinkat(folder, &name, AtFlags::empty())?,
            }
        }
        Ok(folders)
    }

    /// A restored folder may be closed to its owner.
    fn enter(above: impl AsFd, name: &CStr) -> io::Result<OwnedFd> {
        chmodat(&above, name, Mode::RWXU, AtFlags::empty())?;
        Ok(openat(above, name, FOLDER_FLAGS, Mode::empty())?)
    }

    if !meta.is_dir() {
        return fs::remove_file(path);
    }
    chmodat(CWD, path, Mode::RWXU, AtFlags::empty())?;
    let mut at = openat(CWD, path, FOLDER_FLAGS, Mode::empty())?;
    let mut levels = vec![Level {
        name: CString::default(),
        left: empty(&at)?,
    }];
    // The folders above, as the system knows them: `..` has to lead back to them.
    let mut above = Vec::new();
    while let Some(level) = levels.last_mut() {
        if let Some(name) = level.left.pop() {
            let here = fstat(&at)?;
            above.push((here.st_dev, here.st_ino));
            at = enter(&at, &name)?;
            let left = empty(&at)?;
            levels.push(Level { name, left });
            continue;
        }
        let Some(done) = levels.pop() else { break };
        let Some(expected) = above.pop() else { break };
        let up = openat(&at, "..", FOLDER_FLAGS, Mode::empty())?;
        let found = fstat(&up)?;
        if (found.st_dev, found.st_ino) != expected {
            return Err(io::Error::other("a folder was moved while it was removed"));
        }
        at = up;
        unlinkat(&at, &done.name, AtFlags::REMOVEDIR)?;
    }
    fs::remove_dir(path)
}

/// Windows takes whole paths only, so what is still to do is kept in a list.
#[cfg(windows)]
fn remove_tree(path: &Path, meta: &fs::Metadata) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt as _;

    // With whether it has been emptied.
    let mut ahead = vec![(path.to_owned(), meta.clone(), false)];
    while let Some((path, meta, emptied)) = ahead.pop() {
        // Also a junction is a link: nothing is done behind one.
        if meta.is_symlink() {
            match meta.file_attributes() & 0x10 {
                0 => fs::remove_file(&path)?,
                _ => fs::remove_dir(&path)?,
            }
            continue;
        }
        if meta.permissions().readonly() {
            let mut permissions = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)] // Windows only: no mode is involved.
            permissions.set_readonly(false);
            fs::set_permissions(&path, permissions)?;
        }
        if !meta.is_dir() {
            fs::remove_file(&path)?;
        } else if emptied {
            fs::remove_dir(&path)?;
        } else {
            ahead.push((path.clone(), meta, true));
            for entry in fs::read_dir(&path)? {
                let path = entry?.path();
                let meta = fs::symlink_metadata(&path)?;
                ahead.push((path, meta, false));
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
fn free_space(folder: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let name: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: the name ends with a zero, and the call writes into `free` only.
    let asked = unsafe {
        GetDiskFreeSpaceExW(
            name.as_ptr(),
            &raw mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    match asked {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(free),
    }
}

#[cfg(unix)]
fn free_space(folder: &Path) -> io::Result<u64> {
    let found = rustix::fs::statvfs(folder)?;
    Ok(found.f_bavail.saturating_mul(found.f_frsize))
}

/// The order asks for more than a trial may.
fn too_large(message: impl Into<String>) -> Option<CommandResult> {
    Some(Said::new(reason::TRIAL_TOO_LARGE, message).failed())
}

/// The trial could not be made, which says nothing about the backup.
fn failed(message: impl Into<String>) -> Option<CommandResult> {
    let message = message.into();
    Some(Said::about(reason::TRIAL_NOT_POSSIBLE, message.clone(), message).failed())
}

/// Runs a trial. `dir` is the agent's folder. `Ok(None)` when there is nobody to answer, as for a
/// restore.
pub async fn execute(
    api: &Api,
    command: i64,
    trial: Trial,
    control: Arc<Control>,
    dir: PathBuf,
    lane: &restore::Lane,
) -> Result<Option<CommandResult>, ApiError> {
    let Trial {
        snapshot_id,
        paths,
        platform,
    } = trial;
    if paths.is_empty() || paths.len() > MAX_TRIAL_CANDIDATES {
        return Ok(too_large(format!(
            "A trial names 1 to {MAX_TRIAL_CANDIDATES} files."
        )));
    }
    if paths.iter().any(|path| validate_path(path).is_err()) {
        return Ok(failed("The order names something that is not a path."));
    }
    let deep = |path: &String| path.split('/').filter(|name| !name.is_empty()).count() > DEEPEST;
    if paths.iter().any(deep) {
        return Ok(too_large(
            "A path is nested too deeply for a trial restore.",
        ));
    }
    if let Some(said) = restore::still_waiting(lane) {
        return Ok(Some(said.failed()));
    }
    let (paths, tickets) = match show(api, command, &paths, &control).await {
        Ok((paths, _)) if paths.is_empty() => return Ok(Some(unproven().failed())),
        Ok(shown) => shown,
        Err(error @ ApiError::Removed) => return Err(error),
        Err(ApiError::Halted(_) | ApiError::Protocol) => return Ok(None),
        Err(error) if error.status() == Some(409) => return Ok(None),
        Err(error) => return Ok(failed(format!("The files cannot be shown: {error}."))),
    };
    let api = &api.with_tickets(&tickets)?;
    let files = match listed(api, command, &paths, &control).await {
        Ok(files) => files,
        Err(error @ ApiError::Removed) => return Err(error),
        Err(ApiError::Halted(_) | ApiError::Protocol) => return Ok(None),
        Err(error) if error.status() == Some(409) => return Ok(None),
        Err(error) => return Ok(failed(format!("The file list cannot be read: {error}."))),
    };
    if files.values().any(|entry| entry.validate().is_err()) {
        return Ok(failed("The file list is not in order."));
    }
    let is_file = |entry: &Entry| matches!(entry.kind, EntryKind::File { .. });
    if !files.values().all(is_file) {
        return Ok(failed("A trial takes files only."));
    }
    let total = files
        .values()
        .fold(0_u64, |total, entry| total.saturating_add(size_of(entry)));
    // One file alone may be larger: there is no other way to try such a job.
    if total > MAX_TRIAL_BYTES && paths.len() > 1 {
        return Ok(too_large("A trial takes at most 200 MiB in several files."));
    }
    if total > MAX_TRIAL_FILE_BYTES {
        return Ok(too_large("A trial takes at most 1 GiB."));
    }
    let scratch = match Scratch::new(&dir) {
        Ok(scratch) => scratch,
        Err(error) => {
            return Ok(failed(format!(
                "The folder for the trial cannot be made: {error}."
            )))
        }
    };
    match free_space(&scratch.0) {
        Ok(free) if free >= total.saturating_add(SPARE) => {}
        Ok(_) => {
            let text = "There is not enough free space for a trial restore.";
            return Ok(Some(Said::new(reason::NO_SPACE_FOR_TRIAL, text).failed()));
        }
        Err(error) => return Ok(failed(format!("The free space cannot be asked: {error}."))),
    }
    let Ok(folder) = paths::to_protocol(&scratch.0) else {
        return Ok(failed(
            "The folder for the trial has no name a restore can use.",
        ));
    };
    let too_long = |path: &String| restore::below(&folder, platform, path).len() > LONGEST_PATH;
    if paths.iter().any(too_long) {
        return Ok(too_large(
            "A path is too long for a trial restore on this system.",
        ));
    }
    // The entries that were checked, so what is written stays within what was checked.
    let mut entries: Vec<Entry> = files.values().cloned().collect();
    entries.sort_unstable_by(|a, b| compare_paths(&a.path, &b.path));
    let order = RestoreOrder {
        snapshot_id,
        paths: paths.clone(),
        target: RestoreTarget::Folder {
            path: folder.clone(),
        },
        existing: Existing::Keep,
        platform,
        same_device: false,
        copy_suffix: None,
        no_links: false,
    };
    // Nothing of the agent's own is kept out here: the folder is one of them.
    let budget = place::Budget::default;
    let work = (order, Listing::Given(entries));
    let written = restore::write(api, command, work, control, budget, None, lane).await;
    let tally = match written {
        Ok(Some(Written::Done(tally))) => tally,
        other => {
            // Removing may wait, so not on this thread.
            let _ = tokio::task::spawn_blocking(move || scratch.remove()).await;
            return match other? {
                Some(Written::Failed(end, _)) => {
                    Ok(failed(format!("The trial ended early: {}.", end.message)))
                }
                _ => Ok(None),
            };
        }
    };
    let compared = tokio::task::spawn_blocking(move || {
        let result = compare(&paths, &files, &folder, platform, &tally.warnings);
        scratch.remove();
        result
    });
    Ok(compared
        .await
        .map_or_else(|_| failed("The files cannot be compared."), Some))
}

fn unproven() -> Said {
    let text = "None of the files is here any more as it was backed up.";
    Said::new(reason::TRIAL_UNPROVEN, text)
}

/// Shows the server which of these files are still here as they were backed up, until it has enough.
/// Returns those it may be asked for, sorted, and what they are read with.
async fn show(
    api: &Api,
    command: i64,
    paths: &[String],
    control: &Arc<Control>,
) -> Result<(Vec<String>, Vec<ReadTicket>), ApiError> {
    let asked = api.proof_request(command, control).await?;
    let mut taken = Taken::default();
    let (mut proven, mut tickets) = (Vec::new(), Vec::new());
    for file in asked.files {
        let FileToProve { path, size } = file;
        // Only what the order names and was checked.
        if !paths.contains(&path) || proven.contains(&path) || !taken.has_room_for(size) {
            continue;
        }
        let (nonce, of, control_of) = (asked.nonce, path.clone(), control.clone());
        let read = move || original(&nonce, &of, size, &control_of);
        let Some(proof) = tokio::task::spawn_blocking(read).await.unwrap_or(None) else {
            if let Some(reason) = control.halted() {
                return Err(ApiError::Halted(reason));
            }
            continue;
        };
        let shown = FileProof { path, proof };
        let answer = loop {
            let answer = api.show(command, &shown, control).await?;
            if answer.state != ProofState::Checking {
                break answer;
            }
        };
        if let (ProofState::Proven, Some(ticket)) = (answer.state, answer.ticket) {
            taken.add(size);
            tickets.push(ticket);
            proven.push(shown.path);
        }
        if answer.enough {
            break;
        }
    }
    proven.sort_unstable();
    Ok((proven, tickets))
}

/// The proof for the file at `path`, `None` when it is not there, cannot be read or has another size.
/// No link is followed, and nothing is fetched from a cloud service for it.
fn original(nonce: &Nonce, path: &str, size: u64, control: &Control) -> Option<Proof> {
    let system = paths::to_system(path);
    let within = Within::new(system.parent()?).ok()?;
    let is_it = |meta: &fs::Metadata| meta.is_file() && meta.len() == size && !is_elsewhere(meta);
    if !is_it(&within.look(&system).ok()?) {
        return None;
    }
    let mut file = within.open(&system).ok()?;
    if !is_it(&file.metadata().ok()?) {
        return None;
    }
    let mut prover = Prover::new(nonce, path, size);
    let mut piece = vec![0; 1024 * 1024];
    let mut left = size;
    while left > 0 {
        if control.halted().is_some() {
            return None;
        }
        let read = match file.read(&mut piece) {
            Ok(0) => return None,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        left = left.checked_sub(read as u64)?;
        prover.update(&piece[..read]);
    }
    Some(prover.finish())
}

/// Whether only a cloud service has the content.
#[cfg(windows)]
fn is_elsewhere(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    read::cloud_only(meta.file_attributes())
}

#[cfg(unix)]
fn is_elsewhere(_meta: &fs::Metadata) -> bool {
    false
}

fn size_of(entry: &Entry) -> u64 {
    match &entry.kind {
        EntryKind::File { size, .. } => *size,
        EntryKind::Directory | EntryKind::Symlink { .. } => 0,
    }
}

/// The entries of the files asked for.
async fn listed(
    api: &Api,
    command: i64,
    paths: &[String],
    control: &Control,
) -> Result<HashMap<String, Entry>, ApiError> {
    let asked: HashSet<&str> = paths.iter().map(String::as_str).collect();
    let mut found = HashMap::new();
    let mut next = Some(0);
    while let Some(page) = next {
        let answer = match api.restore_entries(command, page, control).await {
            Ok(answer) => answer,
            // A damaged page: what was on it is missed below.
            Err(error) if error.status() == Some(410) => {
                next = page.checked_add(1);
                continue;
            }
            Err(error) => return Err(error),
        };
        for entry in answer.entries {
            if asked.contains(entry.path.as_str()) {
                found.insert(entry.path.clone(), entry);
            }
        }
        next = answer.next_page.filter(|next| *next > page);
    }
    Ok(found)
}

/// Looks at what the restore wrote below `folder`.
fn compare(
    paths: &[String],
    files: &HashMap<String, Entry>,
    folder: &str,
    platform: Platform,
    told: &[Warning],
) -> CommandResult {
    let (mut same, mut bytes, mut warnings) = (0, 0, Vec::new());
    for path in paths {
        let written = paths::to_system(&restore::below(folder, platform, path));
        let checked = match files.get(path) {
            Some(entry) => check(&written, entry),
            None => Err(Said::new(
                reason::NOT_IN_BACKUP,
                "The backup does not have this.",
            )),
        };
        match checked {
            Ok(size) => {
                same += 1;
                bytes += size;
            }
            Err(why) => {
                // What the restore itself said of it tells more.
                let said = told.iter().find(|warning| warning.path == *path);
                warnings.push(said.cloned().unwrap_or_else(|| why.warning(path)));
            }
        }
    }
    CommandResult::Restored {
        files: same,
        bytes,
        kept: 0,
        failed: paths.len() as u64 - same,
        warnings,
    }
}

/// The size of the file at `path` when it is what `entry` says, by content, size and time.
fn check(path: &Path, entry: &Entry) -> Result<u64, Said> {
    let EntryKind::File { size, chunks } = &entry.kind else {
        return Err(Said::about(
            reason::TRIAL_NOT_POSSIBLE,
            "It is not a file.",
            "It is not a file.",
        ));
    };
    let differs = |what: &str, text: &str| Said::about(reason::CAME_BACK_DIFFERENT, what, text);
    let meta = fs::symlink_metadata(path)
        .map_err(|_| Said::about(reason::WRITE_FAILED, "not there", "It was not restored."))?;
    if !meta.is_file() || meta.len() != *size {
        return Err(differs("size", "It came back with another size."));
    }
    // NTFS keeps tenths of microseconds.
    let step = if cfg!(windows) { 100 } else { 1 };
    if modified_ns(&meta).div_euclid(step) != entry.modified_ns.div_euclid(step) {
        return Err(differs("time", "It came back with another time."));
    }
    match holds(path, chunks) {
        Ok(true) => Ok(*size),
        Ok(false) => Err(differs("content", "It came back with other content.")),
        Err(_) => Err(Said::about(
            reason::TRIAL_NOT_POSSIBLE,
            "It cannot be read back.",
            "It cannot be read back.",
        )),
    }
}

/// Whether the file is these chunks, one after the other and nothing more.
fn holds(path: &Path, chunks: &[ChunkRef]) -> io::Result<bool> {
    let mut file = File::open(path)?;
    let mut data = Vec::new();
    for chunk in chunks {
        data.clear();
        (&mut file)
            .take(u64::from(chunk.len))
            .read_to_end(&mut data)?;
        if data.len() != chunk.len as usize || ChunkId::of(&data) != chunk.id {
            return Ok(false);
        }
    }
    Ok(file.read(&mut [0])? == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    /// Deeper than any path reaches, with folders that nobody may write to.
    #[cfg(unix)]
    #[test]
    fn what_lies_deeper_than_a_path_reaches_goes_too() {
        use rustix::fs::{fchmod, mkdirat, openat, Mode, OFlags, CWD};
        let dir = TempDir::new("trial-deep");
        let left = dir.path().join(FOLDER);
        fs::create_dir_all(&left).unwrap();
        let flags = OFlags::RDONLY | OFlags::DIRECTORY;
        let mut held = vec![openat(CWD, &left, flags, Mode::empty()).unwrap()];
        for _ in 0..24 {
            let above = held.last().unwrap();
            let name = "n".repeat(200);
            mkdirat(above, &name, Mode::RWXU).unwrap();
            held.push(openat(above, &name, flags, Mode::empty()).unwrap());
        }
        for folder in held {
            fchmod(&folder, Mode::RUSR | Mode::XUSR).unwrap();
        }
        sweep(dir.path());
        assert!(!left.exists());
    }

    #[test]
    fn the_free_space_is_told() {
        let dir = TempDir::new("trial-space");
        assert!(free_space(dir.path()).unwrap() > 0);
    }

    #[test]
    fn a_file_with_other_content_size_or_time_is_not_the_one_of_the_backup() {
        let dir = TempDir::new("trial-check");
        let path = dir.path().join("file");
        fs::write(&path, "content").unwrap();
        let mut entry = Entry {
            path: "/file".into(),
            kind: EntryKind::File {
                size: 7,
                chunks: vec![ChunkRef {
                    id: ChunkId::of(b"content"),
                    len: 7,
                }],
            },
            modified_ns: modified_ns(&fs::metadata(&path).unwrap()),
            changed_ns: None,
            mode: None,
            uid: None,
            gid: None,
            readonly: false,
            hidden: false,
            system: false,
        };
        assert_eq!(check(&path, &entry), Ok(7));
        entry.modified_ns += 1_000_000_000;
        assert!(check(&path, &entry).is_err());
        entry.modified_ns -= 1_000_000_000;
        fs::write(&path, "CONTENT").unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_nanos(entry.modified_ns as u64))
            .unwrap();
        assert_eq!(
            check(&path, &entry).map_err(|said| said.message),
            Err("It came back with other content.".to_owned())
        );
    }
}

#[cfg(all(test, windows))]
mod reasons {
    use std::os::windows::fs::OpenOptionsExt as _;

    use super::*;
    use crate::testutil::TempDir;

    /// A file that cannot be read back says nothing about what it holds.
    #[test]
    fn a_file_that_cannot_be_read_back_has_not_come_back_different() {
        let dir = TempDir::new("trial-held");
        let path = dir.path().join("a");
        fs::write(&path, b"x").unwrap();
        let entry = Entry {
            path: "a".into(),
            modified_ns: modified_ns(&fs::metadata(&path).unwrap()),
            changed_ns: None,
            mode: None,
            uid: None,
            gid: None,
            readonly: false,
            hidden: false,
            system: false,
            kind: EntryKind::File {
                size: 1,
                chunks: Vec::new(),
            },
        };
        let _held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let why = check(&path, &entry).unwrap_err();
        assert_eq!(
            why.reason.code,
            reason::TRIAL_NOT_POSSIBLE,
            "{}",
            why.message
        );
    }
}
