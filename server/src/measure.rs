//! Measuring folders of a device and checking before deleting: ask the device, wait, and compare.

use std::time::Duration;

use hangar_backup_protocol::agent::CommandResult;
use hangar_backup_protocol::measure::{
    CoverAnswer, MeasureAnswer, MeasureRequest, MEASURE_SECONDS,
};
use tokio::time::{timeout_at, Instant};

use crate::app::App;
use crate::clock::now_ms;
use crate::jobs::JobsError;
use crate::store::StoreError;

/// What the device has beside its own time to look: asking it and hearing the answer.
pub const MEASURE_WAIT: Duration = Duration::from_secs(MEASURE_SECONDS + 20);

#[derive(Debug, thiserror::Error)]
pub enum MeasureError {
    #[error(transparent)]
    Jobs(#[from] JobsError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// What came of asking.
#[derive(Debug)]
pub enum Asked<T> {
    Answered(T),
    /// The device cannot do it.
    Refused,
    /// The device did not answer in time.
    Silent,
}

impl App {
    pub async fn measure_folders(
        &self,
        device: i64,
        request: MeasureRequest,
    ) -> Result<Asked<MeasureAnswer>, MeasureError> {
        let mut asking = self
            .commands
            .order_measure(device, request, now_ms())
            .await?;
        self.changes.send_replace(());
        let mut stopping = self.stopping.subscribe();
        let result = tokio::select! {
            answer = tokio::time::timeout(self.measure_wait, asking.answer()) => {
                answer.ok().flatten()
            }
            _ = stopping.wait_for(|stop| *stop) => None,
        };
        Ok(match result {
            Some(CommandResult::Measured { mut answer }) => {
                answer.bytes_per_second = self.commands.speed(device).await?;
                Asked::Answered(answer)
            }
            Some(_) => Asked::Refused,
            None => Asked::Silent,
        })
    }

    pub async fn cover(
        &self,
        device: i64,
        path: String,
    ) -> Result<Asked<CoverAnswer>, MeasureError> {
        let (mut asking, mut pages, path) =
            self.commands.order_cover(device, path, now_ms()).await?;
        self.changes.send_replace(());
        let mut against = self.store.cover(device, path).await?;
        let deadline = Instant::now() + self.measure_wait;
        let mut stopping = self.stopping.subscribe();
        let mut heard = false;
        let result = {
            let answered = async {
                // The pages end when the answer is there, which comes after the last one.
                while let Some(page) = pages.recv().await {
                    heard = true;
                    against.take(page.entries).await;
                }
                asking.answer().await
            };
            tokio::select! {
                answer = timeout_at(deadline, answered) => answer.ok().flatten(),
                _ = stopping.wait_for(|stop| *stop) => None,
            }
        };
        Ok(match result {
            Some(CommandResult::Covered {
                unreadable,
                partial,
            }) => Asked::Answered(against.answer(unreadable, partial)),
            Some(_) => Asked::Refused,
            // What was compared until now is worth something, and says it is a part.
            None if heard => Asked::Answered(against.answer(0, true)),
            None => Asked::Silent,
        })
    }
}
