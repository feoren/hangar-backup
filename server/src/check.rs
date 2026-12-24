//! The check of the store (ADR 0006): reads everything the backups name, slowly, so damage shows
//! before the day it is needed. What is damaged comes back from the second copy when that has it
//! whole; the rest is named by backup until it is gone.
//!
//! Lists come first, because they name the chunks. A restart goes on with the chunks where it was.
//! A sweep may delete meanwhile what a deleted backup named: that is no damage, so whatever is
//! missing is looked at again once no sweep is going on, and when one has deleted anything since
//! the names were read, they are read anew.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use hangar_backup_protocol::people::Deed;
use hangar_backup_protocol::watch::{
    CheckProgress, CheckResult, CheckSettings, CheckStatus, MAX_DAMAGED_SNAPSHOTS,
};
use sqlx::SqlitePool;
use tokio::sync::{watch, Mutex, Notify};

use crate::activity::note;
use crate::clock::now_ms;
use crate::copy::{SecondCopy, Source};
use crate::names::from_json;
use crate::outgoing::Outgoing;
use crate::pace::Pace;
use crate::person::Person;
use crate::store::{Damage, ListKind, ObjectKind, ObjectName, Store, StoreError};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_DAYS: u32 = 365;
/// How often a running check notes how far it is.
const NOTE_EVERY: Duration = Duration::from_secs(5);
/// So many names of chunks are in memory at once, 32 bytes each and at most twice as many before
/// the double ones go: 64 MB. A larger store has its lists read once more for each part, which is
/// little beside a million chunks.
const PART: usize = 1_000_000;
/// Looking for the backups that need something damaged reads every list, so the store rests this
/// many times as long as that took.
const RECHECK_REST: u32 = 20;

#[derive(Debug, thiserror::Error)]
pub enum CheckError {
    #[error("the days between two checks are 1 to {MAX_DAYS}")]
    Days,
    #[error("a check is running")]
    Running,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
}

/// The last check that went through, as it is kept. What is damaged comes from the tables: it
/// changes afterwards.
#[derive(serde::Serialize, serde::Deserialize)]
struct Last {
    started_ms: i64,
    finished_ms: i64,
    checked: u64,
    bytes: u64,
    repaired: u64,
}

#[derive(sqlx::FromRow)]
struct State {
    every_days: Option<u32>,
    running: bool,
    started_ms: i64,
    after: Option<Vec<u8>>,
    checked: i64,
    total: i64,
    bytes: i64,
    last: Option<String>,
}

pub struct Check {
    pool: SqlitePool,
    wake: Notify,
    rechecked: Mutex<Rechecked>,
    /// So many chunks are gone through before the lists are read for the next ones.
    part: usize,
}

/// How the known damage was looked at last.
#[derive(Default)]
struct Rechecked {
    /// What it depends on, as it was then.
    of: Option<(i64, i64, u64, Option<i64>, usize)>,
    ended: Option<Instant>,
    took: Duration,
}

/// What the work needs from the rest of the server.
#[derive(Clone, Copy)]
pub struct Around<'a> {
    pub store: &'a Store,
    pub copy: &'a SecondCopy,
    pub out: &'a Outgoing,
    pub stopping: &'a watch::Sender<bool>,
}

/// How far the running check is.
struct Progress {
    after: Option<ObjectName>,
    lists_done: bool,
    checked: u64,
    total: u64,
    bytes: u64,
    /// Not noted yet.
    repaired: u64,
    noted: Instant,
}

enum Step {
    Done,
    /// The next chunks are due: the names are read anew.
    Part,
    /// A sweep deleted something: the names are read anew.
    Changed,
    Stopped,
}

enum Verdict {
    Sound(u64, Vec<ObjectName>),
    Damaged,
    Changed,
}

impl Check {
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            pool,
            wake: Notify::new(),
            rechecked: Mutex::default(),
            part: PART,
        }
    }

    /// Fewer chunks at once than [`PART`].
    pub fn set_part(&mut self, chunks: usize) {
        self.part = chunks.max(1);
    }

    async fn state(&self) -> Result<State, CheckError> {
        Ok(sqlx::query_as(
            "SELECT every_days, running, started_ms, after, checked, total, bytes, last FROM check_state",
        )
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn status(&self, store: &Store) -> Result<CheckStatus, CheckError> {
        let state = self.state().await?;
        let last: Option<Last> = state.last.as_deref().map(from_json).transpose()?;
        let last = match last {
            None => None,
            Some(last) => {
                let (damaged, snapshots) = store.known_damage(MAX_DAMAGED_SNAPSHOTS).await?;
                Some(CheckResult {
                    started_at: last.started_ms / 1000,
                    finished_at: last.finished_ms / 1000,
                    checked: last.checked,
                    bytes: last.bytes,
                    repaired: last.repaired,
                    damaged,
                    snapshots,
                })
            }
        };
        let count = |number: i64| u64::try_from(number).unwrap_or(0);
        Ok(CheckStatus {
            settings: CheckSettings {
                every_days: state.every_days,
            },
            running: state.running.then(|| CheckProgress {
                started_at: state.started_ms / 1000,
                checked: count(state.checked),
                total: count(state.total),
            }),
            last,
        })
    }

    /// One that is running goes on.
    pub async fn save(&self, settings: CheckSettings) -> Result<(), CheckError> {
        if settings
            .every_days
            .is_some_and(|days| !(1..=MAX_DAYS).contains(&days))
        {
            return Err(CheckError::Days);
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let changed =
            sqlx::query("UPDATE check_state SET every_days = ?1 WHERE every_days IS NOT ?1")
                .bind(settings.every_days)
                .execute(&mut *tx)
                .await?
                .rows_affected();
        if changed > 0 {
            let deed = Deed::CheckChanged;
            note(&mut tx, Person::Admin, deed, None, None, now_ms()).await?;
        }
        tx.commit().await?;
        self.wake.notify_one();
        Ok(())
    }

    /// Begins one, which [`Check::round`] then does.
    pub async fn start(&self, now_ms: i64) -> Result<(), CheckError> {
        let started = sqlx::query(
            "UPDATE check_state SET running = 1, started_ms = ?, after = NULL, checked = 0,
               total = 0, bytes = 0, repaired = 0 WHERE running = 0",
        )
        .bind(now_ms)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if started == 0 {
            return Err(CheckError::Running);
        }
        self.wake.notify_one();
        Ok(())
    }

    /// Ready when somebody started a check or changed how often there is one.
    pub async fn woken(&self) {
        self.wake.notified().await;
    }

    /// Starts a check that is due and does the one that is running, to its end or until the server
    /// stops.
    pub async fn round(&self, around: Around<'_>) -> Result<(), CheckError> {
        let mut state = self.state().await?;
        if !state.running {
            let Some(days) = state.every_days else {
                return Ok(());
            };
            // Before the first one the oldest backup counts: what lies there for a month was never
            // read since.
            let oldest: Option<i64> =
                sqlx::query_scalar("SELECT MIN(started_ms) FROM runs WHERE has_snapshot = 1")
                    .fetch_one(&self.pool)
                    .await?;
            let Some(oldest) = oldest else {
                return Ok(());
            };
            let since = if state.started_ms > 0 {
                state.started_ms
            } else {
                oldest
            };
            if now_ms() - since < i64::from(days) * DAY_MS {
                return Ok(());
            }
            match self.start(now_ms()).await {
                Ok(()) | Err(CheckError::Running) => {}
                Err(error) => return Err(error),
            }
            state = self.state().await?;
        }
        self.run(around, state).await
    }

    async fn run(&self, around: Around<'_>, state: State) -> Result<(), CheckError> {
        let count = |number: i64| u64::try_from(number).unwrap_or(0);
        let after = state
            .after
            .as_deref()
            .map(|after| <[u8; 32]>::try_from(after).map(ObjectName::from_bytes));
        let mut progress = Progress {
            // Before the first chunk the name is empty.
            lists_done: after.is_some(),
            after: after.and_then(Result::ok),
            checked: count(state.checked),
            total: count(state.total),
            bytes: count(state.bytes),
            repaired: 0,
            noted: Instant::now(),
        };
        let mut source = None;
        loop {
            match self.pass(around, &mut progress, &mut source).await? {
                Step::Done => break,
                Step::Part | Step::Changed => {}
                Step::Stopped => return self.note(&mut progress).await,
            }
        }
        self.note(&mut progress).await?;
        // Says which backups need what was found.
        if !self.recheck(around, true).await? {
            return Ok(());
        }
        let last = Last {
            started_ms: state.started_ms,
            finished_ms: now_ms(),
            checked: progress.checked,
            bytes: progress.bytes,
            repaired: 0,
        };
        let last =
            serde_json::to_string(&last).map_err(|error| sqlx::Error::Encode(error.into()))?;
        let repaired: i64 = sqlx::query_scalar(
            "UPDATE check_state SET running = 0, after = NULL,
               last = json_set(?, '$.repaired', repaired) RETURNING repaired",
        )
        .bind(last)
        .fetch_one(&self.pool)
        .await?;
        let (damaged, _) = around.store.known_damage(0).await?;
        println!(
            "checked {} objects, {} bytes: {repaired} repaired from the second copy, \
             {damaged} damaged",
            progress.checked, progress.bytes
        );
        Ok(())
    }

    /// Goes through the lists, and then through the chunks after the last one looked at.
    async fn pass(
        &self,
        around: Around<'_>,
        progress: &mut Progress,
        source: &mut Option<Source>,
    ) -> Result<Step, CheckError> {
        let store = around.store;
        let deletions = store.deletions();
        let mut pace = Pace::slow(store, around.stopping.subscribe());
        let lists = store.named_lists().await?;
        let counting = !progress.lists_done;
        if counting {
            (progress.checked, progress.bytes) = (0, 0);
            progress.total = lists.len() as u64 + store.estimated_chunks().await?;
            self.note(progress).await?;
        }
        let mut chunks = Names::new(progress.after, self.part);
        for (name, kind) in lists {
            let begin = Instant::now();
            let found = store.inspect_list(name, kind).await?;
            let object = (ObjectKind::List, name, kind);
            let verdict = self.judge(around, object, found, deletions, progress, source);
            match verdict.await? {
                Verdict::Changed => return Ok(Step::Changed),
                Verdict::Damaged => {}
                Verdict::Sound(bytes, named) => {
                    chunks.add(named);
                    if counting {
                        progress.bytes += bytes;
                    }
                }
            }
            if counting {
                progress.checked += 1;
            }
            self.note_sometimes(progress).await?;
            if !pace.go_on(begin.elapsed()).await? {
                return Ok(Step::Stopped);
            }
        }
        progress.lists_done = true;
        let (chunks, more) = chunks.sorted();
        let known = progress.checked + chunks.len() as u64;
        progress.total = match more {
            // How many come after them is only estimated.
            true => progress.total.max(known + 1),
            false => known,
        };
        for name in chunks {
            let begin = Instant::now();
            let found = store.inspect_chunk(name).await?;
            let object = (ObjectKind::Chunk, name, ListKind::Page);
            let verdict = self.judge(around, object, found, deletions, progress, source);
            match verdict.await? {
                Verdict::Changed => return Ok(Step::Changed),
                Verdict::Damaged => {}
                Verdict::Sound(bytes, _) => progress.bytes += bytes,
            }
            progress.checked += 1;
            progress.after = Some(name);
            self.note_sometimes(progress).await?;
            if !pace.go_on(begin.elapsed()).await? {
                return Ok(Step::Stopped);
            }
        }
        Ok(match more {
            true => Step::Part,
            false => Step::Done,
        })
    }

    /// Whether what looks damaged really is, and whether the second copy helps.
    async fn judge(
        &self,
        around: Around<'_>,
        (kind, name, list): (ObjectKind, ObjectName, ListKind),
        found: Damage,
        deletions: u64,
        progress: &mut Progress,
        source: &mut Option<Source>,
    ) -> Result<Verdict, CheckError> {
        let store = around.store;
        if let Damage::None(bytes, named) = found {
            return Ok(Verdict::Sound(bytes, named));
        }
        store.sweep_over().await;
        if store.deletions() != deletions {
            return Ok(Verdict::Changed);
        }
        // A backup may just have written it anew.
        if let Damage::None(bytes, named) = inspect(store, kind, name, list).await? {
            return Ok(Verdict::Sound(bytes, named));
        }
        if heal(around, kind, name, source).await? {
            progress.repaired += 1;
            if let Damage::None(bytes, named) = inspect(store, kind, name, list).await? {
                return Ok(Verdict::Sound(bytes, named));
            }
        }
        store.note_damage(kind, name).await?;
        Ok(Verdict::Damaged)
    }

    /// Looks at the known damage again: a backup may have sent it anew, the copy may have it now, or
    /// nothing needs it any more. Finds the backups that need the rest. `false` when the server
    /// stops. Without `now` only when something changed since the last time.
    pub async fn recheck(&self, around: Around<'_>, now: bool) -> Result<bool, CheckError> {
        let store = around.store;
        let mut rechecked = self.rechecked.lock().await;
        let damage = store.damage().await?;
        if damage.is_empty() {
            store.set_damaged_snapshots(&HashSet::new()).await?;
            return Ok(true);
        }
        let (ended, snapshots) = store.state_of_backups().await?;
        let complete = around.copy.complete_ms().await?;
        let of = (ended, snapshots, store.deletions(), complete, damage.len());
        let rested = rechecked
            .ended
            .is_none_or(|ended| ended.elapsed() > rechecked.took * RECHECK_REST);
        if !now && (rechecked.of == Some(of) || !rested) {
            return Ok(true);
        }
        let begin = Instant::now();
        let mut pace = Pace::slow(store, around.stopping.subscribe());
        let mut source = None;
        let named: HashMap<_, _> = store.named_lists().await?.into_iter().collect();
        let mut left = HashSet::new();
        for (kind, name) in damage {
            let begin = Instant::now();
            // A list that no backup names any more is fine whatever it holds.
            let sound = match (kind, named.get(&name)) {
                (ObjectKind::Chunk, _) => store.inspect_chunk(name).await? != Damage::Damaged,
                (ObjectKind::List, None) => true,
                (ObjectKind::List, Some(list)) => {
                    store.inspect_list(name, *list).await? != Damage::Damaged
                }
            };
            if sound {
                store.forget_damage(kind, name).await?;
            } else if heal(around, kind, name, &mut source).await? {
                store.forget_damage(kind, name).await?;
                self.note_repaired().await?;
            } else {
                left.insert((kind, name));
            }
            if !pace.go_on(begin.elapsed()).await? {
                return Ok(false);
            }
        }
        // The lists that are damaged or name a damaged chunk.
        let mut lists = HashSet::new();
        let mut needed = HashSet::new();
        for (name, kind) in named {
            if left.is_empty() {
                break;
            }
            let begin = Instant::now();
            if left.contains(&(ObjectKind::List, name)) {
                lists.insert(name);
                needed.insert((ObjectKind::List, name));
            } else if let Damage::None(_, chunks) = store.inspect_list(name, kind).await? {
                for chunk in chunks {
                    if left.contains(&(ObjectKind::Chunk, chunk)) {
                        lists.insert(name);
                        needed.insert((ObjectKind::Chunk, chunk));
                    }
                }
            }
            if !pace.go_on(begin.elapsed()).await? {
                return Ok(false);
            }
        }
        for (kind, name) in left.difference(&needed) {
            store.forget_damage(*kind, *name).await?;
        }
        let snapshots = store.snapshots_with(&lists).await?;
        store.set_damaged_snapshots(&snapshots).await?;
        *rechecked = Rechecked {
            of: Some((of.0, of.1, of.2, of.3, needed.len())),
            ended: Some(Instant::now()),
            took: begin.elapsed(),
        };
        Ok(true)
    }

    /// Something came back after the check had passed it.
    async fn note_repaired(&self) -> Result<(), CheckError> {
        sqlx::query(
            "UPDATE check_state SET repaired = repaired + running,
               last = CASE WHEN running = 0 AND last IS NOT NULL
                 THEN json_set(last, '$.repaired', json_extract(last, '$.repaired') + 1)
                 ELSE last END",
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn note_sometimes(&self, progress: &mut Progress) -> Result<(), CheckError> {
        if progress.noted.elapsed() > NOTE_EVERY {
            self.note(progress).await?;
            progress.noted = Instant::now();
        }
        Ok(())
    }

    async fn note(&self, progress: &mut Progress) -> Result<(), CheckError> {
        let number = |count: u64| i64::try_from(count).unwrap_or(i64::MAX);
        let after = progress.lists_done.then(|| {
            progress
                .after
                .map_or(Vec::new(), |name| name.as_bytes().to_vec())
        });
        sqlx::query(
            "UPDATE check_state SET after = ?, checked = ?, total = ?, bytes = ?,
               repaired = repaired + ?
             WHERE running = 1",
        )
        .bind(after)
        .bind(number(progress.checked))
        .bind(number(progress.total))
        .bind(number(progress.bytes))
        .bind(number(progress.repaired))
        .execute(&self.pool)
        .await?;
        progress.repaired = 0;
        Ok(())
    }
}

/// The first names of chunks after `after`, in order and each once, and no more than `limit`: a store
/// may have millions, and a check that takes days must not hold them all.
struct Names {
    all: Vec<ObjectName>,
    after: Option<ObjectName>,
    /// Those behind it are for the next part.
    until: Option<ObjectName>,
    limit: usize,
}

impl Names {
    fn new(after: Option<ObjectName>, limit: usize) -> Self {
        Self {
            all: Vec::new(),
            after,
            until: None,
            limit,
        }
    }

    fn add(&mut self, names: Vec<ObjectName>) {
        for name in names {
            let passed = self.after.is_some_and(|after| name <= after);
            if passed || self.until.is_some_and(|until| name > until) {
                continue;
            }
            self.all.push(name);
            // Most come up again and again.
            if self.all.len() >= 2 * self.limit {
                self.tidy();
            }
        }
    }

    fn tidy(&mut self) {
        self.all.sort_unstable();
        self.all.dedup();
        if self.all.len() > self.limit {
            self.all.truncate(self.limit);
            self.until = self.all.last().copied();
        }
    }

    /// The names, and whether more come after them.
    fn sorted(mut self) -> (Vec<ObjectName>, bool) {
        self.tidy();
        (self.all, self.until.is_some())
    }
}

async fn inspect(
    store: &Store,
    kind: ObjectKind,
    name: ObjectName,
    list: ListKind,
) -> Result<Damage, StoreError> {
    match kind {
        ObjectKind::Chunk => store.inspect_chunk(name).await,
        ObjectKind::List => store.inspect_list(name, list).await,
    }
}

/// Takes one object back from the second copy. Trouble with the copy or a full disk is no reason to
/// end a check: the object stays damaged and is tried again later.
async fn heal(
    around: Around<'_>,
    kind: ObjectKind,
    name: ObjectName,
    source: &mut Option<Source>,
) -> Result<bool, CheckError> {
    let source = match source {
        Some(source) => source,
        None => source.insert(around.copy.source(around.store, around.out).await),
    };
    let mut stopping = around.stopping.subscribe();
    let sealed = tokio::select! {
        sealed = source.fetch(kind, name) => sealed,
        _ = stopping.wait_for(|stop| *stop) => None,
    };
    let Some(sealed) = sealed else {
        return Ok(false);
    };
    match around.store.heal(kind, name, sealed).await {
        Ok(healed) => Ok(healed),
        Err(error) => {
            eprintln!("error: putting back something damaged from the second copy: {error}");
            Ok(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_has_the_first_names_after_the_last_one_and_no_more() {
        let name = |first: u8| ObjectName::from_bytes([first; 32]);
        let mut after = None;
        let mut seen = Vec::new();
        loop {
            let mut names = Names::new(after, 4);
            for round in 0..50_u8 {
                names.add((0..11).map(|at| name((at * 7 + round) % 11)).collect());
                assert!(names.all.len() < 8);
            }
            let (part, more) = names.sorted();
            assert!(part.len() <= 4);
            after = part.last().copied();
            seen.extend(part);
            if !more {
                break;
            }
        }
        assert_eq!(seen, (0..11).map(name).collect::<Vec<_>>());
    }
}
