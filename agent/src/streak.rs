//! How long something has gone on while the computer was awake: what sleep, hibernation or a
//! stopped computer cover does not count.

use std::time::{Duration, SystemTime};

/// A trouble that is looked at again and again.
#[derive(Debug, Default, Clone, Copy)]
pub struct Streak {
    last: Option<SystemTime>,
    lasted: Duration,
}

impl Streak {
    /// The trouble is there at `now`. A look more than `longest_gap` after the one before, or a
    /// clock that was set back, means the computer slept or nobody looked: the count starts anew.
    pub fn note(&mut self, now: SystemTime, longest_gap: Duration) -> Duration {
        let gap = self
            .last
            .replace(now)
            .and_then(|last| now.duration_since(last).ok());
        self.lasted = match gap {
            Some(gap) if gap <= longest_gap => self.lasted + gap,
            _ => Duration::ZERO,
        };
        self.lasted
    }

    /// The trouble is over.
    pub fn end(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAP: Duration = Duration::from_secs(60);

    #[test]
    fn only_the_time_between_close_looks_counts() {
        let at = |seconds| SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
        let mut streak = Streak::default();
        assert_eq!(streak.note(at(100), GAP), Duration::ZERO);
        assert_eq!(streak.note(at(160), GAP), GAP);
        assert_eq!(streak.note(at(200), GAP), Duration::from_secs(100));
        // Asleep for a night.
        assert_eq!(streak.note(at(30_000), GAP), Duration::ZERO);
        assert_eq!(streak.note(at(30_010), GAP), Duration::from_secs(10));
        // A clock that was set back.
        assert_eq!(streak.note(at(20_000), GAP), Duration::ZERO);
        streak.note(at(20_050), GAP);
        streak.end();
        assert_eq!(streak.note(at(20_060), GAP), Duration::ZERO);
    }
}
