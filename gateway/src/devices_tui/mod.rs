//! `rd-mcp-devices`: manage the device store without touching the gateway's HTTP or MCP API.
//!
//! - No subcommand: a terminal UI (list, add, edit, delete). The password is typed blind and
//!   never shown.
//! - `list`, `add`, `remove`, `path`: non-interactive, for scripts and tests. None of them ever
//!   prints a password; `add` reads it from stdin.
//!
//! All logic lives here (unit-tested without a terminal); `src/bin/rd-mcp-devices.rs` only owns
//! the terminal setup and teardown.

pub mod cli;
pub mod form;
pub mod ui;
