//! The console and the computer as the rescue stick has them: the terminal on standard input and
//! output, and the helpers of the stick (`tools/rescue-stick/README.md`), started with their
//! arguments, never through a shell.

use std::io::{self, Write as _};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use hangar_backup_protocol::disk::{DiskId, DiskInfo};

use super::flow::{self, parse_never, Card, Config, Exit, Machine, Never};
use super::screen::{ansi, Key, Screen, Term};
use crate::disks::write::Target;
use crate::disks::{self, DiskError};

/// Memory, gone with the computer's power.
const STATE: &str = "/run/hangar-backup-rescue/session.json";

/// What `tools/rescue-stick/README.md` says an exit code does.
const AGAIN: u8 = 10;
const RESTART: u8 = 11;
const POWER_OFF: u8 = 12;

pub fn run() -> u8 {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build();
    let (runtime, mut console) = match (runtime, Console::open()) {
        (Ok(runtime), Ok(console)) => (runtime, console),
        (Err(error), _) | (_, Err(error)) => {
            eprintln!("hangar-backup-agent: the console cannot be used: {error}");
            return 1;
        }
    };
    let config = Config::new(PathBuf::from(STATE));
    let exit = flow::run(&mut console, &mut Stick, &config, runtime.handle().clone());
    // Downloads that still hang must not keep the program.
    runtime.shutdown_background();
    match exit {
        Exit::Again => AGAIN,
        Exit::Restart => RESTART,
        Exit::PowerOff => POWER_OFF,
    }
}

/// The terminal, without echo and line editing, and put back as it was at the end.
struct Console {
    before: libc::termios,
}

impl Console {
    fn open() -> io::Result<Self> {
        // SAFETY: an all zero termios is a value `tcgetattr` overwrites; fd 0 is only asked.
        let mut before: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: `before` is a valid place for the answer.
        if unsafe { libc::tcgetattr(0, &mut before) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut raw = before;
        // Ctrl+C arrives as a key: it asks before anything is cancelled.
        raw.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG | libc::IEXTEN);
        raw.c_iflag &= !(libc::IXON | libc::ICRNL | libc::INLCR);
        raw.c_cc[libc::VMIN] = 1;
        raw.c_cc[libc::VTIME] = 0;
        // SAFETY: `raw` is what `tcgetattr` gave, with flags of termios changed.
        if unsafe { libc::tcsetattr(0, libc::TCSAFLUSH, &raw) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { before })
    }

    fn byte(wait: Option<Duration>) -> Option<u8> {
        let millis = wait.map_or(-1, |wait| {
            i32::try_from(wait.as_millis()).unwrap_or(i32::MAX)
        });
        let mut poll = libc::pollfd {
            fd: 0,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        if unsafe { libc::poll(&mut poll, 1, millis) } <= 0 {
            return None;
        }
        let mut byte = 0u8;
        // SAFETY: room for the one byte asked for.
        let read = unsafe { libc::read(0, std::ptr::from_mut(&mut byte).cast(), 1) };
        (read == 1).then_some(byte)
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        // Nothing of the session stays on the screen.
        print!("\x1bc");
        let _ = io::stdout().flush();
        // SAFETY: the settings that were there before.
        unsafe { libc::tcsetattr(0, libc::TCSAFLUSH, &self.before) };
    }
}

impl Term for Console {
    fn size(&self) -> (usize, usize) {
        // SAFETY: an all zero winsize is valid, and the request fills it.
        let mut size: libc::winsize = unsafe { std::mem::zeroed() };
        // SAFETY: `TIOCGWINSZ` writes one winsize.
        let asked = unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &mut size) };
        match (asked, size.ws_col, size.ws_row) {
            (0, columns @ 40.., rows @ 10..) => (usize::from(columns), usize::from(rows)),
            _ => (80, 25),
        }
    }

    fn flush(&mut self) {
        // SAFETY: discards what was received on standard input and not read yet.
        unsafe { libc::tcflush(0, libc::TCIFLUSH) };
    }

    fn draw(&mut self, screen: &Screen) {
        let (columns, rows) = self.size();
        let mut out = io::stdout().lock();
        // A console that cannot be written to leaves nothing to tell.
        let _ = out.write_all(ansi(screen, columns, rows).as_bytes());
        let _ = out.flush();
    }

    fn key(&mut self, wait: Option<Duration>) -> Option<Key> {
        let first = Self::byte(wait)?;
        Some(match first {
            b'\r' | b'\n' => Key::Enter,
            3 => Key::Escape,
            8 | 127 => Key::Backspace,
            27 => {
                // Alone it is Esc; arrows send it with more right behind.
                let soon = Some(Duration::from_millis(30));
                let mut last = None;
                while let Some(byte) = Self::byte(soon) {
                    last = Some(byte);
                    if byte.is_ascii_alphabetic() || byte == b'~' {
                        break;
                    }
                }
                match last {
                    None => Key::Escape,
                    Some(b'A') => Key::Up,
                    Some(b'B') => Key::Down,
                    Some(_) => return None,
                }
            }
            first => {
                let more = match first {
                    0xf0.. => 3,
                    0xe0.. => 2,
                    0xc0.. => 1,
                    _ => 0,
                };
                let mut bytes = vec![first];
                for _ in 0..more {
                    bytes.push(Self::byte(Some(Duration::from_millis(30)))?);
                }
                Key::Char(std::str::from_utf8(&bytes).ok()?.chars().next()?)
            }
        })
    }
}

struct Stick;

/// Standard output of a helper; its complaint when it fails.
fn helper(name: &str, arguments: &[&str]) -> Result<String, String> {
    let ran = Command::new(name)
        .args(arguments)
        .output()
        .map_err(|error| format!("{name}: {error}"))?;
    if !ran.status.success() {
        return Err(String::from_utf8_lossy(&ran.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&ran.stdout).into_owned())
}

impl Machine for Stick {
    fn cards(&mut self) -> Vec<Card> {
        let list = helper("hangar-rescue-net", &["list"]).unwrap_or_default();
        list.lines()
            .filter_map(|line| {
                let mut fields = line.split('\t');
                let name = fields.next()?.to_owned();
                let cable = fields.nth(1)? == "1";
                let mut after = fields.skip(1);
                Some(Card {
                    name,
                    cable,
                    addresses: after.next().unwrap_or_default().to_owned(),
                    gateways: after.next().unwrap_or_default().to_owned(),
                })
            })
            .collect()
    }

    fn wait_for_address(&mut self) {
        // It fails when no card got an address, which the list shows as well.
        let _ = helper("hangar-rescue-net", &["wait", "20"]);
    }

    fn fixed_address(
        &mut self,
        card: &str,
        address: &str,
        gateway: &str,
        name_server: &str,
    ) -> Result<(), String> {
        let arguments = ["static", card, address, gateway, name_server];
        helper("hangar-rescue-net", &arguments).map(drop)
    }

    fn dhcp(&mut self, card: &str) {
        let _ = helper("hangar-rescue-net", &["dhcp", card]);
    }

    fn clock(&mut self) -> String {
        // Without the word before the time: a time server's answer proves nothing.
        let said = helper("hangar-rescue-clock", &[]).unwrap_or_default();
        said.split_whitespace().nth(1).unwrap_or("?").to_owned()
    }

    fn set_clock(&mut self, date: &str, time: &str) -> Result<(), String> {
        helper("hangar-rescue-clock", &["set", date, time]).map(drop)
    }

    fn keyboards(&mut self) -> Vec<(String, String)> {
        let list = helper("hangar-rescue-keyboard", &["list"]).unwrap_or_default();
        list.lines()
            .filter_map(|line| line.split_once('\t'))
            .map(|(name, label)| (name.to_owned(), label.to_owned()))
            .collect()
    }

    fn set_keyboard(&mut self, name: &str) {
        let _ = helper("hangar-rescue-keyboard", &["set", name]);
    }

    fn disks(&mut self) -> Vec<DiskInfo> {
        disks::list()
    }

    fn never(&mut self) -> Option<Vec<Never>> {
        helper("hangar-rescue-medium", &[])
            .ok()
            .map(|said| parse_never(&said))
    }

    fn open_target(&mut self, id: &DiskId, never: &[DiskId]) -> Result<Box<dyn Target>, DiskError> {
        disks::open_target(id, never)
    }
}
