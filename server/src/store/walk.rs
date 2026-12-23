//! Everything in a folder of a backup, one entry after the other.

use hangar_backup_protocol::{compare_paths, fold_case, is_below, Entry, EntryKind};

use super::compare::List;
use super::{Store, StoreError};

/// How the names of a folder are compared.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Case {
    Exact,
    /// Upper and lower case are the same, as `fold_case` has it.
    Any,
}

pub struct Walk<'a> {
    list: List<'a>,
    folder: Option<String>,
}

impl Store {
    /// Whether a snapshot is the image of a source and has no files.
    pub async fn is_image(&self, snapshot: i64) -> Result<bool, StoreError> {
        sqlx::query_scalar(
            "SELECT json_type(settings, '$.image') IS NOT NULL
             FROM runs JOIN jobs ON jobs.id = job_id WHERE runs.id = ? AND has_snapshot = 1",
        )
        .bind(snapshot)
        .fetch_optional(&self.db.pool)
        .await?
        .ok_or(StoreError::NoSnapshot(snapshot))
    }

    /// For each of these folders whether anything of a snapshot is it or lies in it. `Case::Any` reads
    /// the whole list: it is sorted by the exact names, so other spellings may be anywhere.
    pub async fn holds<const N: usize>(
        &self,
        snapshot: i64,
        folders: [(&str, Case); N],
    ) -> Result<[bool; N], StoreError> {
        let mut held = [false; N];
        let mut any = Vec::new();
        for (index, (folder, case)) in folders.into_iter().enumerate() {
            if case == Case::Any {
                any.push((index, fold_case(folder)));
                continue;
            }
            let mut tx = self.db.pool.begin().await?;
            let mut list = List::open(self, &mut tx, snapshot).await?;
            drop(tx);
            list.seek(&|path: &str| compare_paths(path, folder).is_lt())
                .await?;
            held[index] = list
                .first()
                .is_some_and(|entry| entry.path == folder || is_below(&entry.path, folder));
        }
        if any.is_empty() {
            return Ok(held);
        }
        let mut tx = self.db.pool.begin().await?;
        let mut list = List::open(self, &mut tx, snapshot).await?;
        drop(tx);
        while let Some(entry) = list.next().await? {
            let path = fold_case(&entry.path);
            any.retain(|(index, folder)| {
                let found = path == *folder || is_below(&path, folder);
                held[*index] |= found;
                !found
            });
            if any.is_empty() {
                break;
            }
        }
        Ok(held)
    }

    /// The folder itself first and then what lies in it, or the whole backup without one.
    pub async fn walk(&self, snapshot: i64, folder: Option<&str>) -> Result<Walk<'_>, StoreError> {
        let mut tx = self.db.pool.begin().await?;
        let mut list = List::open(self, &mut tx, snapshot).await?;
        drop(tx);
        if let Some(folder) = folder {
            list.seek(&|path: &str| compare_paths(path, folder).is_lt())
                .await?;
            let found = list.first();
            if !found
                .is_some_and(|entry| entry.path == folder && entry.kind == EntryKind::Directory)
            {
                return Err(StoreError::NotListed);
            }
        } else {
            // Damage at the very beginning is told before anything is sent.
            list.fill().await?;
        }
        Ok(Walk {
            list,
            folder: folder.map(str::to_owned),
        })
    }
}

impl Walk<'_> {
    pub async fn next(&mut self) -> Result<Option<Entry>, StoreError> {
        let entry = self.list.next().await?;
        Ok(entry.filter(|entry| {
            self.folder
                .as_ref()
                .is_none_or(|folder| entry.path == *folder || is_below(&entry.path, folder))
        }))
    }
}
