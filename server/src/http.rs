//! The routes of `docs/http-api.md`.

use axum::routing::get;
use axum::{Json, Router};
use hangar_backup_protocol::PROTOCOL_VERSION;
use serde::{Deserialize, Serialize};

use crate::{web, VERSION};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    pub version: String,
    pub protocol_version: u32,
}

pub fn router() -> Router {
    Router::new()
        .route("/api/v1/health", get(health))
        .fallback(web::serve)
}

async fn health() -> Json<Health> {
    Json(Health {
        version: VERSION.to_owned(),
        protocol_version: PROTOCOL_VERSION,
    })
}

#[cfg(test)]
mod tests {
    use axum::body::{to_bytes, Body};
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt as _;

    use super::*;

    async fn get(path: &str) -> (StatusCode, Vec<u8>) {
        let request = Request::get(path).body(Body::empty()).unwrap();
        let response = router().oneshot(request).await.unwrap();
        let status = response.status();
        (
            status,
            to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap()
                .to_vec(),
        )
    }

    #[tokio::test]
    async fn health_names_version_and_protocol() {
        let (status, body) = get("/api/v1/health").await;
        assert_eq!(status, StatusCode::OK);
        let health: Health = serde_json::from_slice(&body).unwrap();
        assert_eq!(health.version, VERSION);
        assert_eq!(health.protocol_version, PROTOCOL_VERSION);
    }

    #[tokio::test]
    async fn unknown_api_routes_are_not_answered_with_the_page() {
        for path in ["/api/v1/nope", "/agent/v1/nope", "/assets/nope.js"] {
            assert_eq!(get(path).await.0, StatusCode::NOT_FOUND, "{path}");
        }
    }
}
