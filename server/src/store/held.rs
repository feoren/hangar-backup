//! What running runs count on that no snapshot names yet, so that a sweep can delete beside them.
//!
//! A run says here which objects it needs before it looks whether they are there, and the sweep asks
//! here in the moment it deletes one. So an object is either gone before the run looks, and sent
//! again, or it stays. Only in memory: a run ends with the server.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::RunOf;

#[derive(Default)]
pub(super) struct Held(Mutex<State>);

/// Chunks and pages alike by their short names, which come from different keys. A device can hold no
/// more than it has sent, see [`super::Store::missing_chunks`].
#[derive(Default)]
struct State {
    /// The sweep has read what the pages name, or is about to: nothing leaves this list until it
    /// is over.
    sweeping: bool,
    /// Sweeps that are over.
    swept: u64,
    runs: HashMap<RunOf, HashSet<u128>>,
}

impl Held {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Before looking whether they are there.
    pub(super) fn hold(&self, of: RunOf, names: impl IntoIterator<Item = u128>) {
        self.state().hold(of, names);
    }

    /// Sweeps that are over, for [`Self::hold_since`].
    pub(super) fn swept(&self) -> u64 {
        self.state().swept
    }

    /// As [`Self::hold`]. Says whether a sweep may have decided about them since `swept` was asked:
    /// one that goes on, or one that ended in the meantime.
    pub(super) fn hold_since(
        &self,
        swept: u64,
        of: RunOf,
        names: impl IntoIterator<Item = u128>,
    ) -> bool {
        let mut state = self.state();
        state.hold(of, names);
        state.sweeping || state.swept != swept
    }

    /// They are on a page of the run that is in the database now, where the next sweep finds them.
    pub(super) fn listed(&self, of: RunOf, names: impl IntoIterator<Item = u128>) {
        let mut state = self.state();
        if state.sweeping {
            return;
        }
        if let Some(held) = state.runs.get_mut(&of) {
            for name in names {
                held.remove(&name);
            }
        }
    }

    /// These runs are over in the database.
    pub(super) fn ended(&self, runs: &[RunOf]) {
        let mut state = self.state();
        if !state.sweeping {
            state.runs.retain(|of, _| !runs.contains(of));
        }
    }

    /// Until the answer is dropped nothing leaves the list. `running` are the runs that go on.
    pub(super) fn sweep(self: &Arc<Self>, running: &[RunOf]) -> Sweeping {
        let mut state = self.state();
        state.runs.retain(|of, _| running.contains(of));
        state.sweeping = true;
        Sweeping(self.clone())
    }

    /// Whether a run of this device holds it.
    pub(super) fn holds(&self, device: i64, name: u128) -> bool {
        let state = self.state();
        let mut runs = state.runs.iter().filter(|(of, _)| of.device == device);
        runs.any(|(_, held)| held.contains(&name))
    }

    /// Whether any run holds it.
    pub(super) fn holds_any(&self, name: u128) -> bool {
        self.state().holds(name)
    }

    /// A run of this device that holds it, the oldest of them.
    pub(super) fn holder(&self, device: i64, name: u128) -> Option<i64> {
        let state = self.state();
        let runs = state.runs.iter().filter(|(of, _)| of.device == device);
        let holders = runs.filter(|(_, held)| held.contains(&name));
        holders.map(|(of, _)| of.run).min()
    }

    /// `None` when a run holds it. Otherwise nobody can begin to as long as the answer lives, which
    /// is for one file only: everybody who sends waits.
    pub(super) fn release(&self, name: u128) -> Option<impl Drop + '_> {
        let state = self.state();
        (!state.holds(name)).then_some(state)
    }
}

impl State {
    fn hold(&mut self, of: RunOf, names: impl IntoIterator<Item = u128>) {
        self.runs.entry(of).or_default().extend(names);
    }

    fn holds(&self, name: u128) -> bool {
        self.runs.values().any(|held| held.contains(&name))
    }
}

pub(super) struct Sweeping(Arc<Held>);

impl Drop for Sweeping {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.sweeping = false;
        state.swept += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUN: RunOf = RunOf { device: 1, run: 7 };

    #[test]
    fn what_is_listed_is_held_until_no_sweep_looks() {
        let held = Arc::new(Held::default());
        held.hold(RUN, [1, 2]);
        held.listed(RUN, [1]);
        assert!(!held.holds_any(1) && held.holds_any(2));
        let sweeping = held.sweep(&[RUN]);
        held.listed(RUN, [2]);
        held.ended(&[RUN]);
        assert!(held.release(2).is_none());
        drop(sweeping);
        held.ended(&[RUN]);
        assert!(held.release(2).is_some());
    }

    #[test]
    fn a_sweep_forgets_what_runs_held_that_are_over() {
        let held = Arc::new(Held::default());
        let other = RunOf { device: 2, run: 8 };
        held.hold(RUN, [1]);
        held.hold(other, [2]);
        let _sweeping = held.sweep(&[other]);
        assert!(!held.holds_any(1));
        assert!(held.holds(2, 2) && !held.holds(1, 2));
    }
}
