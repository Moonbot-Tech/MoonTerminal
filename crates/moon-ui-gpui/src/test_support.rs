//! Shared test fixtures, timing, and isolation for the process-wide tape window.

pub(crate) mod bench;
pub(crate) mod coin_list;
pub(crate) mod fixtures;

// The test platform reports no desktop pointer owner. Exchange book hit tests use this stand-in.
thread_local! {
    /// A binding may reach the dispatcher with no selected figure or eligible order.
    /// Record the accepted recipient even when that command has nothing to change.
    pub(crate) static ROUTED_KEY: std::cell::Cell<Option<(gpui::WindowId, crate::hotkeys::HotkeyAction)>> =
        const { std::cell::Cell::new(None) };
    pub(crate) static HOVERED: std::cell::Cell<Option<gpui::WindowId>> =
        const { std::cell::Cell::new(None) };
}

/// All tests reading or mutating the shared trade window hold this lock through restoration.
pub(crate) static SHARED_WINDOW_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Restore the window on unwind before releasing the crate-wide isolation lock.
pub(crate) struct SharedWindowGuard {
    window: moon_core::station_api::TapeWindow,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl SharedWindowGuard {
    /// Serialize a test's process-wide window edits and remember their previous values.
    pub(crate) fn take() -> Self {
        let lock = SHARED_WINDOW_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self {
            window: moon_core::market::trade_replay::window(),
            _lock: lock,
        }
    }
}

impl Drop for SharedWindowGuard {
    /// Restore both fields before the lock is released.
    fn drop(&mut self) {
        moon_core::market::trade_replay::set_margin_s(self.window.margin_s);
        moon_core::market::trade_replay::set_long_position_min(self.window.long_position_min);
    }
}
