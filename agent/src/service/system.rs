//! The agent as the system's service runs it. An end nobody asked for is a failure, so the system
//! starts the agent again after a pause (`system/`).

use std::future::Future;

use tokio::sync::watch;

use super::{run, ServiceError};
use crate::api::ApiError;
use crate::{log, AccessError, Settings};

async fn asked(mut stopped: watch::Receiver<bool>) {
    let _ = stopped.wait_for(|stop| *stop).await;
}

/// `Ok`: the system is to leave the agent stopped, because it was told to stop or is not yet
/// connected. Anything else is an error.
pub async fn run_for_system(
    settings: &Settings,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<(), ServiceError> {
    let (sender, stopped) = watch::channel(false);
    let forward = tokio::spawn(async move {
        stop.await;
        sender.send_replace(true);
    });
    let ended = run(settings, asked(stopped.clone())).await;
    // Perhaps only for now, as with a server brought back from an older copy: it is asked again,
    // but not every minute.
    if matches!(ended, Err(ServiceError::Api(ApiError::Removed))) {
        log(format!(
            "{}; the agent tries again in {} minutes",
            ApiError::Removed,
            settings.timing.removed_wait.as_secs() / 60
        ));
        tokio::select! {
            () = asked(stopped.clone()) => {}
            () = tokio::time::sleep(settings.timing.removed_wait) => {}
        }
    }
    forward.abort();
    // What an administrator stops stays stopped, however it ended.
    if *stopped.borrow() {
        return Ok(());
    }
    match ended {
        // Installed by a package and not yet connected: `install <invite>` starts it.
        Err(ServiceError::Access(AccessError::Missing)) => {
            log(AccessError::Missing.to_string());
            Ok(())
        }
        Ok(()) => Err(ServiceError::Unasked),
        failed => failed,
    }
}
