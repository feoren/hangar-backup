//! The parts of the running agent, each a task of its own. An agent that has lost one would look
//! alive and back up nothing, so it ends with an error and the system starts it again.

use std::future::Future;
use std::path::Path;

use tokio::task::{Id, JoinSet};

use crate::api::ApiError;

/// What only the asking of the server ends with; the others have nothing to say.
pub(super) type Ended = Result<(), ApiError>;

/// Their end is the end of the agent.
pub(super) const POLLING: &str = "polling";
/// Ends by itself once a new program has had its time.
pub(super) const UPDATE_TRIAL: &str = "update trial";
pub(super) const BACKUPS: &str = "backups";
pub(super) const SCHEDULE: &str = "schedule";
pub(super) const PAUSES: &str = "pauses";
pub(super) const ICON: &str = "icon channel";

/// In a test, the part a test has named for this agent fails here, as a bug would make it.
pub(super) fn step(dir: &Path, part: &str) {
    #[cfg(feature = "test-hooks")]
    crate::testing::part_runs(dir, part);
    #[cfg(not(feature = "test-hooks"))]
    let _ = (dir, part);
}

#[derive(Default)]
pub(super) struct Parts {
    tasks: JoinSet<Ended>,
    names: Vec<(Id, &'static str)>,
}

impl Parts {
    pub fn start(
        &mut self,
        name: &'static str,
        part: impl Future<Output = Ended> + Send + 'static,
    ) {
        let id = self.tasks.spawn(part).id();
        self.names.push((id, name));
    }

    fn name(&self, id: Id) -> &'static str {
        let found = self.names.iter().find(|(known, _)| *known == id);
        found.map_or(POLLING, |(_, name)| name)
    }

    /// Until the polling ends, which gives its result, or a part ends that must not, which gives
    /// its name. `ending`: the agent is on its way out, and a part may return.
    pub async fn watch(&mut self, ending: impl Fn() -> bool) -> Result<Ended, &'static str> {
        while let Some(ended) = self.tasks.join_next_with_id().await {
            match ended {
                Ok((id, result)) => match self.name(id) {
                    POLLING => return Ok(result),
                    UPDATE_TRIAL => {}
                    _ if ending() => {}
                    name => return Err(name),
                },
                // A panic; what it said may name files and is not repeated.
                Err(error) => return Err(self.name(error.id())),
            }
        }
        Err(POLLING)
    }

    /// Until the others have ended too, after they were told to.
    pub async fn finish(&mut self) {
        while self.tasks.join_next().await.is_some() {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn runs_on() -> Ended {
        std::future::pending().await
    }

    #[tokio::test]
    async fn a_part_that_returns_or_panics_is_named() {
        for (name, panics) in [(BACKUPS, false), (SCHEDULE, true), (POLLING, true)] {
            let mut parts = Parts::default();
            parts.start(PAUSES, runs_on());
            parts.start(name, async move {
                assert!(!panics, "broken for the test");
                Ok(())
            });
            let ended = parts.watch(|| false).await;
            match (name, panics) {
                (POLLING, false) => assert!(ended.is_ok()),
                _ => assert_eq!(ended.err(), Some(name)),
            }
        }
    }

    #[tokio::test]
    async fn the_ends_that_are_meant_are_waited_through() {
        for ending in [false, true] {
            let mut parts = Parts::default();
            parts.start(UPDATE_TRIAL, async { Ok(()) });
            if ending {
                parts.start(BACKUPS, async { Ok(()) });
            }
            parts.start(POLLING, async {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                Ok(())
            });
            assert!(parts.watch(|| ending).await.is_ok());
        }
    }
}
