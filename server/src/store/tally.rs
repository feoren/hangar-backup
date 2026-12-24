//! What the devices with a limit have on the disk that no backup of theirs names: what their runs
//! wrote, listed or count on. A run may count on what another one sent that is over by now, so its
//! own bytes alone would say too little, and a device could keep more than its limit that way.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::adopt::Loose;
use super::held::Held;
use super::runs::PageInUse;
use super::usage::charged;
use super::{RunOf, Store, StoreError};

/// Filled by a sweep: first by the lists, then by the files it comes by.
#[derive(Default)]
pub(super) struct Tally(HashMap<i64, Device>);

#[derive(Default)]
struct Device {
    /// What its backups name; that is measured on its own.
    backups: HashSet<u128>,
    /// What only a run lists, with that run.
    listed: HashMap<u128, i64>,
    /// The bytes on the disk that count for each run.
    left: BTreeMap<i64, u64>,
}

impl Tally {
    /// For these devices, as far as they have a run whose bytes count.
    pub(super) fn new(limited: &[i64], running: &[RunOf], pages: &[PageInUse]) -> Self {
        let runs = running.iter().map(|of| of.device);
        let lists = pages.iter().filter(|page| !page.is_backup);
        let devices = runs.chain(lists.map(|page| page.device));
        let devices = devices.filter(|device| limited.contains(device));
        Self(
            devices
                .map(|device| (device, Device::default()))
                .collect::<HashMap<_, _>>(),
        )
    }

    pub(super) fn list(&mut self, page: &PageInUse, chunks: impl Iterator<Item = u128>) {
        let Some(device) = self.0.get_mut(&page.device) else {
            return;
        };
        let names = chunks.chain([page.object.short()]);
        match page.is_backup {
            true => device.backups.extend(names),
            false => names.for_each(|name| {
                device.listed.entry(name).or_insert(page.run);
            }),
        }
    }

    /// A file that is there, before it is decided whether it goes: what nobody holds in that moment
    /// goes, or is another device's.
    pub(super) fn see(&mut self, name: u128, held: &Held, bytes: impl Fn() -> u64) {
        for (id, device) in &mut self.0 {
            if device.backups.contains(&name) {
                continue;
            }
            let run = device.listed.get(&name).copied();
            if let Some(run) = run.or_else(|| held.holder(*id, name)) {
                *device.left.entry(run).or_default() += charged(bytes());
            }
        }
    }

    fn left(self) -> impl Iterator<Item = (i64, BTreeMap<i64, u64>)> {
        let left = self.0.into_iter().map(|(id, device)| (id, device.left));
        left.filter(|(_, left)| !left.is_empty())
    }
}

impl Store {
    pub(super) async fn limited_devices(&self) -> Result<Vec<i64>, StoreError> {
        Ok(
            sqlx::query_scalar("SELECT id FROM devices WHERE quota_bytes IS NOT NULL")
                .fetch_all(&self.db.pool)
                .await?,
        )
    }

    /// After a whole sweep: the deleted snapshots have given their space back, and what these runs
    /// left behind is gone, but for what the runs of the tally still have of it. That counts for
    /// them from now on.
    pub(super) async fn note_swept(
        &self,
        snapshots: &[i64],
        loose: &Loose,
        tally: Tally,
    ) -> Result<(), StoreError> {
        let mut tx = self.db.pool.begin_with("BEGIN IMMEDIATE").await?;
        for snapshot in snapshots {
            sqlx::query("UPDATE gone_snapshots SET swept = 1 WHERE run_id = ?")
                .bind(snapshot)
                .execute(&mut *tx)
                .await?;
        }
        for run in &loose.0 {
            sqlx::query("DELETE FROM fresh_bytes WHERE run_id = ?")
                .bind(run)
                .execute(&mut *tx)
                .await?;
        }
        for (device, left) in tally.left() {
            let rows: Vec<(i64, i64)> = sqlx::query_as(
                "SELECT id, COALESCE(bytes, 0) FROM runs LEFT JOIN fresh_bytes ON run_id = id
                 WHERE runs.device_id = ?1 AND has_snapshot = 0
                   AND (state = 'running' OR bytes IS NOT NULL
                        OR EXISTS (SELECT 1 FROM run_pages WHERE run_id = id))",
            )
            .bind(device)
            .fetch_all(&mut *tx)
            .await?;
            for (run, bytes) in lacking(&rows, &left) {
                sqlx::query(
                    "INSERT INTO fresh_bytes (run_id, device_id, bytes) VALUES (?, ?, ?)
                     ON CONFLICT (run_id) DO UPDATE SET bytes = bytes + excluded.bytes",
                )
                .bind(run)
                .bind(device)
                .bind(bytes)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }
}

/// What has to be added to the noted bytes of each run (`rows`) so that all of them together come to
/// what is there. One that wrote something counts it already, whoever else uses it by now.
fn lacking(rows: &[(i64, i64)], left: &BTreeMap<i64, u64>) -> Vec<(i64, i64)> {
    let of = |run| i64::try_from(left.get(&run).copied().unwrap_or(0)).unwrap_or(i64::MAX);
    let noted: i64 = rows.iter().map(|(_, bytes)| *bytes).sum();
    let there: i64 = rows.iter().map(|(run, _)| of(*run)).sum();
    let mut missing = there - noted;
    let mut added = Vec::new();
    for (run, bytes) in rows {
        let more = (of(*run) - bytes).min(missing);
        if more > 0 {
            missing -= more;
            added.push((*run, more));
        }
    }
    added
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_no_run_has_counted_is_added() {
        let left = |of: &[(i64, u64)]| of.iter().copied().collect::<BTreeMap<_, _>>();
        assert_eq!(lacking(&[(1, 0)], &left(&[(1, 5)])), [(1, 5)]);
        assert_eq!(lacking(&[(1, 5)], &left(&[(1, 5)])), []);
        // Run 1 sent what run 2 listed first.
        assert_eq!(lacking(&[(1, 9), (2, 0)], &left(&[(2, 9)])), []);
        assert_eq!(lacking(&[(1, 9), (2, 0)], &left(&[(2, 12)])), [(2, 3)]);
        // Of a run that is a backup by now, or gone.
        assert_eq!(lacking(&[(1, 0)], &left(&[(7, 9)])), []);
    }
}
