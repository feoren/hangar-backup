//! What the second copy is made of (ADR 0006): the files of the store as they are, each checked
//! before it goes out, and what is known to be there. Where it goes, `crate::copy` decides.
//!
//! A row is written after its file, and goes before it: a copy that has more than the tables say
//! costs time, one that has less would be missed in a restore.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::io;
use std::path::PathBuf;

use super::folder::{if_there, Folder};
use super::manifest::{self, describe};
use super::objects::{ObjectKind, ObjectName};
use super::runs::object_name;
use super::short_names::SortedNames;
use super::{
    blocking, parse_listing, ListKind, Store, StoreError, CHUNKS, DATABASE_FILE, MANIFESTS, PAGES,
};

pub const MAX_MANIFEST_BYTES: usize = manifest::MAX_SEALED_BYTES;
/// Rows looked at or written in one step.
const BATCH: usize = 5000;

/// Everything a copy holds.
#[derive(Debug, Default)]
pub struct Listing {
    /// Millions in a large copy: 32 bytes each and nothing more.
    chunks: Vec<ObjectName>,
    lists: Vec<ObjectName>,
    pub manifests: BTreeSet<i64>,
}

impl Listing {
    /// Takes in a file by its path below the copy; what is none of ours is left alone.
    pub fn add(&mut self, path: &str) {
        let mut parts = path.split('/');
        match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some(MANIFESTS), Some(name), None, None) => {
                self.manifests.extend(manifest::parse_file_name(name));
            }
            (Some(folder), Some(first), Some(name), None) => {
                let kind = ObjectKind::ALL
                    .into_iter()
                    .find(|kind| folder_of(*kind) == folder);
                let object = ObjectName::parse(name).filter(|_| name.starts_with(first));
                match (kind, object) {
                    (Some(ObjectKind::Chunk), Some(object)) => self.chunks.push(object),
                    (Some(ObjectKind::List), Some(object)) => self.lists.push(object),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty() && self.lists.is_empty() && self.manifests.is_empty()
    }
}

fn folder_of(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Chunk => CHUNKS,
        ObjectKind::List => PAGES,
    }
}

/// Below the data folder and below the copy, with `/`.
pub fn path_of_object(kind: ObjectKind, name: ObjectName) -> String {
    let text = name.to_string();
    format!("{}/{}/{text}", folder_of(kind), &text[..2])
}

pub fn path_of_manifest(snapshot: i64) -> String {
    format!("{MANIFESTS}/{}", manifest::file_name(snapshot))
}

/// The folder of the copy, as the server's environment names it. It is opened anew for each step:
/// the disk may be another one by then.
#[derive(Debug, Clone)]
pub struct CopyFolder {
    path: PathBuf,
    /// The server's own folders.
    own: Vec<PathBuf>,
}

/// The copy would lie among the server's own files.
#[derive(Debug, thiserror::Error)]
#[error("the folder of the copy lies in the data or the configuration of the server")]
pub struct Inside;

impl Inside {
    pub fn is(error: &io::Error) -> bool {
        error.get_ref().is_some_and(|inner| inner.is::<Self>())
    }
}

impl CopyFolder {
    pub fn new(path: PathBuf, own: Vec<PathBuf>) -> Self {
        Self { path, own }
    }

    /// Links on the way to it are the admin's; none is followed from here on.
    pub fn open(&self) -> io::Result<Folder> {
        let path = fs::canonicalize(&self.path)?;
        let own = self.own.iter().filter_map(|own| fs::canonicalize(own).ok());
        for own in own {
            if path.starts_with(own) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, Inside));
            }
        }
        Folder::open(&path)
    }

    pub fn free_bytes(&self) -> io::Result<u64> {
        fs4::available_space(&self.path)
    }
}

const TEMPORARY: &str = super::objects::TEMPORARY;

fn first_letters() -> impl Iterator<Item = String> {
    (0..=u8::MAX).map(|first| format!("{first:02x}"))
}

/// The folders of a store, so that writing a file never creates one: on a disk that is gone it
/// fails instead of filling whatever is in its place.
pub fn make_layout(root: &Folder) -> io::Result<()> {
    let make = |folder: &Folder, name: &str| {
        folder.make(name)?;
        folder.enter(name)
    };
    for folder in [CHUNKS, PAGES] {
        let folder = make(root, folder)?;
        make(&folder, TEMPORARY)?;
        for first in first_letters() {
            make(&folder, &first)?;
        }
        folder.sync()?;
    }
    make(root, MANIFESTS)?;
    root.sync()
}

/// Fails when any folder of the copy is a link. One that is not there is another trouble.
pub fn check_layout(root: &Folder) -> io::Result<()> {
    for folder in [CHUNKS, PAGES] {
        let Some(folder) = if_there(root.enter(folder))? else {
            continue;
        };
        for name in first_letters().chain([TEMPORARY.to_owned()]) {
            if_there(folder.enter(&name))?;
        }
    }
    if_there(root.enter(MANIFESTS))?;
    Ok(())
}

/// Whether a store, or a copy of one, lies in this folder.
pub fn has_store(root: &Folder) -> io::Result<bool> {
    Ok(!list_folder(root)?.is_empty() || root.names()?.iter().any(|name| name == DATABASE_FILE))
}

/// What lies in a copy. Fails without its folders: an empty mount point has none.
pub fn list_copy(root: &Folder) -> io::Result<Listing> {
    list(root, |folder| folder.map(Some))
}

fn list_folder(root: &Folder) -> io::Result<Listing> {
    list(root, if_there)
}

/// `main` says what one of the three folders is that is not there.
fn list(
    root: &Folder,
    main: fn(io::Result<Folder>) -> io::Result<Option<Folder>>,
) -> io::Result<Listing> {
    let mut listing = Listing::default();
    let mut add = |folder: &Folder, path: &str| {
        for name in folder.names()? {
            listing.add(&format!("{path}/{name}"));
        }
        io::Result::Ok(())
    };
    if let Some(manifests) = main(root.enter(MANIFESTS))? {
        add(&manifests, MANIFESTS)?;
    }
    for kind in [CHUNKS, PAGES] {
        let Some(folder) = main(root.enter(kind))? else {
            continue;
        };
        for first in first_letters() {
            if let Some(objects) = if_there(folder.enter(&first))? {
                add(&objects, &format!("{kind}/{first}"))?;
            }
        }
    }
    Ok(listing)
}

pub fn remove_half_written(root: &Folder) -> io::Result<()> {
    let clean = |folder: Option<Folder>, is_ours: fn(&str) -> bool| {
        let Some(folder) = folder else { return Ok(()) };
        for name in folder.names()? {
            if is_ours(&name) && if_there(folder.is_file(&name))? == Some(true) {
                folder.remove_if_there(&name)?;
            }
        }
        io::Result::Ok(())
    };
    for folder in [CHUNKS, PAGES] {
        if let Some(folder) = if_there(root.enter(folder))? {
            let temporary = if_there(folder.enter(TEMPORARY))?;
            clean(temporary, super::objects::is_half_written)?;
        }
    }
    clean(if_there(root.enter(MANIFESTS))?, manifest::is_half_written)
}

/// The folder a file of the copy lies in, and its name there. `path` comes from
/// [`path_of_object`], [`path_of_manifest`] or is a plain name.
fn place_of(root: Folder, path: &str) -> io::Result<(Folder, &str)> {
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
    let mut folder = root;
    for part in folders.split('/').filter(|part| !part.is_empty()) {
        folder = folder.enter(part)?;
    }
    Ok((folder, name))
}

/// The first folder on the way to `path`, and the way from there. Every copy has it, so without it
/// the disk is away, which must not pass for a missing file.
fn main_folder(root: Folder, path: &str) -> io::Result<(Folder, &str)> {
    match path.split_once('/') {
        Some((first, rest)) => Ok((root.enter(first)?, rest)),
        None => Ok((root, path)),
    }
}

/// `None` when the file is not there or longer than `max_bytes`; an error when the copy is gone.
pub fn read_file(root: Folder, path: &str, max_bytes: usize) -> io::Result<Option<Vec<u8>>> {
    let (root, path) = main_folder(root, path)?;
    let read = place_of(root, path).and_then(|(folder, name)| folder.read(name, max_bytes));
    Ok(if_there(read)?.flatten())
}

/// One that is not there is fine; an error when the copy is gone.
pub fn remove_file(root: Folder, path: &str) -> io::Result<()> {
    let (root, path) = main_folder(root, path)?;
    let removed = place_of(root, path).and_then(|(folder, name)| folder.remove_if_there(name));
    if_there(removed).map(drop)
}

/// Writes one file of the copy, complete or not at all.
pub fn write_file(root: Folder, path: &str, bytes: &[u8]) -> io::Result<()> {
    let first = path.split('/').next();
    let temporaries = match first.filter(|first| [CHUNKS, PAGES].contains(first)) {
        // Where the start of a store cleans up as well, should the copy become one.
        Some(folder) => Some(root.enter(folder)?.enter(TEMPORARY)?),
        None => None,
    };
    let (folder, name) = place_of(root, path)?;
    if let Some(temporaries) = temporaries {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let temporary = format!("{:032x}", u128::from_be_bytes(random));
        return temporaries.write(&temporary, &folder, name, bytes);
    }
    let temporary = format!("{name}.new");
    folder.remove_if_there(&temporary)?;
    folder.write(&temporary, &folder, name, bytes)
}

impl Store {
    /// Whose copy it is, without telling the key.
    pub fn key_id(&self) -> String {
        self.key
            .id()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    pub fn reserve(&self) -> u64 {
        self.reserve
    }

    pub fn max_sealed_bytes(&self, kind: ObjectKind) -> usize {
        self.objects(kind).max_sealed_bytes()
    }

    /// The file of a chunk as it is, checked.
    pub async fn sealed_chunk(&self, name: ObjectName) -> Result<Vec<u8>, StoreError> {
        let chunks = self.chunks.clone();
        blocking(move || Ok(chunks.sealed(&name)?)).await
    }

    /// The file of a list as it is, checked.
    pub async fn sealed_list(&self, name: ObjectName) -> Result<Vec<u8>, StoreError> {
        let pages = self.pages.clone();
        blocking(move || Ok(pages.sealed(&name)?)).await
    }

    /// The chunks a list names, from its bytes. `None` when they are not this list.
    pub async fn chunks_of(
        &self,
        name: ObjectName,
        kind: ListKind,
        sealed: Vec<u8>,
    ) -> Result<Option<Vec<ObjectName>>, StoreError> {
        let (pages, chunks) = (self.pages.clone(), self.chunks.clone());
        blocking(move || {
            let Some(plain) = pages.open_sealed(&name, &sealed) else {
                return Ok(None);
            };
            if kind == ListKind::Report {
                return Ok(Some(Vec::new()));
            }
            Ok(parse_listing(&plain).map(|listing| {
                let refs = listing.refs();
                refs.iter().map(|chunk| chunks.name_of(&chunk.id)).collect()
            }))
        })
        .await
    }

    /// The manifest of a snapshot as it is, if it is whole and says what the database does.
    pub async fn sealed_manifest(&self, snapshot: i64) -> Result<Option<Vec<u8>>, StoreError> {
        let mut connection = self.db.pool.acquire().await?;
        let Some(known) = describe(&mut connection, snapshot).await? else {
            return Ok(None);
        };
        drop(connection);
        let manifests = self.manifests.clone();
        blocking(move || {
            let sealed = manifests.sealed(snapshot)?;
            Ok(sealed.filter(|sealed| {
                manifests
                    .open_sealed(snapshot, sealed)
                    .is_some_and(|written| written.pages == known.pages)
            }))
        })
        .await
    }

    /// The lists a manifest from the copy names. `None` when it is damaged.
    pub async fn lists_of_manifest(
        &self,
        snapshot: i64,
        sealed: Vec<u8>,
    ) -> Result<Option<Vec<(ObjectName, ListKind)>>, StoreError> {
        let manifests = self.manifests.clone();
        blocking(move || {
            let Some(manifest) = manifests.open_sealed(snapshot, &sealed) else {
                return Ok(None);
            };
            let mut lists: Vec<_> = manifest
                .pages
                .into_iter()
                .map(|page| (page, ListKind::Page))
                .collect();
            if let Some(report) = manifest.run.report {
                lists.push((object_name(report)?, ListKind::Report));
            }
            Ok(Some(lists))
        })
        .await
    }

    /// The lists of one snapshot; none when it is deleted.
    pub async fn lists_of(&self, snapshot: i64) -> Result<Vec<(ObjectName, ListKind)>, StoreError> {
        let rows: Vec<(Vec<u8>, bool)> = sqlx::query_as(
            "SELECT object, 0 FROM run_pages JOIN runs ON runs.id = run_id
             WHERE run_id = ?1 AND has_snapshot = 1
             UNION ALL
             SELECT report, 1 FROM runs
             WHERE id = ?1 AND has_snapshot = 1 AND report IS NOT NULL",
        )
        .bind(snapshot)
        .fetch_all(&self.db.pool)
        .await?;
        let lists = rows.into_iter().map(|(object, report)| {
            let kind = match report {
                true => ListKind::Report,
                false => ListKind::Page,
            };
            Ok((object_name(object)?, kind))
        });
        lists.collect()
    }

    pub async fn has_snapshot(&self, snapshot: i64) -> Result<bool, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM runs WHERE id = ? AND has_snapshot = 1)",
        )
        .bind(snapshot)
        .fetch_one(&self.db.pool)
        .await?)
    }

    /// The snapshots the copy does not have as they are now, newest first, each with the number of
    /// its lists.
    pub async fn uncopied(&self) -> Result<Vec<(i64, u64)>, StoreError> {
        let rows: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT id, COALESCE(pages, 0) + (report IS NOT NULL) FROM runs
             WHERE has_snapshot = 1
               AND id NOT IN (SELECT run_id FROM copied_manifests WHERE stale = 0)
             ORDER BY id DESC",
        )
        .fetch_all(&self.db.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(id, lists)| (id, u64::try_from(lists).unwrap_or(0)))
            .collect())
    }

    /// Those of these objects the copy does not have, each once.
    pub async fn not_copied(
        &self,
        kind: ObjectKind,
        names: Vec<ObjectName>,
    ) -> Result<Vec<ObjectName>, StoreError> {
        let mut connection = self.db.pool.acquire().await?;
        let mut seen = HashSet::new();
        let mut missing = Vec::new();
        for name in names {
            if !seen.insert(name) {
                continue;
            }
            let there: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM copied_objects WHERE kind = ? AND object = ?)",
            )
            .bind(kind.number())
            .bind(name.as_bytes().as_slice())
            .fetch_one(&mut *connection)
            .await?;
            if !there {
                missing.push(name);
            }
        }
        Ok(missing)
    }

    /// Lost in a power failure it is only copied again.
    pub async fn note_copied(
        &self,
        kind: ObjectKind,
        names: &[ObjectName],
    ) -> Result<(), StoreError> {
        let mut tx = self.db.quick.begin().await?;
        for name in names {
            sqlx::query("INSERT OR IGNORE INTO copied_objects (kind, object) VALUES (?, ?)")
                .bind(kind.number())
                .bind(name.as_bytes().as_slice())
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Notes that the copy has this manifest. When it was written anew here meanwhile, the copy has
    /// the older one and gets it again.
    pub async fn note_copied_manifest(
        &self,
        snapshot: i64,
        sealed: &[u8],
    ) -> Result<(), StoreError> {
        // Manifests are written anew only by whoever holds the lock for writing.
        let mut tx = self.db.pool.begin_with("BEGIN IMMEDIATE").await?;
        let manifests = self.manifests.clone();
        let now = blocking(move || manifests.sealed(snapshot)).await?;
        let stale = now.is_some_and(|now| now != sealed);
        sqlx::query(
            "INSERT INTO copied_manifests (run_id, stale) VALUES (?1, ?2)
             ON CONFLICT (run_id) DO UPDATE SET stale = ?2, gone_ms = NULL",
        )
        .bind(snapshot)
        .bind(stale)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// From now on the days of the manifests whose snapshots are deleted count.
    pub async fn note_gone_manifests(&self, now_ms: i64) -> Result<(), StoreError> {
        for change in [
            "UPDATE copied_manifests SET gone_ms = ?1 WHERE gone_ms IS NULL
               AND run_id NOT IN (SELECT id FROM runs WHERE has_snapshot = 1)",
            // One that came back from its manifest.
            "UPDATE copied_manifests SET gone_ms = NULL WHERE gone_ms IS NOT NULL AND ?1 >= 0
               AND run_id IN (SELECT id FROM runs WHERE has_snapshot = 1)",
        ] {
            sqlx::query(change)
                .bind(now_ms)
                .execute(&self.db.pool)
                .await?;
        }
        Ok(())
    }

    /// The manifests of deleted snapshots in the copy, split at `before`: those whose days are over
    /// first.
    pub async fn gone_manifests(&self, before_ms: i64) -> Result<(Vec<i64>, Vec<i64>), StoreError> {
        let rows: Vec<(i64, bool)> = sqlx::query_as(
            "SELECT run_id, gone_ms <= ? FROM copied_manifests WHERE gone_ms IS NOT NULL",
        )
        .bind(before_ms)
        .fetch_all(&self.db.pool)
        .await?;
        let (over, waiting): (Vec<_>, Vec<_>) = rows.into_iter().partition(|(_, over)| *over);
        let ids = |rows: Vec<(i64, bool)>| rows.into_iter().map(|(id, _)| id).collect();
        Ok((ids(over), ids(waiting)))
    }

    pub async fn forget_copied_manifest(&self, snapshot: i64) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM copied_manifests WHERE run_id = ?")
            .bind(snapshot)
            .execute(&self.db.pool)
            .await?;
        Ok(())
    }

    /// The next objects of the copy after `after`, in order, that are not among `needed`, and where
    /// to go on; `None` at the end.
    pub async fn unneeded_after(
        &self,
        kind: ObjectKind,
        after: &[u8],
        needed: &SortedNames,
    ) -> Result<(Vec<ObjectName>, Option<Vec<u8>>), StoreError> {
        let rows: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT object FROM copied_objects WHERE kind = ? AND object > ?
             ORDER BY object LIMIT ?",
        )
        .bind(kind.number())
        .bind(after)
        .bind(i64::try_from(BATCH).unwrap_or(i64::MAX))
        .fetch_all(&self.db.pool)
        .await?;
        let next = rows.last().cloned();
        let mut unneeded = Vec::new();
        for row in rows {
            let name = object_name(row)?;
            if !needed.contains(name.short()) {
                unneeded.push(name);
            }
        }
        Ok((unneeded, next))
    }

    /// Before their files go: one that is still named would be missed later.
    pub async fn forget_copied(
        &self,
        kind: ObjectKind,
        names: &[ObjectName],
    ) -> Result<(), StoreError> {
        let mut tx = self.db.pool.begin_with("BEGIN IMMEDIATE").await?;
        for name in names {
            sqlx::query("DELETE FROM copied_objects WHERE kind = ? AND object = ?")
                .bind(kind.number())
                .bind(name.as_bytes().as_slice())
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Brings the tables in line with what really is in the copy named `copy_id`, in small steps so
    /// that backups can write meanwhile. The state comes last: cut off, it all happens again.
    pub async fn adopt_listing(
        &self,
        copy_id: &str,
        listing: Listing,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let pool = &self.db.pool;
        let known_copy: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM copy_state WHERE copy_id = ?)")
                .bind(copy_id)
                .fetch_one(pool)
                .await?;
        if !known_copy {
            for table in ["DELETE FROM copied_objects", "DELETE FROM copied_manifests"] {
                sqlx::query(table).execute(pool).await?;
            }
            self.look_through_again().await?;
        }
        // A lost database no longer knows that these numbers were taken. The start skips them as
        // well, unless the clock was wrong then.
        if let Some(last) = listing.manifests.last() {
            self.db.skip_run_ids(*last).await?;
        }
        let mut more = false;
        for (kind, there) in [
            (ObjectKind::Chunk, listing.chunks),
            (ObjectKind::List, listing.lists),
        ] {
            more |= self.adopt_objects(kind, there).await?;
        }
        let known: Vec<(i64, bool)> = sqlx::query_as(
            "SELECT run_id, run_id IN (SELECT id FROM runs WHERE has_snapshot = 1)
             FROM copied_manifests",
        )
        .fetch_all(pool)
        .await?;
        for (id, is_here) in known {
            if listing.manifests.contains(&id) {
                continue;
            }
            if is_here {
                self.forget_copied_manifest(id).await?;
            } else {
                // Only the copy had it: the cleaning finds out whether it is lost.
                more = true;
            }
        }
        for id in listing.manifests {
            // One of a snapshot that is here is looked at and copied again; the days of the others
            // begin with the next look.
            sqlx::query("INSERT OR IGNORE INTO copied_manifests (run_id, stale) VALUES (?, 1)")
                .bind(id)
                .execute(pool)
                .await?;
        }
        sqlx::query("UPDATE copy_state SET copy_id = ?, listed_ms = ?, cleaning = cleaning OR ?")
            .bind(copy_id)
            .bind(now_ms)
            .bind(more)
            .execute(pool)
            .await?;
        Ok(())
    }

    /// Every backup is gone through again; what is there is not copied twice.
    async fn look_through_again(&self) -> Result<(), StoreError> {
        for change in [
            "UPDATE copy_state SET unsure = 1",
            "UPDATE copied_manifests SET stale = 1 WHERE gone_ms IS NULL",
        ] {
            sqlx::query(change).execute(&self.db.pool).await?;
        }
        Ok(())
    }

    /// Notes what is there, and nothing else. `true` when some of it was not known. Both sides are
    /// gone through in order, so only the list itself is in memory.
    async fn adopt_objects(
        &self,
        kind: ObjectKind,
        mut there: Vec<ObjectName>,
    ) -> Result<bool, StoreError> {
        there.sort_unstable();
        there.dedup();
        let mut there = there.into_iter().peekable();
        let (mut after, mut more, mut unsure) = (Some(Vec::new()), false, false);
        while let Some(from) = after {
            let (known, next) = self
                .unneeded_after(kind, &from, &SortedNames::default())
                .await?;
            let (mut lost, mut unknown) = (Vec::new(), Vec::new());
            for name in known {
                while let Some(new) = there.next_if(|one| *one < name) {
                    unknown.push(new);
                    if unknown.len() == BATCH {
                        self.note_copied(kind, &unknown).await?;
                        unknown.clear();
                        more = true;
                    }
                }
                if there.next_if_eq(&name).is_none() {
                    lost.push(name);
                }
            }
            if !lost.is_empty() && !std::mem::replace(&mut unsure, true) {
                self.look_through_again().await?;
            }
            for part in lost.chunks(BATCH) {
                self.forget_copied(kind, part).await?;
            }
            // Behind the last known one, or between those of this step.
            loop {
                more |= !unknown.is_empty();
                self.note_copied(kind, &unknown).await?;
                if next.is_some() {
                    break;
                }
                unknown = there.by_ref().take(BATCH).collect();
                if unknown.is_empty() {
                    break;
                }
            }
            after = next;
        }
        Ok(more)
    }

    /// While something is missing in the copy, only those that were looked at since count.
    pub async fn copied_snapshots(&self) -> Result<u64, StoreError> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM copied_manifests
             WHERE stale = 0 OR NOT (SELECT unsure FROM copy_state)",
        )
        .fetch_one(&self.db.pool)
        .await?;
        Ok(u64::try_from(count).unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listing_takes_only_what_is_ours() {
        let name = "ab".repeat(32);
        let mut listing = Listing::default();
        for path in [
            "hangar-backup-copy.json",
            "manifests/07.manifest",
            "manifests/7.manifest.new",
            "manifests/x/7.manifest",
            "chunks/tmp/1",
            "chunks/ab/short",
            &format!("chunks/cd/{name}"),
            &format!("other/ab/{name}"),
            &format!("chunks/ab/{name}/x"),
        ] {
            listing.add(path);
        }
        assert!(listing.is_empty(), "{listing:?}");
        let object = ObjectName::parse(&name).unwrap();
        for kind in ObjectKind::ALL {
            listing.add(&path_of_object(kind, object));
        }
        listing.add(&path_of_manifest(7));
        assert_eq!((listing.chunks.len(), listing.lists.len()), (1, 1));
        assert!(listing.manifests.contains(&7));
    }
}
