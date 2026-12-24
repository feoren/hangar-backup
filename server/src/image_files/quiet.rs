//! Panics over what an image holds. The `ntfs` crate gives up that way on some damaged records, and
//! an image may have a million of them: the log gets one line a minute for each place in the code,
//! without the text, which may quote the image. All other panics are told as always.

use std::cell::Cell;
use std::collections::HashMap;
use std::panic::{self, catch_unwind, AssertUnwindSafe};
use std::sync::{Mutex, Once, PoisonError};
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(60);

thread_local! {
    static INSIDE: Cell<bool> = const { Cell::new(false) };
}

/// Does the work. `None` when it panicked.
pub fn catch<T>(work: impl FnOnce() -> T) -> Option<T> {
    static HOOK: Once = Once::new();
    HOOK.call_once(install);
    let before = INSIDE.replace(true);
    let done = catch_unwind(AssertUnwindSafe(work));
    INSIDE.set(before);
    done.ok()
}

fn install() {
    static TOLD: Mutex<Option<Told>> = Mutex::new(None);
    let usual = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        if !INSIDE.get() {
            return usual(info);
        }
        let place = info
            .location()
            .map_or(("unknown", 0), |at| (at.file(), at.line()));
        let mut told = TOLD.lock().unwrap_or_else(PoisonError::into_inner);
        let more = told
            .get_or_insert_default()
            .take(place.0, place.1, Instant::now());
        if let Some(more) = more {
            eprintln!(
                "warning: gave up on a damaged part of an image at {}:{} ({more} more since the last such line)",
                place.0, place.1
            );
        }
    }));
}

/// When a place was last told, and how often it was left out since. There are only as many places as
/// the code has.
#[derive(Default)]
struct Told(HashMap<(String, u32), (Instant, u64)>);

impl Told {
    /// How many were left out, when it is time for a line.
    fn take(&mut self, file: &str, line: u32, now: Instant) -> Option<u64> {
        let place = (file.to_owned(), line);
        let Some((last, more)) = self.0.get_mut(&place) else {
            self.0.insert(place, (now, 0));
            return Some(0);
        };
        if now.saturating_duration_since(*last) < EVERY {
            *more += 1;
            return None;
        }
        *last = now;
        Some(std::mem::take(more))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_told_once_a_minute_and_each_place_by_itself() {
        let mut told = Told::default();
        let begin = Instant::now();
        assert_eq!(told.take("a.rs", 1, begin), Some(0));
        for _ in 0..1000 {
            assert_eq!(told.take("a.rs", 1, begin), None);
        }
        assert_eq!(told.take("a.rs", 2, begin), Some(0));
        assert_eq!(told.take("a.rs", 1, begin + EVERY), Some(1000));
        assert_eq!(told.take("a.rs", 1, begin + EVERY), None);
    }

    #[test]
    fn only_what_is_inside_is_kept_short() {
        assert_eq!(catch(|| INSIDE.get()), Some(true));
        assert_eq!(catch(|| -> u8 { panic!("over an image") }), None);
        assert!(!INSIDE.get(), "a panic from here on is told as always");
    }
}
