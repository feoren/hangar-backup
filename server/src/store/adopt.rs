//! Manifests and the database compared: what only a manifest knows goes back into the database, at
//! the start, before a sweep, or all of it when the database is lost.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use hangar_backup_protocol::agent::MAX_PAGE_BYTES;
use hangar_backup_protocol::MAX_CHUNK_BYTES;

use super::db::Db;
use super::key::{KeyError, MasterKey, KEY_FILE};
use super::manifest::{self, describe, Manifest, Manifests};
use super::objects::{ObjectError, ObjectName, Objects};
use super::retention::hold;
use super::safeguards::SafeguardsFile;
use super::{
    blocking, files, folder_error, lock, read_listing, Store, StoreError, CHUNKS, DATABASE_FILE,
    MANIFESTS, PAGES,
};
use crate::clock::now_ms;

/// More runs than any server has between two copies of its database.
const MAX_SKIPPED: i64 = 1_000_000;

/// What the name of a database ends with for the file with its latest changes.
const JOURNAL: &str = "-wal";

/// What [`Store::rebuild`] found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Rebuilt {
    pub snapshots: usize,
    /// Their manifest cannot be read or contradicts a newer one, so they are not in the database.
    pub lost: Vec<i64>,
    /// In the database, but a part of their file list cannot be read.
    pub damaged: Vec<i64>,
    /// The names of the devices that may connect again. One that was removed since its last backup
    /// may be among them.
    pub devices: Vec<String>,
    /// The lock period, from the file beside the database; `None` when it is off, or the file gone.
    pub lock_days: Option<u16>,
}

/// Runs that left nothing behind but what the next sweep deletes.
pub(super) struct Loose(pub(super) Vec<i64>);

impl Store {
    /// Takes in what only manifests know. Before anything else at the start: a new run must not get
    /// the number of a snapshot this database has not heard of. What cannot be taken in stays where
    /// it is and keeps the sweep from deleting anything. Says how many it took in.
    pub(super) async fn adopt_unknown(&self) -> Result<usize, StoreError> {
        let manifests = self.manifests.clone();
        let there = blocking(move || manifests.ids()).await?;
        #[cfg(feature = "faults")]
        self.reach(super::faults::Point::Listed).await?;
        let accounted = self.db.accounted().await?;
        let mut problem = None;
        let mut count = 0;
        // The newest first: its name and settings of device and job are the latest.
        for &id in there.iter().rev().filter(|id| !accounted.contains(id)) {
            let manifests = self.manifests.clone();
            let adopted = match blocking(move || manifests.read(id)).await? {
                Some(manifest) => self.db.adopt(&manifest).await,
                None => {
                    // Taken back since the names were read, see `Db::finish_run`.
                    let manifests = self.manifests.clone();
                    if !blocking(move || manifests.ids()).await?.contains(&id) {
                        continue;
                    }
                    Err(StoreError::ManifestDamaged(id))
                }
            };
            match adopted {
                Ok(()) => {
                    eprintln!("the database did not know backup {id}; it is listed again");
                    count += 1;
                }
                Err(error @ (StoreError::ManifestDamaged(_) | StoreError::Conflict(_))) => {
                    problem = Some(error);
                }
                Err(error) => return Err(error),
            }
        }
        if let Some(last) = there.last() {
            self.db.skip_run_ids(*last).await?;
        }
        problem.map_or(Ok(count), Err)
    }

    /// Removes the manifests of deleted snapshots, also one that somebody put back, and the lists of
    /// those that a run needed until now. Needs no sweep: as long as a backup runs a removed device
    /// would otherwise come back with a lost database.
    pub async fn drop_gone(&self) -> Result<(), StoreError> {
        self.db.drop_bases().await?;
        let manifests = self.manifests.clone();
        let there = blocking(move || manifests.ids()).await?;
        let gone: Vec<i64> = sqlx::query_scalar("SELECT run_id FROM gone_snapshots")
            .fetch_all(&self.db.pool)
            .await?;
        let gone: Vec<i64> = gone.into_iter().filter(|id| there.contains(id)).collect();
        if gone.is_empty() {
            return Ok(());
        }
        let manifests = self.manifests.clone();
        blocking(move || manifests.remove(&gone)).await
    }

    /// The deleted snapshots whose space has not come back yet, but for those a running backup still
    /// builds upon: a sweep would do nothing for them. And the runs that left something
    /// behind on a device with a limit, since that counts until it is swept.
    pub async fn unswept(&self) -> Result<Vec<i64>, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT run_id FROM gone_snapshots WHERE swept = 0
               AND NOT EXISTS (SELECT 1 FROM run_pages
                               WHERE run_pages.run_id = gone_snapshots.run_id)
             UNION SELECT run_id FROM fresh_bytes JOIN runs ON runs.id = run_id
               JOIN devices ON devices.id = fresh_bytes.device_id
             WHERE quota_bytes IS NOT NULL AND bytes > 0 AND state <> 'running'
               AND has_snapshot = 0
               AND NOT EXISTS (SELECT 1 FROM run_pages WHERE run_pages.run_id = runs.id)",
        )
        .fetch_all(&self.db.pool)
        .await?)
    }

    /// The runs that are over and have nothing in the store any more once a sweep is through.
    pub(super) async fn loose_runs(&self) -> Result<Loose, StoreError> {
        let runs = sqlx::query_scalar(
            "SELECT run_id FROM fresh_bytes JOIN runs ON runs.id = run_id
             WHERE state <> 'running' AND has_snapshot = 0
               AND NOT EXISTS (SELECT 1 FROM run_pages WHERE run_pages.run_id = runs.id)",
        );
        Ok(Loose(runs.fetch_all(&self.db.pool).await?))
    }

    /// Gives up a snapshot whose manifest cannot be taken in, so the sweep can go on. What only that
    /// one needs goes with the next sweep.
    pub async fn discard_manifest(&self, snapshot: i64) -> Result<(), StoreError> {
        let manifests = self.manifests.clone();
        let there = blocking(move || manifests.ids()).await?;
        if !there.contains(&snapshot) || self.db.accounted().await?.contains(&snapshot) {
            return Err(StoreError::NotDiscarded(snapshot));
        }
        sqlx::query("INSERT INTO gone_snapshots (run_id) VALUES (?)")
            .bind(snapshot)
            .execute(&self.db.pool)
            .await?;
        self.drop_gone().await
    }

    /// Compares every snapshot with its manifest, and writes the missing ones: those of snapshots
    /// from before there were any, and damaged ones. `false` when a run wants to start.
    pub(super) async fn check_manifests(&self) -> Result<bool, StoreError> {
        let snapshots: Vec<i64> =
            sqlx::query_scalar("SELECT id FROM runs WHERE has_snapshot = 1 ORDER BY id")
                .fetch_all(&self.db.pool)
                .await?;
        for snapshot in snapshots {
            if self.waiting_runs.load(Ordering::SeqCst) > 0 {
                return Ok(false);
            }
            let mut tx = self.db.pool.begin().await?;
            let known = describe(&mut tx, snapshot).await?;
            tx.commit().await?;
            // Deleted in this moment.
            let Some(known) = known else {
                continue;
            };
            let manifests = self.manifests.clone();
            match blocking(move || manifests.read(snapshot)).await? {
                Some(written) if written.pages == known.pages => {
                    if written.run.kept.is_some() != known.run.kept.is_some() {
                        self.adopt_mark(snapshot).await?;
                    }
                }
                Some(_) => return Err(StoreError::Swapped(snapshot)),
                // An older copy of the database also lists what was deleted since. Such a snapshot
                // may have lost files, and a manifest vouches for a complete one.
                None => {
                    if !self.check_complete(snapshot, &known.pages).await? {
                        return Ok(false);
                    }
                    let manifests = self.manifests.clone();
                    blocking(move || manifests.write(&known)).await?;
                }
            }
        }
        Ok(true)
    }

    /// `false` when a run wants to start.
    async fn check_complete(
        &self,
        snapshot: i64,
        pages: &[ObjectName],
    ) -> Result<bool, StoreError> {
        for page in pages {
            if self.waiting_runs.load(Ordering::SeqCst) > 0 {
                return Ok(false);
            }
            let refs = self.read_listing(snapshot, *page).await?.refs();
            let chunks = self.chunks.clone();
            blocking(move || {
                for chunk in &refs {
                    let name = chunks.name_of(&chunk.id);
                    if !chunks.contains(&name).map_err(ObjectError::Io)? {
                        return Err(StoreError::Incomplete(snapshot));
                    }
                }
                Ok(())
            })
            .await?;
        }
        Ok(true)
    }

    /// Makes the database anew from the manifests when it is lost. Devices stay connected; the
    /// password, the history of failed runs and jobs without a backup are gone.
    pub async fn rebuild(data: &Path, config: &Path) -> Result<Rebuilt, StoreError> {
        let _locks = [lock(data)?, lock(config)?];
        let database = data.join(DATABASE_FILE);
        match fs::metadata(&database) {
            Ok(file) if file.len() > 0 && !Db::is_blank(&database).await => {
                return Err(StoreError::DatabaseThere(database));
            }
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(folder_error(data)(error));
            }
            _ => {}
        }
        let root = data.join(MANIFESTS);
        let there = manifest::ids(&root).map_err(folder_error(&root))?;
        if there.is_empty() {
            return Err(StoreError::NoManifests(root));
        }
        let key_file = config.join(KEY_FILE);
        let key = MasterKey::load(config)?.ok_or_else(|| KeyError::Missing(key_file.clone()))?;
        let manifests = Manifests::open(root, &key).map_err(folder_error(data))?;
        let open = |folder: &str, purpose, max_bytes| {
            Objects::open(data.join(folder), &key, purpose, max_bytes).map_err(folder_error(data))
        };
        let chunks = open(CHUNKS, "chunk", MAX_CHUNK_BYTES as usize)?;
        let pages = open(PAGES, "page", MAX_PAGE_BYTES)?;

        // Beside its place until it is complete.
        let temporary = database.with_added_extension("new");
        remove_database(&temporary).map_err(folder_error(data))?;
        let db = Db::open(&temporary).await?;
        db.migrate().await?;
        db.set_key_id(&key.id()).await?;
        let mut rebuilt = Rebuilt::default();
        // Snapshots share the pages that did not change: whether each could be read.
        let mut seen: HashMap<(i64, u128), bool> = HashMap::new();
        for &id in there.iter().rev() {
            let Some(manifest) = manifests.read(id)? else {
                rebuilt.lost.push(id);
                continue;
            };
            match db.adopt(&manifest).await {
                Ok(()) => rebuilt.snapshots += 1,
                Err(StoreError::Conflict(_)) => {
                    rebuilt.lost.push(id);
                    continue;
                }
                Err(error) => return Err(error),
            }
            let mut readable = true;
            for &page in &manifest.pages {
                let key = (manifest.device.id, page.short());
                let page_readable = match seen.get(&key) {
                    Some(known) => *known,
                    None => db.know_chunks(&manifest, page, &pages, &chunks).await?,
                };
                seen.insert(key, page_readable);
                readable &= page_readable;
            }
            if !readable {
                rebuilt.damaged.push(id);
            }
        }
        if let Some(last) = there.last() {
            db.skip_run_ids(*last).await?;
        }
        // The clock of the lock period goes on from the newest backup: nobody knows how much of the
        // time since then has passed.
        let clock_ms: i64 = sqlx::query_scalar(
            "UPDATE lock_state SET clock_ms =
               MIN(clock_ms, COALESCE((SELECT MAX(lock_ms) FROM runs), clock_ms))
             RETURNING clock_ms",
        )
        .fetch_one(&db.pool)
        .await?;
        let safeguards = Arc::new(SafeguardsFile::new(data, &key));
        db.apply_safeguards(&safeguards, clock_ms).await?;
        rebuilt.lock_days = sqlx::query_scalar("SELECT days FROM lock_state")
            .fetch_one(&db.pool)
            .await?;
        rebuilt.devices =
            sqlx::query_scalar("SELECT name FROM devices WHERE detached_ms IS NULL ORDER BY id")
                .fetch_all(&db.pool)
                .await?;
        db.close().await?;
        if rebuilt.snapshots == 0 {
            remove_database(&temporary).map_err(folder_error(data))?;
            return Err(KeyError::Wrong(key_file).into());
        }
        put_in_place(&temporary, &database)
            .and_then(|()| files::sync_folder(data))
            .map_err(folder_error(data))?;
        Ok(rebuilt)
    }
}

/// Only the file itself gets the new name, so nothing may be left in its journal.
fn put_in_place(new: &Path, database: &Path) -> io::Result<()> {
    match fs::metadata(beside(new, JOURNAL)) {
        Ok(journal) if journal.len() > 0 => {
            return Err(io::Error::other(
                "the new database is not whole without its journal",
            ));
        }
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    remove_beside(new)?;
    fs::File::options().write(true).open(new)?.sync_all()?;
    // What belonged to the lost file would be read as a part of the new one.
    remove_database(database)?;
    fs::rename(new, database)
}

/// Removes a database with the files SQLite keeps beside it.
fn remove_database(path: &Path) -> io::Result<()> {
    files::remove_if_there(path)?;
    remove_beside(path)
}

fn remove_beside(database: &Path) -> io::Result<()> {
    [JOURNAL, "-shm"]
        .iter()
        .try_for_each(|end| files::remove_if_there(&beside(database, end)))
}

fn beside(database: &Path, end: &str) -> PathBuf {
    let mut path = database.as_os_str().to_owned();
    path.push(end);
    path.into()
}

impl Db {
    /// Every manifest the database can account for: those of its snapshots, of deleted ones, and of
    /// runs that are ending, whose manifest is written a moment before. Asked in one go, so one
    /// that ends or is deleted right now is in here either way.
    async fn accounted(&self) -> Result<HashSet<i64>, StoreError> {
        let ids: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM runs WHERE has_snapshot = 1 OR state = 'running'
             UNION SELECT run_id FROM gone_snapshots",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(ids.into_iter().collect())
    }

    /// Takes a snapshot in that only its manifest knows, with its device and job when they are gone
    /// too. Fails when the numbers belong to something else here.
    async fn adopt(&self, manifest: &Manifest) -> Result<(), StoreError> {
        let Manifest {
            device,
            job,
            run,
            pages,
        } = manifest;
        let conflict = || StoreError::Conflict(run.id);
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query(
            "INSERT INTO devices (id, name, platform, os_version, agent_version, token_hash,
                                  enrolled_ms)
             VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT DO NOTHING",
        )
        .bind(device.id)
        .bind(&device.name)
        .bind(&device.platform)
        .bind(&device.os_version)
        .bind(&device.agent_version)
        .bind(&device.token_hash)
        .bind(device.enrolled_ms)
        .execute(&mut *tx)
        .await?;
        let same_device: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM devices WHERE id = ? AND token_hash = ?)",
        )
        .bind(device.id)
        .bind(&device.token_hash)
        .fetch_one(&mut *tx)
        .await?;
        if !same_device {
            return Err(conflict());
        }
        let added = sqlx::query(
            "INSERT INTO jobs (id, device_id, settings) VALUES (?, ?, ?) ON CONFLICT DO NOTHING",
        )
        .bind(job.id)
        .bind(device.id)
        .bind(&job.settings)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if added == 1 {
            // With its old settings, and its device may have lost its access since.
            sqlx::query(
                "UPDATE jobs SET settings = json_set(settings, '$.enabled', json('false'))
                 WHERE id = ? AND device_id IN
                   (SELECT id FROM devices WHERE detached_ms IS NOT NULL)",
            )
            .bind(job.id)
            .execute(&mut *tx)
            .await?;
            // Differs from every number an agent that is still running may know.
            sqlx::query("UPDATE devices SET config_revision = ? WHERE id = ?")
                .bind(now_ms())
                .bind(device.id)
                .execute(&mut *tx)
                .await?;
        }
        let same_job: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM jobs WHERE id = ? AND device_id = ?)")
                .bind(job.id)
                .bind(device.id)
                .fetch_one(&mut *tx)
                .await?;
        if !same_job {
            return Err(conflict());
        }
        // The database is not up to date, and so may be the rules for deleting.
        hold(&mut tx).await?;
        // The run may be there without its end: the copy was made, or the server ended, before that.
        let adopted = sqlx::query(
            "INSERT INTO runs (id, device_id, job_id, kind, started_by, state, has_snapshot, pages,
                               stats, report, started_ms, sign_ms, finished_ms, local, kept,
                               connected, lacks_path, lock_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8, ?9, ?10, ?10, ?11, ?12, ?13, ?14, ?15,
                     (SELECT MIN(COALESCE(?16, ?11, clock_ms), clock_ms) FROM lock_state))
             ON CONFLICT (id) DO UPDATE SET state = excluded.state, has_snapshot = 1,
               pages = excluded.pages, stats = excluded.stats, report = excluded.report,
               finished_ms = excluded.finished_ms, kept = excluded.kept, ended_by = NULL,
               stopped_for = NULL, held = 0,
               lacks_path = excluded.lacks_path, lock_ms = excluded.lock_ms
             WHERE device_id = ?2 AND job_id = ?3 AND started_ms = ?10",
        )
        .bind(run.id)
        .bind(device.id)
        .bind(job.id)
        .bind(&run.kind)
        .bind(&run.started_by)
        .bind(&run.state)
        .bind(i64::try_from(pages.len()).unwrap_or(i64::MAX))
        .bind(&run.stats)
        .bind(&run.report)
        .bind(run.started_ms)
        .bind(run.finished_ms)
        .bind(run.local)
        .bind(&run.kept)
        .bind(run.connected)
        .bind(run.lacks_path)
        .bind(run.lock_ms)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if adopted == 0 {
            return Err(conflict());
        }
        sqlx::query("DELETE FROM run_pages WHERE run_id = ?")
            .bind(run.id)
            .execute(&mut *tx)
            .await?;
        for (page, object) in (0_i64..).zip(pages) {
            sqlx::query("INSERT INTO run_pages (run_id, page, object) VALUES (?, ?, ?)")
                .bind(run.id)
                .bind(page)
                .bind(object.as_bytes().as_slice())
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// No new run takes a number up to this one. A file anybody could have named must not use up the
    /// numbers, so this goes only so far at once; what was taken in counts anyway.
    pub(super) async fn skip_run_ids(&self, last: i64) -> Result<(), StoreError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query(
            "INSERT INTO sqlite_sequence (name, seq)
             SELECT 'runs', 0 WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = 'runs')",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE sqlite_sequence SET seq = MAX(seq, MIN(?, seq + ?)) WHERE name = 'runs'",
        )
        .bind(last)
        .bind(MAX_SKIPPED)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Notes the chunks of a page as sent by the device of the snapshot, so it need not send them
    /// again. `false` when the page cannot be read.
    async fn know_chunks(
        &self,
        manifest: &Manifest,
        page: ObjectName,
        pages: &Objects,
        chunks: &Objects,
    ) -> Result<bool, StoreError> {
        let Ok(listing) = read_listing(pages, manifest.run.id, page) else {
            return Ok(false);
        };
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        for chunk in listing.refs() {
            let name = chunks.name_of(&chunk.id);
            sqlx::query(
                "INSERT INTO device_chunks (device_id, chunk, masked_len) VALUES (?, ?, ?)
                 ON CONFLICT DO NOTHING",
            )
            .bind(manifest.device.id)
            .bind(name.short().to_be_bytes().as_slice())
            .bind(chunks.mask(&name, chunk.len))
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_database_that_is_not_whole_takes_no_place() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/.tmp/server")
            .join(std::process::id().to_string())
            .join("put-in-place");
        fs::create_dir_all(&folder).unwrap();
        let [new, database] = ["a.db.new", "a.db"].map(|name| folder.join(name));
        fs::write(&new, "new").unwrap();
        fs::write(&database, "old").unwrap();
        fs::write(beside(&new, JOURNAL), "the rest").unwrap();
        assert!(put_in_place(&new, &database).is_err());
        assert_eq!(fs::read(&database).unwrap(), b"old");
        assert_eq!(fs::read(beside(&new, JOURNAL)).unwrap(), b"the rest");

        fs::write(beside(&new, JOURNAL), "").unwrap();
        fs::write(beside(&database, JOURNAL), "of the old one").unwrap();
        put_in_place(&new, &database).unwrap();
        assert_eq!(fs::read(&database).unwrap(), b"new");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        fs::remove_dir_all(&folder).unwrap();
    }
}
