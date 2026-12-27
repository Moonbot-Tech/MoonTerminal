//! MoonTerminal backend core — the UI-agnostic core of the terminal.
//!
//! Contains everything independent of the rendering engine (GPUI/DX11): the data stream
//! from the Moonbot core, multiple-core support and market-data deduplication, configuration
//! with secrets, the local reports database, and domain types. It communicates with the UI
//! through `feed::FeedMsg` (core → UI) and `feed::CoreCmd` (UI → core); the UI never calls
//! the transport (moonproto) directly.
//!
//! Used by the `moonterminal` GPUI shell (which depends on the core, not vice versa). The old
//! `moon-terminal` egui shell has been removed.

pub mod account;
pub mod ai_clients;
pub mod alert_blob;
pub mod applog;
pub mod arb_coverage;
pub mod automation;
mod backup_store;
pub mod backups;
pub mod candles_5m_diag;
pub mod coin_naming;
pub mod config;
pub mod core_move;
pub mod crowd;
pub mod data;
pub mod db;
pub mod detect_diag;
pub mod diagnostics;
pub mod disk_reserve;
pub mod feed;
pub mod figures;
pub mod fixture;
pub mod hl_diag;
pub mod local_core;
pub mod market;
pub mod metrics;
pub mod moonbot_windows;
pub mod order_diag;
pub mod palette;
pub mod problem_report;
pub mod session;
pub mod settings_diag;
pub mod station_api;
pub mod strat_db;
/// Strategy-name matching shared by report readers and the Strategies window.
pub mod strategy_query {
    pub use moon_report_model::strategy_query::*;
}
pub mod symbol;
pub mod telegram;
pub mod update;
pub mod util;
pub mod venue;
