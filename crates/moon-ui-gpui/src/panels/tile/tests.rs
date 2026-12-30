//! Tile parity with Report totals, shared reads and live snapshots.

mod live;
mod reports;

/// GPUI test windows have no native handle. Supply the OS minimization signal per app.
pub(super) struct Minimized(pub gpui::WindowId);
impl gpui::Global for Minimized {}
