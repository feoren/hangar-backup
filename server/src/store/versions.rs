//! The states of one file over all backups of a device.

use std::collections::HashMap;

use hangar_backup_protocol::watch::{FileVersion, FileVersions};
use hangar_backup_protocol::{validate_path, ChunkRef, EntryKind};

use super::runs::object_name;
use super::{with_upper_drive, ObjectName, Store, StoreError};

/// Backups one answer looks into. Each takes a handful of pages, most of them none at all because
/// it shares the page with the one before.
const MAX_LOOKED_AT: usize = 500;
/// Pages one answer reads, so no request holds the server for long.
const MAX_LISTS_READ: usize = 100;

/// What was found in the backup looked at last, for the next one of the same job.
struct Last {
    /// The page that says it, unless its neighbours have a say too.
    page: Option<ObjectName>,
    /// The version told last.
    told: Option<(u64, i64, Vec<ChunkRef>)>,
}

impl Store {
    pub async fn versions(&self, device: i64, path: &str) -> Result<FileVersions, StoreError> {
        validate_path(path)?;
        let path = with_upper_drive(path);
        let known: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM devices WHERE id = ?)")
            .bind(device)
            .fetch_one(&self.db.pool)
            .await?;
        if !known {
            return Err(StoreError::NotListed);
        }
        let _turn = self
            .searches
            .acquire()
            .await
            .map_err(|_| StoreError::Stopping)?;
        let snapshots: Vec<(i64, i64, i64)> = sqlx::query_as(
            "SELECT runs.id, job_id, started_ms FROM runs JOIN jobs ON jobs.id = job_id
             WHERE runs.device_id = ? AND has_snapshot = 1
               AND json_type(settings, '$.image') IS NULL
             ORDER BY runs.id DESC LIMIT ?",
        )
        .bind(device)
        .bind(i64::try_from(MAX_LOOKED_AT + 1).unwrap_or(i64::MAX))
        .fetch_all(&self.db.pool)
        .await?;
        let mut answer = FileVersions {
            versions: Vec::new(),
            more: snapshots.len() > MAX_LOOKED_AT,
        };
        let mut jobs: HashMap<i64, Last> = HashMap::new();
        let mut read = 0;
        for (snapshot, job_id, started_ms) in snapshots.into_iter().take(MAX_LOOKED_AT) {
            if let Some(page) = jobs.get(&job_id).and_then(|last| last.page) {
                if self.has_page(snapshot, page).await? {
                    // The same page says the same about the file.
                    continue;
                }
            }
            if read >= MAX_LISTS_READ {
                answer.more = true;
                break;
            }
            read += 1;
            let (page, entry) = match self.place(snapshot, &path).await {
                Ok(found) => found,
                // Deleted in this moment.
                Err(StoreError::NoSnapshot(_)) => continue,
                // Shown as damage elsewhere; the others still say something.
                Err(StoreError::FileList { .. } | StoreError::PagesMissing(_)) => {
                    answer.more = true;
                    continue;
                }
                Err(error) => return Err(error),
            };
            let told = jobs.remove(&job_id).and_then(|last| last.told);
            let mut last = Last { page, told };
            if let Some((EntryKind::File { size, chunks }, modified_ns)) = entry {
                let state = (size, modified_ns, chunks);
                if last.told.as_ref() != Some(&state) {
                    answer.versions.push(FileVersion {
                        snapshot_id: snapshot,
                        job_id,
                        backed_up_at: started_ms / 1000,
                        size,
                        modified_ns,
                    });
                    last.told = Some(state);
                }
            }
            jobs.insert(job_id, last);
        }
        Ok(answer)
    }

    async fn has_page(&self, snapshot: i64, page: ObjectName) -> Result<bool, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM run_pages WHERE run_id = ? AND object = ?)",
        )
        .bind(snapshot)
        .bind(page.as_bytes().as_slice())
        .fetch_one(&self.db.pool)
        .await?)
    }

    /// The page of a snapshot that says whether a path is there, and what it is.
    async fn place(
        &self,
        snapshot: i64,
        path: &str,
    ) -> Result<(Option<ObjectName>, Option<(EntryKind, i64)>), StoreError> {
        let (number, entry) = self.page_of(snapshot, path).await?;
        let entry = entry.map(|entry| (entry.kind, entry.modified_ns));
        let Some(number) = number else {
            return Ok((None, entry));
        };
        let object: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT object FROM run_pages WHERE run_id = ? AND page = ?")
                .bind(snapshot)
                .bind(number)
                .fetch_optional(&self.db.pool)
                .await?;
        let object = object.ok_or(StoreError::NoSnapshot(snapshot))?;
        Ok((Some(object_name(object)?), entry))
    }
}
