//! Hangar Backup server. So far the admin signs in, devices connect with an invite ([`admin`],
//! [`devices`]), and there is the encrypted store ([`store`]), which no route uses yet; the order
//! of work is in
//! `docs/wiki/pages/decisions/0002-roadmap.md`.

pub mod admin;
pub mod app;
mod attempts;
mod clock;
pub mod config;
pub mod devices;
pub mod http;
pub mod jobs;
mod limits;
mod names;
mod secret;
pub mod serve;
pub mod store;
pub mod tls;
mod web;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
