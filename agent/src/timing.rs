//! Every wait and limit of the agent in one place, so a test can shrink them.

use std::time::Duration;

use hangar_backup_protocol::agent::MAX_HOLD_SECONDS;
use hangar_backup_protocol::measure::MEASURE_SECONDS;

/// How long the server may give no answer before the icon says so: longer than an update of the
/// server, a restart of it or of the router and most maintenance take, and short enough to be heard
/// of the same day.
pub const UNREACHABLE_AFTER: Duration = Duration::from_secs(4 * 60 * 60);

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// How long one request, retries included, may take before the run gives up.
    pub request_limit: Duration,
    /// One try. Eight chunks of up to 4 MiB share the line, so this bears about 1 Mbit/s.
    pub attempt_timeout: Duration,
    pub connect_timeout: Duration,
    /// The first wait between two tries, doubled up to [`Timing::retry_max`].
    pub retry_first: Duration,
    pub retry_max: Duration,
    /// Longest `Retry-After` the agent honours.
    pub retry_after_max: Duration,
    /// The server holds a poll open for 25 seconds; this is how long the agent waits for it.
    pub poll_timeout: Duration,
    /// Wait after a failed poll; doubles up to `poll_error_max`.
    pub poll_error_first: Duration,
    pub poll_error_max: Duration,
    /// Wait after 426: an update of one side is needed, not a quick retry.
    pub protocol_wait: Duration,
    /// An answering poll that comes back at once must not turn into a busy loop.
    pub poll_min_gap: Duration,
    pub progress_interval: Duration,
    /// How often the schedule is looked at.
    pub schedule_interval: Duration,
    /// For the last word of a run that already failed (or was stopped).
    pub final_limit: Duration,
    /// How old the last change of a file must be when it is read, so that a later one is sure to
    /// show. File systems note times in steps of up to two seconds (FAT), and Linux notes writes
    /// to a file mapped into memory only once per page until the page is on the disk, which takes
    /// up to 35 seconds.
    pub settle: Duration,
    /// How long the folders and drives of the computer may take to be asked. A dead drive answers
    /// never.
    pub listing_limit: Duration,
    /// How long folders are looked through for a measure or a check before deleting; then the
    /// answer has what was found until then.
    pub measure_limit: Duration,
    /// How long one try of a program after a backup that is still owed may take: everything else
    /// waits for it.
    pub owed_limit: Duration,
    /// How long a running backup waits for the end of a pause, all its waiting together.
    pub hold_limit: Duration,
    /// Failed polls of a computer that is awake after which the server counts as lost.
    pub unreachable_after: Duration,
    /// How long the service of a device the server no longer knows waits before it ends and the
    /// system starts it again.
    pub removed_wait: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            request_limit: Duration::from_secs(15 * 60),
            attempt_timeout: Duration::from_secs(5 * 60),
            connect_timeout: Duration::from_secs(15),
            retry_first: Duration::from_secs(1),
            retry_max: Duration::from_secs(20),
            retry_after_max: Duration::from_secs(60),
            poll_timeout: Duration::from_secs(45),
            poll_error_first: Duration::from_secs(1),
            poll_error_max: Duration::from_secs(60),
            protocol_wait: Duration::from_secs(60),
            poll_min_gap: Duration::from_secs(1),
            progress_interval: Duration::from_secs(5),
            schedule_interval: Duration::from_secs(15),
            final_limit: Duration::from_secs(10),
            settle: Duration::from_secs(60),
            listing_limit: Duration::from_secs(30),
            measure_limit: Duration::from_secs(MEASURE_SECONDS),
            owed_limit: Duration::from_secs(5 * 60),
            hold_limit: Duration::from_secs(MAX_HOLD_SECONDS),
            unreachable_after: UNREACHABLE_AFTER,
            removed_wait: Duration::from_secs(60 * 60),
        }
    }
}
