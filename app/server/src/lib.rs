//! The headless target shares domain rules and migrations, without Tauri.
#[cfg(unix)]
pub mod admin;
pub mod api;
pub mod approved;
pub mod db;
pub use workbench_core::{domain, records};
pub mod mcp;
pub mod store;
mod tool_tx;
