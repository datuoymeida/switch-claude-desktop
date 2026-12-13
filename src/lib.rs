//! Switch between Claude accounts in the Claude Desktop app without logging out.
//!
//! - [`switcher`] holds the operations (save, switch, add, rename, remove).
//! - [`session`], [`config_json`] and [`cookies`] know how Claude Desktop stores a login.
//! - [`claude_app`] quits and launches the app; [`paths`] finds its data directory.
//! - [`store`] is this tool's own list of saved accounts.
//! - [`install`] puts the app into Applications on macOS when it runs from elsewhere.
//! - [`update`] replaces the app with the latest GitHub release when asked to.
//! - `ui` is the window; it is only built with the `gui` feature, which is on by default.

pub mod claude_app;
pub mod config_json;
pub mod cookies;
pub mod fsutil;
pub mod install;
pub mod paths;
pub mod session;
pub mod store;
pub mod switcher;
#[cfg(feature = "gui")]
pub mod ui;
pub mod update;
