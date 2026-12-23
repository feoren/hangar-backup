//! One backup run: start, walk and upload, report progress, finish.

use std::convert::Infallible;
use std::future::pending;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_backup_protocol::agent::{FinishRun, Progress, StartRun};
use hangar_backup_protocol::{BackupKind, Job, RunState, RunStats, Trigger, MAX_MESSAGE_CHARS};
use jiff::Timestamp;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, Semaphore};

use crate::api::{Api, ApiError};
use crate::control::{Control, Halt};
use crate::earlier::{Earlier, Failure, Remote};
use crate::exclude::{ExcludeError, Excludes};
use crate::hooks;
use crate::image::{self, ReadError, Reading, Source};
use crate::shared::Shared;
use crate::upload::{ChannelSink, Uploader, BUDGET_KIB, QUEUE_ITEMS};
use crate::walk::{Stopped, Summary, Walker};

#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("{0}")]
    Api(#[from] ApiError),
    #[error("{0}")]
    Excludes(#[from] ExcludeError),
    /// Worth another try once the server answers again: what it has got need not be sent, and mostly
    /// not even be read, a second time.
    #[error("the run broke off: {error}")]
    BrokeOff {
        /// `None` when there was no run yet.
        run_id: Option<i64>,
        error: ApiError,
    },
}

/// What to back up, and how.
#[derive(Debug, Clone, Copy)]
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub run_id: i64,
    /// As the server made it: full when there was nothing to build upon.
    pub kind: BackupKind,
    pub state: RunState,
    pub stats: RunStats,
}

/// How the reading of a run ended, when it was not stopped.
enum Walked {
    Files(Summary),
    /// The source of an image was read to its end, or this is why it was not.
    Image(Result<(), String>),
    /// The program before the backup did not allow it, with this message.
    Refused(String),
}

/// What a run ends with, before the server is told.
struct End {
    state: RunState,
    pages: u32,
    message: Option<String>,
    /// The run failed on this side: the server is told once, briefly, and not for minutes.
    urgent: bool,
}

impl End {
    fn failed(message: impl Into<String>) -> Self {
        Self {
            state: RunState::Failed,
            pages: 0,
            message: Some(message.into()),
            urgent: true,
        }
    }
}

/// Calls `begun` once the server knows the run. `dir` is the agent's folder with its hooks.
pub async fn execute(
    api: &Api,
    job: &Job,
    order: Order,
    control: Arc<Control>,
    dir: &Path,
    begun: impl FnOnce(),
) -> Result<Finished, RunError> {
    let timing = *api.timing();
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
            })
        }
        Err(error) => return Err(error.into()),
    };
    begun();
    let run_id = started.run_id;
    let broke_off = |error| RunError::BrokeOff {
        run_id: Some(run_id),
        error,
    };
    let shared = Arc::new(Shared::default());
    // The run exists now, so whatever goes wrong from here is told to the server.
    let last_word = Control::idle();
    let send = |end: &End, limit: Option<Duration>, control: Arc<Control>| {
        let finish = FinishRun {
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
    let finished = |state| Finished {
        run_id,
        kind: started.kind,
        state,
        stats: shared.stats(),
    };
    let excludes = match Excludes::new(&job.settings.excludes) {
        Ok(excludes) => excludes,
        Err(error) => {
            let end = End::failed("A pattern of the job is not usable.");
            let _ = send(&end, Some(timing.final_limit), last_word.clone()).await;
            return Err(error.into());
        }
    };
    let mut progress = tokio::spawn(report(
        api.clone(),
        run_id,
        shared.clone(),
        control.clone(),
        timing.progress_interval,
    ));

    let hooked = job.settings.hooks.clone().unwrap_or_default();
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
            let message = match control.halted() {
                Some(Halt::Shutdown) => "The agent was stopped.".to_owned(),
                _ => format!("The program before the backup failed: {error}."),
            };
            (Ok(0), Ok(Ok(Ok(Walked::Refused(message)))))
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
                let paths = job.settings.paths.clone();
                let image_source = job
                    .settings
                    .image
                    .as_ref()
                    .map(|image| image.source.clone());
                let sink = ChannelSink {
                    tx,
                    budget: Arc::new(Semaphore::new(BUDGET_KIB)),
                    handle: Handle::current(),
                    control: control.clone(),
                };
                tokio::task::spawn_blocking(move || {
                    let mut sink = sink;
                    let halted = || control.halted().is_some();
                    if let Some(source) = image_source {
                        return read_image(&mut sink, &source, &shared, &halted);
                    }
                    let seed = started.chunk_seed;
                    let settle = timing.settle;
                    Walker::new(
                        &mut sink, &shared, &excludes, earlier, seed, settle, &halted,
                    )
                    .run(&paths)
                    .map(Walked::Files)
                })
            };
            let uploader = Uploader::new(api.clone(), run_id, shared.clone(), control.clone());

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
                let (state, message) = match walked {
                    Walked::Files(summary) => judge(summary, &shared),
                    Walked::Image(Ok(())) => (RunState::Succeeded, None),
                    Walked::Image(Err(message)) | Walked::Refused(message) => {
                        (RunState::Failed, Some(message))
                    }
                };
                Ok(if control.halted() == Some(Halt::Cancelled) {
                    End {
                        state: RunState::Cancelled,
                        pages,
                        message: Some("Cancelled by the admin.".into()),
                        urgent: false,
                    }
                } else {
                    End {
                        state,
                        pages,
                        message,
                        urgent: false,
                    }
                })
            }
            Ok(Ok(Err(_))) => Ok(End::failed("The reading of the files was stopped.")),
            Ok(Err(_)) => Ok(End::failed("The thread that reads the files failed.")),
            Err(_) => Ok(End::failed("The reading of the files did not stop.")),
        },
        Err(ApiError::Halted(Halt::Cancelled)) => Ok(End {
            state: RunState::Cancelled,
            pages: 0,
            message: Some("Cancelled by the admin.".into()),
            urgent: true,
        }),
        // The server already knows the run is over, or the device is gone.
        Err(error @ (ApiError::Removed | ApiError::Protocol)) => Err(error.into()),
        Err(error) if error.status() == Some(409) => Err(match error.is_break() {
            true => broke_off(error),
            false => error.into(),
        }),
        Err(ApiError::Halted(Halt::Shutdown)) => Ok(End::failed("The agent was stopped.")),
        Err(error) => {
            let end = End::failed(error.to_string());
            broken = error.is_break().then_some(error);
            Ok(end)
        }
    };
    let mut end = end;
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
        if let Err(error) = ran {
            let message = format!("The program after the backup failed: {error}.");
            shared.warn(&hooks::path_of(dir, name), &message, false);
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
    match (broken, sent) {
        (_, Err(error @ (ApiError::Removed | ApiError::Protocol))) => Err(error.into()),
        (Some(error), _) => Err(broke_off(error)),
        (None, Ok(())) => Ok(finished(end.state)),
        (None, Err(error)) => {
            // The server refused the end it was given (a missing chunk or page, say): the run
            // must not stay open.
            // A server that does not answer is not asked again while the agent stops.
            let gone = error.is_break() && control.halted() == Some(Halt::Shutdown);
            if end.state != RunState::Failed && error.status() != Some(409) && !gone {
                let again = End::failed(format!("The server did not accept the end: {error}"));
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
    shared: &Shared,
    halted: &dyn Fn() -> bool,
) -> Result<Walked, Stopped> {
    let _reading = Reading::begin(source);
    let read = Source::open(source)
        .map_err(ReadError::from)
        .and_then(|mut source| image::read(sink, &mut source, shared, halted));
    match read {
        Ok(_) => Ok(Walked::Image(Ok(()))),
        Err(ReadError::Stopped) => Err(Stopped),
        Err(ReadError::Source(error)) => Ok(Walked::Image(Err(format!(
            "The image could not be read: {error}."
        )))),
    }
}

/// An empty backup of a drive that was unplugged must never count as a success.
fn judge(summary: Summary, shared: &Shared) -> (RunState, Option<String>) {
    if summary.roots > 0 && summary.readable == 0 {
        (
            RunState::Failed,
            Some("None of the paths of the job could be read completely.".to_owned()),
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
