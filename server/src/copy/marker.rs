//! Whose copy it is.

use std::time::Duration;

use hangar_backup_protocol::watch::CopyError;
use serde::{Deserialize, Serialize};

use super::failure::Failure;
use super::place::Place;
use super::{CopyingError, SecondCopy};
use crate::outgoing::Outgoing;
use crate::store::{SealError, Store};

const MARKER_FORMAT: u32 = 1;
/// An attempt that finds no marker is over soon; a copy that goes on is not.
const TURN_WAIT: Duration = Duration::from_secs(10);

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Marker {
    pub(super) format: u32,
    /// Of the key the copy opens with.
    pub(super) key_id: String,
    /// Drawn when the place was prepared or taken over.
    pub(super) copy_id: String,
    /// The only server that writes and deletes there. Another one with the same key can be one that
    /// still runs, or this one before its database was made anew.
    #[serde(default)]
    pub(super) server_id: String,
    /// Drawn anew at the beginning of every round.
    #[serde(default)]
    pub(super) round_id: String,
}

fn random_id() -> Result<String, SealError> {
    let mut id = [0; 16];
    getrandom::fill(&mut id).map_err(|_| SealError::Random)?;
    Ok(format!("{:032x}", u128::from_be_bytes(id)))
}

/// Whose copy it is.
#[derive(Debug, Clone, Copy)]
pub(super) enum Owner {
    Us,
    /// The key fits: the admin can have it taken over. Also a clone of this one.
    OtherServer,
    /// Or no marker this version can read.
    OtherKey,
}

impl SecondCopy {
    /// Makes an empty place the one of the copy, or takes over the copy of another server with the
    /// same key. One that is ours already stays as it is.
    pub async fn prepare(&self, store: &Store, out: &Outgoing) -> Result<(), CopyingError> {
        let settings = self.stored().await?;
        let place = self.place(&settings, store, out);
        let place = place.map_err(CopyingError::Place)?;
        let place = place.ok_or(CopyingError::Target("there is none"))?;
        {
            let turn = tokio::time::timeout(TURN_WAIT, self.turn.lock()).await;
            let _turn = turn.map_err(|_| CopyingError::Running)?;
            let marker = place.marker().await.map_err(CopyingError::Place)?;
            let owner = match &marker {
                Some(marker) => Some(self.owner(marker).await?),
                None => None,
            };
            match owner {
                Some(Owner::Us) => {}
                Some(Owner::OtherKey) => return Err(CopyingError::Foreign),
                None if place.is_taken().await.map_err(CopyingError::Place)? => {
                    return Err(CopyingError::Foreign);
                }
                None | Some(Owner::OtherServer) => {
                    // Always a new `copy_id`: what the tables say of the copy may be from before
                    // another server wrote there.
                    let marker = Marker {
                        format: MARKER_FORMAT,
                        key_id: self.key_id.clone(),
                        copy_id: random_id()?,
                        server_id: self.server_id().await?,
                        round_id: random_id()?,
                    };
                    // Before the marker: one that is there and not known would be another's.
                    sqlx::query("INSERT INTO copy_rounds (copy_id, round_id) VALUES (?, ?)")
                        .bind(&marker.copy_id)
                        .bind(&marker.round_id)
                        .execute(&self.pool)
                        .await?;
                    let ready = async {
                        place.make_ready().await?;
                        place.put_marker(&marker).await
                    };
                    ready.await.map_err(CopyingError::Place)?;
                    if owner.is_some() {
                        println!("this server took over the second copy of another one");
                    }
                }
            }
            sqlx::query("UPDATE copy_state SET error = NULL, error_since_ms = NULL")
                .execute(&self.pool)
                .await?;
        }
        self.try_soon();
        Ok(())
    }

    /// Drawn the first time.
    async fn server_id(&self) -> Result<String, CopyingError> {
        let id = sqlx::query_scalar(
            "UPDATE copy_state SET server_id = COALESCE(server_id, ?) RETURNING server_id",
        )
        .bind(random_id()?)
        .fetch_one(&self.pool)
        .await?;
        Ok(id)
    }

    pub(super) async fn owner(&self, marker: &Marker) -> Result<Owner, sqlx::Error> {
        if marker.format != MARKER_FORMAT || marker.key_id != self.key_id {
            return Ok(Owner::OtherKey);
        }
        let ours: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM copy_state WHERE server_id = ?1)
                AND EXISTS (SELECT 1 FROM copy_rounds
                            WHERE copy_id = ?2 AND ?3 IN (round_id, next_id))",
        )
        .bind(&marker.server_id)
        .bind(&marker.copy_id)
        .bind(&marker.round_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(match ours {
            true => Owner::Us,
            false => Owner::OtherServer,
        })
    }

    /// Puts a new number into the marker, which is ours. Wherever this ends, the one that is there
    /// is known.
    pub(super) async fn begin_round(
        &self,
        place: &Place,
        mut marker: Marker,
    ) -> Result<(), Failure> {
        let next =
            random_id().map_err(|error| Failure::new(CopyError::Failed, error.to_string()))?;
        sqlx::query("UPDATE copy_rounds SET round_id = ?, next_id = ? WHERE copy_id = ?")
            .bind(&marker.round_id)
            .bind(&next)
            .bind(&marker.copy_id)
            .execute(&self.pool)
            .await?;
        marker.round_id = next;
        place.put_marker(&marker).await?;
        sqlx::query("UPDATE copy_rounds SET round_id = next_id, next_id = NULL WHERE copy_id = ?")
            .bind(&marker.copy_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
