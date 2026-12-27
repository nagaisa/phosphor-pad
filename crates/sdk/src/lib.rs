//! Write Phosphor plugins in Rust.
//!
//! A plugin is a program that talks to Phosphor over stdin and stdout, one JSON object per line
//! (docs/PLUGINS.md has the protocol). This crate does the talking: a plugin only describes its
//! actions and what they do.
//!
//! ```no_run
//! use phosphor_sdk::{json, Action};
//!
//! fn main() {
//!     phosphor_sdk::run(|_api| {
//!         vec![Action::new("hello", "Say Hello").icon("i:message").desc("Shows a greeting.")
//!             .fields(json!([{"key": "name", "label": "Name", "type": "text", "default": "world"}]))
//!             .on_press(|ctx| async move {
//!                 ctx.toast(&format!("Hello {}", ctx.str("name")), "info");
//!                 Ok(())
//!             })]
//!     });
//! }
//! ```

mod action;
pub mod alerts;
mod api;
mod helpers;
mod runtime;
mod storage;

pub use action::{Action, Ctx, Device};
pub use api::{Fetched, Follow, PluginApi, RouteResponse, Status};
pub use helpers::{helper, now_secs, num, open_on_computer, run_cmd, spawn_detached, uid};
pub use runtime::run;
pub use storage::Storage;

pub use anyhow;
pub use serde_json::{json, Value};
