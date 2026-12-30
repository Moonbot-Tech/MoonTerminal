//! Tile parity with Report totals, shared reads and live snapshots.

mod live;
mod reports;

/// GPUI test windows have no native handle. Supply the OS minimization signal per app.
pub(super) struct Minimized(pub gpui::WindowId);
impl gpui::Global for Minimized {}

thread_local! {
    /// Identify reads by native window. A draft can be drawing another copy in the same frame.
    static READS: std::cell::RefCell<std::collections::HashMap<gpui::WindowId, usize>> =
        std::cell::RefCell::default();
}

/// Count the real live sampling path, including clock wakes between rendered frames.
pub(super) fn sampled(host: gpui::AnyWindowHandle) {
    READS.with_borrow_mut(|reads| *reads.entry(host.window_id()).or_default() += 1);
}

/// Start a fresh observation interval for the supplied window.
pub(crate) fn take_samples(id: gpui::WindowId) -> usize {
    READS.with_borrow_mut(|reads| reads.remove(&id).unwrap_or_default())
}
