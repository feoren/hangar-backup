//! `/api/v1/share`: whoever has a link to a file. There is no cookie, only the token in the body, so
//! another website can do nothing in anybody's name; and a form cannot send `x-hangar-backup`.

use std::sync::Arc;

use axum::extract::rejection::FormRejection;
use axum::extract::{Form, State};
use axum::response::Response;
use axum::routing::post;
use axum::{Json, Router};
use hangar_backup_protocol::share::{ShareTokenRequest, SharedFile};
use hangar_backup_protocol::EntryKind;
use zeroize::Zeroizing;

use super::download::{self, BUSY_SECONDS, PATIENCE};
use super::error::{ApiError, ApiResult};
use super::reading::Continues;
use super::{Body, Client};
use crate::app::App;
use crate::attempts::Guesser;
use crate::clock::now_ms;
use crate::person::Person;
use crate::shares::{OpenShare, ShareError};
use crate::store::StoreError;

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/", post(look))
        .route("/download", post(load))
}

/// A right token always gets through, whoever guesses from the same address. 256 random bits cannot be
/// guessed at any pace; the count of the wrong ones tells a guesser to stop.
async fn opened(app: &App, client: Client, token: String) -> ApiResult<OpenShare> {
    let token = Zeroizing::new(token);
    let opened = app.shares.open(&token, now_ms()).await;
    if let Err(ShareError::Gone) = opened {
        app.share_attempts
            .begin(Guesser::Address(client.0), now_ms())
            .map_err(ApiError::too_many_attempts)?;
    }
    Ok(opened?)
}

async fn look(
    State(app): State<Arc<App>>,
    client: Client,
    Body(request): Body<ShareTokenRequest>,
) -> ApiResult<Json<SharedFile>> {
    Ok(Json(opened(&app, client, request.token).await?.told()))
}

/// A download through a share, asked before each piece.
#[derive(Clone, Copy)]
struct ThroughShare(i64);

impl Continues for ThroughShare {
    async fn go_on(self, app: &App) -> Result<(), StoreError> {
        match app.shares.is_valid(self.0, now_ms()).await? {
            true => Ok(()),
            false => Err(StoreError::Withdrawn),
        }
    }
}

/// What a stranger hears when the backup cannot give the file. The log says when it is damaged.
fn gone(error: StoreError) -> ApiError {
    match error {
        StoreError::NoSnapshot(_) | StoreError::NotListed | StoreError::PagesMissing(_) => {
            ShareError::Gone.into()
        }
        error if error.is_unreadable() => {
            eprintln!("error: a shared file cannot be read: {error}");
            ShareError::Gone.into()
        }
        error => error.into(),
    }
}

/// The file. It counts once its first piece is read, right before the answer begins: a refusal uses
/// nothing up, and a browser that goes away in the middle has used its download.
async fn load(
    State(app): State<Arc<App>>,
    client: Client,
    form: Result<Form<ShareTokenRequest>, FormRejection>,
) -> ApiResult<Response> {
    let share = opened(&app, client, form?.0.token).await?;
    // Room of their own, a part of it for each share, so one of them keeps no other out.
    let busy = || ApiError::busy(BUSY_SECONDS);
    let who = Person::Member(share.id);
    let slot = app.share_downloads.take(who, 1, PATIENCE).await;
    let slot = slot.ok_or_else(busy)?;
    let listed = app.share_lists.take(who, 1, PATIENCE).await;
    let listed = listed.ok_or_else(busy)?;
    // For the admin, who shared it.
    let entry = app.store.entry(Person::Admin, share.snapshot, &share.path);
    let EntryKind::File { size, chunks } = entry.await.map_err(gone)?.kind else {
        return Err(ShareError::Gone.into());
    };
    let units = download::units(&app.share_room, &chunks, 0);
    let room = app.share_room.take(who, units, PATIENCE).await;
    let place = room.ok_or_else(busy)?.and(slot);
    drop(listed);
    let through = ThroughShare(share.id);
    let mut response = download::stream(app.clone(), through, size, chunks, place)
        .await
        .map_err(gone)?;
    // Dropped with what was read when nothing is left by now.
    app.shares.count(share.id, now_ms()).await?;
    app.activity
        .share_used(share.id, share.snapshot, now_ms())
        .await;
    download::set_headers(&mut response, &share.path);
    Ok(response)
}
