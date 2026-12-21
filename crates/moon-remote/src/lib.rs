//! moon-remote: prepares a Linux server for the station over SSH, from the terminal's machine,
//! and installs MoonBot cores on Linux servers: moved ones (`core_move`) and fresh ones set up
//! through the core's own command line (`core_new`).
//!
//! The mechanics of `docs-internal/STATION.md` §4.6 and §5.1, without the UI yet: the `moon-remote`
//! binary drives them from a command line; the terminal's "Server" page will call the same
//! functions. The server-side half is the scripts under `remote/` — POSIX shell, and one Python
//! script for a Vultr server's static address (`vultr_ipv4`) — carried inside this crate so the
//! binary that runs a setup is the one whose scripts run on the server.

pub mod app_key;
pub mod core_cmds;
pub mod core_move;
pub mod core_new;
pub mod egress;
pub mod error;
pub mod hosts;
pub mod key_only;
pub mod keys;
pub mod progress;
pub mod release;
pub mod script;
pub mod setup;
pub mod ssh;
pub mod station;
pub mod vultr_ipv4;
