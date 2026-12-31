//! A detached Buttons panel paints in its own window but operates the registered group window.

use gpui::{
    AppContext as _, Entity, Focusable as _, Modifiers, VisualTestContext, point, px, size,
};
use moon_core::config::presets::sections::bars::controls;

use super::super::key;
use super::{FIRST, Keys, OtherRow, Stand, anchors, with_cores};
use crate::{
    chart_tabs::{
        common::{CoinPopupHost as _, LayoutPopupHost as _},
        popup_slot::ChartPopup,
    },
    shell::editor::gate,
};

/// Keep only a row in the second window. The shell and its chart never move from their window.
fn panel(
    app: &mut gpui::TestAppContext,
    owner: &mut Stand,
    buttons: &'static [&'static str],
) -> (Stand, Entity<OtherRow>) {
    let Keys::Group(shell) = &owner.keys else {
        unreachable!()
    };
    let target = owner.visual.update(|window, _| window.window_handle());
    let mut built = None;
    let window = app.open_window(size(px(1400.), px(900.)), |w, cx| {
        assert_ne!(w.window_handle(), target);
        let row = cx.new(|_| OtherRow {
            shell: shell.clone(),
            backend: owner.backend.clone(),
            buttons,
            painted: Vec::new(),
            widths: Vec::new(),
            compact: false,
            pair: None,
            target: Some(target),
        });
        built = Some(row.clone());
        moon_ui::Root::new(row, w, cx)
    });
    let mut panel = Stand {
        visual: VisualTestContext::from_window(window.into(), app),
        backend: owner.backend.clone(),
        keys: Keys::Group(shell.clone()),
    };
    panel.draw();
    (panel, built.expect("panel row"))
}

/// The same live face must both change the owner's stack and refuse while that owner is
/// being edited. Editing leaves the painting window unlocked.
#[test]
fn a_detached_timeframe_uses_the_owner_and_its_edit_lock() {
    with_cores(
        concat!(
            module_path!(),
            "::a_detached_timeframe_uses_the_owner_and_its_edit_lock"
        ),
        |app, backend| {
            let mut owner = Stand::group(app, backend.clone());
            owner.register_group();
            let stack = owner.add_tab(7, &[FIRST]);
            let (mut panel, row) = panel(app, &mut owner, &[controls::TIMEFRAMES]);
            let bar = anchors(&panel, &row)[0];
            let day = point(bar.right() - px(8.), bar.center().y);
            let minute = point(bar.left() + px(8.), bar.center().y);
            let timeframe = |cx: &mut gpui::TestAppContext| {
                stack.read_with(cx, |s, _| s.candle_view().map(|view| view.tf_min))
            };
            assert_ne!(timeframe(app), Some(1440));
            panel.visual.simulate_click(day, Modifiers::none());
            owner.draw();
            assert_eq!(
                timeframe(app),
                Some(1440),
                "the panel did not reach the owning chart"
            );
            owner
                .visual
                .update(|w, cx| gate::begin(&backend, w, cx, None));
            owner.draw();
            panel.draw();
            assert_eq!(anchors(&panel, &row)[0], bar);
            assert!(
                owner
                    .visual
                    .update(|w, cx| gate::is_edited(backend.read(cx), w.window_handle()))
            );
            assert!(
                !panel
                    .visual
                    .update(|w, cx| gate::is_edited(backend.read(cx), w.window_handle()))
            );
            panel.visual.simulate_click(minute, Modifiers::none());
            owner.draw();
            assert_eq!(timeframe(app), Some(1440), "the owner's lock was bypassed");
            owner.visual.update(|w, cx| gate::end(&backend, w, cx));
            owner.draw();
            panel.draw();
            panel.visual.simulate_click(minute, Modifiers::none());
            owner.draw();
            assert_eq!(timeframe(app), Some(1));
            panel.close();
            owner.close();
        },
    );
}

/// Search belongs to the target strip, but its results and focus belong beside the field.
/// Losing the entire panel window must retire the claim before the owner can paint it again.
#[test]
fn a_detached_search_paints_in_its_panel_and_picks_in_the_owner() {
    with_cores(
        concat!(
            module_path!(),
            "::a_detached_search_paints_in_its_panel_and_picks_in_the_owner"
        ),
        |app, backend| {
            let mut owner = Stand::group(app, backend.clone());
            owner.register_group();
            backend.update(app, |b, _| b.push_recent_coin(FIRST.0, FIRST.1));
            let (mut panel, row) = panel(app, &mut owner, &["chart.coin_search"]);
            let field = anchors(&panel, &row)[0];
            panel
                .visual
                .simulate_click(field.center(), Modifiers::none());
            owner.draw();
            panel.draw();
            let results = panel
                .visual
                .debug_bounds("chart-coin-list")
                .expect("results must stay beside the detached field");
            assert!(owner.visual.debug_bounds("chart-coin-list").is_none());
            assert!(
                results.top() >= field.bottom() && (results.right() - field.right()).abs() < px(3.)
            );
            let focus = owner.tabs(|tabs, cx| tabs.coin_field().read(cx).focus_handle(cx));
            assert!(panel.visual.update(|w, _| focus.is_focused(w)));
            let coin = panel.visual.debug_bounds("coin-row").expect("recent coin");
            panel
                .visual
                .simulate_click(coin.center(), Modifiers::none());
            panel.draw();
            owner.draw();
            assert_eq!(
                owner.active_chart().expect("owner chart").market,
                key(FIRST)
            );
            assert!(panel.visual.debug_bounds("chart-coin-list").is_none());
            assert!(!panel.visual.update(|w, _| focus.is_focused(w)));
            panel
                .visual
                .simulate_click(field.center(), Modifiers::none());
            panel.draw();
            assert!(panel.visual.debug_bounds("chart-coin-list").is_some());
            panel.close();
            owner.draw();
            assert!(owner.visual.debug_bounds("chart-coin-list").is_none());
            owner.tabs(|tabs, _| {
                assert!(!tabs.popup_shows(ChartPopup::Coin));
                assert!(tabs.placement().is_none());
                assert_eq!(tabs.coin_field(), &tabs.coin_search().original);
            });
            owner.close();
        },
    );
}

/// The chart, its group's editor and the panel are three different GPUI windows.
/// Only the panel has a tab stop here, the search field lent by the detached chart.
#[test]
fn an_edited_group_removes_its_detached_search_from_the_panels_tab_order() {
    use super::{GROUP, Tab};
    use crate::chart_tabs::{DetachedChartHost, active::Strip};
    use moon_core::config::{ChartBucket, WorkspaceMode};
    with_cores(
        concat!(
            module_path!(),
            "::an_edited_group_removes_its_detached_search_from_the_panels_tab_order"
        ),
        |app, backend| {
            backend.update(app, |b, _| {
                b.layout
                    .workspace_mode_by_group
                    .insert(GROUP.into(), WorkspaceMode::Classic);
            });
            let mut owner = Stand::group(app, backend.clone());
            owner.register_group();
            let target = owner.visual.update(|window, _| window.window_handle());
            owner.add_tab(7, &[FIRST]);
            owner.tabs(|tabs, cx| tabs.detach(Tab::Add(7, ChartBucket::Shared), None, cx));
            let handle = backend.read_with(app, |b, _| b.detached_chart_windows[0].1);
            let host = handle
                .read_with(app, |root, _| {
                    root.view().clone().downcast::<DetachedChartHost>().unwrap()
                })
                .unwrap();
            let mut chart = Stand {
                visual: VisualTestContext::from_window(handle.into(), app),
                backend: backend.clone(),
                keys: Keys::Detached(host.clone()),
            };
            chart.draw();
            chart.point_at(FIRST);
            chart.rest();
            let (mut panel, row) = panel(app, &mut owner, &["chart.coin_search"]);
            let at = anchors(&panel, &row)[0].center();
            let check_owner = |panel: &mut Stand| {
                panel.visual.update(|_, cx| {
                    let current =
                        crate::chrome::controls::chart_target(backend.read(cx), GROUP, target, cx)
                            .expect("detached stack is still the target");
                    assert!(matches!(current.strip, Strip::Detached(view) if view == host));
                })
            };
            let tab = |panel: &mut Stand| {
                panel.visual.update(|w, c| {
                    w.blur();
                    w.focus_next(c);
                    w.focused(c)
                })
            };
            check_owner(&mut panel);
            panel.visual.simulate_click(at, Modifiers::none());
            panel.draw();
            let field = host.read_with(app, |h, c| h.coin_field().read(c).focus_handle(c));
            assert!(panel.visual.update(|w, _| field.is_focused(w)));
            assert_eq!(tab(&mut panel), Some(field));
            owner
                .visual
                .update(|w, c| gate::begin(&backend, w, c, None));
            owner.draw();
            chart.draw();
            panel.draw();
            check_owner(&mut panel);
            assert!(
                panel
                    .visual
                    .update(|w, c| gate::is_edited(backend.read(c), target)
                        && !gate::is_edited(backend.read(c), w.window_handle()))
            );
            assert_eq!(anchors(&panel, &row)[0].center(), at);
            panel.visual.simulate_keystrokes("tab");
            assert!(
                tab(&mut panel).is_none(),
                "Tab reached a search in the locked group"
            );
            panel.visual.simulate_click(at, Modifiers::none());
            panel.draw();
            assert!(panel.visual.debug_bounds("coin-field").is_none());
            assert!(panel.visual.debug_bounds("chart-coin-list").is_none());
            owner.visual.update(|w, c| gate::end(&backend, w, c));
            owner.draw();
            panel.draw();
            check_owner(&mut panel);
            assert!(tab(&mut panel).is_some());
            panel.visual.simulate_click(at, Modifiers::none());
            panel.draw();
            assert!(panel.visual.debug_bounds("coin-field").is_some());
            let field = host.read_with(app, |h, c| h.coin_field().read(c).focus_handle(c));
            assert!(panel.visual.update(|w, _| field.is_focused(w)));
            panel.close();
            chart.close();
            owner.close();
        },
    );
}

/// A disabled text input also registers a tab stop. In an otherwise empty
/// detached panel there must be nothing to focus while the group is locked.
#[test]
fn the_disabled_search_preview_cannot_take_keyboard_focus() {
    with_cores(
        concat!(
            module_path!(),
            "::the_disabled_search_preview_cannot_take_keyboard_focus"
        ),
        |app, backend| {
            let mut owner = Stand::group(app, backend.clone());
            owner.register_group();
            let (mut panel, row) = panel(app, &mut owner, &["chart.coin_search"]);
            let at = anchors(&panel, &row)[0].center();
            let focus = |view: &mut VisualTestContext| {
                view.update(|w, c| {
                    w.blur();
                    w.focus_next(c);
                    w.focused(c)
                })
            };
            assert!(focus(&mut panel.visual).is_some());
            owner
                .visual
                .update(|w, c| gate::begin(&backend, w, c, None));
            owner.draw();
            panel.draw();
            assert!(panel.visual.debug_bounds("coin-field").is_none());
            assert_eq!(anchors(&panel, &row)[0].center(), at);
            assert!(
                focus(&mut panel.visual).is_none(),
                "disabled preview is a tab stop"
            );
            owner.visual.update(|w, c| gate::end(&backend, w, c));
            owner.draw();
            panel.draw();
            assert!(focus(&mut panel.visual).is_some());
            panel.close();
            owner.close();
        },
    );
}
