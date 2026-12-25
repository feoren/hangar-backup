//! One round of copying and cleaning.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use hangar_backup_protocol::watch::CopyError;
use tokio::sync::watch;

use super::failure::Failure;
use super::marker::{Marker, Owner};
use super::place::Place;
use super::{Outcome, SecondCopy, DAY_MS};
use crate::clock::now_ms;
use crate::pace::Pace;
use crate::store::copying::{path_of_manifest, path_of_object, MAX_MANIFEST_BYTES};
use crate::store::{ListKind, ObjectError, ObjectKind, ObjectName, ShortNames, Store, StoreError};

/// How often everything in the copy is listed, in case somebody deleted something there.
const LIST_EVERY_MS: i64 = 7 * DAY_MS;

/// The most that counts between two looks for a missing manifest. After an error the next try is
/// sooner, so a longer time is one in which nobody could look, such as while the disk was away.
const LOOK_COUNTS: Duration = Duration::from_secs(60 * 60);

fn counted_ms(between: Duration) -> i64 {
    i64::try_from(between.min(LOOK_COUNTS).as_millis()).unwrap_or(0)
}
/// Backups may end while the ones before them are copied.
const MAX_PASSES: u32 = 5;
/// So many files go there or away before the marker is looked at again.
const PART: usize = 64;

/// The copy as the place damaged objects come back from.
pub struct Source {
    pub(super) place: Option<Place>,
    pub(super) limits: [(ObjectKind, usize); 2],
    pub(super) told: bool,
}

impl Source {
    /// The file of an object as it lies in the copy. Whether it is whole, the store finds out.
    pub async fn fetch(&mut self, kind: ObjectKind, name: ObjectName) -> Option<Vec<u8>> {
        let place = self.place.as_ref()?;
        let limit = self.limits.iter().find(|limit| limit.0 == kind)?.1;
        match place.get(&path_of_object(kind, name), limit).await {
            Ok(bytes) => bytes,
            Err(failure) => {
                // Once: with a thousand damaged objects it would be the same a thousand times.
                if !std::mem::replace(&mut self.told, true) {
                    eprintln!("error: reading the second copy: {}", failure.cause);
                }
                None
            }
        }
    }
}

/// One attempt to bring the copy up to date.
pub(super) struct Job<'a> {
    pub(super) copy: &'a SecondCopy,
    pub(super) store: &'a Store,
    pub(super) place: &'a Place,
    pub(super) stopping: &'a watch::Sender<bool>,
}

type Unneeded = Vec<(ObjectKind, Vec<ObjectName>)>;

impl Job<'_> {
    pub(super) async fn run(&self, keep_days: u32) -> Result<Outcome, Failure> {
        let (store, place) = (self.store, self.place);
        let marker = place.marker().await?;
        let Some(marker) = marker else {
            return Err(Failure::new(
                CopyError::NotPrepared,
                "the place has no copy yet; prepare it in the web interface",
            ));
        };
        self.check_owner(&marker).await?;
        place.check_folders().await?;
        let copy_id = marker.copy_id.clone();
        // At the beginning: a clone that starts at the same time is found out before anything is
        // written or deleted.
        self.copy.begin_round(place, marker).await?;
        self.still_ours().await?;
        place.tidy().await?;
        let state = self.copy.state().await?;
        let known = state.copy_id.as_ref() == Some(&copy_id);
        let listed = state.listed_ms.unwrap_or(0);
        if !known || (now_ms() - listed).abs() > LIST_EVERY_MS {
            let _alone = store.all_names().await;
            let listing = place.list().await?;
            store.adopt_listing(&copy_id, listing, now_ms()).await?;
        }
        let unsure = self.copy.state().await?.unsure;
        let mut incomplete = 0;
        let mut complete_ms = None;
        for _ in 0..MAX_PASSES {
            let begin = now_ms();
            let waiting = store.uncopied().await?;
            if waiting.is_empty() {
                complete_ms = Some(begin);
                break;
            }
            self.add_total(waiting.iter().map(|(_, lists)| lists).sum());
            incomplete = 0;
            for (snapshot, _) in waiting {
                if !self.snapshot(snapshot, unsure).await? {
                    incomplete += 1;
                }
            }
            if incomplete > 0 {
                break;
            }
        }
        if let Some(complete_ms) = complete_ms {
            sqlx::query("UPDATE copy_state SET complete_ms = ?, unsure = 0")
                .bind(complete_ms)
                .execute(&self.copy.pool)
                .await?;
        }
        self.clean(keep_days).await?;
        if incomplete > 0 {
            return Err(Failure::new(
                CopyError::Failed,
                format!(
                    "{incomplete} backups have damaged or missing parts and are not copied; a \
                     check of the store names them"
                ),
            ));
        }
        Ok(Outcome::Complete)
    }

    async fn check_owner(&self, marker: &Marker) -> Result<(), Failure> {
        let cause = match self.copy.owner(marker).await? {
            Owner::Us => return Ok(()),
            Owner::OtherServer => {
                "another server with the same key makes this copy, such as a clone of this one, or \
                 this one did before its database was made anew or put back; prepare it in the web \
                 interface to take it over"
            }
            Owner::OtherKey => "the copy of another server is there",
        };
        Err(Failure::new(CopyError::Foreign, cause))
    }

    /// Looks again whether the copy is still ours, before a few more files go there or away: another
    /// server may have taken it over, and a disk that was pulled out looks like an empty one.
    async fn still_ours(&self) -> Result<(), Failure> {
        match self.place.marker().await? {
            Some(marker) => self.check_owner(&marker).await,
            None => {
                let cause = "the place of the copy is gone";
                Err(Failure::new(CopyError::Unreachable, cause))
            }
        }
    }

    /// Before a few files are deleted there.
    async fn may_delete(&self) -> Result<(), Failure> {
        self.place.check_folders().await?;
        self.still_ours().await
    }

    fn add_total(&self, lists: u64) {
        if let Some(progress) = self.copy.running().as_mut() {
            progress.total = progress.checked + lists;
        }
    }

    /// `false` when a part of it is damaged here. A snapshot that is deleted meanwhile is done.
    async fn snapshot(&self, snapshot: i64, unsure: bool) -> Result<bool, Failure> {
        let store = self.store;
        for (name, kind) in store.lists_of(snapshot).await? {
            if !self.list(name, kind, unsure).await? {
                return Ok(!store.has_snapshot(snapshot).await?);
            }
            if let Some(progress) = self.copy.running().as_mut() {
                progress.checked += 1;
            }
        }
        let Some(sealed) = store.sealed_manifest(snapshot).await? else {
            // The next sweep writes it.
            return Ok(!store.has_snapshot(snapshot).await?);
        };
        // The other server may have another backup under the same number.
        self.still_ours().await?;
        self.place
            .put(path_of_manifest(snapshot), sealed.clone())
            .await?;
        store.note_copied_manifest(snapshot, &sealed).await?;
        Ok(true)
    }

    /// The chunks a list names, then the list.
    async fn list(&self, name: ObjectName, kind: ListKind, unsure: bool) -> Result<bool, Failure> {
        let store = self.store;
        let new = !store
            .not_copied(ObjectKind::List, vec![name])
            .await?
            .is_empty();
        // One that is there came after its chunks.
        if !new && !unsure {
            return Ok(true);
        }
        let Some(sealed) = whole(store.sealed_list(name).await)? else {
            return Ok(false);
        };
        let Some(chunks) = store.chunks_of(name, kind, sealed.clone()).await? else {
            return Ok(false);
        };
        let chunks = store.not_copied(ObjectKind::Chunk, chunks).await?;
        // Noted in parts, so a broken connection does not cost a whole list of large chunks.
        for part in chunks.chunks(PART) {
            self.still_ours().await?;
            if !self.chunks(part).await? {
                return Ok(false);
            }
            store.note_copied(ObjectKind::Chunk, part).await?;
        }
        if new {
            if chunks.is_empty() {
                self.still_ours().await?;
            }
            let path = path_of_object(ObjectKind::List, name);
            self.place.put(path, sealed).await?;
            store.note_copied(ObjectKind::List, &[name]).await?;
        }
        Ok(true)
    }

    /// Takes the next one until there is none, or one is damaged.
    async fn one_by_one(
        &self,
        next: &std::sync::Mutex<impl Iterator<Item = ObjectName> + Send>,
        damaged: &AtomicBool,
    ) -> Result<(), Failure> {
        let mut pace = Pace::quick(self.store, self.stopping.subscribe());
        loop {
            let name = next.lock().unwrap_or_else(PoisonError::into_inner).next();
            let Some(name) = name.filter(|_| !damaged.load(Ordering::SeqCst)) else {
                return Ok(());
            };
            let begin = Instant::now();
            match whole(self.store.sealed_chunk(name).await)? {
                Some(sealed) => {
                    let path = path_of_object(ObjectKind::Chunk, name);
                    self.place.put(path, sealed).await?;
                }
                None => damaged.store(true, Ordering::SeqCst),
            }
            if !pace.go_on(begin.elapsed()).await? {
                return Err(Failure::new(CopyError::Failed, "the server stops"));
            }
        }
    }

    /// `false` when one of them is damaged here.
    async fn chunks(&self, names: &[ObjectName]) -> Result<bool, Failure> {
        let next = std::sync::Mutex::new(names.iter().copied());
        let damaged = AtomicBool::new(false);
        let one_by_one = || self.one_by_one(&next, &damaged);
        if self.place.is_far() {
            tokio::try_join!(one_by_one(), one_by_one(), one_by_one(), one_by_one())?;
        } else {
            one_by_one().await?;
        }
        Ok(!damaged.load(Ordering::SeqCst))
    }

    /// Deletes in the copy what was deleted here long enough ago. What is still needed is found out
    /// before anything goes: by the backups here, and by those that only the copy still has.
    async fn clean(&self, keep_days: u32) -> Result<(), Failure> {
        let (store, place) = (self.store, self.place);
        let now = now_ms();
        store.note_gone_manifests(now).await?;
        let before = now - i64::from(keep_days) * DAY_MS;
        let mut pace = Pace::quick(store, self.stopping.subscribe());
        loop {
            let (over, _) = store.gone_manifests(before).await?;
            if over.is_empty() && !self.copy.state().await?.cleaning {
                return Ok(());
            }
            let Some((unneeded, more)) = self.unneeded(&over, before, &mut pace).await? else {
                return Ok(());
            };
            // A disk that was pulled out meanwhile looks like one without the manifests asked for.
            self.may_delete().await?;
            self.set_cleaning(true).await?;
            // The manifest first: without it nobody misses the rest.
            for snapshot in over {
                self.may_delete().await?;
                place.remove(path_of_manifest(snapshot)).await?;
                store.forget_copied_manifest(snapshot).await?;
            }
            for (kind, names) in unneeded {
                for part in names.chunks(PART) {
                    self.may_delete().await?;
                    store.forget_copied(kind, part).await?;
                    for name in part {
                        let begin = Instant::now();
                        place.remove(path_of_object(kind, *name)).await?;
                        if !pace.go_on(begin.elapsed()).await? {
                            return Ok(());
                        }
                    }
                }
            }
            if !more {
                return self.set_cleaning(false).await;
            }
        }
    }

    /// What the copy has and nobody needs, lists before chunks, and whether there is more of it.
    /// `over` are the backups that go in the copy as well; all others that only the copy still has
    /// are needed. `None` when the server stops. The names of everything that is needed are in memory
    /// only in here, not while files are deleted.
    async fn unneeded(
        &self,
        over: &[i64],
        before_ms: i64,
        pace: &mut Pace<'_>,
    ) -> Result<Option<(Unneeded, bool)>, Failure> {
        let (store, place) = (self.store, self.place);
        let _alone = store.all_names().await;
        #[cfg(feature = "faults")]
        store.reach(crate::store::faults::Point::CopyCleans).await?;
        // The backups here first: one that is deleted in between is on both lists. The other way
        // round it would be on none, and the copy would lose it days before its time.
        let mut lists: Vec<_> = store.named_lists().await?;
        store.note_gone_manifests(now_ms()).await?;
        let (old, waiting) = store.gone_manifests(before_ms).await?;
        let only_there = old.into_iter().chain(waiting);
        self.may_delete().await?;
        let mut missing = HashSet::new();
        for snapshot in only_there.filter(|snapshot| !over.contains(snapshot)) {
            let sealed = place
                .get(&path_of_manifest(snapshot), MAX_MANIFEST_BYTES)
                .await?;
            let Some(sealed) = sealed else {
                missing.insert(snapshot);
                continue;
            };
            // A damaged one names nothing that could still be restored.
            lists.extend(
                store
                    .lists_of_manifest(snapshot, sealed)
                    .await?
                    .unwrap_or_default(),
            );
        }
        #[cfg(feature = "faults")]
        store.reach(crate::store::faults::Point::CopyRead).await?;
        self.forget_lost(missing).await?;
        let (mut needed_lists, mut needed_chunks) = (HashSet::new(), ShortNames::default());
        for (name, kind) in lists {
            if !needed_lists.insert(name.short()) {
                continue;
            }
            let begin = Instant::now();
            for chunk in self.chunks_named_by(name, kind).await? {
                needed_chunks.add(chunk.short());
            }
            if !pace.go_on(begin.elapsed()).await? {
                return Ok(None);
            }
        }
        let mut sorted_lists = ShortNames::default();
        needed_lists
            .into_iter()
            .for_each(|name| sorted_lists.add(name));
        let mut found = Vec::new();
        let mut count = 0;
        for (kind, needed) in [
            (ObjectKind::List, sorted_lists.finish()),
            (ObjectKind::Chunk, needed_chunks.finish()),
        ] {
            let mut names = Vec::new();
            let mut after = Some(Vec::new());
            while let Some(from) = after {
                if count >= self.copy.at_once {
                    found.push((kind, names));
                    return Ok(Some((found, true)));
                }
                let (unneeded, next) = store.unneeded_after(kind, &from, &needed).await?;
                count += unneeded.len();
                names.extend(unneeded);
                after = next;
            }
            found.push((kind, names));
        }
        Ok(Some((found, false)))
    }

    /// Manifests that have to be in the copy and are not. At first nothing may be deleted: the disk may
    /// be back only in part, and what they name would look unneeded. Those that no look found for a day
    /// are lost, and no longer keep anything from being cleaned.
    async fn forget_lost(&self, missing: HashSet<i64>) -> Result<(), Failure> {
        if !missing.is_empty() {
            self.may_delete().await?;
        }
        let copy_id = self.copy.state().await?.copy_id;
        let last = {
            let now = (!missing.is_empty()).then(Instant::now);
            let missed = self.copy.missed.lock();
            std::mem::replace(&mut *missed.unwrap_or_else(PoisonError::into_inner), now)
        };
        let since_last = last.map_or(0, |at| counted_ms(at.elapsed()));
        let mut tx = self.copy.pool.begin_with("BEGIN IMMEDIATE").await?;
        let known: Vec<(i64, Option<String>, i64)> =
            sqlx::query_as("DELETE FROM copy_missing RETURNING run_id, copy_id, waited_ms")
                .fetch_all(&mut *tx)
                .await?;
        let known: HashMap<i64, i64> = known
            .into_iter()
            .filter(|(_, on, _)| *on == copy_id)
            .map(|(snapshot, _, waited_ms)| (snapshot, waited_ms.saturating_add(since_last)))
            .collect();
        for snapshot in &missing {
            sqlx::query("INSERT INTO copy_missing (run_id, copy_id, waited_ms) VALUES (?, ?, ?)")
                .bind(snapshot)
                .bind(&copy_id)
                .bind(known.get(snapshot).copied().unwrap_or(0))
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        let is_lost = |id| known.get(id).is_some_and(|waited_ms| *waited_ms >= DAY_MS);
        if !missing.iter().all(is_lost) {
            let cause = "the manifest of a deleted backup is missing in the copy; nothing is \
                         deleted there until it is back or was missing for a day";
            return Err(Failure::new(CopyError::Failed, cause));
        }
        if missing.is_empty() {
            return Ok(());
        }
        eprintln!(
            "error: {} deleted backups can no longer be restored from the second copy: their \
             manifests are gone there",
            missing.len()
        );
        for snapshot in missing {
            self.store.forget_copied_manifest(snapshot).await?;
        }
        Ok(())
    }

    async fn set_cleaning(&self, cleaning: bool) -> Result<(), Failure> {
        sqlx::query("UPDATE copy_state SET cleaning = ?")
            .bind(cleaning)
            .execute(&self.copy.pool)
            .await?;
        Ok(())
    }

    /// From the store, or from the copy when the store has it no more. When neither can say what a
    /// list names, nothing may be deleted.
    async fn chunks_named_by(
        &self,
        name: ObjectName,
        kind: ListKind,
    ) -> Result<Vec<ObjectName>, Failure> {
        let store = self.store;
        let mut sealed = whole(store.sealed_list(name).await)?;
        if sealed.is_none() {
            let limit = store.max_sealed_bytes(ObjectKind::List);
            let path = path_of_object(ObjectKind::List, name);
            sealed = self.place.get(&path, limit).await?;
        }
        let chunks = match sealed {
            Some(sealed) => store.chunks_of(name, kind, sealed).await?,
            None => None,
        };
        chunks.ok_or_else(|| {
            let cause = "a file list cannot be read, so nothing is deleted in the copy";
            Failure::new(CopyError::Failed, cause)
        })
    }
}

/// `None` when the object is damaged or gone here.
fn whole(read: Result<Vec<u8>, StoreError>) -> Result<Option<Vec<u8>>, Failure> {
    match read {
        Ok(sealed) => Ok(Some(sealed)),
        Err(StoreError::Object(
            ObjectError::Missing(_) | ObjectError::Damaged(_) | ObjectError::Io(_),
        )) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A disk that was away for days and comes back in part has not been looked at for days.
    #[test]
    fn time_in_which_nobody_could_look_does_not_count() {
        assert_eq!(counted_ms(Duration::from_secs(15 * 60)), 15 * 60 * 1000);
        assert_eq!(
            counted_ms(Duration::from_secs(2 * 24 * 60 * 60)),
            60 * 60 * 1000
        );
    }
}
