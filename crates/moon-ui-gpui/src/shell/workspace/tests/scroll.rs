//! Real wheel input with silent data changes between two draws of a group window.

use std::rc::Rc;

use gpui::{
    AppContext, Modifiers, Pixels, Point, ScrollDelta, ScrollWheelEvent, VisualTestContext, point,
    px, size,
};
use moon_core::config::WorkspaceMode;
use moon_core::feed::{ConnStatus, FeedMsg};
use moon_ui::{DockItem, Root};

use crate::panels::OrdersPanel;
use crate::shell::Shell;
use crate::test_support::fixtures;

/// A render count includes actual misses, never a replay of a cached GPUI scene.
fn wheel(v: &mut VisualTestContext, position: Point<Pixels>, second: i64) -> [bool; 3] {
    moon_core::util::time::pin_clock(fixtures::EPOCH_MS + second * 1000);
    v.update(|_, cx| {
        cx.take_view_render_counts();
    });
    v.simulate_event(ScrollWheelEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(-28.))),
        ..Default::default()
    });
    v.simulate_frame();
    let counts = v.update(|_, cx| cx.take_view_render_counts());
    let drew = |part: &str| {
        counts
            .iter()
            .any(|(name, n)| name.contains(part) && *n != 0)
    };
    assert!(
        drew("orders::OrdersPanel"),
        "wheel missed the live table: {counts:?}"
    );
    [
        drew("regions::Header"),
        drew("ToolbarInputs"),
        drew("regions::Snapshot"),
    ]
}

/// A shell-wide repaint on a wheel wastes a frame. Checking only notifications
/// instead would leave a stale price, command button or connection dot on it.
#[test]
fn wheel_reuses_only_unchanged_shell_regions() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::wheel_reuses_only_unchanged_shell_regions"
        ),
        || {
            fixtures::on_visual_stack(check_regions);
        },
    );
}

/// Keep the clock and data directory private to the fixture process.
fn check_regions() {
    let mut app = fixtures::visual_app();
    app.update(moon_ui::init);
    let backend = app.update(|cx| fixtures::backend_with_cores(2, cx));
    let group = "UNIT_01";
    backend.update(&mut app, |b, _| {
        b.opening_group_windows.insert(group.into());
        *b.session.store_mut() = fixtures::core_store(2, 0, 240, 0, 0);
        let core = b.session.store_mut().core_mut(1).expect("first core");
        let mut assets = core.assets.clone();
        assets.global.usd_rate_known = true;
        assets.global.free_usdt = 10.;
        assets.global.total_usdt = 50.;
        core.apply(FeedMsg::Assets(assets));
        b.layout
            .workspace_mode_by_group
            .insert(group.into(), WorkspaceMode::AutoTrading);
        b.layout
            .auto_workspace_core_by_group
            .insert(group.into(), 999);
    });
    let mut table = None;
    let window = app.open_window(size(px(1800.), px(620.)), |w, cx| {
        let shell = cx.new(|cx| {
            Shell::new(
                backend.clone(),
                group.into(),
                None,
                0.,
                Default::default(),
                w,
                cx,
            )
        });
        let dock = shell.read(cx).dock.clone();
        let orders = cx.new(|cx| OrdersPanel::new(backend.clone(), group.into(), w, cx));
        table = Some(orders.read(cx).table_state());
        let tab = DockItem::tabs(vec![Rc::new(orders)], &dock.downgrade(), w, cx);
        dock.update(cx, |area, cx| area.set_center(tab, w, cx));
        Root::new(shell, w, cx)
    });
    let mut v = VisualTestContext::from_window(window.into(), &app);
    let handle = table
        .expect("orders")
        .read_with(&app, |s, _| s.horizontal_scroll_handle());
    for _ in 0..3 {
        v.update(|w, cx| {
            w.refresh();
            w.draw(cx).clear();
        });
    }
    let at = handle.bounds().center();
    v.simulate_mouse_move(at, None, Modifiers::none());
    app.update(|cx| cx.set_view_render_tracking(true));
    for _ in 0..3 {
        wheel(&mut v, at, 0);
    }
    assert_eq!(wheel(&mut v, at, 0), [false; 3]);
    // No backend notify. The wheel is the only reason for this frame.
    // A rename changes the roster without bumping the run controls' revision.
    backend.update(&mut app, |b, _| {
        b.config.servers[1].name = "CORE_RENAMED".into()
    });
    assert_eq!(wheel(&mut v, at, 0), [false, false, true]);
    wheel(&mut v, at, 0);
    backend.update(&mut app, |b, _| {
        b.session
            .store_mut()
            .core_mut(2)
            .expect("second core")
            .apply(FeedMsg::Status(ConnStatus::Disconnected));
    });
    assert_eq!(wheel(&mut v, at, 0), [false, false, true]);
    wheel(&mut v, at, 0);
    backend.update(&mut app, |b, _| {
        let core = b.session.store_mut().core_mut(1).expect("first core");
        core.apply(FeedMsg::StrategiesRunning(true, None));
    });
    assert_eq!(wheel(&mut v, at, 0), [false, false, true]);
    wheel(&mut v, at, 0);
    moon_core::util::fmt::set_notation(moon_core::util::fmt::Notation::Compact);
    assert_eq!(wheel(&mut v, at, 0), [false, true, false]);
    wheel(&mut v, at, 0);
    backend.update(&mut app, |b, _| b.follow = !b.follow);
    assert_eq!(wheel(&mut v, at, 0), [false, true, false]);
    wheel(&mut v, at, 0);
    assert_eq!(wheel(&mut v, at, 1), [true, false, false]);
    wheel(&mut v, at, 1);
    assert_eq!(wheel(&mut v, at, 1), [false; 3]);
    backend.update(&mut app, |b, _| b.set_header_ticker(1, "XBRAVOUSDT".into()));
    assert_eq!(wheel(&mut v, at, 1), [true, false, false]);
    backend.update(&mut app, |b, _| {
        b.layout
            .auto_workspace_core_by_group
            .insert(group.into(), 1);
        assert_eq!(b.scoped_trade_core(group), Some(1));
    });
    for _ in 0..3 {
        wheel(&mut v, at, 1);
    }
    assert_eq!(wheel(&mut v, at, 1), [false; 3]);
    backend.update(&mut app, |b, _| {
        let core = b.session.store_mut().core_mut(1).expect("first core");
        let mut assets = core.assets.clone();
        assets.global.free_usdt += 5.;
        core.apply(FeedMsg::Assets(assets));
    });
    assert_eq!(wheel(&mut v, at, 1), [true, false, false]);
    v.update(|w, _| w.remove_window());
}
