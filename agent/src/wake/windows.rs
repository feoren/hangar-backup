//! A waitable timer that resumes the system, and the thread execution state.

use std::io;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::ptr;
use std::sync::mpsc;
use std::time::Duration;

use jiff::Timestamp;
use windows_sys::Win32::Foundation::{LocalFree, ERROR_NOT_SUPPORTED};
use windows_sys::Win32::System::Power::{
    CallNtPowerInformation, PowerGetActiveScheme, PowerReadACValueIndex, PowerSystemUnspecified,
    SetThreadExecutionState, SystemPowerCapabilities, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
    SYSTEM_POWER_CAPABILITIES,
};
use windows_sys::Win32::System::SystemServices::{GUID_ALLOW_RTC_WAKE, GUID_SLEEP_SUBGROUP};
use windows_sys::Win32::System::Threading::{
    CancelWaitableTimer, CreateWaitableTimerW, SetWaitableTimer,
};

use super::{Awake, Machine};

/// From 1601, where Windows counts from, to 1970, in steps of 100 nanoseconds.
const EPOCH: i64 = 116_444_736_000_000_000;

#[derive(Default)]
pub struct System {
    timer: Option<OwnedHandle>,
}

impl System {
    /// Sleep or hibernation the clock can wake from, and wake timers allowed on mains. Modern
    /// Standby is left out: nothing says that these timers wake it.
    pub fn supported() -> bool {
        capable(capabilities()) && timers_allowed() == Some(1)
    }
}

fn capable(found: Option<SYSTEM_POWER_CAPABILITIES>) -> bool {
    found.is_some_and(|system| {
        system.RtcWake != PowerSystemUnspecified
            && (system.SystemS3 || system.SystemS4)
            && !system.AoAc
    })
}

fn capabilities() -> Option<SYSTEM_POWER_CAPABILITIES> {
    let mut found = SYSTEM_POWER_CAPABILITIES::default();
    let size = u32::try_from(size_of::<SYSTEM_POWER_CAPABILITIES>()).ok()?;
    // SAFETY: this level takes no input, and `found` has the `size` bytes the call may write.
    let status = unsafe {
        CallNtPowerInformation(
            SystemPowerCapabilities,
            ptr::null(),
            0,
            (&raw mut found).cast(),
            size,
        )
    };
    (status == 0).then_some(found)
}

/// "Allow wake timers" of the active power plan on mains: 1 is yes.
fn timers_allowed() -> Option<u32> {
    let mut scheme = ptr::null_mut();
    // SAFETY: `scheme` outlives the call, which writes the address of the plan's id into it.
    if unsafe { PowerGetActiveScheme(ptr::null_mut(), &raw mut scheme) } != 0 {
        return None;
    }
    let mut value = 0;
    // SAFETY: the three ids and `value` outlive the call.
    let read = unsafe {
        PowerReadACValueIndex(
            ptr::null_mut(),
            scheme,
            &GUID_SLEEP_SUBGROUP,
            &GUID_ALLOW_RTC_WAKE,
            &raw mut value,
        )
    };
    // SAFETY: the system allocated the id, and nothing uses it any more.
    unsafe { LocalFree(scheme.cast()) };
    (read == 0).then_some(value)
}

impl Machine for System {
    fn set_alarm(&mut self, at: Option<Timestamp>) -> io::Result<()> {
        let Some(at) = at else {
            if let Some(timer) = &self.timer {
                // SAFETY: the handle is open.
                if unsafe { CancelWaitableTimer(timer.as_raw_handle()) } == 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            return Ok(());
        };
        let timer = match &self.timer {
            Some(timer) => timer,
            None => {
                // SAFETY: no attributes and no name; the handle is checked and owned right away.
                let made = unsafe { CreateWaitableTimerW(ptr::null(), 0, ptr::null()) };
                if made.is_null() {
                    return Err(io::Error::last_os_error());
                }
                // SAFETY: a new handle that nobody else closes.
                self.timer
                    .insert(unsafe { OwnedHandle::from_raw_handle(made) })
            }
        };
        // Positive: a time of day in UTC, which follows changes of the clock.
        let due = i64::try_from(at.as_nanosecond() / 100)
            .ok()
            .and_then(|steps| steps.checked_add(EPOCH))
            .ok_or(io::ErrorKind::InvalidInput)?;
        // SAFETY: the handle is open, `due` outlives the call, and there is no routine to call.
        let set = unsafe { SetWaitableTimer(timer.as_raw_handle(), &due, 0, None, ptr::null(), 1) };
        let error = io::Error::last_os_error();
        // It succeeds and says so when the system cannot wake.
        if set == 0 || error.raw_os_error() == Some(ERROR_NOT_SUPPORTED.cast_signed()) {
            return Err(error);
        }
        Ok(())
    }

    /// The state belongs to the thread that sets it, so one thread holds it until dropped.
    fn keep_awake(&mut self, _unattended: bool) -> io::Result<Awake> {
        let (release, held) = mpsc::channel::<()>();
        let (told, set) = mpsc::channel();
        std::thread::Builder::new()
            .name("awake".into())
            .spawn(move || {
                // SAFETY: the call takes flags only.
                let before = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
                let _ = told.send(before != 0);
                // Ends when the sender is dropped, and the state with the thread.
                let _ = held.recv();
            })?;
        match set.recv_timeout(Duration::from_secs(5)) {
            Ok(true) => Ok(Box::new(release)),
            _ => Err(io::Error::other("Windows refused to stay awake")),
        }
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

#[cfg(test)]
mod tests {
    use windows_sys::Win32::System::Power::PowerSystemHibernate;

    use super::*;

    #[test]
    fn only_a_clock_that_can_wake_a_sleeping_system_counts() {
        let system = |s3, modern| SYSTEM_POWER_CAPABILITIES {
            SystemS3: s3,
            AoAc: modern,
            RtcWake: PowerSystemHibernate,
            ..Default::default()
        };
        assert!(capable(Some(system(true, false))));
        assert!(!capable(Some(system(true, true))));
        assert!(!capable(Some(system(false, false))));
        assert!(!capable(None));
        // The calls themselves work; what they find depends on the computer.
        assert!(capabilities().is_some());
        let _ = System::supported();
    }
}
