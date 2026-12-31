//! A visiting button must keep its own in-progress destination while other buttons can follow a rest.

use gpui::{AppContext as _, Entity, Focusable as _, Modifiers};
use moon_core::config::presets::sections::bars::{BarId, controls};
use moon_ui::MoonPalette;

use super::super::key;
use super::{ControlHost, FIRST, GROUP, OtherRow, SECOND, Stand, anchors, other_row, with_cores};
use crate::{
    Backend,
    chart_tabs::{
        ChartTabs,
        active::TARGET_SCANS,
        common::{CoinPopupHost as _, LayoutPopupHost as _},
        popup_slot::ChartPopup,
    },
    chrome::controls::RowControls,
    panels::instance::BlockCx,
};

/// Keep two real strips and an independent visiting row in the same window. Resting on either
/// pane exercises the real dwell timer, not a remembered id injected by the test.
fn two_strips(
    app: &mut gpui::TestAppContext,
    backend: Entity<Backend>,
    button: &'static [&'static str],
) -> (
    Stand,
    Entity<OtherRow>,
    Entity<ChartTabs>,
    Entity<ChartTabs>,
) {
    const COPY: &str = "ChartTabs~copy";
    let (mut s, row) = other_row(app, backend.clone(), button);
    s.add_tab(8, &[FIRST]);
    let (first, second) = s.visual.update(|window, cx| {
        let first = backend.read(cx).preset_charts[GROUP].upgrade().unwrap();
        let second = cx.new(|cx| {
            ChartTabs::for_block(
                backend.clone(),
                BlockCx {
                    preview: None,
                    group: GROUP.into(),
                    name: COPY.into(),
                },
                Some(key(SECOND)),
                0.,
                Default::default(),
                window,
                cx,
            )
        });
        backend.update(cx, |b, cx| {
            b.sync_chart_hosts(GROUP, &["ChartTabs".into(), COPY.into()], &[], cx)
        });
        row.update(cx, |probe, cx| {
            probe.pair = Some([first.clone(), second.clone()]);
            cx.notify();
        });
        (first, second)
    });
    s.draw();
    s.point_at(FIRST);
    s.rest();
    s.draw();
    assert_eq!(s.active_chart().expect("first market").market, key(FIRST));
    (s, row, first, second)
}

/// The old tab must receive its typed slot height even if the pointer now rests on the other strip.
#[test]
fn a_borrowed_layout_waits_for_its_own_commit_across_a_second_strip() {
    with_cores(
        concat!(
            module_path!(),
            "::a_borrowed_layout_waits_for_its_own_commit_across_a_second_strip"
        ),
        |app, backend| {
            let (mut s, row, first, second) = two_strips(app, backend, &["chart.layout"]);
            let gear = anchors(&s, &row)[0].center();
            let untouched = second.read_with(app, |tabs, cx| tabs.current_layout(cx));
            s.visual.simulate_click(gear, Modifiers::none());
            s.draw();
            let input = first.read_with(app, |tabs, _| {
                assert!(tabs.popup_shows(ChartPopup::Layout));
                tabs.fit_input().clone()
            });
            s.visual.update(|window, cx| {
                window.focus(&input.read(cx).focus_handle(cx), cx);
                input.update(cx, |field, cx| field.set_value("356", window, cx));
            });
            s.point_at(SECOND);
            s.rest();
            s.draw();
            assert_eq!(s.active_chart().expect("second market").market, key(SECOND));
            assert!(
                s.visual
                    .debug_bounds("chart-layout-popover:popup")
                    .is_some(),
                "a rest on the other strip dropped the editor"
            );
            assert!(first.read_with(app, |tabs, _| tabs.popup_shows(ChartPopup::Layout)));
            assert_eq!(
                input.read_with(app, |input, _| input.value()).as_ref(),
                "356"
            );
            s.visual.simulate_click(gear, Modifiers::none());
            s.draw();
            assert_eq!(
                first.read_with(app, |tabs, cx| tabs.current_layout(cx).1),
                Some(356)
            );
            assert_eq!(
                second.read_with(app, |tabs, cx| tabs.current_layout(cx)),
                untouched
            );
            assert!(
                s.visual
                    .debug_bounds("chart-layout-popover:popup")
                    .is_none()
            );
            s.visual.simulate_click(gear, Modifiers::none());
            s.draw();
            assert!(
                second.read_with(app, |tabs, _| tabs.popup_shows(ChartPopup::Layout)),
                "idle gear did not follow the latest rest"
            );
            s.close();
        },
    );
}

/// A focused market field still belongs to the first strip even when its list is closed.
#[test]
fn a_focused_search_stays_with_its_strip_without_a_popup() {
    with_cores(
        concat!(
            module_path!(),
            "::a_focused_search_stays_with_its_strip_without_a_popup"
        ),
        |app, backend| {
            let (mut s, row, first, second) = two_strips(app, backend, &["chart.coin_search"]);
            let at = anchors(&s, &row)[0].center();
            s.visual.simulate_click(at, Modifiers::none());
            s.draw();
            let field = first.read_with(app, |tabs, _| tabs.coin_field().clone());
            let focus = s.visual.update(|window, cx| {
                field.update(cx, |input, cx| input.set_value("XAL", window, cx));
                first.update(cx, |tabs, cx| {
                    assert!(tabs.popup_shows(ChartPopup::Coin));
                    tabs.close_chart_popup(ChartPopup::Coin, cx);
                });
                field.read(cx).focus_handle(cx)
            });
            s.draw();
            assert!(s.visual.update(|w, _| focus.is_focused(w)));
            s.point_at(SECOND);
            s.rest();
            s.draw();
            assert_eq!(s.active_chart().expect("second market").market, key(SECOND));
            assert!(
                s.visual.update(|w, _| focus.is_focused(w)),
                "a rest stole the focused search"
            );
            assert_eq!(
                first
                    .read_with(app, |tabs, cx| tabs.coin_field().read(cx).value())
                    .as_ref(),
                "XAL"
            );
            assert!(!second.read_with(app, |tabs, _| tabs.popup_shows(ChartPopup::Coin)));
            s.visual.update(|w, _| w.blur());
            s.draw();
            s.visual.simulate_click(at, Modifiers::none());
            s.draw();
            assert!(
                second.read_with(app, |tabs, _| tabs.popup_shows(ChartPopup::Coin)),
                "a blurred search did not release its strip"
            );
            s.close();
        },
    );
}

/// A row can visit several chart controls and request both geometry and replay keys. The first
/// lookup, including a missing target, must suffice for all those reads until the next frame.
#[test]
fn one_row_resolves_chart_destinations_once_per_frame() {
    with_cores(
        concat!(
            module_path!(),
            "::one_row_resolves_chart_destinations_once_per_frame"
        ),
        |app, backend| {
            let mut s = Stand::group(app, backend.clone());
            s.register_group();
            for visible in [true, false] {
                if !visible {
                    s.visual.update(|w, cx| {
                        let owner = backend.read(cx).preset_charts[GROUP].upgrade().unwrap();
                        owner.update(cx, |tabs, cx| {
                            moon_ui::Panel::set_active(tabs, false, w, cx)
                        });
                    });
                }
                s.visual.update(|w, cx| {
                    TARGET_SCANS.set(0);
                    let row = RowControls::default();
                    for place in ["chart.scale", "chart.layout", controls::TIMEFRAMES] {
                        let host = ControlHost {
                            window: w.window_handle(),
                            group: GROUP,
                            row: &BarId::Header,
                            host: "header",
                            place,
                            count: None,
                            tab: None,
                        };
                        assert!(row.facts(place, &host, &backend, cx).is_some());
                        assert!(
                            row.draw(place, host, &backend, None, MoonPalette::active(cx), cx)
                                .is_some()
                        );
                    }
                    assert_eq!(
                        TARGET_SCANS.get(),
                        1,
                        "repeated chart resolution for one row"
                    );
                });
            }
            s.close();
        },
    );
}
