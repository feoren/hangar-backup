//! What the icon asks of the desktop besides being there: a notice, the browser, and a word when
//! something cannot be done.

/// Shows a notice of the icon. `icon` is the icon it comes from.
#[cfg(windows)]
pub fn notify(icon: &tray_icon::TrayIcon, title: &str, text: &str) -> std::io::Result<()> {
    use windows_sys::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_INFO, NIIF_WARNING, NIM_MODIFY, NOTIFYICONDATAW,
    };

    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: icon.window_handle().cast(),
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_WARNING,
        ..Default::default()
    };
    fill(&mut data.szInfoTitle, title);
    fill(&mut data.szInfo, text);
    // The number of the icon is private to its library, which counts from 1; changing an icon that
    // is not there does nothing.
    for id in 1..=16 {
        data.uID = id;
        // SAFETY: `data` names its own size, and its texts end with a zero.
        if unsafe { Shell_NotifyIconW(NIM_MODIFY, &raw const data) } != 0 {
            return Ok(());
        }
    }
    Err(std::io::Error::other("the notice could not be shown"))
}

/// As much of `text` as fits, ending with a zero.
#[cfg(windows)]
fn fill(field: &mut [u16], text: &str) {
    let room = field.len().saturating_sub(1);
    let mut length = 0;
    for letter in text.chars() {
        let end = length + letter.len_utf16();
        if end > room {
            break;
        }
        letter.encode_utf16(&mut field[length..end]);
        length = end;
    }
    field[length..].fill(0);
}

/// Through `osascript`, with the words as arguments and never as part of the script.
#[cfg(target_os = "macos")]
pub fn notify(_icon: &tray_icon::TrayIcon, title: &str, text: &str) -> std::io::Result<()> {
    let mut child = std::process::Command::new("/usr/bin/osascript")
        .args(["-e", "on run argv"])
        .args([
            "-e",
            "display notification (item 1 of argv) with title (item 2 of argv)",
        ])
        .args(["-e", "end run", "--", text, title])
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Opens `address`, which the caller has checked and encoded, in the browser.
#[cfg(windows)]
pub fn open_in_browser(address: &str) -> std::io::Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
    let (verb, address) = (wide("open"), wide(address));
    // SAFETY: both texts end with a zero and outlive the call; the other pointers may be null.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            address.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // Above 32 it worked.
    match result as usize > 32 {
        true => Ok(()),
        false => Err(std::io::Error::other("no browser could be started")),
    }
}

#[cfg(target_os = "macos")]
pub fn open_in_browser(address: &str) -> std::io::Result<()> {
    let mut child = std::process::Command::new("/usr/bin/open")
        .arg(address)
        .spawn()?;
    child.wait().map(drop)
}

/// The program has no console: what cannot be done is said in a box.
#[cfg(windows)]
pub fn tell(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING, MB_OK};

    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
    let (title, text) = (wide(title), wide(text));
    // SAFETY: both texts end with a zero and outlive the call; there is no owning window.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONWARNING,
        )
    };
}

#[cfg(target_os = "macos")]
pub fn tell(title: &str, text: &str) {
    eprintln!("{title}: {text}");
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_long_notice_is_cut_between_letters() {
        let mut field = [7_u16; 6];
        fill(&mut field, "abcd\u{1F4BE}");
        assert_eq!(field, [97, 98, 99, 100, 0, 0]);
        fill(&mut field, "ab");
        assert_eq!(field, [97, 98, 0, 0, 0, 0]);
    }
}
