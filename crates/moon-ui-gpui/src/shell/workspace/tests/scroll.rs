//! Real wheel input with silent data changes between two draws of a group window.

use std::rc::Rc;

use gpui::{
    AppContext, Modifiers, Pixels, Point, ScrollDelta, ScrollWheelEvent, VisualTestContext, point,
    px, size,
};
use moon_core::config::WorkspaceMode;
use moon_core::feed::{ClientSettingsEdit as Edit, ConnStatus, FeedMsg};
use moon_core::market::{MarketLimits, MaxOrder, MaxOrderSource};
use moon_ui::{DockItem, Root};

use crate::controls::toolbar::{ToolbarDraw, ToolbarProbe};
use crate::panels::OrdersPanel;
use crate::shell::Shell;
use crate::test_support::fixtures;

/// A render count includes actual misses, never a replay of a cached GPUI scene.
fn wheel(v: &mut VisualTestContext, position: Point<Pixels>, second: i64) -> [bool; 3] {
    let _clock = fixtures::freeze_clock(second * 1000);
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

/// A silent toolbar change must miss on the first wheel, may record again on the second, and replay on the third.
#[track_caller]
fn toolbar_change(v: &mut VisualTestContext, at: Point<Pixels>, input: &str) -> ToolbarDraw {
    let take_draw =
        |v: &mut VisualTestContext| v.update(|_, cx| cx.global::<ToolbarProbe>().drawn.take());
    take_draw(v);
    assert!(wheel(v, at, 1)[1], "stale toolbar after {input}");
    let drawn = take_draw(v).expect("the toolbar must receive the new row on the first wheel");
    wheel(v, at, 1);
    take_draw(v);
    assert_eq!(wheel(v, at, 1), [false; 3], "no replay after {input}");
    assert!(take_draw(v).is_none(), "rebuilt the row after {input}");
    drawn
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
    let _clock = fixtures::freeze_clock(0);
    let mut app = fixtures::visual_app();
    app.update(moon_ui::init);
    app.update(|cx| cx.set_global(ToolbarProbe::default()));
    let backend = app.update(|cx| fixtures::backend_with_cores(2, cx));
    let group = "UNIT_01";
    backend.update(&mut app, |b, _| {
        b.opening_group_windows.insert(group.into());
        *b.session.store_mut() = fixtures::core_store(2, 0, 480, 0, 0);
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
    const MARKET: &str = "XALPHAUSDT";
    backend.update(&mut app, |b, _| {
        b.initialize_main_chart_target(group, Some((1, MARKET.into())));
        b.set_core_own_trade(1, true);
        b.set_core_own_trade(2, true);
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
    // Saving a new name can leave both the selected identity and the controls unchanged.
    backend.update(&mut app, |b, _| {
        use moon_core::config::presets::{PresetMode, user};
        let preset = user::snapshot("LAYOUT_A", PresetMode::Auto, Default::default()).unwrap();
        b.presets.active_auto = preset.id.clone();
        b.presets.users.push(preset);
    });
    assert_eq!(wheel(&mut v, at, 0), [true, false, false]);
    wheel(&mut v, at, 0);
    assert_eq!(wheel(&mut v, at, 0), [false; 3]);
    backend.update(&mut app, |b, _| {
        b.presets.users.last_mut().unwrap().name =
            moon_core::config::presets::PresetName::Text("LAYOUT_B".into());
    });
    assert_eq!(wheel(&mut v, at, 0), [true, false, false]);
    wheel(&mut v, at, 0);
    assert_eq!(wheel(&mut v, at, 0), [false; 3]);
    backend.update(&mut app, |b, _| {
        b.presets.highlight_picker = !b.presets.highlight_picker
    });
    assert_eq!(wheel(&mut v, at, 0), [true, false, false]);
    wheel(&mut v, at, 0);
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
        // A later leverage change must not also change the unavailable tooltip.
        for id in [1, 2] {
            let core = b.session.store_mut().core_mut(id).expect("fixture core");
            core.assets.leverage.insert(MARKET.into(), 3);
        }
        b.layout
            .auto_workspace_core_by_group
            .insert(group.into(), 1);
        assert_eq!(b.scoped_trade_core(group), Some(1));
    });
    let first = toolbar_change(&mut v, at, "leaving Overview");
    assert_eq!(first.core, Some(1));
    assert_eq!((first.sl_core, first.tp_core), (Some(1), Some(1)));
    backend.update(&mut app, |b, _| {
        let core = b.session.store_mut().core_mut(1).expect("first core");
        let mut assets = core.assets.clone();
        assets.global.free_usdt += 5.;
        core.apply(FeedMsg::Assets(assets));
    });
    assert_eq!(wheel(&mut v, at, 1), [true, false, false]);
    wheel(&mut v, at, 1);
    assert_eq!(wheel(&mut v, at, 1), [false; 3]);

    // Both cores start with the same numbers. A new destination alone must
    // replace the handlers, even when the captions have not changed.
    backend.update(&mut app, |b, _| {
        b.layout
            .auto_workspace_core_by_group
            .insert(group.into(), 2);
        b.initialize_main_chart_target(group, Some((2, MARKET.into())));
        assert_eq!(b.size_owner(group), Some(2));
    });
    let second = toolbar_change(&mut v, at, "switching the write core");
    assert_eq!(second.core, Some(2));
    assert_eq!((second.sl_core, second.tp_core), (Some(2), Some(2)));
    assert_eq!(second.sizes, first.sizes);
    assert_eq!(second.sell, first.sell);
    assert_eq!(second.leverage.as_deref(), Some("×3"));
    assert_eq!(second.leverage, first.leverage);

    backend.update(&mut app, |b, _| b.set_order_size_value(group, 0, 321.));
    assert_eq!(toolbar_change(&mut v, at, "order size").sizes[0], 321.);
    backend.update(&mut app, |b, _| {
        assert!(b.edit_group_exit(group, Edit::SetFixedSellPct { slot: 1, pct: 17. }));
    });
    assert_eq!(toolbar_change(&mut v, at, "sell step").sell[0], 17.);
    backend.update(&mut app, |b, _| {
        let core = b.session.store_mut().core_mut(2).expect("second core");
        core.assets.leverage.insert(MARKET.into(), 7);
    });
    assert_eq!(
        toolbar_change(&mut v, at, "leverage").leverage.as_deref(),
        Some("×7")
    );
    backend.update(&mut app, |b, _| {
        assert!(b.edit_group_exit(group, Edit::StopLossPct(-7.)));
    });
    assert_eq!(toolbar_change(&mut v, at, "stop loss").sl, "-7.00%");
    backend.update(&mut app, |b, _| {
        assert!(b.edit_group_exit(
            group,
            Edit::TakeProfit {
                pct: 13.,
                extended: false
            }
        ));
    });
    assert_eq!(toolbar_change(&mut v, at, "take profit").tp, "13.00%");
    app.update(|cx| {
        let limits = MarketLimits {
            max_order: MaxOrder {
                value: 875.,
                source: MaxOrderSource::Stated,
            },
            ..Default::default()
        };
        cx.global::<ToolbarProbe>()
            .limits
            .set(Some((2, MARKET, limits)));
    });
    assert_eq!(toolbar_change(&mut v, at, "maximum order").max, Some(875.));
    v.update(|w, _| w.remove_window());
}

/// Equal numeric zoom can still change which size the narrow toolbar shows. A colour or
/// zoom change invalidates every surface, but ordinary draws must replay all three again.
#[test]
fn region_replay_tracks_preset_appearance() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::region_replay_tracks_preset_appearance"),
        || {
            fixtures::on_visual_stack(|| {
                use crate::{design::window_look::Look, shell::presets::tests::terminal::Terminal};
                use moon_core::config::UiThemeMode;
                use moon_ui::MoonPalette;

                const GROUP: &str = "UNIT_01";
                let mode = WorkspaceMode::AutoTrading;
                let _clock = fixtures::freeze_clock(0);
                let mut app = Terminal::app();
                let backend = app.update(|cx| fixtures::backend_with_cores(2, cx));
                backend.update(&mut app, |b, _| {
                    b.layout.workspace_mode_by_group.insert(GROUP.into(), mode);
                    b.layout
                        .auto_workspace_core_by_group
                        .insert(GROUP.into(), 999);
                    b.presets.group_mut(GROUP);
                });
                let mut t = Terminal::open(app, backend, GROUP, [2400., 1350.], None);
                let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
                v.update(|_, cx| cx.set_view_render_tracking(true));
                // Backend notifications flush dirty windows before update returns. Only silent
                // transitions and the idle replay probes need a manually requested draw.
                let mut sample = |draw: bool| {
                    v.update(|w, cx| {
                        if draw {
                            cx.take_view_render_counts();
                            w.draw(cx).clear();
                        }
                        let counts = cx.take_view_render_counts();
                        let rebuilt = ["regions::Header", "ToolbarInputs", "regions::Snapshot"]
                            .map(|part| {
                                counts
                                    .iter()
                                    .any(|(name, n)| name.contains(part) && *n != 0)
                            });
                        (rebuilt, MoonPalette::active(cx), w.content_zoom())
                    })
                };
                for _ in 0..3 {
                    sample(true);
                }
                assert_eq!(sample(true).0, [false; 3]);
                // No global refresh can mask a missing key when the effective palette and zoom agree.
                for scale in [Some(1.), None] {
                    t.backend.update(&mut t.cx, |b, _| {
                        b.window_looks
                            .get_mut(GROUP)
                            .unwrap()
                            .set(mode, Look::new(None, scale));
                    });
                    assert_eq!(sample(true).0, [false, true, false]);
                    sample(true);
                    assert_eq!(sample(true).0, [false; 3]);
                }
                for (theme, zoom, palette) in [
                    (Some(UiThemeMode::Obsidian), 1., MoonPalette::OBSIDIAN),
                    (Some(UiThemeMode::Obsidian), 2., MoonPalette::OBSIDIAN),
                    (None, 2., MoonPalette::LIGHT),
                ] {
                    t.backend.update(&mut t.cx, |b, cx| {
                        b.window_looks
                            .get_mut(GROUP)
                            .unwrap()
                            .set(mode, Look::new(theme, Some(zoom)));
                        cx.notify();
                    });
                    assert_eq!(sample(false), ([true; 3], palette, zoom));
                    sample(true);
                    assert_eq!(sample(true), ([false; 3], palette, zoom));
                }
                // Manual draws do not deliver the next-frame callbacks for measured header
                // space and input focus. Let them settle, then check one real idle frame.
                t.settle();
                v.update(|_, cx| cx.take_view_render_counts());
                v.simulate_frame();
                let idle = v.update(|_, cx| cx.take_view_render_counts());
                assert!(
                    !idle
                        .iter()
                        .any(|(name, n)| name.contains("regions::Region") && *n != 0),
                    "{idle:?}"
                );
                v.update(|w, _| w.remove_window());
            });
        },
    );
}
