//! Whether the store could take a backup right now, for the heartbeat ([`crate::heartbeat`]).

use std::fs;

use super::error::{folder_error, StoreError};
use super::objects::TEMPORARY;
use super::turns::blocking;
use super::{files, ObjectError, Store, CHUNKS, DATABASE_FILE};

impl Store {
    /// Goes the way of a backup in small: room on the disk, a file that is written, synced, renamed
    /// and deleted beside the chunks, and a write to the database that reaches the disk and changes
    /// nothing. Reads no chunk: finding damage is the work of the check.
    pub async fn prove_working(&self) -> Result<(), StoreError> {
        let (chunks, pages) = (self.chunks.clone(), self.pages.clone());
        let (data, reserve) = (self.data.clone(), self.backup_reserve());
        blocking(move || {
            // SQLite goes on with a file that somebody deleted, and the next start finds none.
            let database = data.join(DATABASE_FILE);
            if !fs::exists(&database).map_err(folder_error(&data))? {
                return Err(StoreError::DatabaseLost(database));
            }
            if !pages.is_there() {
                return Err(folder_error(&data)(std::io::ErrorKind::NotFound.into()));
            }
            let free = chunks.free_bytes().map_err(ObjectError::Io)?;
            if free < reserve || !files::has_room_for_files(&data).map_err(ObjectError::Io)? {
                return Err(ObjectError::Full(reserve).into());
            }
            let mut random = [0; 16];
            getrandom::fill(&mut random).map_err(|_| ObjectError::Random)?;
            // Named like what a crash leaves half written, so the next start clears them away.
            let number = u128::from_be_bytes(random);
            let place = |number: u128| {
                let folder = data.join(CHUNKS).join(TEMPORARY);
                folder.join(format!("{number:032x}"))
            };
            let written = place(!number);
            files::write_durably(&place(number), &written, &random)
                .and_then(|()| fs::remove_file(&written))
                .map_err(|error| match files::is_full(&error) {
                    true => ObjectError::NoSpace,
                    false => ObjectError::Io(error),
                })?;
            Ok(())
        })
        .await?;
        let known = sqlx::query("UPDATE meta SET value = value WHERE key = 'key_id' AND value = ?")
            .bind(self.key.id().to_vec())
            .execute(&self.db.pool)
            .await?;
        match known.rows_affected() {
            0 => Err(StoreError::DatabaseLost(self.data.join(DATABASE_FILE))),
            _ => Ok(()),
        }
    }
}
