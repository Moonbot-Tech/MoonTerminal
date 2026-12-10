//! The Telegram bot and its Mini App, over whichever process runs them.
//!
//! The transport — polling the Bot API, parsing commands, the Mini App's HTTP server, the tunnel —
//! is `moon_core::telegram` and stays there. This crate is what the transport hands work to: the
//! chat reports, the navigation and labels in the user's language, the Mini App's routes, pairing
//! and the service's lifecycle. Two hosts run it, the desktop terminal and the station, each
//! through [`TgHost`]; nothing here knows which.
//!
//! Translations are the terminal's own `locales/<lang>/*.yml` files, read by this crate's `i18n`
//! module: the same files, one locale per process (`rust_i18n` keeps one current locale per crate).

mod i18n;
pub(crate) use i18n::_rust_i18n_t;
pub use i18n::{
    _rust_i18n_available_locales, _rust_i18n_backend, _rust_i18n_extend,
    _rust_i18n_lookup_fallback, _rust_i18n_translate, _rust_i18n_try_translate,
};

mod control;
mod deal_chart;
mod dispatch;
mod host;
mod html;
mod labels;
mod menu;
mod mini_app;
pub(crate) mod notify;
mod preview;
mod report;
mod state;
mod station_status;
mod units;
// The terminal's own helper, compiled into this crate's test binary too: `rust_i18n` keeps one
// locale per process, and each test binary is its own process with its own lock.
#[cfg(test)]
#[path = "../../moon-ui-gpui/src/test_locale.rs"]
mod test_locale;

pub use dispatch::{drain_work, issue_pairing, reconcile, reset_pairing, tick};
pub use host::{CandleCacheOpener, Finish, HostKind, Job, ReportRevision, TgHost};
pub use labels::{station_owner_navigation, status_text};
pub use mini_app::{check_notify_rows, notify_rows, save_notify_rows};
/// The stop desk a host lends the Mini App's chart orders (`TgHost::stop_desk`), re-exported so a
/// host names it without depending on `moon-app` itself.
pub use moon_app::manual_trading::StopDesk;
pub use preview::{
    PreviewLine, PreviewRow, PreviewRowKind, PreviewTable, Span, Tone, preview_card, preview_report,
};

/// How long a closed trade waits for its dollar value when a chat's threshold needs one, in
/// minutes; the terminal's notification editor says so.
pub const TRADE_HOLD_MINUTES: i64 = notify::trades::HOLD_SECS / 60;
pub use state::TelegramState;
pub use station_status::{
    ReleaseCheck, ReleaseFailure, Section, StatusFacts, UpdateRefusal, linux_auto_text,
    linux_event_text, linux_line, station_status_reply, station_status_text,
};
pub use units::size_text;

/// Initialize this crate's dictionary once on a joined thread with an 8 MiB stack.
///
/// The eight-locale dictionary outgrows a default spawned thread's stack, so the initializing
/// lookups run on this larger stack rather than the caller's. Concurrent calls wait for
/// initialization; after it succeeds, later calls reuse the completed `Once`.
///
/// Hosts call this at startup, and the crate-local [`t`] macro calls it before every lookup.
/// A successful return means every per-language dictionary is ready, including when the first
/// wrapped lookup is reached deep inside a request.
///
/// The initializing lookups use `rust_i18n::t!` directly to avoid recursively entering [`t`].
///
/// # Panics
///
/// Panics if the thread cannot be spawned, a lookup panics, or an earlier initialization
/// attempt poisoned the `Once`.
pub fn warm_locales() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(|| {
                for language in moon_core::config::Language::ALL {
                    let _ = rust_i18n::t!("common.loading", locale = language.code());
                }
            })
            .expect("locale dictionary thread")
            .join()
            .expect("locale dictionary");
    });
}

/// Look up a key in this crate's dictionary.
///
/// Calls [`warm_locales`] before forwarding all arguments unchanged to `rust_i18n::t!`, so
/// a lookup on a small caller stack uses an initialized dictionary. Available only inside
/// this crate; initialization panics are described by [`warm_locales`].
macro_rules! t {
    ($($all:tt)*) => {{
        $crate::warm_locales();
        rust_i18n::t!($($all)*)
    }};
}
pub(crate) use t;

/// Answer in `language` from now on.
///
/// The locale is one per process for every crate's `i18n!`, so a host with a dictionary of its
/// own (the terminal) sets it there instead; this is for a host that has none (the station).
pub fn set_locale(language: moon_core::config::Language) {
    rust_i18n::set_locale(language.code());
}
