//! Headless input and command checks for the editor.

mod lock;
mod screen;

/// GPUI's fixture platform supplies one display. The map can see alternate work
/// areas without changing the actual display used by the terminal fixture.
pub(super) struct TestMonitors(
    pub Vec<moon_core::config::presets::sections::windows::placement::Monitor>,
);

impl gpui::Global for TestMonitors {}

/// Work areas measured in physical desktop pixels, paired with TestMonitors by UUID.
pub(super) struct TestPhysical(
    pub Vec<moon_core::config::presets::sections::windows::placement::Monitor>,
);

impl gpui::Global for TestPhysical {}

thread_local! {
    /// This test records the final paint bounds of guarded controls on one isolated host.
    pub(super) static CORNERS: std::cell::RefCell<Option<Vec<gpui::Bounds<gpui::Pixels>>>> =
        const { std::cell::RefCell::new(None) };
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
