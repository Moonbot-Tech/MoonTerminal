//! Static UI contract for `moon-ui-gpui`.
//!
//! `moon-ui-contract` declares this file as the root of one integration test target.
//! It reads the binary crate's sources without building the executable.
//!
//! Add a new invariant to the module that owns its surface, and reach for [`support`] rather
//! than re-reading a source file by hand.

/// Keep manifest-relative paths anchored at the UI crate throughout this module tree,
/// including new contracts that use the same idiom as their neighbours.
macro_rules! env {
    ("CARGO_MANIFEST_DIR" $(, $message:literal)? $(,)?) => {
        $crate::support::ui_manifest_dir()
    };
    ($($args:tt)*) => {
        std::env!($($args)*)
    };
}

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
