//! A run from its start to its end: what a device sends.

use std::collections::HashSet;

use hangar_backup_protocol::agent::{FinishRun, StartedRun, MAX_PAGE_CHUNKS, MAX_PAGE_ENTRIES};
use hangar_backup_protocol::image::ImagePage;
use hangar_backup_protocol::{
    reason, BackupKind, ChunkId, ChunkRef, Entry, EntryKind, RunState, RunStats,
};
use serde::Serialize;

use super::error::StoreError;
use super::lists::{with_upper_drive, ImageList, RunList};
use super::objects::{Objects, Sent};
use super::reading::count_files;
use super::report::{lacks_path, missing, Report};
use super::runs::{Ending, GivenUp};
use super::turns::{blocking, Waiting};
use super::{NewRun, ObjectError, ObjectKind, ObjectName, RunOf, Store, Stored};

/// Of one run, so its manifest stays readable: at least 500 million files, or as many with 4 MiB of
/// names in every 2000.
const MAX_PAGES: u32 = 250_000;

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
        // The same id again would only be the same work again.
        let mut seen = HashSet::new();
        let ids: Vec<_> = ids.into_iter().filter(|id| seen.insert(*id)).collect();
        let turn = self.turn(of.device).await?;
        let names: Vec<_> = ids.iter().map(|id| self.chunks.name_of(id)).collect();
        let shorts: Vec<_> = names.iter().map(ObjectName::short).collect();
        let mut known = self.db.known_chunks(of.device, &shorts).await?;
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
        let sent = match self.db.known_chunks(of.device, &[short]).await?[..] {
            [Some(_)] => Sent::Before,
            _ => Sent::First,
        };
        let (chunks, reserve) = (self.chunks.clone(), self.backup_reserve());
        let turn = self.turn(of.device).await?;
        let (name, stored) = blocking(move || {
            let _turn = turn;
            Ok(chunks.put(&id, &plain, reserve, sent)?)
        })
        .await?;
        self.db
            .add_known_chunk(of.device, name.short(), self.chunks.mask(&name, len))
            .await?;
        Ok(stored)
    }

    /// The names of chunks, and whether the device has sent each one, with this length.
    pub(super) async fn sent(
        &self,
        device: i64,
        refs: &[ChunkRef],
    ) -> Result<(Vec<ObjectName>, Vec<bool>), StoreError> {
        let names: Vec<_> = refs
            .iter()
            .map(|chunk| self.chunks.name_of(&chunk.id))
            .collect();
        let shorts: Vec<_> = names.iter().map(ObjectName::short).collect();
        let known = self.db.known_chunks(device, &shorts).await?;
        let asked = refs.iter().zip(&names).zip(known);
        let sent = asked.map(|((chunk, name), len)| len == Some(self.chunks.mask(name, chunk.len)));
        let sent = sent.collect();
        Ok((names, sent))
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
                refs.extend(chunks);
            }
        }
        // Retention goes by this, never by what the device says it has.
        let files = count_files(&entries);
        if entries.len() > MAX_PAGE_ENTRIES || (entries.len() > 1 && refs.len() > MAX_PAGE_CHUNKS) {
            return Err(StoreError::PageLimits);
        }
        let turn = self.turn(of.device).await?;
        let (names, sent) = self.sent(of.device, &refs).await?;
        if sent.contains(&false) {
            return Err(StoreError::ChunksMissing);
        }
        let (chunks, pages, reserve) = (
            self.chunks.clone(),
            self.pages.clone(),
            self.backup_reserve(),
        );
        let name = blocking(move || {
            let _turn = turn;
            for name in &names {
                if !chunks.contains(name).map_err(ObjectError::Io)? {
                    return Err(StoreError::ChunksMissing);
                }
            }
            put_json(&pages, &entries, reserve)
        })
        .await?;
        self.db.insert_page(of, page, &name, files).await?;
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
        let (names, sent) = self.sent(of.device, &refs).await?;
        if sent.contains(&false) {
            return Err(StoreError::ChunksMissing);
        }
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
        let name = blocking(move || {
            let _turn = turn;
            for name in &names {
                if !chunks.contains(name).map_err(ObjectError::Io)? {
                    return Err(StoreError::ChunksMissing);
                }
            }
            put_json(&pages, &page, reserve)
        })
        .await?;
        // Retention counts the blocks as it counts the files of a file list.
        self.db.insert_page(of, number, &name, blocks).await?;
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
        self.db.progress(of, &stats.clone().limited(), held).await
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
            Some(
                blocking(move || {
                    let _turn = turn;
                    match put_json(&pages, &report, reserve) {
                        // That the disk is full must still fit on it, a long list need not.
                        Err(StoreError::Object(ObjectError::Full(_) | ObjectError::NoSpace)) => {
                            let short = Report {
                                warnings: Vec::new(),
                                ..report
                            };
                            put_json(&pages, &short, 0)
                        }
                        stored => stored,
                    }
                })
                .await?,
            )
        };
        self.db
            .finish_run(
                of,
                &end,
                Ending {
                    report: report.as_ref(),
                    lacks_path,
                    paused,
                },
                &self.manifests,
                &self.lock_clock,
            )
            .await?;
        self.lists().remove(&of.run);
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

fn put_json(
    pages: &Objects,
    value: &impl Serialize,
    reserve: u64,
) -> Result<ObjectName, StoreError> {
    let plain = serde_json::to_vec(value).map_err(|error| ObjectError::Io(error.into()))?;
    // Looked at when there: nobody guesses a whole page of another device, as one could a file.
    Ok(pages
        .put(&ChunkId::of(&plain), &plain, reserve, Sent::Before)?
        .0)
}
