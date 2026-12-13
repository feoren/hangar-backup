//! One backup run: start, walk and upload, report progress, finish.

use std::convert::Infallible;
use std::future::pending;
use std::sync::Arc;
use std::time::Duration;

use hangar_backup_protocol::agent::{FinishRun, Progress, StartRun};
use hangar_backup_protocol::{BackupKind, Job, RunState, RunStats, Trigger, MAX_MESSAGE_CHARS};
use tokio::runtime::Handle;
use tokio::sync::{mpsc, Semaphore};

use crate::api::{Api, ApiError};
use crate::control::{Control, Halt};
use crate::exclude::{ExcludeError, Excludes};
use crate::shared::Shared;
use crate::upload::{ChannelSink, Uploader, BUDGET_KIB, QUEUE_ITEMS};
use crate::walk::{Summary, Walker};

#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("{0}")]
    Api(#[from] ApiError),
    #[error("{0}")]
    Excludes(#[from] ExcludeError),
    #[error("the thread that reads the files failed")]
    Reader,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub run_id: i64,
    pub state: RunState,
    pub stats: RunStats,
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

pub async fn execute(
    api: &Api,
    job: &Job,
    kind: BackupKind,
    control: Arc<Control>,
) -> Result<Finished, RunError> {
    let timing = *api.timing();
    let started = api
        .start_run(
            &StartRun {
                job_id: job.id,
                kind,
                trigger: Trigger::Manual,
            },
            &control,
        )
        .await?;
    // So far every run is a full one; `started.baseline` is for the incremental kinds.
    let run_id = started.run_id;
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
    let progress = tokio::spawn(report(
        api.clone(),
        run_id,
        shared.clone(),
        control.clone(),
        timing.progress_interval,
    ));

    let (tx, queue) = mpsc::channel(QUEUE_ITEMS);
    let reader = {
        let (shared, control) = (shared.clone(), control.clone());
        let paths = job.settings.paths.clone();
        let sink = ChannelSink {
            tx,
            budget: Arc::new(Semaphore::new(BUDGET_KIB)),
            handle: Handle::current(),
            control: control.clone(),
        };
        tokio::task::spawn_blocking(move || {
            let mut sink = sink;
            let halted = || control.halted().is_some();
            Walker::new(&mut sink, &shared, &excludes, started.chunk_seed, &halted).run(&paths)
        })
    };
    let uploader = Uploader::new(api.clone(), run_id, shared.clone(), control.clone());

    let mut progress = progress;
    let piped = tokio::select! {
        done = uploader.drive(queue) => done,
        ended = &mut progress => Err(match ended {
            Ok(error) => error,
            Err(_) => ApiError::Halted(Halt::Failed),
        }),
    };
    progress.abort();
    if piped.is_err() {
        control.halt(Halt::Failed);
    }
    // A thread stuck in a read of a dead network drive cannot be stopped; it is left behind
    // after the time a last word is given, and the next run uses another thread.
    let walked = tokio::time::timeout(timing.final_limit, reader).await;

    let end = match piped {
        Ok(pages) => match walked {
            Ok(Ok(Ok(summary))) => {
                let (state, message) = judge(summary, &shared);
                if control.halted() == Some(Halt::Cancelled) {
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
                }
            }
            Ok(Ok(Err(_))) => End::failed("The reading of the files was stopped."),
            Ok(Err(_)) => End::failed("The thread that reads the files failed."),
            Err(_) => End::failed("The reading of the files did not stop."),
        },
        Err(ApiError::Halted(Halt::Cancelled)) => End {
            state: RunState::Cancelled,
            pages: 0,
            message: Some("Cancelled by the admin.".into()),
            urgent: true,
        },
        // The server already knows the run is over, or the device is gone.
        Err(error @ (ApiError::Removed | ApiError::Protocol)) => return Err(error.into()),
        Err(error) if error.status() == Some(409) => return Err(error.into()),
        Err(ApiError::Halted(Halt::Shutdown)) => End::failed("The agent was stopped."),
        Err(error) => End::failed(error.to_string()),
    };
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
    match sent {
        Ok(()) => Ok(finished(end.state)),
        Err(error @ (ApiError::Removed | ApiError::Protocol)) => Err(error.into()),
        Err(error) if error.status() == Some(409) => Err(error.into()),
        Err(error) => {
            // The server refused the end it was given (a missing chunk or page, say): the run
            // must not stay open.
            if end.state != RunState::Failed {
                let again = End::failed(format!("The server did not accept the end: {error}"));
                let _ = send(&again, Some(timing.final_limit), last_word.clone()).await;
            }
            Err(error.into())
        }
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
