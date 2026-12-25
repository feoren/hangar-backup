//! What a command leaves behind when it is stopped in the middle, as with Ctrl+C: nothing is dropped
//! then, so this is where it can be undone from outside.

use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::hidden::Hidden;

/// While the terminal is held back or a file has its name for the time being only.
#[derive(Default)]
pub struct Undone {
    pub hidden: Option<Hidden>,
    pub parts: Vec<PathBuf>,
}

static UNDONE: Mutex<Undone> = Mutex::new(Undone {
    hidden: None,
    parts: Vec::new(),
});

/// Held only for the step that makes or ends something in it.
pub fn undone() -> MutexGuard<'static, Undone> {
    UNDONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Undoes everything, for good: what still runs in another thread stops at its next step, so it
/// neither makes a file nor gives one its name. Only for a program that ends right afterwards.
pub fn undo() {
    let mut undone = undone();
    undone.hidden = None;
    for part in undone.parts.drain(..) {
        let _ = std::fs::remove_file(part);
    }
    std::mem::forget(undone);
}

/// Every way a person or the system asks a command to end.
pub struct Stop {
    #[cfg(unix)]
    signals: [tokio::signal::unix::Signal; 3],
    #[cfg(windows)]
    keys: tokio::signal::windows::CtrlC,
    #[cfg(windows)]
    broken: tokio::signal::windows::CtrlBreak,
    #[cfg(windows)]
    closed: tokio::signal::windows::CtrlClose,
}

impl Stop {
    /// From here on none of them ends the program by itself. Within a runtime.
    #[cfg(unix)]
    pub fn listen() -> io::Result<Self> {
        use tokio::signal::unix::{signal, SignalKind};
        Ok(Self {
            signals: [
                signal(SignalKind::interrupt())?,
                signal(SignalKind::terminate())?,
                signal(SignalKind::hangup())?,
            ],
        })
    }

    #[cfg(windows)]
    pub fn listen() -> io::Result<Self> {
        use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close};
        Ok(Self {
            keys: ctrl_c()?,
            broken: ctrl_break()?,
            closed: ctrl_close()?,
        })
    }

    #[cfg(unix)]
    pub async fn asked(&mut self) {
        let [interrupt, terminate, hangup] = &mut self.signals;
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
            _ = hangup.recv() => {}
        }
    }

    #[cfg(windows)]
    pub async fn asked(&mut self) {
        tokio::select! {
            _ = self.keys.recv() => {}
            _ = self.broken.recv() => {}
            _ = self.closed.recv() => {}
        }
    }
}
