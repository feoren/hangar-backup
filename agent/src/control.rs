//! Why a run has to end early, visible to every task and retry loop of that run.

use std::future::pending;
use std::sync::Arc;

use tokio::sync::watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Halt {
    /// The admin cancelled the run.
    Cancelled,
    /// The agent is stopping.
    Shutdown,
    /// Another part of the run failed; the rest has to stop.
    Failed,
    /// The computer is paused and the run cannot wait for the end of it.
    Paused,
}

pub struct Control {
    halt: watch::Sender<Option<Halt>>,
    shutdown: watch::Receiver<bool>,
    /// Keeps the channel of [`Control::idle`] open.
    _idle: Option<watch::Sender<bool>>,
}

impl Control {
    pub fn new(shutdown: watch::Receiver<bool>) -> Arc<Self> {
        Arc::new(Self {
            halt: watch::channel(None).0,
            shutdown,
            _idle: None,
        })
    }

    /// Never halts by itself; for requests that nobody may interrupt.
    pub fn idle() -> Arc<Self> {
        let (sender, receiver) = watch::channel(false);
        Arc::new(Self {
            halt: watch::channel(None).0,
            shutdown: receiver,
            _idle: Some(sender),
        })
    }

    pub fn halted(&self) -> Option<Halt> {
        (*self.halt.borrow()).or_else(|| (*self.shutdown.borrow()).then_some(Halt::Shutdown))
    }

    /// The first reason stays.
    pub fn halt(&self, reason: Halt) {
        self.halt.send_if_modified(|current| {
            current.is_none() && {
                *current = Some(reason);
                true
            }
        });
    }

    /// Until the agent is told to end, whatever happens to the run.
    pub async fn shutdown(&self) {
        let mut shutdown = self.shutdown.clone();
        if shutdown.wait_for(|stop| *stop).await.is_err() {
            pending::<()>().await;
        }
    }

    pub async fn wait(&self) -> Halt {
        let mut halt = self.halt.subscribe();
        let mut shutdown = self.shutdown.clone();
        loop {
            if let Some(reason) = self.halted() {
                return reason;
            }
            tokio::select! {
                changed = halt.changed() => if changed.is_err() { pending::<()>().await },
                changed = shutdown.changed() => if changed.is_err() { pending::<()>().await },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_first_reason_stays() {
        let (_stop, receiver) = watch::channel(false);
        let control = Control::new(receiver);
        assert_eq!(control.halted(), None);
        control.halt(Halt::Cancelled);
        control.halt(Halt::Failed);
        assert_eq!(control.wait().await, Halt::Cancelled);
    }

    #[tokio::test]
    async fn a_shutdown_halts_waiters() {
        let (stop, receiver) = watch::channel(false);
        let control = Control::new(receiver);
        let waiter = tokio::spawn({
            let control = control.clone();
            async move { control.wait().await }
        });
        stop.send_replace(true);
        assert_eq!(waiter.await.unwrap(), Halt::Shutdown);
        assert_eq!(Control::idle().halted(), None);
    }
}
