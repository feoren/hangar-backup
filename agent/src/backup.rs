//! One backup run: start, walk and upload, report progress, finish.

use std::convert::Infallible;
use std::future::pending;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_backup_protocol::agent::{FinishRun, Progress, StartRun};
use hangar_backup_protocol::disk::DiskId;
use hangar_backup_protocol::ease::PausedBy;
use hangar_backup_protocol::pattern::Excludes;
use hangar_backup_protocol::{
    reason, BackupKind, Job, Reason, RunState, RunStats, Trigger, MAX_MESSAGE_CHARS,
};
use jiff::Timestamp;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, Semaphore};

use crate::api::{Api, ApiError};
use crate::connected;
use crate::control::{Control, Halt};
use crate::device::platform;
use crate::disks::notes::{self, Notes};
use crate::disks::{self, DiskError};
use crate::drives;
use crate::earlier::{Earlier, Failure, Remote};
use crate::hooks::{self, HookError};
use crate::image::{self, ReadError, Reading, Source};
use crate::log::log;
use crate::pause::{Book, Gate};
use crate::place::Private;
use crate::running;
use crate::shared::{Said, Shared};
use crate::survey::Ahead;
use crate::system::private_folders;
use crate::upload::{ChannelSink, Uploader, BUDGET_KIB, QUEUE_ITEMS};
use crate::walk::{Stopped, Summary, Walker};

#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("{0}")]
    Api(#[from] ApiError),
    /// Worth another try once the server answers again: what it has got need not be sent, and mostly
    /// not even be read, a second time.
    #[error("the run broke off: {error}")]
    BrokeOff {
        /// `None` when there was no run yet.
        run_id: Option<i64>,
        error: ApiError,
        /// Whose pause had ended it before the server could be told.
        paused: Option<PausedBy>,
    },
}

/// What to back up, and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Order {
    pub job_id: i64,
    pub kind: BackupKind,
    /// Who asked for it. What the admin ordered is made although the job is switched off.
    pub trigger: Trigger,
    /// The backup counts for every time of the schedule up to this one.
    pub until: Option<Timestamp>,
    /// The run that broke off, when this is another try.
    pub after: Option<i64>,
    /// How many runs broke off before this one.
    pub broken: u32,
    /// Somebody asked for it: it never waits for the device's limits.
    pub hand: bool,
}

impl Order {
    /// A job that is switched off stops the schedule and whoever sits at the computer, not what the
    /// admin orders.
    pub fn may_run(&self, job: &Job) -> bool {
        self.trigger == Trigger::Manual || job.settings.enabled
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub run_id: i64,
    /// As the server made it: full when there was nothing to build upon.
    pub kind: BackupKind,
    pub state: RunState,
    pub stats: RunStats,
    /// For a job that waits for a drive: that was there with a path of the job on it, and no path was
    /// left out for it.
    pub whole_drive: bool,
    /// It ended because the computer was paused, and by whom; it is made after the pause.
    pub paused: Option<PausedBy>,
}

/// How the reading of a run ended, when it was not stopped.
enum Walked {
    Files(Summary),
    /// The source of an image was read to its end, or this is why it was not.
    Image(Result<(), Said>),
    /// The program before the backup did not allow it, with this message.
    Refused(Said),
}

/// What a run ends with, before the server is told.
struct End {
    state: RunState,
    pages: u32,
    message: Option<String>,
    reason: Option<Reason>,
    /// The run failed on this side: the server is told once, briefly, and not for minutes.
    urgent: bool,
}

impl End {
    fn failed(said: Said) -> Self {
        Self {
            state: RunState::Failed,
            pages: 0,
            message: Some(said.message),
            reason: Some(said.reason),
            urgent: true,
        }
    }
}

impl End {
    fn cancelled(pages: u32, urgent: bool) -> Self {
        let said = Said::new(reason::CANCELLED, "Cancelled by the admin.");
        Self {
            state: RunState::Cancelled,
            pages,
            message: Some(said.message),
            reason: Some(said.reason),
            urgent,
        }
    }
}

fn stopped() -> Said {
    Said::new(reason::AGENT_STOPPED, "The agent was stopped.")
}

/// Something in the agent itself did not work.
fn own(text: &str) -> Said {
    Said::about(reason::AGENT_FAILED, text, text)
}

/// A program that ran and ended badly has its exit code; one that did not run, or not to its end,
/// says why.
fn hook_failed(exit: &str, other: &str, error: &HookError, message: String) -> Said {
    match error {
        HookError::Exit(Some(code)) => Said::about(exit, code.to_string(), message),
        _ => Said::about(other, error.to_string(), message),
    }
}

/// Runs the programs after that earlier runs left owed, see [`running::Owed`]. `false` when one of
/// them is still owed. Only between two backups. Everything else waits meanwhile, so each try has
/// only `limit`.
pub async fn run_owed(dir: &Path, control: &Control, limit: Duration) -> bool {
    let mut all = true;
    for owed in running::owed(dir).into_iter().filter(|owed| !owed.gone) {
        let variables = [
            (JOB_VARIABLE, owed.job.as_str()),
            // Cut off before the end was known, the backup failed.
            (
                RESULT_VARIABLE,
                result_name(owed.result.unwrap_or(RunState::Failed)),
            ),
        ];
        let stop = control.shutdown();
        let limit = limit.min(hooks::LIMIT);
        match hooks::run(dir, &owed.program, &variables, limit, stop).await {
            Ok(()) => pay(dir, &owed),
            // Kept to be told with the next backup.
            Err(HookError::Missing) => {
                let mut gone = owed.clone();
                gone.gone = true;
                note_owed(dir, &gone);
            }
            Err(error) => {
                log(format!(
                    "the program after an unfinished backup failed: {error}"
                ));
                all = false;
            }
        }
    }
    all
}

fn note_owed(dir: &Path, owed: &running::Owed) {
    if let Err(error) = running::owe(dir, owed) {
        log(format!(
            "the program after the backup cannot be noted: {error}"
        ));
    }
}

fn pay(dir: &Path, owed: &running::Owed) {
    if let Err(error) = running::paid(dir, owed) {
        log(format!("the program after a backup stays noted: {error}"));
    }
}

/// What this computer adds to a job.
pub struct Here<'a> {
    /// The agent's folder with its hooks.
    pub dir: &'a Path,
    /// What the icon reads: kept out of every backup like `dir`.
    pub status_dir: &'a Path,
    /// Where the drive the job waits for was seen last.
    pub place: Option<String>,
    pub pause: Arc<Book>,
}

/// Calls `begun` with the run once the server knows it.
pub async fn execute(
    api: &Api,
    job: &Job,
    order: Order,
    control: Arc<Control>,
    here: Here<'_>,
    begun: impl FnOnce(i64),
) -> Result<Finished, RunError> {
    let Here {
        dir,
        status_dir,
        place,
        pause,
    } = here;
    let timing = *api.timing();
    let hooks_before = job
        .settings
        .hooks
        .as_ref()
        .is_some_and(|hooks| hooks.before.is_some());
    let gate = Arc::new(Gate::new(pause, timing.hold_limit, hooks_before));
    let start = StartRun {
        job_id: job.id,
        kind: order.kind,
        trigger: order.trigger,
        after: order.after,
    };
    let started = match api.start_run(&start, &control).await {
        Ok(started) => started,
        Err(error) if error.is_break() => {
            return Err(RunError::BrokeOff {
                run_id: order.after,
                error,
                paused: None,
            })
        }
        Err(error) => return Err(error.into()),
    };
    begun(started.run_id);
    let run_id = started.run_id;
    let broke_off = |error| RunError::BrokeOff {
        run_id: Some(run_id),
        error,
        paused: gate.ended_by(),
    };
    let shared = Arc::new(Shared::of(&job.settings.paths));
    // The run exists now, so whatever goes wrong from here is told to the server.
    let last_word = Control::idle();
    let send = |end: &End, limit: Option<Duration>, control: Arc<Control>| {
        let finish = FinishRun {
            reason: end.reason.clone(),
            state: end.state,
            pages: end.pages,
            stats: shared.stats(),
            warnings: shared.warnings(),
            message: end
                .message
                .as_ref()
                .map(|text| text.chars().take(MAX_MESSAGE_CHARS).collect()),
        };
        let api = api.clone();
        async move { api.finish(run_id, &finish, limit, &control).await }
    };
    let finished = |state, whole_drive| Finished {
        run_id,
        kind: started.kind,
        state,
        stats: shared.stats(),
        whole_drive,
        paused: None,
    };
    // What is still owed from before is told with this run.
    let left = running::owed(dir);
    for owed in &left {
        let text = "A program after an earlier backup has not run successfully.";
        let said = Said::about(reason::HOOK_AFTER_OWED, owed.program.clone(), text);
        shared.warn(&hooks::path_of(dir, &owed.program), said, false);
    }
    // For a job that waits for a drive: the drive when it is there, and which of the paths mean it.
    let mut paths = job.settings.paths.clone();
    let mut drive = None;
    let mut whole_drive = false;
    if let Some(wanted) = &job.settings.on_connect {
        let drives = drives::now(timing.listing_limit).await;
        let sorted = connected::sort_paths(job, wanted, &drives, place.as_deref());
        whole_drive = sorted.whole_drive(job);
        drive = sorted.drive;
        // A backup for the drive's sake needs something of the job on it.
        let refused = order.trigger == Trigger::Connected
            && !drive
                .as_ref()
                .is_some_and(|drive| connected::touches(job, drive));
        if refused || (sorted.walk.is_empty() && !sorted.missing.is_empty()) {
            let end = End::failed(connected::away(drive.as_ref()));
            send(&end, Some(timing.final_limit), last_word.clone()).await?;
            return Ok(finished(RunState::Failed, false));
        }
        for path in &sorted.missing {
            shared.warn(path, connected::away(drive.as_ref()), true);
        }
        paths = sorted.walk;
    }
    let excludes = Excludes::new(&job.settings.excludes, platform());
    // Without an earlier backup nobody else can say how far the run is.
    let _ahead = (started.baseline.is_none()
        && job.settings.image.is_none()
        && api.takes_expected())
    .then(|| {
        Ahead::count(
            shared.clone(),
            paths.clone(),
            job.settings.excludes.clone(),
            private_folders(dir, status_dir),
        )
    });
    let mut progress = tokio::spawn(report(
        api.clone(),
        run_id,
        shared.clone(),
        control.clone(),
        gate.clone(),
        timing.progress_interval,
    ));

    let hooked = job.settings.hooks.clone().unwrap_or_default();
    // Noted before anything is stopped; the program after stays owed until it ended well.
    let owed = hooked
        .after
        .as_ref()
        .map(|name| running::Owed::new(name, &job.settings.name));
    if let Some(owed) = &owed {
        note_owed(dir, owed);
    }
    let before = match &hooked.before {
        None => Ok(Ok(())),
        Some(name) => {
            let variables = [(JOB_VARIABLE, job.settings.name.as_str())];
            let stop = async {
                control.wait().await;
            };
            // Dropped, the program ends: the server gave the run up.
            tokio::select! {
                ran = hooks::run(dir, name, &variables, hooks::LIMIT, stop) => Ok(ran),
                ended = &mut progress => Err(ended.unwrap_or(ApiError::Halted(Halt::Failed))),
            }
        }
    };
    let (piped, walked) = match before {
        Err(error) => (Err(error), Ok(Ok(Err(Stopped)))),
        Ok(Err(error)) => {
            let said = match control.halted() {
                Some(Halt::Shutdown) => stopped(),
                _ => {
                    let text = format!("The program before the backup failed: {error}.");
                    hook_failed(
                        reason::HOOK_BEFORE_EXIT,
                        reason::HOOK_BEFORE_FAILED,
                        &error,
                        text,
                    )
                }
            };
            (Ok(0), Ok(Ok(Ok(Walked::Refused(said)))))
        }
        Ok(Ok(())) => {
            let failure = Failure::default();
            let mut earlier = Earlier::default();
            // What was read last is the likeliest to be unchanged.
            for run in [started.resumes, started.baseline].into_iter().flatten() {
                earlier.add(Box::new(Remote::new(
                    api.clone(),
                    control.clone(),
                    Handle::current(),
                    run_id,
                    run,
                    failure.clone(),
                )));
            }
            let (tx, queue) = mpsc::channel(QUEUE_ITEMS);
            let reader = {
                let (shared, control) = (shared.clone(), control.clone());
                let paths = paths.clone();
                let data = dir.to_owned();
                let folders = private_folders(dir, status_dir);
                let image_source = job
                    .settings
                    .image
                    .as_ref()
                    .map(|image| (image.source.clone(), image.disk.clone()));
                let sink = ChannelSink {
                    tx,
                    budget: Arc::new(Semaphore::new(BUDGET_KIB)),
                    handle: Handle::current(),
                    control: control.clone(),
                };
                tokio::task::spawn_blocking(move || {
                    let mut sink = sink;
                    let halted = || control.halted().is_some();
                    let private = match Private::new(&folders) {
                        Ok(private) => private,
                        Err(error) => {
                            let text = format!("The agent's own folders cannot be told: {error}.");
                            let said = Said::about(reason::AGENT_FAILED, text.clone(), text);
                            return Ok(Walked::Refused(said));
                        }
                    };
                    if let Some((source, disk)) = image_source {
                        // Never the path alone: it may name another disk by now.
                        return match disk {
                            Some(id) => read_disk(&mut sink, &id, &data, &shared, &halted),
                            None => read_image(&mut sink, &source, &private, &shared, &halted),
                        };
                    }
                    let seed = started.chunk_seed;
                    let settle = timing.settle;
                    Walker::new(
                        &mut sink, &shared, &excludes, earlier, seed, settle, &halted,
                    )
                    .keeping_out(&private)
                    .run(&paths)
                    .map(Walked::Files)
                })
            };
            let uploader = Uploader::new(
                api.clone(),
                run_id,
                shared.clone(),
                control.clone(),
                gate.clone(),
            );

            let piped = tokio::select! {
                done = uploader.drive(queue) => done,
                ended = &mut progress => Err(match ended {
                    Ok(error) => error,
                    Err(_) => ApiError::Halted(Halt::Failed),
                }),
            };
            if piped.is_err() {
                control.halt(Halt::Failed);
            }
            // A thread stuck in a read of a dead network drive cannot be stopped; it is left behind
            // after the time a last word is given, and the next run uses another thread.
            let walked = tokio::time::timeout(timing.final_limit, reader).await;
            let piped = match failure.take() {
                Some(error) => piped.and(Err(error)),
                None => piped,
            };
            (piped, walked)
        }
    };
    progress.abort();
    let mut broken = None;
    let end: Result<End, RunError> = match piped {
        Ok(pages) => match walked {
            Ok(Ok(Ok(walked))) => {
                let (state, said) = match walked {
                    Walked::Files(summary) => judge(summary, &shared),
                    // A disk may hold a volume that could not be read as it should.
                    Walked::Image(Ok(())) if shared.warned() => (RunState::Warnings, None),
                    Walked::Image(Ok(())) => (RunState::Succeeded, None),
                    Walked::Image(Err(said)) | Walked::Refused(said) => {
                        (RunState::Failed, Some(said))
                    }
                };
                Ok(if control.halted() == Some(Halt::Cancelled) {
                    End::cancelled(pages, false)
                } else {
                    let (message, reason) = said.map(|said| (said.message, said.reason)).unzip();
                    End {
                        state,
                        pages,
                        message,
                        reason,
                        urgent: false,
                    }
                })
            }
            Ok(Ok(Err(_))) => Ok(End::failed(own("The reading of the files was stopped."))),
            Ok(Err(_)) => Ok(End::failed(own("The thread that reads the files failed."))),
            Err(_) => Ok(End::failed(own("The reading of the files did not stop."))),
        },
        Err(ApiError::Halted(Halt::Cancelled)) => Ok(End::cancelled(0, true)),
        // The server already knows the run is over, or the device is gone.
        Err(error @ (ApiError::Removed | ApiError::Protocol)) => Err(error.into()),
        Err(error) if error.status() == Some(409) => Err(match error.is_break() {
            true => broke_off(error),
            false => error.into(),
        }),
        Err(ApiError::Halted(Halt::Shutdown)) => Ok(End::failed(stopped())),
        Err(ApiError::Halted(Halt::Paused)) => Ok(End::failed(Said::new(
            reason::PAUSED,
            "The backups of this computer were paused.",
        ))),
        Err(error) => {
            let why = error.to_string();
            let code = match &error {
                ApiError::DiskFull => reason::SERVER_DISK_FULL,
                error if error.is_break() => reason::SERVER_UNREACHABLE,
                _ => reason::AGENT_FAILED,
            };
            let end = End::failed(Said::about(code, why.clone(), why));
            broken = error.is_break().then_some(error);
            Ok(end)
        }
    };
    let mut end = end;
    // What was read of a drive that was pulled out is no backup of it.
    let lying = drive.filter(|drive| {
        let on = |path: &String| connected::under(path, &drive.path);
        paths.iter().any(on)
    });
    if let (Some(drive), Ok(end)) = (lying, &mut end) {
        let there = drives::now(timing.listing_limit)
            .await
            .iter()
            .any(|now| now.volume == drive.volume && now.path == drive.path);
        if !there && end.state != RunState::Cancelled {
            let text = "The drive was taken away while it was backed up.";
            *end = End {
                pages: end.pages,
                ..End::failed(Said::new(reason::DRIVE_REMOVED, text))
            };
        }
    }
    // Also when the backup failed or the server gave the run up: what the program before has
    // stopped has to start again.
    if let Some(name) = &hooked.after {
        let result = end.as_ref().map_or(RunState::Failed, |end| end.state);
        let variables = [
            (JOB_VARIABLE, job.settings.name.as_str()),
            (RESULT_VARIABLE, result_name(result)),
        ];
        let alive = tokio::spawn(keep_alive(
            api.clone(),
            run_id,
            shared.clone(),
            timing.progress_interval,
        ));
        let stop = async {
            control.shutdown().await;
            tokio::time::sleep(hooks::LAST_CHANCE).await;
        };
        let ran = hooks::run(dir, name, &variables, hooks::LIMIT, stop).await;
        alive.abort();
        if let Some(owed) = &owed {
            if matches!(ran, Ok(()) | Err(HookError::Missing)) {
                pay(dir, owed);
            } else {
                let mut failed = owed.clone();
                failed.result = Some(result);
                note_owed(dir, &failed);
            }
        }
        if let Err(error) = ran {
            let message = format!("The program after the backup failed: {error}.");
            let said = hook_failed(
                reason::HOOK_AFTER_EXIT,
                reason::HOOK_AFTER_FAILED,
                &error,
                message,
            );
            shared.warn(&hooks::path_of(dir, name), said, false);
            if let Ok(end) = &mut end {
                if end.state == RunState::Succeeded {
                    end.state = RunState::Warnings;
                }
            }
        }
    }
    let end = end?;
    // A run that ends because the agent stops has little time; so has one that already failed.
    let short = control.halted().is_some() || end.urgent;
    let limit = short.then_some(timing.final_limit);
    // Until the agent is told to stop, the end waits for the server as long as any request; then
    // it has only the last word's time.
    let first = if short {
        last_word.clone()
    } else {
        control.clone()
    };
    let sent = match send(&end, limit, first).await {
        Err(ApiError::Halted(_)) => send(&end, Some(timing.final_limit), last_word.clone()).await,
        other => other,
    };
    // What is gone for good has been told now.
    if sent.is_ok() {
        let gone = |owed: &&running::Owed| {
            owed.gone || !Path::new(&hooks::path_of(dir, &owed.program)).exists()
        };
        for owed in left.iter().filter(gone) {
            pay(dir, owed);
        }
    }
    match (broken, sent) {
        (_, Err(error @ (ApiError::Removed | ApiError::Protocol))) => Err(error.into()),
        (Some(error), _) => Err(broke_off(error)),
        (None, Ok(())) => Ok(Finished {
            paused: gate.ended_by().filter(|_| {
                let why = end.reason.as_ref();
                why.is_some_and(|why| why.code == reason::PAUSED)
            }),
            ..finished(end.state, whole_drive)
        }),
        (None, Err(error)) => {
            // The server refused the end it was given (a missing chunk or page, say): the run
            // must not stay open.
            // A server that does not answer is not asked again while the agent stops.
            let gone = error.is_break() && control.halted() == Some(Halt::Shutdown);
            if end.state != RunState::Failed && error.status() != Some(409) && !gone {
                let why = error.to_string();
                let text = format!("The server did not accept the end: {why}");
                let again = End::failed(Said::about(reason::RUN_REJECTED, why, text));
                let _ = send(&again, Some(timing.final_limit), last_word.clone()).await;
            }
            Err(match error.is_break() {
                true => broke_off(error),
                false => error.into(),
            })
        }
    }
}

/// Reads the source of an image into the queue. A source that cannot be read to its end fails the
/// run, and says why without naming the source.
fn read_image(
    sink: &mut ChannelSink,
    source: &str,
    private: &Private,
    shared: &Shared,
    halted: &dyn Fn() -> bool,
) -> Result<Walked, Stopped> {
    let _reading = Reading::begin(source);
    let read = Source::open_keeping_out(source, private)
        .map_err(ReadError::from)
        .and_then(|mut source| image::read(sink, &mut source, shared, halted));
    match read {
        Ok(_) => Ok(Walked::Image(Ok(()))),
        Err(ReadError::Stopped) => Err(Stopped),
        Err(ReadError::Source(error)) => {
            let text = format!("The image could not be read: {error}.");
            let said = Said::about(reason::IMAGE_UNREADABLE, error.to_string(), text);
            Ok(Walked::Image(Err(said)))
        }
    }
}

/// Reads a whole disk, found by its identity, into the queue.
fn read_disk(
    sink: &mut ChannelSink,
    id: &DiskId,
    data: &Path,
    shared: &Shared,
    halted: &dyn Fn() -> bool,
) -> Result<Walked, Stopped> {
    let failed = |error: DiskError| {
        let text = format!("The disk could not be backed up: {error}.");
        Ok(Walked::Image(Err(error.said(text))))
    };
    let (path, mut source) = match disks::open_source(id, halted) {
        Ok(opened) => opened,
        Err(_) if halted() => return Err(Stopped),
        Err(error) => return failed(error),
    };
    let _reading = Reading::begin(&path);
    let notes = Notes::new(data, "");
    let table = notes::table_of(source.as_mut());
    let replaced = notes.replaced(id, &table);
    match image::read(sink, source.as_mut(), shared, halted) {
        Ok(_) => {}
        Err(ReadError::Stopped) => return Err(Stopped),
        // What ended the reading may be that the disk was taken into use.
        Err(ReadError::Source(error)) => match source.finish() {
            Err(changed @ DiskError::Changed) => return failed(changed),
            _ => {
                let text = format!("The disk could not be read: {error}.");
                let said = Said::about(reason::IMAGE_UNREADABLE, error.to_string(), text);
                return Ok(Walked::Image(Err(said)));
            }
        },
    }
    if let Err(error) = source.finish() {
        return failed(error);
    }
    for (drive, said) in source.warnings() {
        shared.warn(&drive, said, false);
    }
    if replaced {
        let text = format!(
            "{path} has another partition table than at the last backup of this disk. Check \
             that it is the right one."
        );
        shared.warn(&path, Said::new(reason::DISK_REPLACED, text), false);
    }
    if let Err(error) = notes.backed_up(id, &table) {
        log(format!("the table of the disk cannot be noted: {error}"));
    }
    Ok(Walked::Image(Ok(())))
}

/// An empty backup of a drive that was unplugged must never count as a success.
fn judge(summary: Summary, shared: &Shared) -> (RunState, Option<Said>) {
    if summary.roots > 0 && summary.empty == summary.roots {
        // Where a drive is mounted there is an empty folder without it, so this is no backup either.
        (
            RunState::Failed,
            Some(Said::new(
                reason::ALL_EMPTY,
                "Every folder of the job is empty; nothing was backed up.",
            )),
        )
    } else if summary.roots > 0 && summary.readable == 0 {
        (
            RunState::Failed,
            Some(Said::new(
                reason::NOTHING_READABLE,
                "None of the paths of the job could be read completely.",
            )),
        )
    } else if shared.warned() || summary.readable < summary.roots {
        (RunState::Warnings, None)
    } else {
        (RunState::Succeeded, None)
    }
}

const JOB_VARIABLE: &str = "HANGAR_BACKUP_JOB";
const RESULT_VARIABLE: &str = "HANGAR_BACKUP_RESULT";

/// As the protocol writes the state.
fn result_name(state: RunState) -> &'static str {
    match state {
        RunState::Running => "running",
        RunState::Succeeded => "succeeded",
        RunState::Warnings => "warnings",
        RunState::Failed => "failed",
        RunState::Cancelled => "cancelled",
    }
}

/// While the program after the backup runs: the run is not over, so the server must keep hearing of
/// it. A cancel no longer stops anything.
async fn keep_alive(api: Api, run_id: i64, shared: Arc<Shared>, interval: Duration) {
    loop {
        tokio::time::sleep(interval).await;
        let progress = Progress {
            stats: shared.stats(),
            current_path: None,
            held: false,
            expected: shared.expected(),
        };
        let _ = api.progress(run_id, &progress, &Control::idle()).await;
    }
}

/// Tells the server how far the run is, whatever else is going on, and learns of a cancel.
/// Only returns on an error that ends the run.
async fn report(
    api: Api,
    run_id: i64,
    shared: Arc<Shared>,
    control: Arc<Control>,
    gate: Arc<Gate>,
    interval: Duration,
) -> ApiError {
    let never = || async { pending::<Infallible>().await };
    loop {
        tokio::time::sleep(interval).await;
        if control.halted().is_some() {
            match never().await {}
        }
        let progress = Progress {
            stats: shared.stats(),
            current_path: shared.current(),
            held: gate.holding(),
            expected: shared.expected(),
        };
        match api.progress(run_id, &progress, &control).await {
            Ok(answer) if answer.cancel => {
                control.halt(Halt::Cancelled);
                match never().await {}
            }
            Ok(_) | Err(ApiError::Halted(_)) => {}
            Err(error) => return error,
        }
    }
}
