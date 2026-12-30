//! Headless input and command checks for the editor.

mod lock;
mod screen;

thread_local! {
    /// Counts are local to the fixture's dedicated visual thread.
    pub(super) static DECODE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static SYNCS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Palette actually handed to each editor surface, in strip and pane order.
    pub(super) static CHROME: std::cell::Cell<[Option<moon_ui::MoonPalette>; 2]> =
        const { std::cell::Cell::new([None; 2]) };
    pub(super) static CHART_VIEWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// GPUI can settle another frame before a test reads the final debug bounds.
    pub(super) static FIRST_ART: std::cell::OnceCell<f32> = const { std::cell::OnceCell::new() };
    pub(super) static SEARCHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static CARRIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Selection passed to the actual segmented control or disclosure on this visual test thread.
    pub(super) static CHOICES: std::cell::RefCell<std::collections::BTreeMap<&'static str, Option<usize>>> =
        const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
}
