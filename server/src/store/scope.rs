//! Which backups somebody may see at all.

use super::{Store, StoreError};
use crate::person::{in_scope, Person};

impl Store {
    /// A backup of a device that is not in the scope is no backup, as one that does not exist. For
    /// the admin whatever reads it says so itself.
    pub async fn visible(&self, who: Person, snapshot: i64) -> Result<(), StoreError> {
        if who == Person::Admin {
            return Ok(());
        }
        let visible: bool = sqlx::query_scalar(concat!(
            "SELECT EXISTS (SELECT 1 FROM runs WHERE id = ?1 AND has_snapshot = 1 AND ",
            in_scope!("device_id", "?2"),
            ")"
        ))
        .bind(snapshot)
        .bind(who.member_id())
        .fetch_one(&self.db.pool)
        .await?;
        visible
            .then_some(())
            .ok_or(StoreError::NoSnapshot(snapshot))
    }

    /// The same for a device.
    pub(super) async fn visible_device(&self, who: Person, device: i64) -> Result<(), StoreError> {
        let visible: bool = sqlx::query_scalar(concat!(
            "SELECT EXISTS (SELECT 1 FROM devices WHERE id = ?1 AND ",
            in_scope!("id", "?2"),
            ")"
        ))
        .bind(device)
        .bind(who.member_id())
        .fetch_one(&self.db.pool)
        .await?;
        visible.then_some(()).ok_or(StoreError::NotListed)
    }
}
