//! A `timerfd` on the alarm clock of the kernel, a lock of logind, and `systemctl suspend`.

/// Whether a session stands for a person at the computer or signed in to it from afar. The greeter,
/// services and the user's manager are none; what is not known counts as one.
fn is_person(class: &str) -> bool {
    !matches!(class.trim(), "greeter" | "lock-screen" | "background")
        && !class.trim().starts_with("manager")
}

#[cfg(target_os = "linux")]
pub use os::System;

#[cfg(target_os = "linux")]
mod os {
    use std::fs;
    use std::io;
    use std::os::fd::OwnedFd;
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    use jiff::Timestamp;
    use rustix::time::{
        clock_gettime, timerfd_create, timerfd_settime, ClockId, Itimerspec, TimerfdClockId,
        TimerfdFlags, TimerfdTimerFlags, Timespec,
    };

    use super::super::{Awake, Machine};
    use super::is_person;

    #[derive(Default)]
    pub struct System {
        timer: Option<OwnedFd>,
    }

    impl System {
        /// The right to wake, a clock that may wake, and a system that can suspend.
        pub fn supported() -> bool {
            let can_sleep = fs::read_to_string("/sys/power/state").is_ok_and(|states| {
                states
                    .split_whitespace()
                    .any(|state| matches!(state, "mem" | "freeze" | "standby"))
            });
            let clock_wakes = fs::read_dir("/sys/class/rtc").is_ok_and(|clocks| {
                clocks.flatten().any(|clock| {
                    fs::read_to_string(clock.path().join("device/power/wakeup"))
                        .is_ok_and(|text| text.trim() == "enabled")
                })
            });
            // Without the right the clock cannot even be opened.
            can_sleep && clock_wakes && alarm().is_ok()
        }
    }

    fn alarm() -> io::Result<OwnedFd> {
        Ok(timerfd_create(
            TimerfdClockId::RealtimeAlarm,
            TimerfdFlags::CLOEXEC,
        )?)
    }

    /// `systemd-inhibit` holds its lock while `cat` waits for the end of its input, which also
    /// comes when the agent ends.
    struct Lock(Child);

    impl Drop for Lock {
        fn drop(&mut self) {
            drop(self.0.stdin.take());
            let _ = self.0.wait();
        }
    }

    impl Machine for System {
        fn set_alarm(&mut self, at: Option<Timestamp>) -> io::Result<()> {
            let Some(at) = at else {
                // Closing it removes the alarm, and nobody else's.
                self.timer = None;
                return Ok(());
            };
            let timer = match &self.timer {
                Some(timer) => timer,
                None => self.timer.insert(alarm()?),
            };
            let time = Itimerspec {
                it_interval: Timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                },
                it_value: Timespec {
                    tv_sec: at.as_second(),
                    tv_nsec: 0,
                },
            };
            timerfd_settime(timer, TimerfdTimerFlags::ABSTIME, &time)?;
            Ok(())
        }

        fn keep_awake(&mut self, unattended: bool) -> io::Result<Awake> {
            // Somebody who suspends on purpose is not held up.
            let what = match unattended {
                true => "--what=idle:sleep",
                false => "--what=idle",
            };
            let child = Command::new("/usr/bin/systemd-inhibit")
                .args([
                    what,
                    "--who=Hangar Backup",
                    "--why=A backup is running",
                    "--mode=block",
                    "/bin/cat",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            Ok(Box::new(Lock(child)))
        }

        fn slept(&self) -> Option<Duration> {
            // The one clock goes on while suspended, the other stands.
            let seconds = |id| clock_gettime(id).tv_sec;
            let asleep = seconds(ClockId::Boottime) - seconds(ClockId::Monotonic);
            Some(Duration::from_secs(asleep.try_into().unwrap_or(0)))
        }

        fn nobody_there(&self) -> bool {
            let ask = |args: &[&str]| {
                let output = Command::new("/usr/bin/loginctl").args(args).output().ok()?;
                output
                    .status
                    .success()
                    .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
            };
            let Some(sessions) = ask(&["list-sessions", "--no-legend"]) else {
                return false;
            };
            sessions
                .lines()
                .filter_map(|line| line.split_whitespace().next())
                .all(|id| {
                    ask(&["show-session", "--property=Class", "--value", id])
                        .is_some_and(|class| !is_person(&class))
                })
        }

        fn suspend(&mut self) -> io::Result<()> {
            // Whatever any program holds against it counts, also against root.
            let status = Command::new("/usr/bin/systemctl")
                .args(["suspend", "--check-inhibitors=yes"])
                .status()?;
            match status.success() {
                true => Ok(()),
                false => Err(io::Error::other("systemd did not suspend")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_login_screen_and_services_are_nobody() {
        for nobody in [
            "greeter\n",
            "background",
            "manager",
            "manager-early",
            "lock-screen",
        ] {
            assert!(!is_person(nobody), "{nobody}");
        }
        for person in ["user", "user-early", "user-light", "", "something new"] {
            assert!(is_person(person), "{person}");
        }
    }
}
