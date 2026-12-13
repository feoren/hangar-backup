//! Hangar Backup server. So far it answers its health check, serves the web interface and has its
//! encrypted store ([`store`]), which no route uses yet; the order of work is in
//! `docs/wiki/pages/decisions/0002-roadmap.md`.

pub mod http;
pub mod store;
mod web;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
