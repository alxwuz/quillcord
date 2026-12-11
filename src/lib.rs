// shortcut: backend features the UI wires up in later phases look unused until then; remove after phase 5.
#![allow(dead_code)]

pub mod app;
pub mod config;
pub mod discord;
pub mod error;
pub mod gui;
mod klipy;
pub mod logging;
mod support;
mod translation;

pub use app::App;
pub use discord::{AppEvent, DiscordClient};
pub use error::{AppError, Result};
pub(crate) use support::url_policy;
pub use support::{paths, token_store, version_check};
