//! What the agent keeps between starts: the server's address and certificate fingerprint, its own
//! device id and token. One JSON file in the agent's folder.

use std::ffi::OsString;
use std::fmt;
use std::fs::File;
use std::fs::{self, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};

use hangar_backup_protocol::agent::{DeviceToken, Platform};
use hangar_backup_protocol::{validate_address, ChunkId, Fingerprint};
use serde::{Deserialize, Serialize};

pub const FILE_NAME: &str = "access.json";
pub const DIR_VARIABLE: &str = "HANGAR_BACKUP_AGENT_DIR";

#[derive(Debug, thiserror::Error)]
pub enum AccessError {
    #[error("this device is not connected to a server yet")]
    Missing,
    #[error("the access file is damaged")]
    Damaged,
    #[error("the access file cannot be read or written: {0}")]
    Io(#[from] io::Error),
    /// Whoever can change it can name a server of their own choice, which then gets the data and
    /// gives the agent its orders.
    #[error("the access file is not safe: {0}; give it back to the system and the administrators, or connect this device again")]
    Unprotected(Weakness),
}

/// Why the access file is not safe to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Weakness {
    #[error("it is a link")]
    Link,
    #[error(
        "it belongs to somebody else than the system, an administrator or this program's user"
    )]
    Owner,
    #[error("others than the system and the administrators can change it")]
    Writable,
    #[error("the folder it lies in belongs to somebody else or others can change what is in it")]
    Folder,
}

/// Who besides its owner can read the access file, which holds the token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readers {
    Owner,
    Others,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Access {
    pub address: String,
    pub fingerprint: Option<Fingerprint>,
    pub device_id: i64,
    pub token: DeviceToken,
}

/// Hides the token.
impl fmt::Debug for Access {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Access({}, device {})", self.address, self.device_id)
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    address: String,
    fingerprint: Option<String>,
    device_id: i64,
    token: String,
}

impl Access {
    pub fn exists(dir: &Path) -> bool {
        dir.join(FILE_NAME).exists()
    }

    /// Tells what the agent noted with this access from what it noted with an earlier one: every
    /// server counts its jobs from 1. Nothing of the token can be learned from it.
    pub fn origin(&self) -> String {
        let mut origin = ChunkId::of(self.token.0.as_bytes()).to_string();
        origin.truncate(16);
        origin
    }

    /// Makes the folder of the agent if it is not there, and tells whether it is one the agent
    /// starts in: before anything is done that cannot be done a second time.
    pub fn prepare(dir: &Path) -> Result<(), AccessError> {
        make_folder(dir)?;
        match folder_weakness(dir)? {
            Some(weakness) => Err(AccessError::Unprotected(weakness)),
            None => Ok(()),
        }
    }

    /// Whether the access file in `dir`, and the folder it lies in, are where only the system, the
    /// administrators and the user of this program decide, and who else can read it. The agent
    /// refuses to start with a file that others can change; a file others can read, which holds the
    /// token, gets its rules back right here. Connecting again writes a new file.
    pub fn check_protected(dir: &Path) -> Result<Readers, AccessError> {
        open_protected(dir).map(|(_, readers)| readers)
    }

    /// An installation runs as an elevated administrator. An access file that an earlier one left
    /// behind may belong to the one user who installed it (UAC off, the built-in administrator).
    /// The installing user trusts it, the service, which runs as the system, does not. So a file
    /// that belongs to exactly the user of this installation, and that nobody else can change, in a
    /// folder nobody else can change, goes to the administrators, on the handle that was looked at.
    /// Whether it did. Anybody else's file, and any other weakness, are left as they are for
    /// [`Access::check_protected`] to refuse.
    pub fn take_over(dir: &Path) -> Result<bool, AccessError> {
        platform::take_over(dir)
    }

    /// As [`Access::load`] after [`Access::check_protected`], both on the same open file: what was
    /// looked at is what is read, whatever happens to the name meanwhile.
    pub fn load_protected(dir: &Path) -> Result<(Self, Readers), AccessError> {
        let (mut file, readers) = open_protected(dir)?;
        let mut text = Vec::new();
        file.read_to_end(&mut text)?;
        Ok((Self::parse(&text)?, readers))
    }

    pub fn load(dir: &Path) -> Result<Self, AccessError> {
        let text = match fs::read(dir.join(FILE_NAME)) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(AccessError::Missing)
            }
            Err(error) => return Err(error.into()),
        };
        Self::parse(&text)
    }

    fn parse(text: &[u8]) -> Result<Self, AccessError> {
        let stored: Stored = serde_json::from_slice(text).map_err(|_| AccessError::Damaged)?;
        let fingerprint = match stored.fingerprint {
            Some(text) => Some(
                text.parse::<Fingerprint>()
                    .map_err(|_| AccessError::Damaged)?,
            ),
            None => None,
        };
        if validate_address(&stored.address).is_err() || stored.token.is_empty() {
            return Err(AccessError::Damaged);
        }
        Ok(Self {
            address: stored.address,
            fingerprint,
            device_id: stored.device_id,
            token: DeviceToken(stored.token),
        })
    }

    /// Complete or not there: written to a temporary file, synced, then renamed over the old one.
    pub fn save(&self, dir: &Path) -> Result<(), AccessError> {
        let stored = Stored {
            address: self.address.clone(),
            fingerprint: self.fingerprint.map(|fingerprint| fingerprint.to_string()),
            device_id: self.device_id,
            token: self.token.0.clone(),
        };
        let text = serde_json::to_vec_pretty(&stored).map_err(|_| AccessError::Damaged)?;
        make_folder(dir)?;
        let temporary = dir.join(format!("{FILE_NAME}.tmp"));
        // A file left by a crash may have other permissions; the new one starts private.
        let _ = fs::remove_file(&temporary);
        let written = write_secret(&temporary, &text)
            .and_then(|()| fs::rename(&temporary, dir.join(FILE_NAME)));
        if let Err(error) = written {
            let _ = fs::remove_file(&temporary);
            return Err(error.into());
        }
        #[cfg(unix)]
        if let Ok(folder) = fs::File::open(dir) {
            let _ = folder.sync_all();
        }
        Ok(())
    }
}

/// Writes a new file only this user may read.
pub fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(data)?;
    file.sync_all()
}

/// Who may open a new access file on Windows: the system, the administrators and its owner.
#[cfg(windows)]
const SECRET_RULES: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;OW)";

/// The same, for a file that belongs to the administrators.
#[cfg(windows)]
const OWNED_RULES: &str = "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;OW)";

/// As [`write_private`], and on Windows only the system, the administrators and this user may open
/// it, from the first moment on: the folders there hand their rules on to the files in them, and
/// `write_private` leaves whatever the folder says.
pub(crate) fn write_secret(path: &Path, data: &[u8]) -> io::Result<()> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::ERROR_INVALID_OWNER;
        // An installation runs as an administrator, and a file made then belongs to that one user
        // (with the built-in administrator, or with UAC off, always), whom the service, which runs
        // as the system, then does not trust. So it is made as the administrators', which the
        // elevated token of an administrator may do.
        let mut file = match crate::real::create_file(path, OWNED_RULES) {
            // Not an administrator: the file belongs to the user who makes it, and so it does when
            // this user is the one who runs the agent.
            Err(error) if error.raw_os_error() == Some(ERROR_INVALID_OWNER.cast_signed()) => {
                crate::real::create_file(path, SECRET_RULES)?
            }
            made => made?,
        };
        file.write_all(data)?;
        file.sync_all()
    }
    #[cfg(not(windows))]
    write_private(path, data)
}

/// The folder of the agent, if it is not there: on Windows for the system, the administrators and
/// this user alone, whatever the folder above hands on.
pub(crate) fn make_folder(dir: &Path) -> io::Result<()> {
    #[cfg(windows)]
    if !dir.exists() {
        if let Some(parent) = dir.parent() {
            fs::create_dir_all(parent)?;
        }
        const RULES: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;OW)";
        return match crate::real::make_folder(dir, RULES) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            made => made,
        };
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        if let Some(parent) = dir.parent() {
            fs::create_dir_all(parent)?;
        }
        // Whatever the umask says, `run` refuses a folder that a group can change.
        match fs::DirBuilder::new().mode(0o700).create(dir) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => Ok(()),
            made => made,
        }
    }
    #[cfg(not(unix))]
    fs::create_dir_all(dir)
}

/// Looks at the folder and the file in it, and opens the file itself and never a link: what is
/// looked at and what the caller reads are the same file.
fn open_protected(dir: &Path) -> Result<(File, Readers), AccessError> {
    match folder_weakness(dir) {
        Ok(None) => {}
        Ok(Some(weakness)) => return Err(AccessError::Unprotected(weakness)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(AccessError::Missing),
        Err(error) => return Err(error.into()),
    }
    let file = match open_file(&dir.join(FILE_NAME)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(AccessError::Missing),
        Err(error) if is_link_error(&error) => {
            return Err(AccessError::Unprotected(Weakness::Link))
        }
        Err(error) => return Err(error.into()),
    };
    let readers = match protection(&file)? {
        Err(weakness) => return Err(AccessError::Unprotected(weakness)),
        // Not everybody who may read it needs to: it is made private again, on this handle.
        Ok(Readers::Others) => match harden(&file) {
            Ok(()) => Readers::Owner,
            Err(_) => Readers::Others,
        },
        Ok(readers) => readers,
    };
    Ok((file, readers))
}

#[cfg(windows)]
mod platform {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
    use std::path::Path;

    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_READ_DATA, READ_CONTROL, WRITE_DAC, WRITE_OWNER,
    };

    use super::{AccessError, Readers, Weakness, FILE_NAME, OWNED_RULES, SECRET_RULES};
    use crate::real;

    const REPARSE_POINT: u32 = 0x400;
    const ADMINISTRATORS: &str = "S-1-5-32-544";
    const SYSTEM: &str = "S-1-5-18";

    /// The file itself; with the right to set its rules where the user has it.
    pub fn open_file(path: &Path) -> io::Result<File> {
        let open = |access: u32| {
            OpenOptions::new()
                .access_mode(access)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)
        };
        let reading = FILE_READ_DATA | READ_CONTROL | FILE_READ_ATTRIBUTES;
        match open(reading | WRITE_DAC) {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => open(reading),
            opened => opened,
        }
    }

    pub fn is_link_error(_: &io::Error) -> bool {
        false
    }

    pub fn protection(file: &File) -> io::Result<Result<Readers, Weakness>> {
        if file.metadata()?.file_attributes() & REPARSE_POINT != 0 {
            return Ok(Err(Weakness::Link));
        }
        let exposure = real::exposure(file, false)?;
        Ok(match exposure {
            exposure if exposure.owner_is_other => Err(Weakness::Owner),
            exposure if exposure.others_change => Err(Weakness::Writable),
            exposure if exposure.others_read => Ok(Readers::Others),
            _ => Ok(Readers::Owner),
        })
    }

    pub fn folder_weakness(dir: &Path) -> io::Result<Option<Weakness>> {
        let folder = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(dir)?;
        if folder.metadata()?.file_attributes() & REPARSE_POINT != 0 {
            return Ok(Some(Weakness::Folder));
        }
        let exposure = real::exposure(&folder, true)?;
        Ok((exposure.owner_is_other || exposure.others_change).then_some(Weakness::Folder))
    }

    pub fn replaceable_in(folder: &Path) -> io::Result<bool> {
        let opened = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(folder)?;
        real::others_replace_in(&opened, folder.parent().is_none())
    }

    /// Back to the rules of a new file, on the handle.
    pub fn harden(file: &File) -> io::Result<()> {
        real::set_rules_on(file, SECRET_RULES)
    }

    /// Whether the owner of an access file may be changed to the administrators by an installation
    /// run by `installer`: only when it is that very user. Both are the text of a SID.
    pub fn may_take_over(owner: &str, installer: &str) -> bool {
        !owner.is_empty() && owner == installer
    }

    pub fn take_over(dir: &Path) -> Result<bool, AccessError> {
        match folder_weakness(dir) {
            Ok(None) => {}
            Ok(Some(_)) => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        }
        let opened = OpenOptions::new()
            .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES | WRITE_OWNER | WRITE_DAC)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(dir.join(FILE_NAME));
        let file = match opened {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        if file.metadata()?.file_attributes() & REPARSE_POINT != 0 {
            return Ok(false);
        }
        let owner = real::owner_text(&file)?.unwrap_or_default();
        let administrators = owner == ADMINISTRATORS || owner == SYSTEM;
        if administrators
            || real::exposure(&file, false)?.others_change
            || !may_take_over(&owner, &real::user_text()?)
        {
            return Ok(false);
        }
        real::set_rules_on(&file, OWNED_RULES)?;
        Ok(true)
    }
}

#[cfg(unix)]
mod platform {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
    use std::path::Path;

    use super::{Readers, Weakness};

    /// Root and the agent's own user are who decide.
    fn trusted(owner: u32) -> bool {
        owner == 0 || owner == rustix::process::geteuid().as_raw()
    }

    pub fn open_file(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
    }

    /// `O_NOFOLLOW` fails for a link.
    pub fn is_link_error(error: &io::Error) -> bool {
        error.raw_os_error() == Some(libc::ELOOP)
    }

    pub fn protection(file: &File) -> io::Result<Result<Readers, Weakness>> {
        let meta = file.metadata()?;
        Ok(match meta {
            meta if !trusted(meta.uid()) => Err(Weakness::Owner),
            meta if meta.mode() & 0o022 != 0 => Err(Weakness::Writable),
            meta if meta.mode() & 0o044 != 0 => Ok(Readers::Others),
            _ => Ok(Readers::Owner),
        })
    }

    pub fn folder_weakness(dir: &Path) -> io::Result<Option<Weakness>> {
        let meta = std::fs::metadata(dir)?;
        let open = !trusted(meta.uid()) || meta.mode() & 0o022 != 0;
        Ok(open.then_some(Weakness::Folder))
    }

    /// With the sticky bit, as `/tmp` has it, only the owner of a name takes it away.
    pub fn replaceable_in(folder: &Path) -> io::Result<bool> {
        let meta = std::fs::metadata(folder)?;
        let mode = meta.mode();
        Ok(!trusted(meta.uid()) || (mode & 0o022 != 0 && mode & 0o1000 == 0))
    }

    pub fn harden(file: &File) -> io::Result<()> {
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
    }

    /// Nothing is handed over here: a file of somebody else than root is refused.
    pub fn take_over(_dir: &Path) -> Result<bool, super::AccessError> {
        Ok(false)
    }
}

/// Also for the programs in the hook folder.
pub(crate) use platform::{folder_weakness, protection};
use platform::{harden, is_link_error, open_file, replaceable_in};

/// The nearest folder above `dir` in which somebody else than [`folder_weakness`] trusts can put
/// another folder in the place of the one on the way to it. The places the agent chooses itself
/// have none; one named with `HANGAR_BACKUP_AGENT_DIR` may. Both the way as it is written and the
/// one its links lead to are looked at; a folder that cannot be asked is passed over.
pub fn parent_weakness(dir: &Path) -> Option<PathBuf> {
    let written = std::path::absolute(dir).ok();
    let led = fs::canonicalize(dir).ok();
    [written, led].iter().flatten().find_map(|way| {
        way.ancestors()
            .skip(1)
            .find(|above| replaceable_in(above).unwrap_or(false))
            .map(Path::to_owned)
    })
}

/// The agent's folder: `HANGAR_BACKUP_AGENT_DIR`, else the place the platform keeps state.
pub fn default_dir(platform: Platform, var: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let set = |name: &str| {
        var(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) = set(DIR_VARIABLE) {
        return Some(dir);
    }
    match platform {
        Platform::Windows => set("LOCALAPPDATA").map(|base| base.join("Hangar Backup Agent")),
        Platform::Macos => {
            set("HOME").map(|home| home.join("Library/Application Support/Hangar Backup Agent"))
        }
        Platform::Linux => set("XDG_STATE_HOME")
            .filter(|base| base.is_absolute())
            .or_else(|| set("HOME").map(|home| home.join(".local/state")))
            .map(|base| base.join("hangar-backup-agent")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn a_folder_above_that_others_may_move_things_out_of_is_named() {
        let dir = TempDir::new("access-above");
        let open = dir.path().join("open");
        #[cfg(windows)]
        {
            crate::real::make_folder(&open, "D:P(A;OICI;FA;;;WD)").unwrap();
            assert!(replaceable_in(&open).unwrap());
            let closed = dir.path().join("closed");
            // Everybody may add to it, as to the folder for all users, and remove nothing.
            let rules = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;OW)(A;;0x100007;;;WD)";
            crate::real::make_folder(&closed, rules).unwrap();
            assert!(!replaceable_in(&closed).unwrap());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::create_dir(&open).unwrap();
            for (mode, replaceable) in [(0o777, true), (0o1777, false), (0o755, false)] {
                fs::set_permissions(&open, fs::Permissions::from_mode(mode)).unwrap();
                assert_eq!(replaceable_in(&open).unwrap(), replaceable, "{mode:o}");
            }
            fs::set_permissions(&open, fs::Permissions::from_mode(0o777)).unwrap();
        }
        let agent = open.join("agent");
        fs::create_dir(&agent).unwrap();
        let named = parent_weakness(&agent).unwrap();
        assert!(named.ends_with("open"), "{named:?}");
    }

    fn access() -> Access {
        Access {
            address: "https://nas.local:8480".into(),
            fingerprint: Some(Fingerprint([0xab; 32])),
            device_id: 7,
            token: DeviceToken("tok-secret".into()),
        }
    }

    #[test]
    fn access_comes_back_and_stays_out_of_debug() {
        let dir = TempDir::new("access-roundtrip");
        assert!(matches!(
            Access::load(dir.path()),
            Err(AccessError::Missing)
        ));
        access().save(dir.path()).unwrap();
        assert!(Access::exists(dir.path()));
        assert_eq!(Access::load(dir.path()).unwrap(), access());
        assert!(!format!("{:?}", access()).contains("tok-secret"));
        let plain = Access {
            fingerprint: None,
            ..access()
        };
        plain.save(dir.path()).unwrap();
        assert_eq!(Access::load(dir.path()).unwrap(), plain);
        let leftovers: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(leftovers.len(), 1);
    }

    #[test]
    fn a_damaged_file_is_named_so() {
        let dir = TempDir::new("access-damaged");
        for text in [
            "not json",
            r#"{"address":"ftp://x","fingerprint":null,"device_id":1,"token":"t"}"#,
            r#"{"address":"https://a","fingerprint":"zz","device_id":1,"token":"t"}"#,
            r#"{"address":"https://a","fingerprint":null,"device_id":1,"token":""}"#,
        ] {
            fs::write(dir.path().join(FILE_NAME), text).unwrap();
            assert!(
                matches!(Access::load(dir.path()), Err(AccessError::Damaged)),
                "{text}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("access-mode");
        access().save(dir.path()).unwrap();
        let mode = fs::metadata(dir.path().join(FILE_NAME))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    /// Gives everybody the right to change the file, or only to read it, in the way of the system.
    fn loosen(path: &Path, mode: u32) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        }
        #[cfg(windows)]
        {
            // Inheritance flags on a file make a rule that holds for nothing.
            let right = match (mode & 0o2 != 0, path.is_dir()) {
                (true, true) => "(OI)(CI)(M)",
                (true, false) => "(M)",
                _ => "(R)",
            };
            let granted = std::process::Command::new("icacls")
                .arg(path)
                .args(["/grant", &format!("*S-1-1-0:{right}")])
                .output()
                .unwrap();
            assert!(granted.status.success());
        }
    }

    #[test]
    fn who_can_change_and_read_the_file_is_looked_at() {
        let temp = TempDir::new("access-protected");
        let dir = temp.path().join("agent");
        let path = dir.join(FILE_NAME);
        assert!(matches!(
            Access::check_protected(&dir),
            Err(AccessError::Missing)
        ));
        access().save(&dir).unwrap();
        assert_eq!(Access::check_protected(&dir).unwrap(), Readers::Owner);
        assert_eq!(
            Access::load_protected(&dir).unwrap(),
            (access(), Readers::Owner)
        );
        // Readable by others: made private again, on the handle that is read.
        loosen(&path, 0o644);
        assert_eq!(Access::check_protected(&dir).unwrap(), Readers::Owner);
        loosen(&path, 0o644);
        let (loaded, readers) = Access::load_protected(&dir).unwrap();
        assert_eq!((loaded, readers), (access(), Readers::Owner));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        loosen(&path, 0o666);
        let found = Access::check_protected(&dir);
        assert!(
            matches!(found, Err(AccessError::Unprotected(Weakness::Writable))),
            "{found:?}"
        );
        assert!(matches!(
            Access::load_protected(&dir),
            Err(AccessError::Unprotected(Weakness::Writable))
        ));
        // Saving makes a new file, whatever the old one allowed.
        access().save(&dir).unwrap();
        assert_eq!(Access::check_protected(&dir).unwrap(), Readers::Owner);
    }

    /// Whoever can put a file of their own in the folder can replace the access file.
    #[test]
    fn a_folder_others_can_change_is_refused() {
        let temp = TempDir::new("access-folder");
        let dir = temp.path().join("agent");
        access().save(&dir).unwrap();
        loosen(&dir, 0o777);
        assert!(matches!(
            Access::check_protected(&dir),
            Err(AccessError::Unprotected(Weakness::Folder))
        ));
    }

    /// A new file is made as the administrators', so that the service, which runs as the system and
    /// trusts only these, accepts what an administrator's installation wrote.
    #[cfg(windows)]
    #[test]
    #[ignore = "needs an elevated administrator"]
    fn the_file_of_an_elevated_installation_belongs_to_the_administrators() {
        let temp = TempDir::new("access-owner");
        let dir = temp.path().join("agent");
        access().save(&dir).unwrap();
        let file = fs::File::open(dir.join(FILE_NAME)).unwrap();
        let owner = crate::real::owner_text(&file).unwrap();
        assert_eq!(owner.as_deref(), Some("S-1-5-32-544"));
        assert_eq!(Access::check_protected(&dir).unwrap(), Readers::Owner);
    }

    #[cfg(windows)]
    #[test]
    fn only_the_user_of_the_installation_gives_the_file_to_the_administrators() {
        use super::platform::may_take_over;
        let user = "S-1-5-21-1-2-3-1001";
        assert!(may_take_over(user, user));
        assert!(!may_take_over("S-1-5-21-1-2-3-1002", user));
        assert!(!may_take_over("S-1-5-21-1-2-3-100", user));
        assert!(!may_take_over("", ""));
        assert!(!may_take_over("S-1-5-18", user));
    }

    /// Nothing is taken over without a file, or in a folder that others can change.
    #[cfg(windows)]
    #[test]
    fn nothing_is_taken_over_where_others_could_have_put_it() {
        let temp = TempDir::new("access-takeover-refused");
        let dir = temp.path().join("agent");
        assert!(!Access::take_over(&dir).unwrap());
        access().save(&dir).unwrap();
        loosen(&dir, 0o777);
        assert!(!Access::take_over(&dir).unwrap());
    }

    /// An old installation made as the one administrator who installed: the file belongs to that
    /// user, and the next installation hands it to the administrators.
    #[cfg(windows)]
    #[test]
    #[ignore = "needs an elevated administrator"]
    fn a_file_of_the_single_user_who_installed_goes_to_the_administrators() {
        let temp = TempDir::new("access-takeover");
        let dir = temp.path().join("agent");
        access().save(&dir).unwrap();
        let user = crate::real::user_text().unwrap();
        let owned = std::process::Command::new("icacls")
            .arg(dir.join(FILE_NAME))
            .args(["/setowner", &format!("*{user}")])
            .output()
            .unwrap();
        assert!(owned.status.success());
        assert!(Access::take_over(&dir).unwrap());
        let file = fs::File::open(dir.join(FILE_NAME)).unwrap();
        let owner = crate::real::owner_text(&file).unwrap();
        assert_eq!(owner.as_deref(), Some("S-1-5-32-544"));
        assert_eq!(Access::check_protected(&dir).unwrap(), Readers::Owner);
        assert!(!Access::take_over(&dir).unwrap());
    }

    /// Not elevated, the file belongs to the user who made it, who then runs the agent.
    #[cfg(windows)]
    #[test]
    fn without_administrator_rights_the_file_still_has_an_owner_the_agent_trusts() {
        let temp = TempDir::new("access-owner-plain");
        let dir = temp.path().join("agent");
        access().save(&dir).unwrap();
        let file = fs::File::open(dir.join(FILE_NAME)).unwrap();
        assert!(crate::real::owner_text(&file).unwrap().is_some());
        assert_eq!(Access::check_protected(&dir).unwrap(), Readers::Owner);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_the_file_is_refused() {
        let temp = TempDir::new("access-link");
        let dir = temp.path().join("agent");
        access().save(&dir).unwrap();
        let elsewhere = dir.join("elsewhere");
        fs::rename(dir.join(FILE_NAME), &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.join(FILE_NAME)).unwrap();
        assert!(matches!(
            Access::check_protected(&dir),
            Err(AccessError::Unprotected(Weakness::Link))
        ));
    }

    const STATE: &str = if cfg!(windows) { "C:\\state" } else { "/state" };

    #[test]
    fn the_folder_follows_the_platform() {
        let env = |pairs: &'static [(&str, &str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| OsString::from(value))
            }
        };
        let own = env(&[(DIR_VARIABLE, "/custom"), ("HOME", "/home/me")]);
        let (home, state) = (PathBuf::from("/home/me"), PathBuf::from(STATE));
        assert_eq!(
            default_dir(Platform::Linux, &own),
            Some(PathBuf::from("/custom"))
        );
        let linux = env(&[("HOME", "/home/me")]);
        assert_eq!(
            default_dir(Platform::Linux, &linux),
            Some(home.join(".local/state").join("hangar-backup-agent"))
        );
        let xdg = env(&[("XDG_STATE_HOME", STATE), ("HOME", "/home/me")]);
        assert_eq!(
            default_dir(Platform::Linux, &xdg),
            Some(state.join("hangar-backup-agent"))
        );
        let mac = env(&[("HOME", "/Users/me")]);
        assert_eq!(
            default_dir(Platform::Macos, &mac),
            Some(
                PathBuf::from("/Users/me").join("Library/Application Support/Hangar Backup Agent")
            )
        );
        let windows = env(&[("LOCALAPPDATA", "C:\\Users\\me\\AppData\\Local")]);
        assert_eq!(
            default_dir(Platform::Windows, &windows),
            Some(PathBuf::from("C:\\Users\\me\\AppData\\Local").join("Hangar Backup Agent"))
        );
        assert_eq!(default_dir(Platform::Linux, &env(&[])), None);
    }
}
