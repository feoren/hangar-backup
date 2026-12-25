//! An answer that takes long: whether whoever asked for it may still have it. Somebody who signed
//! out, was locked or lost the device meanwhile gets no more of it, nor whoever came by a link that
//! was taken back.

use std::future::Future;

use crate::admin::{AdminError, Session};
use crate::app::App;
use crate::clock::now_ms;
use crate::store::StoreError;

/// Who reads, and by what right.
pub trait Continues: Copy + Send + 'static {
    /// Asked before each piece. What the client took too slowly was read before that: at most the
    /// few pieces read ahead.
    fn go_on(self, app: &App) -> impl Future<Output = Result<(), StoreError>> + Send;
}

/// Somebody who is signed in reads a backup.
#[derive(Clone, Copy)]
pub struct Reading {
    pub session: Session,
    pub snapshot: i64,
}

impl Continues for Reading {
    async fn go_on(self, app: &App) -> Result<(), StoreError> {
        match app.admin.still(self.session, now_ms()).await {
            Ok(()) => {}
            Err(AdminError::Database(error)) => return Err(error.into()),
            Err(_) => return Err(StoreError::Withdrawn),
        }
        match app
            .store
            .visible(self.session.person(), self.snapshot)
            .await
        {
            Err(StoreError::NoSnapshot(_)) => Err(StoreError::Withdrawn),
            answer => answer,
        }
    }
}
