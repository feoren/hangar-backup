//! `pmset schedule wake`, told apart from everybody else's by the owner, and `caffeinate`.

use jiff::civil::DateTime;

/// The owner of the agent's entries.
const OWNER: &str = "hangar-backup";

/// The dates of the agent's own wake entries, from `pmset -g sched`, in the form `pmset schedule
/// cancel` takes. A line reads ` [0]  wake at 12/24/2026 03:00:00 by 'hangar-backup'`.
fn own_entries(listing: &str) -> Vec<String> {
    let ours = format!("by '{OWNER}'");
    listing
        .lines()
        .filter(|line| line.contains(&ours))
        .filter_map(|line| {
            let (_, rest) = line.split_once(" wake at ")?;
            let mut words = rest.split_whitespace();
            let text = format!("{} {}", words.next()?, words.next()?);
            let time = DateTime::strptime("%m/%d/%Y %H:%M:%S", &text).ok()?;
            Some(format(time))
        })
        .collect()
}

fn format(time: DateTime) -> String {
    time.strftime("%m/%d/%y %H:%M:%S").to_string()
}

#[cfg(target_os = "macos")]
pub use os::System;

#[cfg(target_os = "macos")]
mod os {
    use std::io;
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    use jiff::tz::TimeZone;
    use jiff::{Timestamp, ZonedDateTime};

    use super::super::{Awake, Machine};
    use super::{format, own_entries, OWNER};

    const PMSET: &str = "/usr/bin/pmset";

    #[derive(Default)]
    pub struct System {}

    impl System {
        /// Only root may plan a wake.
        pub fn supported() -> bool {
            rustix::process::geteuid().is_root()
        }
    }

    fn pmset(args: &[&str]) -> io::Result<String> {
        let output = Command::new(PMSET).args(args).output()?;
        match output.status.success() {
            true => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
            false => Err(io::Error::other("pmset failed")),
        }
    }

    struct Caffeinate(Child);

    impl Drop for Caffeinate {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    impl Machine for System {
        fn set_alarm(&mut self, at: Option<Timestamp>) -> io::Result<()> {
            // Only root has entries of this owner to remove.
            if !System::supported() {
                return match at {
                    Some(_) => Err(io::ErrorKind::PermissionDenied.into()),
                    None => Ok(()),
                };
            }
            for date in own_entries(&pmset(&["-g", "sched"])?) {
                pmset(&["schedule", "cancel", "wake", &date, OWNER])?;
            }
            if let Some(at) = at {
                let time = ZonedDateTime::new(at, TimeZone::system()).datetime();
                pmset(&["schedule", "wake", &format(time), OWNER])?;
            }
            Ok(())
        }

        fn keep_awake(&mut self, _unattended: bool) -> io::Result<Awake> {
            // `-s` holds only on mains. `-w` ends it with the agent.
            let child = Command::new("/usr/bin/caffeinate")
                .args(["-i", "-s", "-w", &std::process::id().to_string()])
                .stdin(Stdio::null())
                .spawn()?;
            Ok(Box::new(Caffeinate(child)))
        }

        fn slept(&self) -> Option<Duration> {
            None
        }

        fn nobody_there(&self) -> bool {
            false
        }

        fn suspend(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_agents_own_wake_entries_are_taken() {
        let listing = "Scheduled power events:\n \
            [0]  wake at 12/24/2026 03:00:00 by 'hangar-backup'\n \
            [1]  wake at 12/24/2026 03:00:00 by 'com.apple.alarm'\n \
            [2]  sleep at 12/24/2026 04:00:00 by 'hangar-backup'\n \
            [3]  wake at 01/05/2027 23:30:05 by 'hangar-backup' leeway secs: 60\n \
            [4]  wake at 12/24/2026 05:00:00 by 'hangar-backup-other'\n";
        assert_eq!(
            own_entries(listing),
            ["12/24/26 03:00:00", "01/05/27 23:30:05"]
        );
        assert!(own_entries("").is_empty());
    }
}
