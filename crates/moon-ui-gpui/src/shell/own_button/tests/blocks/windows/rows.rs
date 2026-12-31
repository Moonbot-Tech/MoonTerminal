//! A row and a button panel have their own caches, independent of the two chart surfaces.

use super::*;
use moon_core::config::presets::{
    edit::bars::{self as edit, BarOp, Source},
    sections::bars::{self, BarId},
};

const THIRD: &str = "ChartTabs~third";

/// Two charts in different native windows can change a command in a third window.
/// Their mark repaints cannot stand in for the command's own change notification.
fn desktop(t: &mut Terminal, third: &str) -> (LibraryId, AnyWindowHandle, AnyWindowHandle) {
    let link = t.backend.update(&mut t.cx, |b, _| {
        orders(b, 1, A_MARKET, false);
        orders(b, 2, B_MARKET, false);
        Arc::make_mut(&mut b.presets.library)
            .add(definition(ButtonAction::Key(K::CancelBuy)))
            .unwrap()
    });
    let mode = PresetMode::Manual;
    let mut blocks = copies::charts(mode);
    if third == THIRD {
        let copy = blocks.entries["ChartTabs"].clone();
        blocks.entries.insert(third.into(), copy);
    }
    let id = save(
        t,
        mode,
        &["ChartTabs"],
        blocks,
        Some(vec![separate(21, &[OTHER]), separate(22, &[third])]),
    );
    t.choose(&id);
    let [other, last] = t.backend.read_with(&t.cx, |b, _| {
        [OTHER, third].map(|name| {
            let item = b
                .preset_windows
                .live
                .values()
                .find(|live| live.item.window.dock.panel_names() == [name])
                .expect("separate window");
            AnyWindowHandle::from(item.handle)
        })
    });
    for handle in [other, last] {
        let mut view = VisualTestContext::from_window(handle, &t.cx);
        view.update(|window, _| window.refresh());
        view.simulate_frame();
    }
    t.settle();
    (link, other, last)
}

/// Measure one live command on a settled target. A later change of chart must update
/// the retained handler without the test forcing any further paint.
fn place(
    t: &mut Terminal,
    link: LibraryId,
    row: BarId,
    source: AnyWindowHandle,
    initial: AnyWindowHandle,
) -> (VisualTestContext, Point<Pixels>) {
    let mut rows = bars::derive(&|_| false, 2, 0);
    let op = match row {
        BarId::Panel(name) => BarOp::CreatePanel {
            name,
            source: Some(Source::Button(link)),
        },
        row => BarOp::Place {
            source: Source::Button(link),
            index: if row == BarId::Header { 3 } else { 0 },
            row,
        },
    };
    edit::apply(&mut rows, &op, 41).unwrap();
    t.backend.update(&mut t.cx, |b, cx| {
        assert!(b.install_bars(GROUP, PresetMode::Manual, Some(rows), cx));
    });
    t.settle();
    rest(t, initial);
    let mut view = VisualTestContext::from_window(source, &t.cx);
    let zoom = view.update(|w, _| {
        w.refresh();
        w.content_zoom()
    });
    view.simulate_frame();
    let bounds = view
        .debug_bounds("own-row-own.button")
        .expect("placed command");
    assert!(!bounds.is_empty());
    (view, bounds.center().map(|px| px * zoom))
}

/// Press the measured face without a frame, a move or a backend tick to rescue a stale callback.
fn click(view: &mut VisualTestContext, source: AnyWindowHandle, at: Point<Pixels>) {
    HOVERED.set(Some(source.window_id()));
    take_sent_core_commands();
    view.simulate_click(at, Modifiers::none());
}

/// A button on any primary row must still command the second chart after a brief
/// crossing of the local one, and follow the local pane only on a full new dwell.
#[test]
fn placed_commands_follow_a_settled_chart_in_another_window() {
    terminal(
        concat!(
            module_path!(),
            "::placed_commands_follow_a_settled_chart_in_another_window"
        ),
        |t| {
            let (link, other, third) = desktop(t, THIRD);
            let main = t.window.into();
            for row in [BarId::Header, BarId::Trading, BarId::Chart] {
                let (mut view, at) = place(t, link, row, main, other);
                let pane = rest(t, third);
                t.backend.read_with(&t.cx, |b, _| {
                    assert!(marked(b, third.window_id(), pane));
                });
                click(&mut view, main, at);
                accepted(1, A_MARKET, "CancelMarketBuys");
                rest(t, other);
                hover(t, main);
                t.cx.executor().advance_clock(Duration::from_millis(100));
                t.cx.run_until_parked();
                click(&mut view, main, at);
                accepted(2, B_MARKET, "CancelMarketBuys");
                rest(t, main);
                click(&mut view, main, at);
                accepted(1, A_MARKET, "CancelMarketBuys");
            }
        },
    );
}

/// A press already down in C belongs to A. Its release cannot command B, but a fresh
/// click in the same slot must reach B even if no feed notification occurred.
#[test]
fn a_panel_away_from_both_charts_rejects_a_retargeted_press() {
    terminal(
        concat!(
            module_path!(),
            "::a_panel_away_from_both_charts_rejects_a_retargeted_press"
        ),
        |t| {
            let (link, other, panel) = desktop(t, "Buttons");
            let main = t.window.into();
            let (mut view, at) = place(t, link, BarId::Panel("Buttons".into()), panel, main);
            click(&mut view, panel, at);
            accepted(1, A_MARKET, "CancelMarketBuys");
            view.simulate_frame();
            view.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
            rest(t, other);
            view.simulate_frame();
            HOVERED.set(Some(panel.window_id()));
            view.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
            assert!(take_sent_core_commands().is_empty());
            view.simulate_frame();
            click(&mut view, panel, at);
            accepted(2, B_MARKET, "CancelMarketBuys");
            rest(t, t.window.into());
            view.simulate_frame();
            click(&mut view, panel, at);
            accepted(1, A_MARKET, "CancelMarketBuys");
        },
    );
}

/// A borrowed timeframe shares a row and group with a command, but owns no chart.
pub(super) fn twins(t: &mut Terminal, link: LibraryId) {
    let mut rows = bars::derive(&|_| false, 2, 0);
    for source in [
        Source::Button(link),
        Source::Add(bars::controls::TIMEFRAMES),
    ] {
        edit::apply(
            &mut rows,
            &BarOp::Place {
                row: BarId::Trading,
                index: 0,
                source,
            },
            49,
        )
        .unwrap();
    }
    t.backend.update(&mut t.cx, |b, cx| {
        assert!(b.install_bars(GROUP, PresetMode::Manual, Some(rows), cx));
    });
    t.settle();
}

/// Compare real pane identities, including the absence of an authorized market.
pub(super) fn same_aim(t: &Terminal) {
    t.backend.read_with(&t.cx, |b, cx| {
        let target = crate::chrome::controls::chart_target(b, GROUP, t.window.into(), cx);
        let pane = target.as_ref().and_then(|target| target.pane.as_ref());
        let command = b.button_chart(GROUP);
        assert!(
            match (pane, command) {
                (Some(pane), Some(command)) => pane.same(command.chart),
                (None, None) => true,
                _ => false,
            },
            "timeframe and command disagree"
        );
    });
}

/// Press the rightmost day setting on the real moved strip, with no explicit repaint.
pub(super) fn day(t: &mut Terminal) {
    HOVERED.set(Some(t.window.window_id()));
    let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
    v.simulate_frame();
    let zoom = v.update(|w, _| w.content_zoom());
    let own = v.debug_bounds("own-row-own.button").expect("own command");
    let bar = v
        .debug_bounds("trade-place:chart.timeframes")
        .expect("moved timeframes");
    assert!(bar.right() <= own.left());
    let at = gpui::point(bar.right() - gpui::px(8.), bar.center().y).map(|p| p * zoom);
    v.simulate_click(at, Modifiers::none());
    t.settle();
}

/// Retiring the newest window releases the older rest, never a press already down.
#[test]
fn the_moved_timeframe_and_the_command_use_the_same_window() {
    terminal(
        concat!(
            module_path!(),
            "::the_moved_timeframe_and_the_command_use_the_same_window"
        ),
        |t| {
            let (child, link) = pair(t);
            twins(t, link);
            let main = t.window.into();
            let minutes = |t: &Terminal, host: &str| {
                t.backend.read_with(&t.cx, |b, cx| {
                    b.preset_charts[GROUP]
                        .named(host)
                        .unwrap()
                        .read(cx)
                        .preset_view(cx)
                        .main
                        .unwrap()
                        .candle_view
                        .tf_min
                })
            };
            rest(t, main);
            same_aim(t);
            let before = minutes(t, "ChartTabs");
            rest(t, child);
            same_aim(t);
            assert_ne!(minutes(t, OTHER), 1440);
            day(t);
            assert_eq!(minutes(t, OTHER), 1440);
            assert_eq!(minutes(t, "ChartTabs"), before);
            tap(t, "own-row-own.button");
            accepted(2, B_MARKET, "CancelMarketBuys");
            child
                .update(&mut t.cx, |_, w, _| w.remove_window())
                .unwrap();
            t.settle();
            same_aim(t);
            day(t);
            assert_eq!(minutes(t, "ChartTabs"), 1440);
            tap(t, "own-row-own.button");
            accepted(1, A_MARKET, "CancelMarketBuys");
        },
    );
}

/// The native detached-panel host has no preset-window binding and no clock or feed wake.
#[test]
fn a_quiet_detached_panel_follows_the_group_mark() {
    use crate::window::detached;
    terminal(
        concat!(
            module_path!(),
            "::a_quiet_detached_panel_follows_the_group_mark"
        ),
        |t| {
            let (link, other, third) = desktop(t, THIRD);
            let name = "Buttons~copy";
            let mut spec = detached::DetachedSpec::new(GROUP.into(), name.into());
            let handle =
                t.cx.update(|app| detached::spawn(app, &t.backend, &mut spec, None, None).unwrap())
                    .into();
            let (mut view, at) = place(t, link, BarId::Panel(name.into()), handle, other);
            click(&mut view, handle, at);
            accepted(2, B_MARKET, "CancelMarketBuys");
            rest(t, third);
            t.cx.executor().advance_clock(Duration::from_millis(260));
            t.cx.run_until_parked();
            view.simulate_frame();
            click(&mut view, handle, at);
            accepted(1, A_MARKET, "CancelMarketBuys");
        },
    );
}
