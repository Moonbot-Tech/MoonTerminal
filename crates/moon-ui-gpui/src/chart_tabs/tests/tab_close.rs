//! A middle click on a chart tab closes that tab and stays out of the chart under the strip.
//! The strip, its items and its close handler are the production ones; the panels are not.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, AppContext, Context, Div, InteractiveElement, IntoElement, Modifiers, MouseButton,
    ParentElement, Render, Styled, VisualTestContext, Window, div, px, size,
};
use moon_core::config::ChartBucket;
use moon_ui::{MoonPalette, MoonTabItem, MoonTabStrip, v_flex};

use super::super::Tab;
use super::super::strip::{drop_tab, on_tab_close, strip_tabs, tab_item};
use crate::test_support::fixtures;

/// Middle presses the stand-in chart received.
pub(in crate::chart_tabs) type ChartPresses = Rc<Cell<usize>>;

/// A tab strip in its row with a chart directly below that counts the middle presses it gets.
pub(in crate::chart_tabs) fn over_chart(
    strip: MoonTabStrip,
    presses: &ChartPresses,
    window: &mut Window,
    cx: &mut gpui::App,
) -> Div {
    let strip: AnyElement =
        crate::design::chrome_tab_strip(strip, MoonPalette::active(cx), window, cx);
    let presses = presses.clone();
    v_flex()
        .size_full()
        .child(
            div()
                .flex_none()
                .w_full()
                .h(crate::design::tab_strip_h(cx))
                .child(strip),
        )
        .child(
            div()
                .debug_selector(|| "chart-below".into())
                .flex_1()
                .w_full()
                .on_mouse_down(MouseButton::Middle, move |_, _, _| {
                    presses.set(presses.get() + 1)
                }),
        )
}

/// Run `check` over a window that shows the view `build` makes.
pub(in crate::chart_tabs) fn with_strip<V: Render>(
    build: impl FnOnce() -> V + Send + 'static,
    check: impl FnOnce(&gpui::Entity<V>, &mut VisualTestContext) + Send + 'static,
) {
    fixtures::on_visual_stack(|| {
        let mut app = fixtures::visual_app();
        let mut view = None;
        let window = app.open_window(size(px(640.), px(320.)), |window, cx| {
            let entity = cx.new(|_| build());
            view = Some(entity.clone());
            moon_ui::Root::new(entity, window, cx)
        });
        let mut visual = VisualTestContext::from_window(window.into(), &app);
        draw(&mut visual);
        check(&view.expect("the view was built"), &mut visual);
    });
}

/// Draw the frame the last change asked for.
fn draw(visual: &mut VisualTestContext) {
    visual.run_until_parked();
    visual.update(|window, cx| {
        window.refresh();
        let _ = window.draw(cx);
    });
}

/// Press and release the middle button in the centre of `target`, then draw the result.
pub(in crate::chart_tabs) fn middle_click(visual: &mut VisualTestContext, target: &'static str) {
    let at = visual
        .debug_bounds(target)
        .unwrap_or_else(|| panic!("{target} is drawn"))
        .center();
    visual.simulate_mouse_down(at, MouseButton::Middle, Modifiers::default());
    visual.simulate_mouse_up(at, MouseButton::Middle, Modifiers::default());
    draw(visual);
}

/// The Main/«+»/numbered/custom strip over its own lists, with unit panels.
struct ChartStrip {
    add: Vec<(u32, ChartBucket, ())>,
    custom: Vec<(u32, ChartBucket, ())>,
    active: Tab,
    presses: ChartPresses,
}

impl ChartStrip {
    /// Tabs left in the strip, in its order.
    fn tabs(&self) -> Vec<Tab> {
        strip_tabs(&self.add, &self.custom)
            .map(|(tab, _)| tab)
            .collect()
    }
}

impl Render for ChartStrip {
    /// Draw the strip the way `ChartTabs` does, the «+» shortcut in second place.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = self.tabs();
        let mut items: Vec<_> = tabs
            .iter()
            .map(|tab| tab_item(tab, "XALPHA".into(), &self.active))
            .collect();
        let mut keys: Vec<_> = tabs.into_iter().map(Some).collect();
        items.insert(1, MoonTabItem::new("+").closable(false));
        keys.insert(1, None);
        let view = cx.entity();
        let strip = MoonTabStrip::new("chart-strip")
            .items(items)
            .on_close(on_tab_close(Rc::new(keys), move |tab, app| {
                view.update(app, |this, cx| {
                    drop_tab(&mut this.add, &mut this.custom, &mut this.active, &tab);
                    cx.notify();
                });
            }));
        over_chart(strip, &self.presses, window, cx)
    }
}

/// Losing the strip's middle-button listener, or `on_tab_close` naming the neighbour of the
/// clicked tab because «+» takes a place in the row, must fail. So must a close that moves the
/// selection off a tab that stayed, lets go of Main, or hands the press to the chart.
#[test]
fn a_middle_click_closes_a_custom_chart_tab_and_never_main_or_the_shortcut() {
    let custom = |n| Tab::Custom(n, ChartBucket::Shared);
    let add = || Tab::Add(1, ChartBucket::Shared);
    with_strip(
        || ChartStrip {
            add: vec![(1, ChartBucket::Shared, ())],
            custom: [100_001, 100_002, 100_003]
                .map(|n| (n, ChartBucket::Shared, ()))
                .into(),
            active: Tab::Custom(100_003, ChartBucket::Shared),
            presses: Default::default(),
        },
        move |view, visual| {
            let expect = |visual: &mut VisualTestContext, target, tabs: &[Tab], active: Tab| {
                middle_click(visual, target);
                visual.update(|_, cx| {
                    let strip = view.read(cx);
                    assert_eq!(strip.tabs(), tabs, "after a middle click on {target}");
                    assert_eq!(strip.active, active, "after a middle click on {target}");
                    assert_eq!(strip.presses.get(), 0, "{target} leaked to the chart");
                });
            };
            let all = [
                Tab::Main,
                add(),
                custom(100_001),
                custom(100_002),
                custom(100_003),
            ];
            // Row places: Main, «+», the numbered tab, then the three custom ones.
            expect(visual, "moon-tab:0", &all, custom(100_003));
            expect(visual, "moon-tab:1", &all, custom(100_003));
            let left = [Tab::Main, add(), custom(100_001), custom(100_003)];
            expect(visual, "moon-tab:4", &left, custom(100_003));
            // Closing the active tab falls back to Main, as its "x" does.
            let left = [Tab::Main, add(), custom(100_001)];
            expect(visual, "moon-tab:4", &left, Tab::Main);
            let left = [Tab::Main, custom(100_001)];
            expect(visual, "moon-tab:2", &left, Tab::Main);

            // The counter is live: a press on the chart itself does arrive.
            middle_click(visual, "chart-below");
            visual.update(|_, cx| assert_eq!(view.read(cx).presses.get(), 1));
        },
    );
}
