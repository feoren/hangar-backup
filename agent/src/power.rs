//! Whether the computer runs on its battery or on a metered connection, so the schedule can wait
//! (ADR 0006). What the system does not tell counts as neither: a backup that waits for a reason
//! that is not there is worse than one that does not wait.

use hangar_backup_protocol::agent::DeviceLimits;

use crate::status::Held;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Conditions {
    pub on_battery: bool,
    pub metered: bool,
}

/// What keeps the schedule waiting, if anything.
pub fn holds(limits: DeviceLimits, now: Conditions) -> Option<Held> {
    if limits.wait_on_battery && now.on_battery {
        Some(Held::Battery)
    } else if limits.wait_on_metered && now.metered {
        Some(Held::Metered)
    } else {
        None
    }
}

/// Asks the system; may block for a few seconds.
pub fn conditions() -> Conditions {
    #[cfg(feature = "test-hooks")]
    if crate::testing::runs_on_battery() {
        return Conditions {
            on_battery: true,
            metered: false,
        };
    }
    os::conditions()
}

#[cfg(windows)]
mod os {
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
    };
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

    use super::Conditions;

    /// `NL_NETWORK_CONNECTIVITY_HINT` of `GetNetworkConnectivityHint`.
    #[repr(C)]
    #[derive(Default)]
    pub struct Hint {
        level: i32,
        /// 0 unknown, 1 unrestricted, 2 fixed, 3 variable.
        cost: i32,
        approaching_limit: u8,
        over_limit: u8,
        roaming: u8,
    }

    pub fn conditions() -> Conditions {
        let mut power = SYSTEM_POWER_STATUS::default();
        // SAFETY: the call writes into `power`, which outlives it.
        let read = unsafe { GetSystemPowerStatus(&raw mut power) } != 0;
        Conditions {
            // 0: not on mains; 255: unknown.
            on_battery: read && power.ACLineStatus == 0,
            metered: network().is_some_and(|hint| is_metered(&hint)),
        }
    }

    fn is_metered(hint: &Hint) -> bool {
        matches!(hint.cost, 2 | 3) || hint.over_limit != 0 || hint.roaming != 0
    }

    /// Looked up at run time: Windows before version 2004, such as Server 2019, has no such
    /// function, and a program that names it would not start there.
    fn network() -> Option<Hint> {
        let library: Vec<u16> = "iphlpapi.dll\0".encode_utf16().collect();
        // SAFETY: the name ends with a zero; only the system's folder is searched. The library
        // stays loaded for the life of the program.
        let library = unsafe {
            LoadLibraryExW(
                library.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if library.is_null() {
            return None;
        }
        // SAFETY: the library is loaded and the name ends with a zero.
        let found =
            unsafe { GetProcAddress(library, c"GetNetworkConnectivityHint".as_ptr().cast()) }?;
        type Get = unsafe extern "system" fn(*mut Hint) -> u32;
        // SAFETY: this is the signature the system documents for the function.
        let get: Get = unsafe { std::mem::transmute(found) };
        let mut hint = Hint::default();
        // SAFETY: `Hint` has the layout of the structure the call writes, and outlives it.
        (unsafe { get(&raw mut hint) } == 0).then_some(hint)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_paid_or_roaming_connection_is_metered() {
            let hint = |cost, roaming| Hint {
                cost,
                roaming,
                ..Hint::default()
            };
            assert!(!is_metered(&hint(0, 0)) && !is_metered(&hint(1, 0)));
            assert!(is_metered(&hint(2, 0)) && is_metered(&hint(3, 0)) && is_metered(&hint(1, 1)));
        }
    }
}

#[cfg(any(target_os = "linux", test))]
mod linux {
    use std::fs;
    use std::path::Path;

    /// On the battery when no charger delivers and a battery of the computer itself runs down.
    pub fn on_battery(supplies: &Path) -> bool {
        let Ok(entries) = fs::read_dir(supplies) else {
            return false;
        };
        let mut draining = false;
        for entry in entries.flatten() {
            let read = |name: &str| {
                let text = fs::read_to_string(entry.path().join(name)).unwrap_or_default();
                text.trim().to_owned()
            };
            match read("type").as_str() {
                "Battery" => {
                    // A mouse or a headset has a battery too.
                    draining |= read("scope") != "Device" && read("status") == "Discharging";
                }
                "" => {}
                _ if read("online") == "1" => return false,
                _ => {}
            }
        }
        draining
    }

    /// `u 1` (yes) and `u 3` (guessed yes) of NetworkManager's `Metered`.
    pub fn is_metered(property: &str) -> bool {
        matches!(property.trim(), "u 1" | "u 3")
    }
}

#[cfg(target_os = "linux")]
mod os {
    use std::path::Path;
    use std::process::Command;

    use super::{linux, Conditions};

    pub fn conditions() -> Conditions {
        // NetworkManager through systemd's tool; where either is missing, nothing is metered.
        let network = Command::new("/usr/bin/busctl")
            .args([
                "--system",
                "--auto-start=no",
                "--timeout=5",
                "get-property",
                "org.freedesktop.NetworkManager",
                "/org/freedesktop/NetworkManager",
                "org.freedesktop.NetworkManager",
                "Metered",
            ])
            .output();
        Conditions {
            on_battery: linux::on_battery(Path::new("/sys/class/power_supply")),
            metered: network.is_ok_and(|out| {
                out.status.success() && linux::is_metered(&String::from_utf8_lossy(&out.stdout))
            }),
        }
    }
}

#[cfg(any(target_os = "macos", test))]
fn pmset_says_battery(output: &str) -> bool {
    output
        .lines()
        .next()
        .is_some_and(|line| line.contains("'Battery Power'"))
}

#[cfg(target_os = "macos")]
mod os {
    use std::process::Command;

    use super::Conditions;

    pub fn conditions() -> Conditions {
        let power = Command::new("/usr/bin/pmset").args(["-g", "batt"]).output();
        Conditions {
            on_battery: power
                .is_ok_and(|out| super::pmset_says_battery(&String::from_utf8_lossy(&out.stdout))),
            // macOS tells no program what a connection costs without an app of its own.
            metered: false,
        }
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod os {
    pub fn conditions() -> super::Conditions {
        super::Conditions::default()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn only_what_is_asked_for_and_true_keeps_the_schedule_waiting() {
        let both = Conditions {
            on_battery: true,
            metered: true,
        };
        let limits = |wait_on_battery, wait_on_metered| DeviceLimits {
            upload_kib_per_second: None,
            wait_on_battery,
            wait_on_metered,
        };
        assert_eq!(holds(limits(false, false), both), None);
        assert_eq!(holds(limits(true, true), Conditions::default()), None);
        assert_eq!(holds(limits(true, false), both), Some(Held::Battery));
        assert_eq!(holds(limits(false, true), both), Some(Held::Metered));
    }

    #[test]
    fn linux_is_on_battery_only_without_a_charger() {
        let dir = TempDir::new("power");
        assert!(!linux::on_battery(&dir.path().join("none")));
        let supply = |name: &str, files: &[(&str, &str)]| {
            fs::create_dir_all(dir.path().join(name)).unwrap();
            for (file, text) in files {
                fs::write(dir.path().join(name).join(file), format!("{text}\n")).unwrap();
            }
        };
        supply(
            "mouse",
            &[
                ("type", "Battery"),
                ("scope", "Device"),
                ("status", "Discharging"),
            ],
        );
        assert!(!linux::on_battery(dir.path()), "only the mouse");
        supply("BAT0", &[("type", "Battery"), ("status", "Discharging")]);
        assert!(linux::on_battery(dir.path()));
        supply("AC", &[("type", "Mains"), ("online", "0")]);
        assert!(linux::on_battery(dir.path()));
        supply("usb", &[("type", "USB"), ("online", "1")]);
        assert!(!linux::on_battery(dir.path()), "charging");
        assert!(linux::is_metered("u 1\n") && linux::is_metered("u 3"));
        assert!(!linux::is_metered("u 2") && !linux::is_metered("u 4") && !linux::is_metered(""));
    }

    #[test]
    fn macos_says_where_the_power_comes_from() {
        assert!(pmset_says_battery("Now drawing from 'Battery Power'\n -x"));
        assert!(!pmset_says_battery("Now drawing from 'AC Power'\n"));
        assert!(!pmset_says_battery(""));
    }
}
