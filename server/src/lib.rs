//! Hangar Backup server. So far it answers its health check and serves the web interface; the
//! order of work is in `docs/wiki/pages/decisions/0002-roadmap.md`.

pub mod http;
mod web;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
