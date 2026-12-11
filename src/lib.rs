// Concord's backend exposes far more than the phase-1 UI uses yet (voice,
// threads, forums, member lists...). Later phases pick these back up, and the
// backend files stay untouched to keep upstream merges clean.
#![allow(dead_code, unused_imports)]

pub mod app;
pub mod config;
pub mod discord;
pub mod error;
mod klipy;
pub mod logging;
mod support;
pub mod ui;

pub use discord::{AppEvent, DiscordClient};
pub use error::{AppError, Result};
pub(crate) use support::url_policy;
pub use support::{paths, token_store, version_check};
