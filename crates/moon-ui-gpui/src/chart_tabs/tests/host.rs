//! The real chart-tab controller over synthetic state, for tests that follow a chart from the way it
//! closes to what the trading keys would then address.

use gpui::{AppContext, Entity, VisualTestContext, px, size};

use crate::chart_tabs::ChartTabs;
use crate::persistence::chart_persist::ChartTabSpec;
use crate::test_support::fixtures;

/// Workspace group every test tab belongs to.
pub(in crate::chart_tabs) const GROUP: &str = "UNIT_01";

/// Run `check` over the controller restored from `specs`. Its window draws no chart.
pub(in crate::chart_tabs) fn with_tabs(
    specs: Vec<ChartTabSpec>,
    check: impl FnOnce(&Entity<ChartTabs>, &mut VisualTestContext) + Send + 'static,
) {
    fixtures::on_visual_stack(|| {
        let mut app = fixtures::visual_app();
        let backend = app.update(|cx| fixtures::backend(specs, cx));
        let mut tabs = None;
        let window = app.open_window(size(px(640.), px(320.)), |window, cx| {
            tabs = Some(cx.new(|cx| {
                ChartTabs::new(
                    backend,
                    GROUP.into(),
                    None,
                    0.0,
                    Default::default(),
                    window,
                    cx,
                )
            }));
            let empty = cx.new(|_| gpui::Empty);
            moon_ui::Root::new(empty, window, cx)
        });
        let mut visual = VisualTestContext::from_window(window.into(), &app);
        visual.run_until_parked();
        check(&tabs.expect("the controller was built"), &mut visual);
        // A tab left behind is held by the timer that suspends its order books.
        visual
            .executor()
            .advance_clock(std::time::Duration::from_secs(6));
        visual.run_until_parked();
    });
}
