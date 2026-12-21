//! Static UI contract for `moon-ui-gpui`.
//!
//! The crate is a BINARY with no `[lib]`, so an integration test cannot import anything from
//! it and can only execute the built exe. These invariants are therefore checked by reading
//! the sources as text — a workaround for that limitation, not a style choice.
//!
//! ONE test target — `theme_contract`, the name every reference to these invariants uses —
//! split by SUBJECT across the modules below. The directory form is what makes that possible:
//! cargo takes `tests/<dir>/main.rs` as a single integration test, while a loose `tests/*.rs`
//! would become a target of its own and lose the shared helpers.
//!
//! Add a new invariant to the module that owns its surface, and reach for [`support`] rather
//! than re-reading a source file by hand.

mod support;

mod locales;

mod analytics;
mod chart;
mod core_pick;
mod core_status;
mod detects;
mod dock_chrome;
mod fonts;
mod log;
mod mini_app;
mod naming;
mod platform_dependencies;
mod report;
mod screener;
mod settings_collapse;
mod settings_preview;
mod shared_config;
mod shell;
mod shot;
mod size_system;
mod startup;
mod strategies;
mod telegram_core;
mod theme;
mod theme_selector;
mod translations;
mod tuner;
mod update;
mod windowing;
mod workspace;
