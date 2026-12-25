//! A run from its start to its end: what a device sends.

use std::collections::HashSet;

use hangar_backup_protocol::agent::{
    FinishRun, StartedRun, MAX_PAGE_CHUNKS, MAX_PAGE_ENTRIES, TARGET_PAGE_BYTES,
};
use hangar_backup_protocol::image::ImagePage;
use hangar_backup_protocol::{
    reason, BackupKind, ChunkId, ChunkRef, Entry, EntryKind, RunState, RunStats, MIN_CHUNK_BYTES,
};
use serde::Serialize;

use super::error::StoreError;
use super::lists::{with_upper_drive, ImageList, RunList};
use super::objects::{Objects, Sent};
use super::reading::count_files;
use super::report::{lacks_path, missing, Report};
use super::runs::{Ending, GivenUp};
use super::turns::{blocking, Waiting};
use super::usage::charged;
use super::{NewRun, ObjectError, ObjectKind, ObjectName, RunOf, Store, Stored};
use crate::clock::now_ms;

/// Of one run, so its manifest stays readable: at least 500 million files, or as many with 4 MiB of
/// names in every 2000.
const MAX_PAGES: u32 = 250_000;

/// So many different pieces of a file may be below [`MIN_CHUNK_BYTES`]. An agent cuts none but the
/// last that small.
const MAX_CRUMBS: usize = 16;

/// Whether a file is cut so small that it fills the disk with files instead of bytes.
fn has_crumbs(chunks: &[ChunkRef]) -> bool {
    let mut crumbs = HashSet::new();
    for chunk in chunks.iter().filter(|chunk| chunk.len < MIN_CHUNK_BYTES) {
        crumbs.insert(chunk.id);
        if crumbs.len() > MAX_CRUMBS {
            return true;
        }
    }
    false
}

/// The bytes of all paths and link targets.
fn text_bytes(entries: &[Entry]) -> usize {
    let of = |entry: &Entry| match &entry.kind {
        EntryKind::Symlink { target, .. } => entry.path.len() + target.len(),
        EntryKind::File { .. } | EntryKind::Directory => entry.path.len(),
    };
    entries.iter().map(of).sum()
}

impl Store {
    /// Fails unless this device has this run and it is running.
    pub async fn check_running(&self, of: RunOf) -> Result<(), StoreError> {
        self.db.running(of).await.map(drop)
    }

    /// Registers a run and finds what it builds upon. A sweep in progress stops for it. `after` is
    /// the run that broke off and is tried again.
    pub async fn start_run(
        &self,
        new: NewRun,
        after: Option<i64>,
    ) -> Result<StartedRun, StoreError> {
        let _waiting = Waiting::new(&self.waiting_runs);
        let _gate = self.gate.lock().await;
        let run = self.db.insert_run(new, after).await?;
        let list = RunList {
            job: new.job,
            paths: run
                .paths
                .iter()
                .map(|path| with_upper_drive(path))
                .collect(),
            platform: run.platform,
            next_page: 0,
            last: None,
            image: run.image.then(ImageList::default),
            device: new.device,
            data_ms: now_ms(),
        };
        let mut lists = self.lists();
        // One run per job: an earlier one is over.
        lists.retain(|_, other| other.job != new.job);
        lists.insert(run.run, list);
        drop(lists);
        Ok(StartedRun {
            run_id: run.run,
            kind: run.kind,
            baseline: run.baseline,
            resumes: run.resumes,
            chunk_seed: self.key.chunk_seed(),
        })
    }

    /// The ids the device has to send, in the order asked: those it never sent, whoever else did,
    /// and those that are gone. A full run also has every chunk read again, so a damaged one is
    /// replaced instead of being passed on to the next snapshot.
    pub async fn missing_chunks(
        &self,
        of: RunOf,
        ids: Vec<ChunkId>,
    ) -> Result<Vec<ChunkId>, StoreError> {
        let read = self.db.running(of).await? == BackupKind::Full;
        // It reads a file, however large that is: it asks for every few parts.
        self.note_data(of);
        // The same id again would only be the same work again.
        let mut seen = HashSet::new();
        let ids: Vec<_> = ids.into_iter().filter(|id| seen.insert(*id)).collect();
        let turn = self.turn(of.device).await?;
        let names: Vec<_> = ids.iter().map(|id| self.chunks.name_of(id)).collect();
        let shorts: Vec<_> = names.iter().map(ObjectName::short).collect();
        // Before looking: what this says is there must still be there when the run lists it.
        let mut known = self.known_and_held(of, &shorts).await?;
        // What the check found damaged the device sends again, and so heals it.
        let damaged = self.damaged_among(ObjectKind::Chunk, &names).await?;
        for (name, known) in names.iter().zip(&mut known) {
            if damaged.contains(name) {
                *known = None;
            }
        }
        let (chunks, reserve) = (self.chunks.clone(), self.backup_reserve());
        blocking(move || {
            let _turn = turn;
            let mut missing = Vec::new();
            for ((id, name), known) in ids.into_iter().zip(names).zip(known) {
                let there = match known {
                    None => false,
                    Some(_) if !read => chunks.contains(&name).unwrap_or(false),
                    Some(len) => match chunks.check(&name, reserve) {
                        Ok(bytes) => bytes == chunks.mask(&name, len) as usize,
                        // One bad sector must not end the backup that could replace the chunk.
                        Err(_) => false,
                    },
                };
                if !there {
                    missing.push(id);
                }
            }
            Ok(missing)
        })
        .await
    }

    /// The masked lengths of those chunks the device has sent, which the run holds from now on: no
    /// sweep takes or forgets one of them.
    async fn known_and_held(
        &self,
        of: RunOf,
        shorts: &[u128],
    ) -> Result<Vec<Option<u32>>, StoreError> {
        let swept = self.held.swept();
        let mut known = self.db.known_chunks(of.device, shorts).await?;
        #[cfg(feature = "faults")]
        self.reach(super::faults::Point::Asked).await?;
        let sent = shorts.iter().zip(&known);
        let sent = sent.filter(|(_, known)| known.is_some());
        if self
            .held
            .hold_since(swept, of, sent.map(|(short, _)| *short))
        {
            // A sweep may have forgotten one since the database was asked.
            let still = self.db.known_after_sweep(of.device, shorts).await?;
            for (known, still) in known.iter_mut().zip(still) {
                *known = known.and(still);
            }
        }
        Ok(known)
    }

    /// Stores a chunk for good, if it is what the device says it is.
    pub async fn put_chunk(
        &self,
        of: RunOf,
        id: ChunkId,
        plain: Vec<u8>,
    ) -> Result<Stored, StoreError> {
        let len = u32::try_from(plain.len()).unwrap_or(u32::MAX);
        if len == 0 {
            return Err(StoreError::EmptyChunk);
        }
        self.db.running(of).await?;
        // Only what the device has sent itself may it find there.
        let short = self.chunks.name_of(&id).short();
        let sent = match self.known_and_held(of, &[short]).await?[..] {
            [Some(_)] => Sent::Before,
            _ => Sent::First,
        };
        let (chunks, reserve) = (self.chunks.clone(), self.backup_reserve());
        let turn = self.write_turn(of.device, len).await?;
        self.held.hold(of, [short]);
        let (name, stored, bytes) = blocking(move || {
            let _turn = turn;
            let (name, stored) = chunks.put(&id, &plain, reserve, sent)?;
            let bytes = chunks.stored_len(&name).map_err(ObjectError::Io)?;
            Ok((name, stored, charged(bytes)))
        })
        .await?;
        self.note_data(of);
        let within = self
            .db
            .add_known_chunk(of, name.short(), self.chunks.mask(&name, len), bytes)
            .await?;
        self.stay_within(of, within).await?;
        Ok(stored)
    }

    /// Ends the run when its device is beyond its limit.
    async fn stay_within(&self, of: RunOf, within: bool) -> Result<(), StoreError> {
        if within {
            return Ok(());
        }
        self.db.give_up(of, GivenUp::Quota).await?;
        self.forget_runs(&[of]);
        Err(StoreError::Quota)
    }

    /// The run sent or asked for something of its files.
    fn note_data(&self, of: RunOf) {
        if let Some(list) = self.lists().get_mut(&of.run) {
            list.data_ms = now_ms();
        }
    }

    /// What is only in memory of runs that are over.
    pub(super) fn forget_runs(&self, over: &[RunOf]) {
        self.lists()
            .retain(|run, _| !over.iter().any(|of| of.run == *run));
        self.held.ended(over);
    }

    /// The names of chunks that the device has all sent, with these lengths. The run holds them from
    /// now on.
    async fn hold_sent(&self, of: RunOf, refs: &[ChunkRef]) -> Result<Vec<ObjectName>, StoreError> {
        let (names, shorts) = self.names_of(refs);
        let known = self.known_and_held(of, &shorts).await?;
        match self.have_lengths(refs, &names, &known).contains(&false) {
            true => Err(StoreError::ChunksMissing),
            false => Ok(names),
        }
    }

    /// The names of chunks, and whether the device has sent each one, with this length. Holds none:
    /// an earlier backup may name more than fit in memory.
    pub(super) async fn sent(
        &self,
        device: i64,
        refs: &[ChunkRef],
    ) -> Result<(Vec<ObjectName>, Vec<bool>), StoreError> {
        let (names, shorts) = self.names_of(refs);
        let known = self.db.known_chunks(device, &shorts).await?;
        let sent = self.have_lengths(refs, &names, &known);
        Ok((names, sent))
    }

    fn names_of(&self, refs: &[ChunkRef]) -> (Vec<ObjectName>, Vec<u128>) {
        let names = refs.iter().map(|chunk| self.chunks.name_of(&chunk.id));
        names.map(|name| (name, name.short())).unzip()
    }

    fn have_lengths(
        &self,
        refs: &[ChunkRef],
        names: &[ObjectName],
        known: &[Option<u32>],
    ) -> Vec<bool> {
        let asked = refs.iter().zip(names).zip(known);
        let sent =
            asked.map(|((chunk, name), len)| *len == Some(self.chunks.mask(name, chunk.len)));
        sent.collect()
    }

    /// Stores one page of a run's file list, one after the other. Every chunk it names must be
    /// there.
    pub async fn put_page(
        &self,
        of: RunOf,
        page: u32,
        entries: Vec<Entry>,
    ) -> Result<(), StoreError> {
        self.db.running(of).await?;
        entries.iter().try_for_each(Entry::validate)?;
        // An empty one would say nothing and only be in the way of whoever looks for a path.
        if entries.is_empty() || page >= MAX_PAGES {
            return Err(StoreError::PageLimits);
        }
        let last = {
            let lists = self.lists();
            let list = lists.get(&of.run).ok_or(StoreError::NotRunning(of.run))?;
            if list.image.is_some() {
                return Err(StoreError::WrongList);
            }
            if page > list.next_page {
                return Err(StoreError::PagesMissing(of.run));
            }
            list.check(page, &entries)?
        };
        let mut refs: Vec<ChunkRef> = Vec::new();
        for entry in &entries {
            if let EntryKind::File { chunks, .. } = &entry.kind {
                if has_crumbs(chunks) {
                    return Err(StoreError::Crumbs);
                }
                refs.extend(chunks);
            }
        }
        // Retention goes by this, never by what the device says it has.
        let files = count_files(&entries);
        if entries.len() > MAX_PAGE_ENTRIES
            || (entries.len() > 1
                && (refs.len() > MAX_PAGE_CHUNKS || text_bytes(&entries) > TARGET_PAGE_BYTES))
        {
            return Err(StoreError::PageLimits);
        }
        let turn = self.turn(of.device).await?;
        let names = self.hold_sent(of, &refs).await?;
        let (chunks, pages, reserve) = (
            self.chunks.clone(),
            self.pages.clone(),
            self.backup_reserve(),
        );
        // The chunks are held already; the page is before it is written.
        let held = self.held.clone();
        let listed: Vec<u128> = names.iter().map(ObjectName::short).collect();
        let (name, bytes) = blocking(move || {
            let _turn = turn;
            for name in &names {
                if !chunks.contains(name).map_err(ObjectError::Io)? {
                    return Err(StoreError::ChunksMissing);
                }
            }
            put_json(&pages, &entries, reserve, |page| {
                held.hold(of, [page]);
            })
        })
        .await?;
        self.db.insert_page(of, page, &name, files).await?;
        self.held
            .listed(of, listed.into_iter().chain([name.short()]));
        self.note_data(of);
        let within = self.db.add_fresh_page(of, bytes).await?;
        self.stay_within(of, within).await?;
        if let Some(list) = self.lists().get_mut(&of.run) {
            if list.next_page == page {
                list.next_page += 1;
                list.last = last;
            }
        }
        Ok(())
    }

    /// Stores one page of the block list of a running image, one after the other. Every chunk it
    /// names must be there, sent by this device, and have the length of its block.
    pub async fn put_image_page(&self, of: RunOf, page: ImagePage) -> Result<(), StoreError> {
        self.db.running(of).await?;
        page.validate()?;
        if page.page >= MAX_PAGES {
            return Err(StoreError::PageLimits);
        }
        {
            let lists = self.lists();
            let list = lists.get(&of.run).ok_or(StoreError::NotRunning(of.run))?;
            let image = list.image.as_ref().ok_or(StoreError::WrongList)?;
            if page.page > list.next_page {
                return Err(StoreError::PagesMissing(of.run));
            }
            image.check(&page, page.page == list.next_page)?;
        }
        let refs = page.chunk_refs();
        let turn = self.turn(of.device).await?;
        let names = self.hold_sent(of, &refs).await?;
        let (chunks, pages, reserve) = (
            self.chunks.clone(),
            self.pages.clone(),
            self.backup_reserve(),
        );
        let (number, blocks) = (
            page.page,
            u32::try_from(page.blocks.len()).unwrap_or(u32::MAX),
        );
        let (first, count) = (page.first, page.blocks.len() as u64);
        let parts = page.parts.clone();
        let held = self.held.clone();
        let listed: Vec<u128> = names.iter().map(ObjectName::short).collect();
        let (name, bytes) = blocking(move || {
            let _turn = turn;
            for name in &names {
                if !chunks.contains(name).map_err(ObjectError::Io)? {
                    return Err(StoreError::ChunksMissing);
                }
            }
            put_json(&pages, &page, reserve, |page| {
                held.hold(of, [page]);
            })
        })
        .await?;
        // Retention counts the blocks as it counts the files of a file list.
        self.db.insert_page(of, number, &name, blocks).await?;
        self.held
            .listed(of, listed.into_iter().chain([name.short()]));
        self.note_data(of);
        let within = self.db.add_fresh_page(of, bytes).await?;
        self.stay_within(of, within).await?;
        let mut lists = self.lists();
        if let Some(list) = lists.get_mut(&of.run) {
            if list.next_page == number {
                list.next_page += 1;
                if let Some(image) = list.image.as_mut() {
                    image.parts.get_or_insert(parts);
                    image.next_block = first + count;
                }
            }
        }
        Ok(())
    }

    /// Takes the sign of life down and tells whether the admin wants the run to end.
    pub async fn progress(
        &self,
        of: RunOf,
        stats: &RunStats,
        held: bool,
    ) -> Result<bool, StoreError> {
        let cancel = self.db.progress(of, &stats.clone().limited(), held).await?;
        // What waits for the end of a pause sends nothing for as long.
        if held && self.db.is_paused(of.device).await? {
            self.note_data(of);
        }
        Ok(cancel)
    }

    pub async fn cancel_run(&self, run: i64) -> Result<(), StoreError> {
        self.db.cancel(run).await
    }

    /// Ends the runs without a sign of life since `before_ms` and names them.
    pub async fn fail_runs(&self, before_ms: i64) -> Result<Vec<i64>, StoreError> {
        let failed = self.db.fail_runs(before_ms, GivenUp::Silent).await?;
        self.lists().retain(|run, _| !failed.contains(run));
        Ok(failed)
    }

    /// Ends the runs that gave signs of life since `before_ms` but neither sent nor asked for any of
    /// their files, and names them. A device that reads one huge file asks all the time.
    pub async fn fail_stalled(&self, before_ms: i64) -> Result<Vec<RunOf>, StoreError> {
        let still: Vec<RunOf> = {
            let lists = self.lists();
            let still = lists.iter().filter(|(_, list)| list.data_ms < before_ms);
            still
                .map(|(run, list)| RunOf {
                    device: list.device,
                    run: *run,
                })
                .collect()
        };
        let mut ended = Vec::new();
        for of in still {
            if self.db.give_up(of, GivenUp::Stalled).await? {
                ended.push(of);
            }
            self.forget_runs(&[of]);
        }
        Ok(ended)
    }

    /// Forgets how far the runs got that broke off before `before_ms`. The space comes back with
    /// the next [`Store::sweep`].
    pub async fn forget_broken(&self, before_ms: i64) -> Result<(), StoreError> {
        self.db.forget_broken(before_ms).await
    }

    /// Ends a run. A snapshot must have all its pages. The same end again is fine.
    pub async fn finish_run(&self, of: RunOf, mut end: FinishRun) -> Result<(), StoreError> {
        end.stats = end.stats.limited();
        if end.state == RunState::Running {
            return Err(StoreError::NotAnEnd);
        }
        self.db.ending(of, end.state).await?;
        // A snapshot of an image names every block of it.
        let gaps = self
            .lists()
            .get(&of.run)
            .and_then(|list| list.image.as_ref())
            .is_some_and(|image| !image.complete());
        if gaps && end.state.has_snapshot() {
            return Err(StoreError::PagesMissing(of.run));
        }
        // Never a success that hides something.
        let hides = !end.warnings.is_empty() || end.stats.files_skipped > 0;
        if end.state == RunState::Succeeded && hides {
            end.state = RunState::Warnings;
        }
        let report = Report::new(
            std::mem::take(&mut end.warnings),
            end.message.take(),
            end.reason.take(),
        );
        // An agent that counts less than it warns of must not make a backup with gaps a whole one.
        end.stats.files_skipped = end.stats.files_skipped.max(missing(&report.warnings));
        let lacks_path = self
            .lists()
            .get(&of.run)
            .is_some_and(|list| lacks_path(&report.warnings, &list.paths, list.platform));
        // The device kept to a pause, which is no trouble.
        let paused = end.state == RunState::Failed
            && report
                .reason
                .as_ref()
                .is_some_and(|why| why.code == reason::PAUSED);
        let report = if report == Report::default() {
            None
        } else {
            let (pages, reserve) = (self.pages.clone(), self.backup_reserve());
            let turn = self.turn(of.device).await?;
            let held = self.held.clone();
            Some(
                blocking(move || {
                    let _turn = turn;
                    let hold = |page| {
                        held.hold(of, [page]);
                    };
                    match put_json(&pages, &report, reserve, hold) {
                        // That the disk is full must still fit on it, a long list need not.
                        Err(StoreError::Object(ObjectError::Full(_) | ObjectError::NoSpace)) => {
                            let short = Report {
                                warnings: Vec::new(),
                                ..report
                            };
                            put_json(&pages, &short, 0, hold)
                        }
                        stored => stored,
                    }
                })
                .await?
                .0,
            )
        };
        let (db, manifests) = (self.db.clone(), self.manifests.clone());
        let lock_clock = self.lock_clock.clone();
        // On its own: a device that hangs up must not leave a manifest behind whose run did not end.
        let ended = tokio::spawn(async move {
            let found = Ending {
                report: report.as_ref(),
                lacks_path,
                paused,
            };
            db.finish_run(of, &end, found, &manifests, &lock_clock)
                .await
        });
        ended.await.map_err(|_| StoreError::Stopping)??;
        self.forget_runs(&[of]);
        Ok(())
    }

    /// What a run had to say at its end, or the server when it gave the run up; empty when it ended
    /// without words.
    pub async fn report(&self, run: i64) -> Result<Report, StoreError> {
        let (name, own) = self.db.report(run).await?;
        let Some(name) = name else {
            return Ok(own);
        };
        let pages = self.pages.clone();
        self.work(move || {
            let plain = pages.get(&name)?;
            Ok(serde_json::from_slice(&plain).map_err(|_| ObjectError::Damaged(name))?)
        })
        .await
    }
}

/// Calls `hold` with the name before looking whether the object is there. Says how many bytes it added
/// for the limit of its device.
fn put_json(
    pages: &Objects,
    value: &impl Serialize,
    reserve: u64,
    hold: impl Fn(u128),
) -> Result<(ObjectName, u64), StoreError> {
    let plain = serde_json::to_vec(value).map_err(|error| ObjectError::Io(error.into()))?;
    let id = ChunkId::of(&plain);
    hold(pages.name_of(&id).short());
    // Looked at when there: nobody guesses a whole page of another device, as one could a file.
    let (name, stored) = pages.put(&id, &plain, reserve, Sent::Before)?;
    let added = match stored {
        Stored::New => charged(pages.stored_len(&name).map_err(ObjectError::Io)?),
        Stored::Known => 0,
    };
    Ok((name, added))
}
