//! `hangar-backup-agent rescue`: the program of the rescue stick. It asks for everything on the
//! text console, reads an image from the server with the access a rescue code opens, and writes it
//! onto a disk with [`crate::disks`]. Linux only.
//!
//! [`flow`] knows the console and the computer only through traits; `linux` is the real one.

#[cfg(any(target_os = "linux", test))]
mod flow;
#[cfg(any(target_os = "linux", test))]
mod input;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(target_os = "linux", test))]
mod screen;
#[cfg(any(target_os = "linux", test))]
mod state;
#[cfg(any(target_os = "linux", test))]
mod texts;
#[cfg(any(target_os = "linux", test))]
mod writing;

#[cfg(test)]
mod tests;

/// Runs the program of the rescue stick. The exit code tells the stick what to do next.
#[cfg(target_os = "linux")]
pub fn rescue() -> u8 {
    linux::run()
}

#[cfg(not(target_os = "linux"))]
pub fn rescue() -> u8 {
    eprintln!(
        "hangar-backup-agent: `rescue` is the program of the rescue stick, which runs Linux."
    );
    1
}
