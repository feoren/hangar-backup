//! A password typed at a terminal, which does not show it.

use std::io::{self, BufRead as _, IsTerminal as _, Write as _};

use zeroize::Zeroizing;

use crate::undone::undone;

/// Asks on the terminal. Without one the password is the first line of the input, for scripts.
pub fn ask(question: &str) -> io::Result<Zeroizing<String>> {
    let stdin = io::stdin();
    if !stdin.is_terminal() {
        return line();
    }
    eprint!("{question}");
    io::stderr().flush()?;
    // An error where the terminal cannot hide it: better no password than one on the screen.
    // Kept where Ctrl+C finds it.
    undone().hidden = Some(Hidden::start()?);
    let typed = line();
    undone().hidden = None;
    // The Enter was not shown either.
    eprintln!();
    typed
}

fn line() -> io::Result<Zeroizing<String>> {
    let mut line = Zeroizing::new(String::new());
    if io::stdin().lock().read_line(&mut line)? == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let len = line.trim_end_matches(['\r', '\n']).len();
    line.truncate(len);
    Ok(line)
}

/// The terminal shows again what is typed once this is dropped.
#[cfg(unix)]
pub struct Hidden(rustix::termios::Termios);

#[cfg(unix)]
impl Hidden {
    fn start() -> io::Result<Self> {
        use rustix::termios::{tcgetattr, tcsetattr, LocalModes, OptionalActions};
        let before = tcgetattr(io::stdin())?;
        let mut quiet = before.clone();
        quiet.local_modes.remove(LocalModes::ECHO);
        // What was typed too early goes as well.
        tcsetattr(io::stdin(), OptionalActions::Flush, &quiet)?;
        Ok(Self(before))
    }
}

#[cfg(unix)]
impl Drop for Hidden {
    fn drop(&mut self) {
        use rustix::termios::{tcsetattr, OptionalActions};
        let _ = tcsetattr(io::stdin(), OptionalActions::Now, &self.0);
    }
}

#[cfg(windows)]
pub struct Hidden(windows_sys::Win32::System::Console::CONSOLE_MODE);

#[cfg(windows)]
impl Hidden {
    fn start() -> io::Result<Self> {
        use std::os::windows::io::AsRawHandle as _;
        use windows_sys::Win32::System::Console::{
            GetConsoleMode, SetConsoleMode, ENABLE_ECHO_INPUT,
        };
        let console = io::stdin().as_raw_handle();
        let mut before = 0;
        // SAFETY: the handle of this program's input is open as long as it runs, and `before`
        // outlives the call.
        if unsafe { GetConsoleMode(console, &mut before) } == 0 {
            return Err(io::Error::other(
                "this window cannot hide a password; use another terminal, or pass it on as input",
            ));
        }
        // SAFETY: as above, without a pointer.
        if unsafe { SetConsoleMode(console, before & !ENABLE_ECHO_INPUT) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(before))
    }
}

#[cfg(windows)]
impl Drop for Hidden {
    fn drop(&mut self) {
        use std::os::windows::io::AsRawHandle as _;
        // SAFETY: as in `start`.
        unsafe {
            windows_sys::Win32::System::Console::SetConsoleMode(
                io::stdin().as_raw_handle(),
                self.0,
            );
        }
    }
}
