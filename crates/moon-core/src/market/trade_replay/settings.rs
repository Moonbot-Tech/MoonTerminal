//! The live `[trade_replay]` settings of `storage.toml`: read once from the file on first use,
//! then from process-wide cells the Storage tab moves.
//!
//! One place for both because they are read from different threads — the replay worker, the
//! tuner's fetch job, the coordination tick — and none of them may open the file: a setting
//! the tab just flipped must be what the next request is built with.

use std::sync::{LazyLock, OnceLock};

use moon_market_record::settings::LiveWindow;

use crate::station_api::TapeWindow;

/// One live handle for both recorders and the application settings controls.
pub(in crate::market) fn live_window() -> &'static LiveWindow {
    static WINDOW: LazyLock<LiveWindow> = LazyLock::new(|| {
        LiveWindow::new(
            crate::config::storage::DEFAULT_TRADE_MARGIN_S,
            crate::db::tuner::ticks::tail::DEFAULT_MIN_TAIL_S,
            crate::config::storage::DEFAULT_LONG_POSITION_MIN,
            crate::station_api::DEFAULT_MAX_AGE_DAYS,
            crate::market::tape_recorder::catchup::window_changed,
        )
    });
    &WINDOW
}

/// Load the two storage settings before the first replay read or edit.
pub(in crate::market) fn window_settings() -> &'static LiveWindow {
    static INIT: OnceLock<()> = OnceLock::new();
    let window = live_window();
    INIT.get_or_init(|| {
        let cfg = crate::config::storage::load();
        window.initialize_replay(
            cfg.trade_replay.margin_s,
            cfg.trade_replay.long_position_min,
        );
        // Once per launch, so a file migrated from `margin_min` shows what it was read as.
        log::info!(
            "[x] trade-replay settings: margin {} s, long position from {} min",
            cfg.trade_replay.margin_s,
            cfg.trade_replay.long_position_min
        );
    });
    window
}

/// Return the live tape window in the station API's seconds and minutes.
pub fn window() -> TapeWindow {
    let window = window_settings();
    TapeWindow {
        margin_s: window.margin_s(),
        long_position_min: window.long_position_min(),
    }
}

/// Reconcile each setting independently, then enforce the local picker bounds.
pub fn adopt_larger(local: TapeWindow, station: TapeWindow) -> TapeWindow {
    normalize(TapeWindow {
        margin_s: local.margin_s.max(station.margin_s),
        long_position_min: local.long_position_min.max(station.long_position_min),
    })
}

/// Apply the picker bounds to every shared-window writer and reconciliation.
pub fn normalize(window: TapeWindow) -> TapeWindow {
    use crate::config::storage::{clamp_long_position_min, snap_trade_margin_s};
    TapeWindow {
        margin_s: snap_trade_margin_s(window.margin_s),
        long_position_min: clamp_long_position_min(window.long_position_min),
    }
}

/// Apply the floor, invalidating catch-up only when the recorded horizon changes.
pub fn set_min_tail_s(s: u32) {
    window_settings().set_min_tail_s(s);
}

/// Current process-wide tuner floor in seconds.
pub fn min_tail_s() -> u32 {
    live_window().min_tail_s()
}

/// Tail required by both the recorder and the tuner, including the configured margin.
pub fn record_tail_ms() -> i64 {
    window_settings().record_tail_ms()
}

/// The configured margin, in milliseconds — what every new [`super::ReplayWindow`] is built
/// with: a chart's, a tuner's, the close-time capture's, and the cleanup's claims. Its floor is
/// the model's pad ([`super::MODEL_PAD_MS`], `config::storage::TRADE_MARGIN_STEPS_S`), so every
/// position carries the whole run-up and tail — a long one gets the margin on both sides of each
/// end ([`super::ReplayWindow::focus_spans`]).
pub fn margin_ms() -> i64 {
    window_settings().margin_ms()
}

/// Move the live margin; the Storage tab writes `storage.toml` beside this. Windows already open
/// keep the margin they were built with; the next one asks for the new stretch, and the tile
/// store hands back what earlier windows already fetched of it. Snapped onto the step list like
/// the file is on load, so the cell never holds a value the tab cannot show.
/// A changed effective value invalidates the station's settled catch-up windows.
pub fn set_margin_s(secs: u32) {
    window_settings().set_margin_s(crate::config::storage::snap_trade_margin_s(secs));
}

/// How long a position must be held to be walked as its two ends — `[trade_replay]
/// long_position_min`, in milliseconds. Captured where a window is built
/// ([`super::replay_window_ms`] → [`super::ReplayWindow::long_position_ms`]) and read from the
/// window from then on, like the margin: a request is clustered, walked, judged and drawn at
/// different moments, and every one of them must split it the same way.
pub fn long_position_ms() -> i64 {
    window_settings().long_position_ms()
}

/// Move the live threshold; the Storage tab writes `storage.toml` beside this. Bounded like
/// the file is on load.
/// A changed effective value invalidates the station's settled catch-up windows.
pub fn set_long_position_min(minutes: u32) {
    window_settings()
        .set_long_position_min(crate::config::storage::clamp_long_position_min(minutes));
}

#[cfg(test)]
mod tests;
