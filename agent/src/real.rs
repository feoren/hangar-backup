//! Where open files and folders lie on Windows, as the system says it and not as they were asked for.

use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io;
use std::mem::offset_of;
use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::path::{Component, Path, PathBuf};
use std::ptr;

use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
use windows_sys::Win32::Foundation::{
    LocalFree, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, GENERIC_ALL, GENERIC_READ, GENERIC_WRITE,
    INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    EqualSid, GetAce, GetSecurityDescriptorDacl, GetSecurityDescriptorGroup,
    GetSecurityDescriptorOwner, GetTokenInformation, IsWellKnownSid, TokenUser,
    WinBuiltinAdministratorsSid, WinLocalSystemSid, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
    DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, INHERIT_ONLY_ACE,
    OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, CreateFileW, FileFullDirectoryInfo, FileFullDirectoryRestartInfo,
    GetFileInformationByHandleEx, GetFinalPathNameByHandleW, CREATE_NEW, DELETE, FILE_APPEND_DATA,
    FILE_ATTRIBUTE_NORMAL, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_FULL_DIR_INFO, FILE_NAME_NORMALIZED, FILE_NAME_OPENED, FILE_READ_ATTRIBUTES,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA,
    MAXIMUM_REPARSE_DATA_BUFFER_SIZE, READ_CONTROL, VOLUME_NAME_DOS, VOLUME_NAME_NT, WRITE_DAC,
    WRITE_OWNER,
};
use windows_sys::Win32::System::Ioctl::FSCTL_GET_REPARSE_POINT;
use windows_sys::Win32::System::LibraryLoader::{
    SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows_sys::Win32::System::SystemInformation::{OSVERSIONINFOEXW, OSVERSIONINFOW};
use windows_sys::Win32::System::SystemServices::{
    ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE, IO_REPARSE_TAG_MOUNT_POINT,
    IO_REPARSE_TAG_SYMLINK, VER_NT_WORKSTATION,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::System::IO::DeviceIoControl;

/// Whether `path` is one name below `folder`. The start of a share has no slash at its end, the
/// paths below it have one there, and to the standard library these are different.
pub fn lies_in(path: &Path, folder: &Path) -> bool {
    let mut rest = match path.strip_prefix(folder) {
        Ok(rest) => rest.components(),
        Err(_) => return false,
    }
    .filter(|part| *part != Component::RootDir);
    matches!(
        (rest.next(), rest.next()),
        (Some(Component::Normal(_)), None)
    )
}

/// Where an open file or folder lies, without any link on the way.
pub fn real_path(file: &File) -> io::Result<PathBuf> {
    // Not every drive has a letter the system can tell, and not every share knows the names on its
    // disk. What is compared was asked for in the same way.
    path_as(file, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS)
        .or_else(|_| path_as(file, FILE_NAME_NORMALIZED | VOLUME_NAME_NT))
        .or_else(|_| path_as(file, FILE_NAME_OPENED | VOLUME_NAME_DOS))
}

/// Where an open file lies in the system's own names (`\Device\HarddiskVolumeShadowCopy3\...`),
/// the only form a shadow copy has.
pub fn real_path_nt(file: &File) -> io::Result<PathBuf> {
    path_as(file, FILE_NAME_NORMALIZED | VOLUME_NAME_NT)
}

fn path_as(file: &File, form: u32) -> io::Result<PathBuf> {
    let mut path = vec![0_u16; 512];
    loop {
        let room = u32::try_from(path.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        // SAFETY: the handle is open for as long as `file` lives, and the call writes at most
        // `room` units into `path`.
        let length = unsafe {
            GetFinalPathNameByHandleW(file.as_raw_handle(), path.as_mut_ptr(), room, form)
        } as usize;
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length < path.len() {
            path.truncate(length);
            return Ok(OsString::from_wide(&path).into());
        }
        path.resize(length + 1, 0);
    }
}

/// The names in an open folder, from the handle and not from a path that may lead elsewhere by now.
/// With an error it is not everything.
pub fn list(folder: &File) -> (Vec<OsString>, Option<io::Error>) {
    const NAME: usize = offset_of!(FILE_FULL_DIR_INFO, FileName);
    // Numbers of 8 bytes, because the entries begin at such.
    let mut buffer = vec![0_u64; 8 * 1024];
    let room = buffer.len() * size_of::<u64>();
    let mut names = Vec::new();
    let mut class = FileFullDirectoryRestartInfo;
    loop {
        // SAFETY: the handle is open for as long as `folder` lives, and the call writes at most
        // `room` bytes into `buffer`.
        let read = unsafe {
            GetFileInformationByHandleEx(
                folder.as_raw_handle(),
                class,
                buffer.as_mut_ptr().cast(),
                room as u32,
            )
        };
        if read == 0 {
            let error = io::Error::last_os_error();
            let code = error.raw_os_error().map(i32::cast_unsigned);
            // Some file systems have not even "." in an empty folder.
            let over = code == Some(ERROR_NO_MORE_FILES)
                || (code == Some(ERROR_FILE_NOT_FOUND) && names.is_empty());
            return (names, (!over).then_some(error));
        }
        class = FileFullDirectoryInfo;
        let mut at = 0;
        loop {
            if at + size_of::<FILE_FULL_DIR_INFO>() > room {
                return (names, Some(io::ErrorKind::InvalidData.into()));
            }
            // SAFETY: the whole structure lies in `buffer`, as just checked, and every pattern of
            // bits is a value of these numbers.
            let (next, bytes) = unsafe {
                let entry = buffer.as_ptr().byte_add(at).cast::<FILE_FULL_DIR_INFO>();
                (
                    (&raw const (*entry).NextEntryOffset).read_unaligned() as usize,
                    (&raw const (*entry).FileNameLength).read_unaligned() as usize,
                )
            };
            if at + NAME + bytes > room {
                return (names, Some(io::ErrorKind::InvalidData.into()));
            }
            let name: Vec<u16> = (0..bytes / 2)
                // SAFETY: each of these units lies in `buffer`, as just checked.
                .map(|unit| unsafe {
                    let first = buffer.as_ptr().byte_add(at + NAME).cast::<u16>();
                    first.add(unit).read_unaligned()
                })
                .collect();
            let name = OsString::from_wide(&name);
            if name != "." && name != ".." {
                names.push(name);
            }
            if next == 0 {
                break;
            }
            at += next;
        }
    }
}

/// What belongs to Windows itself.
const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

/// Every right to turn a folder into a link, to change where one leads, or to get these rights.
const CHANGES: u32 = FILE_WRITE_DATA
    | FILE_APPEND_DATA
    | FILE_WRITE_EA
    | FILE_WRITE_ATTRIBUTES
    | DELETE
    | WRITE_DAC
    | WRITE_OWNER
    | GENERIC_WRITE
    | GENERIC_ALL;

/// Whether nobody who could not read it anyway decided where this link leads. The handle needs
/// `READ_CONTROL`.
pub fn is_link_trusted(link: &File) -> io::Result<bool> {
    // SAFETY: `own_user` hands over a valid SID.
    let system = own_user(|own| unsafe { IsWellKnownSid(own, WinLocalSystemSid) != 0 })?;
    may_follow(link, system)
}

/// The link has to belong to the system, the administrators or the user of this program. Whoever may
/// write to a folder can turn it into a link and it keeps its owner, so for an agent that reads
/// everything (`system`) nobody else may change it either.
fn may_follow(link: &File, system: bool) -> io::Result<bool> {
    let mut owner: PSID = ptr::null_mut();
    let mut list: *mut ACL = ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: the handle is open for as long as `link` lives, and the results outlive the call.
    let code = unsafe {
        GetSecurityInfo(
            link.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &raw mut owner,
            ptr::null_mut(),
            &raw mut list,
            ptr::null_mut(),
            &raw mut descriptor,
        )
    };
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code.cast_signed()));
    }
    let trusted = || {
        // SAFETY: `owner` points into `descriptor`, which is freed only below.
        if owner.is_null() || !unsafe { is_trusted(owner) }? {
            return Ok(false);
        }
        // SAFETY: so does `list`.
        Ok(!system || unsafe { is_closed(list) }?)
    };
    let trusted = trusted();
    // SAFETY: the system allocated it above, and nothing uses it any more.
    unsafe { LocalFree(descriptor) };
    trusted
}

/// The owner, whoever that is.
const OWNER_RIGHTS: &str = "S-1-3-4";

/// Whether nobody but those trusted has one of the rights in [`CHANGES`]. What is denied to somebody
/// is not looked at: that can only be too strict.
///
/// # Safety
/// `list` has to be null or a valid list.
unsafe fn is_closed(list: *const ACL) -> io::Result<bool> {
    // Without a list everybody may do everything.
    if list.is_null() {
        return Ok(false);
    }
    // SAFETY: the caller vouches for the list.
    for index in 0..u32::from(unsafe { (*list).AceCount }) {
        let mut entry = ptr::null_mut();
        // SAFETY: as above, and the call writes the address of an entry of this list.
        if unsafe { GetAce(list, index, &raw mut entry) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: every entry begins with this header.
        let header = unsafe { entry.cast::<ACE_HEADER>().read_unaligned() };
        // Only for what is made in the folder later.
        if u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 {
            continue;
        }
        match u32::from(header.AceType) {
            ACCESS_ALLOWED_ACE_TYPE => {}
            ACCESS_DENIED_ACE_TYPE => continue,
            // Conditions and the like, which files hardly have.
            _ => return Ok(false),
        }
        let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
        // SAFETY: an entry of this type has this structure, with the SID at its end.
        let (mask, sid) = unsafe {
            let mask = (&raw const (*entry).Mask).read_unaligned();
            (mask, (&raw mut (*entry).SidStart).cast())
        };
        // SAFETY: the SID lies in the list.
        let trusted = || unsafe {
            Ok::<_, io::Error>(text_of(sid).as_deref() == Some(OWNER_RIGHTS) || is_trusted(sid)?)
        };
        if mask & CHANGES != 0 && !trusted()? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn wide_text(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// Where an open link leads, from the handle: its path may have another one by now. The same as
/// `std::fs::read_link`.
pub fn link_target(link: &File) -> io::Result<PathBuf> {
    // Numbers of 4 bytes, because the structure begins at such.
    let mut buffer = vec![0_u32; MAXIMUM_REPARSE_DATA_BUFFER_SIZE as usize / 4];
    let mut length = 0;
    // SAFETY: the handle is open for as long as `link` lives, and the call writes at most the size
    // of `buffer` into it.
    let read = unsafe {
        DeviceIoControl(
            link.as_raw_handle(),
            FSCTL_GET_REPARSE_POINT,
            ptr::null(),
            0,
            buffer.as_mut_ptr().cast(),
            MAXIMUM_REPARSE_DATA_BUFFER_SIZE,
            &raw mut length,
            ptr::null_mut(),
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    let bytes: Vec<u8> = buffer.iter().flat_map(|part| part.to_ne_bytes()).collect();
    let bytes = &bytes[..bytes.len().min(length as usize)];
    target_in(bytes).ok_or_else(|| io::ErrorKind::InvalidData.into())
}

/// Reads `REPARSE_DATA_BUFFER`: the kind, two lengths, then for both kinds of links the place and
/// length of the target and of a text for people, and for symbolic links flags.
fn target_in(data: &[u8]) -> Option<PathBuf> {
    let number = |at: usize| {
        let bytes = data.get(at..at + 2)?;
        Some(usize::from(u16::from_le_bytes([bytes[0], bytes[1]])))
    };
    let tag = u32::from_le_bytes(data.get(..4)?.try_into().ok()?);
    let names = match tag {
        IO_REPARSE_TAG_MOUNT_POINT => 16,
        IO_REPARSE_TAG_SYMLINK => 20,
        _ => return None,
    };
    let begin = names + number(8)?;
    let name = data.get(begin..begin + number(10)?)?;
    let units: Vec<u16> = name
        .chunks(2)
        .map(|unit| Some(u16::from_le_bytes(unit.try_into().ok()?)))
        .collect::<Option<_>>()?;
    let is = |at: usize, text: &str| {
        units
            .get(at..)
            .is_some_and(|rest| rest.starts_with(&wide_text(text)))
    };
    // `\??\` is how the kernel writes `\\?\`, and a path with a drive or a server needs neither.
    let (before, rest) = match () {
        () if is(0, r"\??\UNC\") => (r"\\", &units[8..]),
        () if is(0, r"\??\") && is(5, ":") => ("", &units[4..]),
        () if is(0, r"\??\") => (r"\\?\", &units[4..]),
        () => ("", &units[..]),
    };
    let mut name = wide_text(before);
    name.extend(rest);
    Some(OsString::from_wide(&name).into())
}

/// # Safety
/// `sid` has to be a valid one.
unsafe fn is_trusted(sid: PSID) -> io::Result<bool> {
    // SAFETY: the caller vouches for `sid`.
    let known = unsafe {
        IsWellKnownSid(sid, WinLocalSystemSid) != 0
            || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
            || text_of(sid).as_deref() == Some(TRUSTED_INSTALLER)
    };
    // SAFETY: as above, and `own_user` hands over a valid one.
    Ok(known || own_user(|own| unsafe { EqualSid(own, sid) != 0 })?)
}

/// # Safety
/// `sid` has to be a valid one.
unsafe fn text_of(sid: PSID) -> Option<String> {
    let mut text = ptr::null_mut();
    // SAFETY: the caller vouches for `sid`, and the call writes the address of a string.
    if unsafe { ConvertSidToStringSidW(sid, &raw mut text) } == 0 {
        return None;
    }
    let mut length = 0;
    // SAFETY: the string ends with a zero, nothing is read behind that, and it is freed only after
    // its last use.
    unsafe {
        while *text.add(length) != 0 {
            length += 1;
        }
        let found = String::from_utf16(std::slice::from_raw_parts(text, length)).ok();
        LocalFree(text.cast());
        found
    }
}

/// Asks about the user of this program, whose SID is valid only for that long.
fn own_user(ask: impl FnOnce(PSID) -> bool) -> io::Result<bool> {
    let mut token = ptr::null_mut();
    // SAFETY: the handle of this process is always valid, and `token` outlives the call.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call above has just made the handle, and nothing else closes it.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    // Room for the structure and the longest SID behind it, at an address fit for pointers.
    let mut user = [0_u64; 32];
    let mut length = 0;
    // SAFETY: the token is open, and the call writes at most the size of `user` into it.
    let read = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            user.as_mut_ptr().cast(),
            size_of_val(&user) as u32,
            &raw mut length,
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call above has put the structure there, and its SID points into `user`.
    let own = unsafe { user.as_ptr().cast::<TOKEN_USER>().read() };
    Ok(ask(own.User.Sid))
}

/// Who may do what, read from SDDL.
struct Rules(PSECURITY_DESCRIPTOR);

impl Rules {
    fn parse(text: &str) -> io::Result<Self> {
        let text = wide(text.as_ref());
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: the text ends with a zero, `descriptor` outlives the call, and the size may be
        // left out.
        let parsed = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &raw mut descriptor,
                ptr::null_mut(),
            )
        };
        match parsed {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(Self(descriptor)),
        }
    }
}

impl Drop for Rules {
    fn drop(&mut self) {
        // SAFETY: the system allocated it for `parse`, and nothing uses it any more.
        unsafe { LocalFree(self.0) };
    }
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// Makes a folder with these rules (SDDL) about who may do what, and nothing from the folder above
/// unless they say so.
pub fn make_folder(path: &Path, rules: &str) -> io::Result<()> {
    let rules = Rules::parse(rules)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: rules.0,
        bInheritHandle: 0,
    };
    let path = wide(path.as_os_str());
    // SAFETY: the path ends with a zero, and the attributes and their descriptor outlive the call.
    match unsafe { CreateDirectoryW(path.as_ptr(), &raw const attributes) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Makes a new file, for reading and writing, with these rules (SDDL) from the first moment on:
/// nobody else can open it in between, and it is shared neither for deleting nor for renaming.
/// Fails when the name is taken, and never follows a link.
pub fn create_file(path: &Path, rules: &str) -> io::Result<File> {
    let rules = Rules::parse(rules)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: rules.0,
        bInheritHandle: 0,
    };
    let path = wide(path.as_os_str());
    // SAFETY: the path ends with a zero, and the attributes and their descriptor outlive the call.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &raw const attributes,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle is new, valid and owned by nobody else.
    Ok(File::from(unsafe { OwnedHandle::from_raw_handle(handle) }))
}

/// As [`make_folder`], for a folder that is there already, and for what it hands on to everything in
/// it. Fails for a link.
pub fn set_rules(path: &Path, rules: &str) -> io::Result<()> {
    let rules = Rules::parse(rules)?;
    let (mut owner, mut group) = (ptr::null_mut(), ptr::null_mut());
    let mut list: *mut ACL = ptr::null_mut();
    let (mut present, mut defaulted) = (0, 0);
    // SAFETY: the descriptor is valid as long as `rules` lives, and the results, which point into
    // it, outlive the calls.
    let read = unsafe {
        GetSecurityDescriptorOwner(rules.0, &raw mut owner, &raw mut defaulted) != 0
            && GetSecurityDescriptorGroup(rules.0, &raw mut group, &raw mut defaulted) != 0
            && GetSecurityDescriptorDacl(
                rules.0,
                &raw mut present,
                &raw mut list,
                &raw mut defaulted,
            ) != 0
    };
    if !read {
        return Err(io::Error::last_os_error());
    }
    // Without a list everybody may do everything.
    if present == 0 || list.is_null() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut what = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
    let mut access = FILE_READ_ATTRIBUTES | READ_CONTROL | WRITE_DAC;
    if !owner.is_null() {
        what |= OWNER_SECURITY_INFORMATION;
        access |= WRITE_OWNER;
    }
    if !group.is_null() {
        what |= GROUP_SECURITY_INFORMATION;
        access |= WRITE_OWNER;
    }
    let folder = OpenOptions::new()
        .access_mode(access)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    if !folder.metadata()?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    // SAFETY: the handle is open, and everything the pointers lead to lives as long as `rules`.
    let code = unsafe {
        SetSecurityInfo(
            folder.as_raw_handle(),
            SE_FILE_OBJECT,
            what,
            owner,
            group,
            list,
            ptr::null(),
        )
    };
    match code {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(code.cast_signed())),
    }
}

/// Libraries come from the system's folder only and not from the one this program lies in: there
/// somebody could have put one of theirs, for an administrator to start.
pub fn only_system_libraries() {
    // SAFETY: the call takes a number and changes only where libraries are looked for later.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

/// Version and build of Windows, as `(10, 0, 26100)`, and whether it is one for servers.
pub fn windows_version() -> Option<((u32, u32, u32), bool)> {
    let mut info = OSVERSIONINFOEXW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOEXW>() as u32,
        ..Default::default()
    };
    // SAFETY: the longer structure may stand for the shorter one when it names its own size, and it
    // outlives the call.
    let status = unsafe { RtlGetVersion((&raw mut info).cast::<OSVERSIONINFOW>()) };
    let version = (info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber);
    let server = u32::from(info.wProductType) != VER_NT_WORKSTATION;
    (status == 0).then_some((version, server))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn only_what_is_directly_in_a_folder_lies_in_it() {
        for (path, folder, inside) in [
            (r"\\?\C:\a", r"\\?\C:\", true),
            (r"\\?\C:\a\b", r"\\?\C:\a", true),
            (r"\\?\C:\a\b", r"\\?\C:\", false),
            (r"\\?\C:\ab", r"\\?\C:\a", false),
            (r"\\?\C:\a", r"\\?\C:\a", false),
            (r"\\?\UNC\nas\share\a", r"\\?\UNC\nas\share", true),
            (r"\\?\UNC\nas\share\a\b", r"\\?\UNC\nas\share", false),
            (r"\\?\UNC\nas\other\a", r"\\?\UNC\nas\share", false),
            (r"\\?\UNC\nas\share\", r"\\?\UNC\nas\share", false),
        ] {
            assert_eq!(lies_in(path.as_ref(), folder.as_ref()), inside, "{path}");
        }
    }

    /// As for the folder of the secrets, when somebody has made it before.
    #[test]
    fn a_folder_that_is_there_gets_the_rules_too() {
        let dir = TempDir::new("real-rules");
        let folder = dir.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("before"), "").unwrap();
        // Everybody may look, and nobody may read or write.
        set_rules(&folder, "D:P(A;OICI;0x120080;;;WD)").unwrap();
        for name in ["before", "after"] {
            let denied = std::fs::write(folder.join(name), "").unwrap_err();
            assert_eq!(denied.kind(), io::ErrorKind::PermissionDenied, "{name}");
        }
        set_rules(&folder, "D:P(A;OICI;FA;;;WD)").unwrap();
        std::fs::write(folder.join("before"), "").unwrap();
        // Without rules it would be open to everybody.
        set_rules(&folder, "O:BA").unwrap_err();
    }

    fn itself(path: &Path) -> File {
        OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .unwrap()
    }

    /// Somebody who may write to a folder of an administrator can turn it into a link, and the
    /// administrator still owns it.
    #[test]
    fn the_system_follows_no_link_others_may_change() {
        let dir = TempDir::new("real-link");
        let folder = dir.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        // Everybody is named in each, so that this test can clean up.
        for (rules, closed) in [
            ("D:P(A;;FR;;;WD)(A;;FA;;;SY)(A;;FA;;;BA)", true),
            ("D:P(A;;FR;;;WD)(A;;FA;;;OW)", true),
            ("D:P(A;;FR;;;WD)(A;OICIIO;FA;;;AU)", true),
            ("D:P(A;;FR;;;WD)(A;;0x1301bf;;;AU)", false),
            // Only to write attributes is enough for that.
            ("D:P(A;;FR;;;WD)(A;;0x100;;;BU)", false),
            ("D:P(A;;FA;;;WD)", false),
        ] {
            set_rules(&folder, rules).unwrap();
            let link = itself(&folder);
            assert_eq!(may_follow(&link, true).unwrap(), closed, "{rules}");
            assert!(may_follow(&link, false).unwrap(), "{rules}");
        }
    }

    #[test]
    fn links_of_the_system_itself_are_followed() {
        for path in [r"C:\Users\All Users", r"C:\Documents and Settings"] {
            if let Ok(meta) = std::fs::symlink_metadata(path) {
                assert!(meta.is_symlink());
                assert!(may_follow(&itself(path.as_ref()), true).unwrap(), "{path}");
            }
        }
    }

    #[test]
    fn a_handle_says_where_its_link_leads() {
        let dir = TempDir::new("real-target");
        let link = dir.path().join("link");
        let plain = |path: &Path| path.to_str().unwrap().replace(r"\\?\", "");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J", &plain(&link), &plain(dir.path())])
            .output()
            .unwrap();
        assert!(made.status.success());
        let mut links = vec![link.clone()];
        links.extend(
            [r"C:\Users\All Users", r"C:\Documents and Settings"]
                .map(PathBuf::from)
                .into_iter()
                .filter(|path| path.symlink_metadata().is_ok()),
        );
        // Needs a right that not everybody has.
        let relative = dir.path().join("relative");
        if std::os::windows::fs::symlink_dir(r"..\other", &relative).is_ok() {
            links.push(relative);
        }
        for path in links {
            let target = link_target(&itself(&path)).unwrap();
            assert_eq!(target, std::fs::read_link(&path).unwrap());
        }
        link_target(&itself(dir.path())).unwrap_err();
        assert!(target_in(&[]).is_none());
        let target = |text: &str| {
            let name: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let mut data = IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes().to_vec();
            data.extend([0; 6]);
            data.extend(u16::try_from(name.len()).unwrap().to_le_bytes());
            data.extend([0; 4]);
            data.extend(name);
            target_in(&data).unwrap()
        };
        for (kernel, path) in [
            (r"\??\C:\a", r"C:\a"),
            (r"\??\UNC\server\share\a", r"\\server\share\a"),
            (r"\??\Volume{1}\", r"\\?\Volume{1}\"),
            (r"..\a", r"..\a"),
            ("", ""),
        ] {
            assert_eq!(target(kernel), Path::new(path));
        }
        // A target that begins or ends behind the end.
        let mut data = IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes().to_vec();
        data.extend([0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0]);
        assert!(target_in(&data).is_none());
    }
}
