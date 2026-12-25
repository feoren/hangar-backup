//! Hangar Backup server: the admin and the members sign in ([`admin`], [`members`]), devices connect with an invite
//! ([`devices`]), back up what their jobs say ([`jobs`]) into the encrypted store ([`store`]) and
//! restore from it ([`commands`], [`restores`]). The order of work is in
//! `docs/wiki/pages/decisions/0002-roadmap.md`.

pub mod activity;
pub mod admin;
pub mod agents;
pub mod app;
mod archive;
mod attempts;
pub mod browsers;
pub mod check;
mod clock;
pub mod commands;
pub mod config;
pub mod confirmed;
pub mod copy;
pub mod devices;
pub mod drill;
pub mod exports;
pub mod heartbeat;
pub mod http;
pub mod image_files;
pub mod jobs;
mod limits;
pub mod measure;
pub mod members;
mod names;
pub mod notices;
pub mod outgoing;
mod pace;
pub mod passkeys;
mod passwords;
pub mod person;
mod pixels;
mod preview;
pub mod proxies;
pub mod rescue;
pub mod restores;
pub mod room;
pub mod second_factor;
mod secret;
pub mod serve;
pub mod server_update;
pub mod shares;
pub mod store;
mod tickets;
pub mod tls;
mod web;
mod webauthn;

#[cfg(test)]
#[path = "../tests/common/place.rs"]
mod place;

pub use hangar_backup_protocol::VERSION;
mod wrong_codes;
