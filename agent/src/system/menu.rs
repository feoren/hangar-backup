//! The entry of the Explorer's menu for a file or folder that shows its earlier versions
//! (ADR 0006). It starts the icon's program with the path, which opens the web interface.

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows_sys::Win32::System::Registry::{
    RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY, REG_SZ, RRF_RT_REG_SZ,
};

/// Below `HKEY_LOCAL_MACHINE`: the menu of every file, for every user.
pub const KEY: &str = r"Software\Classes\*\shell\HangarBackupVersions";
/// The same for every folder.
pub const FOLDER_KEY: &str = r"Software\Classes\Directory\shell\HangarBackupVersions";

/// In the display language of whoever installs, as the icon beside the clock chooses it: the
/// format of dates and numbers may be that of another country.
pub fn label() -> &'static str {
    label_for(&sys_locale::get_locale().unwrap_or_default())
}

fn label_for(tag: &str) -> &'static str {
    let language = tag.split(['-', '_', '\0']).next().unwrap_or_default();
    match language {
        "de" => "Frühere Versionen (Hangar Backup)",
        "el" => "Προηγούμενες εκδόσεις (Hangar Backup)",
        "es" => "Versiones anteriores (Hangar Backup)",
        "fr" => "Versions précédentes (Hangar Backup)",
        "it" => "Versioni precedenti (Hangar Backup)",
        "ja" => "以前のバージョン (Hangar Backup)",
        "pl" => "Poprzednie wersje (Hangar Backup)",
        "pt" => "Versões anteriores (Hangar Backup)",
        "ru" => "Предыдущие версии (Hangar Backup)",
        "tr" => "Önceki sürümler (Hangar Backup)",
        "zh" => "早期版本 (Hangar Backup)",
        _ => "Earlier versions (Hangar Backup)",
    }
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// The unnamed value of `key` below `root`, which is made if it is not there.
fn set(root: HKEY, key: &str, value: &str) -> io::Result<()> {
    let (key, value) = (wide(key), wide(value));
    let size = u32::try_from(value.len() * 2).map_err(|_| io::ErrorKind::InvalidInput)?;
    // SAFETY: both strings end with a zero and outlive the call, a null name is the unnamed value,
    // and `size` is the length of the text in bytes.
    let code = unsafe {
        RegSetKeyValueW(
            root,
            key.as_ptr(),
            ptr::null(),
            REG_SZ,
            value.as_ptr().cast(),
            size,
        )
    };
    match code {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(code.cast_signed())),
    }
}

/// `%1` is the file or folder; a name cannot hold a quote, so the quotes keep it one argument.
fn command(program: &Path) -> String {
    format!("\"{}\" --versions \"%1\"", program.display())
}

pub fn add(root: HKEY, key: &str, program: &Path, label: &str) -> io::Result<()> {
    set(root, key, label)?;
    set(root, &format!(r"{key}\command"), &command(program))
}

/// The unnamed value of `key`; `None` without one.
fn value(root: HKEY, key: &str) -> Option<String> {
    let key = wide(key);
    let mut text = [0_u16; 512];
    let mut size = size_of_val(&text) as u32;
    // SAFETY: the key ends with a zero, a null name is the unnamed value, and the call writes at
    // most `size` bytes into `text`.
    let code = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            ptr::null(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &raw mut size,
        )
    };
    let length = (size as usize / 2).saturating_sub(1);
    (code == 0).then(|| String::from_utf16_lossy(&text[..length.min(text.len())]))
}

/// Both entries, for files and for folders.
pub fn add_all(root: HKEY, keys: [&str; 2], program: &Path, label: &str) -> io::Result<()> {
    keys.into_iter()
        .try_for_each(|key| add(root, key, program, label))
}

/// Brings the entries of an earlier version up to date, with the label chosen on installing: the
/// service that does this runs as the system, which has a language of its own. Without the entry
/// for files nothing is made.
pub fn refresh(root: HKEY, keys: [&str; 2], program: &Path) -> io::Result<()> {
    match value(root, keys[0]) {
        Some(label) => add_all(root, keys, program, &label),
        None => Ok(()),
    }
}

/// That there is none is fine.
pub fn remove(root: HKEY, key: &str) -> io::Result<()> {
    let key = wide(key);
    // SAFETY: the string ends with a zero and outlives the call.
    match unsafe { RegDeleteTreeW(root, key.as_ptr()) } {
        0 | ERROR_FILE_NOT_FOUND => Ok(()),
        code => Err(io::Error::from_raw_os_error(code.cast_signed())),
    }
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::System::Registry::HKEY_CURRENT_USER;

    use super::*;

    fn read(key: &str) -> Option<String> {
        value(HKEY_CURRENT_USER, key)
    }

    /// Under a key of the test alone, never where the Explorer looks.
    #[test]
    fn the_entry_comes_and_goes() {
        let base = format!(r"Software\HangarBackupTest-{}", std::process::id());
        let key = format!(r"{base}\shell\Versions");
        let program = Path::new(r"C:\Program Files\Hangar Backup\hangar-backup-tray.exe");
        add(HKEY_CURRENT_USER, &key, program, "Earlier").unwrap();
        assert_eq!(read(&key).as_deref(), Some("Earlier"));
        assert_eq!(
            read(&format!(r"{key}\command")).as_deref(),
            Some(r#""C:\Program Files\Hangar Backup\hangar-backup-tray.exe" --versions "%1""#)
        );
        remove(HKEY_CURRENT_USER, &key).unwrap();
        assert_eq!(read(&key), None);
        remove(HKEY_CURRENT_USER, &key).unwrap();
        remove(HKEY_CURRENT_USER, &base).unwrap();
        assert_eq!(read(&base), None);
    }

    #[test]
    fn an_update_adds_the_entry_for_folders_and_keeps_the_label() {
        let base = format!(r"Software\HangarBackupRefreshTest-{}", std::process::id());
        let (files, folders) = (format!(r"{base}\files"), format!(r"{base}\folders"));
        let keys = [files.as_str(), folders.as_str()];
        let program = Path::new(r"C:\Program Files\Hangar Backup\hangar-backup-tray.exe");
        // Nobody installed an entry: none is made.
        refresh(HKEY_CURRENT_USER, keys, program).unwrap();
        assert_eq!(read(&folders), None);
        add(HKEY_CURRENT_USER, &files, program, "Frühere").unwrap();
        refresh(HKEY_CURRENT_USER, keys, program).unwrap();
        assert_eq!(read(&folders).as_deref(), Some("Frühere"));
        assert_eq!(
            read(&format!(r"{folders}\command")).as_deref(),
            Some(r#""C:\Program Files\Hangar Backup\hangar-backup-tray.exe" --versions "%1""#)
        );
        remove(HKEY_CURRENT_USER, &base).unwrap();
        assert_eq!(read(&files), None);
    }

    #[test]
    fn the_label_follows_the_language() {
        assert!(label_for("de-AT").starts_with("Fr"));
        assert!(label_for("nl-NL").starts_with("Earlier"));
        assert!(!label().is_empty());
    }
}
