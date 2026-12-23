//! The one clock of the server.

use std::time::{SystemTime, UNIX_EPOCH};

/// Unix milliseconds; a clock before 1970 reads as 0.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_millis()).ok())
        .unwrap_or(0)
}

/// Date and time of day in UTC, for mail headers and signed requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Civil {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    /// 0 is Monday.
    weekday: i64,
    seconds: i64,
}

impl Civil {
    /// Howard Hinnant's `civil_from_days`, with a year that begins in March.
    pub fn of(ms: i64) -> Self {
        let seconds = ms.div_euclid(1000);
        let days = seconds.div_euclid(86400);
        let shifted = days + 719_468;
        let era = shifted.div_euclid(146_097);
        let day_of_era = shifted.rem_euclid(146_097);
        let year_of_era =
            (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let from_march = (5 * day_of_year + 2) / 153;
        let month = (from_march + 2) % 12 + 1;
        Self {
            year: era * 400 + year_of_era + i64::from(month <= 2),
            month,
            day: day_of_year - (153 * from_march + 2) / 5 + 1,
            // The first day of 1970 was a Thursday.
            weekday: (days + 3).rem_euclid(7),
            seconds: seconds.rem_euclid(86400),
        }
    }

    pub fn time(self) -> (i64, i64, i64) {
        (
            self.seconds / 3600,
            self.seconds / 60 % 60,
            self.seconds % 60,
        )
    }

    /// `Fri, 21 Nov 1997 09:55:06 +0000` (RFC 5322).
    pub fn for_mail(self) -> String {
        const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let name = |names: &[&'static str], index: i64| {
            let index = usize::try_from(index).unwrap_or(0);
            names.get(index).copied().unwrap_or_default()
        };
        let (hour, minute, second) = self.time();
        format!(
            "{}, {:02} {} {:04} {hour:02}:{minute:02}:{second:02} +0000",
            name(&DAYS, self.weekday),
            self.day,
            name(&MONTHS, self.month - 1),
            self.year,
        )
    }

    /// `20130524T000000Z` (ISO 8601).
    pub fn compact(self) -> String {
        let (hour, minute, second) = self.time();
        format!(
            "{:04}{:02}{:02}T{hour:02}{minute:02}{second:02}Z",
            self.year, self.month, self.day
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_those_of_the_calendar() {
        for (seconds, mail, compact) in [
            (0, "Thu, 01 Jan 1970 00:00:00 +0000", "19700101T000000Z"),
            (
                880_106_106,
                "Fri, 21 Nov 1997 09:55:06 +0000",
                "19971121T095506Z",
            ),
            (
                951_782_400,
                "Tue, 29 Feb 2000 00:00:00 +0000",
                "20000229T000000Z",
            ),
            (
                1_798_761_599,
                "Thu, 31 Dec 2026 23:59:59 +0000",
                "20261231T235959Z",
            ),
        ] {
            let civil = Civil::of(seconds * 1000 + 999);
            assert_eq!(civil.for_mail(), mail);
            assert_eq!(civil.compact(), compact);
        }
    }
}
