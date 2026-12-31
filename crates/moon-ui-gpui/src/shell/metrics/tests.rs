//! Exercise real placements, mouse gestures and focus in an isolated group window.

mod fit;
mod hosts;
mod overflow;
mod overview;
mod paint;

use gpui::{
    Bounds, Focusable, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point,
    ScrollDelta, ScrollWheelEvent, VisualTestContext, point, px, size,
};
use moon_core::config::{
    GroupConfig, Language, UiThemeMode, WorkspaceMode,
    presets::{
        PresetMode,
        edit::bars::{self as edit, BarOp, Source},
        sections::bars::{self, BarId, BarsSection, PlaceId, controls},
    },
};
use moon_ui::MoonPalette;

use crate::{
    chrome::controls::{ControlHost, draw},
    shell::presets::tests::terminal::Terminal,
    test_support::fixtures,
    window::group_window::{GROUP_WINDOW_MIN_H, GROUP_WINDOW_MIN_W},
};

const GROUP: &str = "UNIT_01";
const TP: &str = "toolbar.take_profit";

/// All group and detached fixtures start with the same active trading address.
fn backend(app: &mut gpui::App) -> gpui::Entity<crate::Backend> {
    let backend = fixtures::backend_with_cores(2, app);
    backend.update(app, |b, _| {
        b.layout
            .workspace_mode_by_group
            .insert(GROUP.into(), WorkspaceMode::Classic);
        b.layout.active_trade_core_by_group.insert(GROUP.into(), 1);
        b.presets.group_mut(GROUP);
        b.presets_writable = true;
        b.config.groups = vec![GroupConfig::new(GROUP)];
    });
    backend
}

/// Open a genuine shell with no network or access to the trader's data.
fn run(test: &str, check: fn(&mut Terminal, &mut VisualTestContext)) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            let cx = Terminal::app();
            let backend = cx.update(backend);
            let mut t = Terminal::open(cx, backend, GROUP, [1800., 900.], None);
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            check(&mut t, &mut v);
        });
    });
}

/// Go through the same admission and identity rules as a drop in the editor.
fn place(rows: &mut BarsSection, source: Source, row: BarId, index: usize) -> PlaceId {
    edit::apply(rows, &BarOp::Place { source, row, index }, 51)
        .expect("valid drop")
        .place
        .expect("a placement")
}

/// Publish only the rows. No preset switch may close the editor on behalf of the missing button.
fn install(t: &mut Terminal, rows: &BarsSection) {
    t.backend.update(&mut t.cx, |b, cx| {
        assert!(b.install_bars(GROUP, PresetMode::Manual, Some(rows.clone()), cx));
    });
    t.settle();
}

/// Selectors belong to a fresh paint, never to a cached scene.
fn bounds(v: &mut VisualTestContext, name: &'static str) -> Bounds<Pixels> {
    v.debug_bounds(name)
        .unwrap_or_else(|| panic!("missing {name}"))
}

/// Send a single upward notch to a real cell, independently of the current selection.
fn step(v: &mut VisualTestContext, at: Point<Pixels>) {
    v.simulate_event(ScrollWheelEvent {
        position: at,
        modifiers: Modifiers::control(),
        delta: ScrollDelta::Lines(point(0., 1.)),
        ..Default::default()
    });
}

/// Send the native second click after the first click has already updated the selection.
fn double_click(t: &mut Terminal, v: &mut VisualTestContext, at: Point<Pixels>) {
    v.simulate_click(at, Modifiers::none());
    t.settle();
    v.simulate_event(MouseDownEvent {
        position: at,
        button: MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    v.simulate_event(MouseUpEvent {
        position: at,
        button: MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    t.settle();
}

/// A stub painter, a missing launcher or a shell read during header measurement breaks relocation.
#[test]
fn the_header_can_measure_every_trading_control_while_the_shell_is_leased() {
    run(
        concat!(
            module_path!(),
            "::the_header_can_measure_every_trading_control_while_the_shell_is_leased"
        ),
        |t, _| {
            let rows = bars::derive(&|_| true, 6, 6);
            t.with_shell(|s, w, cx| {
                let shell = cx.entity();
                let p = MoonPalette::active(cx);
                let mut seen = std::collections::HashSet::new();
                for item in rows.row(&BarId::Trading).expect("trading list") {
                    let host = ControlHost {
                        window: w.window_handle(),
                        group: GROUP,
                        row: &BarId::Header,
                        host: "header",
                        place: item.place().as_str(),
                        count: item.count(),
                        tab: None,
                    };
                    let face = draw(item.key(), host, &s.backend, Some(&shell), p, cx)
                        .unwrap_or_else(|| panic!("missing {}", item.key()));
                    assert!(face.width.is_finite() && face.width > 0.);
                    let mut width = face.width;
                    for (narrower, _) in &face.folded {
                        assert!(*narrower > 0. && *narrower < width, "{}", item.key());
                        width = *narrower;
                    }
                    assert!(seen.insert(face.anchor.key));
                }
                assert!(seen.len() >= 12);
            });
        },
    );
}

/// A move with no visibility change must replace the recorded layout, including a visiting clock.
#[test]
fn moving_controls_changes_the_painted_order() {
    run(
        concat!(
            module_path!(),
            "::moving_controls_changes_the_painted_order"
        ),
        |t, v| {
            let mut rows = bars::derive(&|k| matches!(k, TP | "header.clock"), 3, 0);
            install(t, &rows);
            assert!(bounds(v, "toolbar-sl").right() <= bounds(v, "toolbar-tp").left());
            place(
                &mut rows,
                Source::Move(PlaceId("trading.take_profit".into())),
                BarId::Trading,
                0,
            );
            place(
                &mut rows,
                Source::Move(PlaceId("header.clock".into())),
                BarId::Trading,
                1,
            );
            install(t, &rows);
            let tp = bounds(v, "toolbar-tp");
            let sizes = bounds(v, "toolbar-size-caption");
            let sl = bounds(v, "toolbar-sl");
            assert!(
                tp.right() <= sizes.left() && sizes.right() <= sl.left(),
                "{tp:?} {sizes:?} {sl:?}"
            );
            v.simulate_click(
                point((tp.right() + sizes.left()) * 0.5, tp.center().y),
                Modifiers::none(),
            );
            t.settle();
            assert!(v.debug_bounds("header-clock-popover:popup").is_some());
        },
    );
}

/// Changing the clock alone or moving the selected size cannot replay the visiting row.
#[test]
fn cached_rows_follow_foreign_values_and_reordered_places() {
    run(
        concat!(
            module_path!(),
            "::cached_rows_follow_foreign_values_and_reordered_places"
        ),
        |t, v| {
            let _clock = fixtures::freeze_clock(0);
            let mut rows = bars::derive(&|key| key == "header.clock", 4, 0);
            place(
                &mut rows,
                Source::Move(PlaceId("header.clock".into())),
                BarId::Trading,
                1,
            );
            place(
                &mut rows,
                Source::Move(PlaceId("trading.size_buttons".into())),
                BarId::Header,
                3,
            );
            install(t, &rows);
            t.cx.update(|app| app.set_view_render_tracking(true));
            let frame = |v: &mut VisualTestContext| {
                v.update(|w, app| {
                    app.take_view_render_counts();
                    w.draw(app).clear();
                    let counts = app.take_view_render_counts();
                    let drew =
                        |part: &str| counts.iter().any(|(name, n)| name.contains(part) && *n > 0);
                    (drew("regions::Header"), drew("ToolbarInputs"))
                })
            };
            for _ in 0..3 {
                frame(v);
            }
            assert_eq!(frame(v), (false, false), "unchanged rows must replay");
            let _later = fixtures::freeze_clock(1000);
            assert!(frame(v).1, "the moved clock did not tick");
            frame(v);
            assert_eq!(frame(v), (false, false));
            t.backend.update(&mut t.cx, |b, _| {
                let old = b.write_aligned_order_sizes(GROUP).1;
                b.set_order_size_sel(GROUP, (old + 1) % 4);
            });
            assert!(frame(v).0, "the size in the header kept the old selection");
            frame(v);
            assert_eq!(frame(v), (false, false));
            place(
                &mut rows,
                Source::Move(PlaceId("header.clock".into())),
                BarId::Trading,
                1,
            );
            t.backend.update(&mut t.cx, |b, cx| {
                assert!(b.install_bars(GROUP, PresetMode::Manual, Some(rows), cx));
            });
            assert!(frame(v).1, "an unchanged set still has an order");
        },
    );
}

/// A stack of visitors must cost one trading read for the whole frame, including the native
/// region and measurement under the header's shell lease. The next frame must read again.
#[test]
fn trading_visitors_share_the_frame_read_with_both_region_keys() {
    use crate::controls::toolbar::ToolbarProbe;
    run(
        concat!(
            module_path!(),
            "::trading_visitors_share_the_frame_read_with_both_region_keys"
        ),
        |t, v| {
            let mut rows = bars::derive(&|k| k == TP, 4, 2);
            for id in [
                "trading.size_buttons",
                "trading.take_profit",
                "trading.sell_buttons",
                "trading.take_profit",
            ] {
                place(
                    &mut rows,
                    Source::Duplicate(PlaceId(id.into())),
                    BarId::Header,
                    3,
                );
            }
            install(t, &rows);
            t.cx.update(|app| app.set_global(ToolbarProbe::default()));
            for size in [230., 500.] {
                t.backend
                    .update(&mut t.cx, |b, _| b.set_order_size_value(GROUP, 0, size));
                v.update(|w, app| {
                    app.global::<ToolbarProbe>().reads.set(0);
                    w.refresh();
                    w.draw(app).clear();
                    let probe = app.global::<ToolbarProbe>();
                    assert_eq!(probe.drawn.take().unwrap().sizes[0], size);
                    assert_eq!(
                        probe.reads.get(),
                        1,
                        "keying duplicated the full trading read"
                    );
                    t.shell.update(app, |s, cx| {
                        let lite = crate::chrome::lite::LiteView::resolve(
                            s.backend.read(cx),
                            GROUP,
                            w.window_handle(),
                            cx,
                        );
                        let key = s.foreign_facts(BarId::Header, &lite, w, cx).unwrap();
                        assert_eq!(key.len(), 1, "the owner already covers every trading copy");
                        let mut measured = 0;
                        for item in lite.row(&BarId::Header) {
                            if controls::home(item.key()) != Some(BarId::Trading) {
                                continue;
                            }
                            let host = ControlHost {
                                window: w.window_handle(),
                                group: GROUP,
                                row: &BarId::Header,
                                host: "header",
                                place: item.place().as_str(),
                                count: item.count(),
                                tab: None,
                            };
                            let face = draw(
                                item.key(),
                                host,
                                &s.backend,
                                Some(&cx.entity()),
                                MoonPalette::active(cx),
                                cx,
                            );
                            assert!(face.is_some());
                            measured += 1;
                        }
                        assert_eq!(measured, 4);
                        assert_eq!(
                            cx.global::<ToolbarProbe>().reads.get(),
                            1,
                            "measurement reread the entire owner"
                        );
                    });
                });
            }
        },
    );
}

/// A control hidden by Overview must stay hidden even when its painter lives in another row.
#[test]
fn overview_does_not_offer_private_sizes_in_a_different_host() {
    run(
        concat!(
            module_path!(),
            "::overview_does_not_offer_private_sizes_in_a_different_host"
        ),
        |t, v| {
            use moon_core::config::presets::edit::spare::Reason;
            let strategy_reason = |t: &Terminal| {
                t.cx.update(|app| {
                    crate::chrome::controls::unavailable(controls::STRATEGY, GROUP, &t.backend, app)
                })
            };
            let offered = |t: &mut Terminal, control: &str| {
                t.with_shell(|s, w, cx| {
                    let owner = cx.entity();
                    let host = ControlHost {
                        window: w.window_handle(),
                        group: GROUP,
                        row: &BarId::Panel("Buttons".into()),
                        host: "Buttons",
                        place: control,
                        count: None,
                        tab: None,
                    };
                    draw(
                        control,
                        host,
                        &s.backend,
                        Some(&owner),
                        MoonPalette::active(cx),
                        cx,
                    )
                    .is_some()
                })
            };
            assert!(offered(t, controls::OWN_TRADE));
            assert_eq!(strategy_reason(t), None);
            t.backend.update(&mut t.cx, |b, _| {
                b.layout
                    .workspace_mode_by_group
                    .insert(GROUP.into(), WorkspaceMode::AutoTrading);
                b.layout.auto_workspace_core_by_group.remove(GROUP);
                assert!(b.is_auto_overview_scope(GROUP));
                assert!(b.active_trade_core(GROUP).is_some());
            });
            assert!(!offered(t, controls::OWN_TRADE));
            assert_eq!(strategy_reason(t), Some(Reason::OneCore));
            assert!(offered(t, "toolbar.leverage"));
            let mut rows = bars::derive(
                &|k| matches!(k, "toolbar.leverage" | controls::OWN_TRADE),
                1,
                0,
            );
            place(
                &mut rows,
                Source::Move(PlaceId("trading.own_trade".into())),
                BarId::Trading,
                2,
            );
            t.backend.update(&mut t.cx, |b, cx| {
                assert!(b.install_bars(GROUP, PresetMode::Auto, Some(rows), cx));
            });
            t.settle();
            assert!(v.debug_bounds("trade-place:trading.own_trade").is_none());
            let lev = bounds(v, "toolbar-lev");
            v.simulate_click(lev.center(), Modifiers::none());
            t.settle();
            t.with_shell(|s, _, cx| {
                assert!(s.open_metric_popup.is_none());
                assert!(
                    crate::controls::TradeMetric::Lev
                        .target(s.backend.read(cx), GROUP)
                        .is_none()
                );
            });
            t.backend.update(&mut t.cx, |b, _| {
                b.layout
                    .auto_workspace_core_by_group
                    .insert(GROUP.into(), 1);
            });
            assert!(offered(t, controls::OWN_TRADE));
            assert_eq!(strategy_reason(t), None);
            t.settle();
            bounds(v, "trade-place:trading.own_trade");
        },
    );
}

/// A move can land between mouse-down and mouse-up. A valid account and market alone
/// cannot authorize the old checkbox to write on behalf of a trigger that moved.
#[test]
fn moving_the_trigger_between_mouse_down_and_up_cancels_the_old_popup_action() {
    run(
        concat!(
            module_path!(),
            "::moving_the_trigger_between_mouse_down_and_up_cancels_the_old_popup_action"
        ),
        |t, v| {
            let mut rows = bars::derive(&|k| k == TP, 1, 0);
            install(t, &rows);
            let mode = |t: &Terminal| {
                t.backend.read_with(&t.cx, |b, _| {
                    b.write_aligned_group_exit(GROUP).take_profit_mode
                })
            };
            let trigger = bounds(v, "toolbar-tp");
            v.simulate_click(trigger.center(), Modifiers::none());
            t.settle();
            let original = mode(t);
            let toggle = bounds(v, "toolbar-tp-ext:box");
            v.simulate_click(toggle.center(), Modifiers::none());
            t.settle();
            let selected = mode(t);
            assert_ne!(
                original, selected,
                "the current checkbox must accept a click"
            );
            let at = bounds(v, "toolbar-tp-ext:box").center();
            v.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
            place(
                &mut rows,
                Source::Move(PlaceId("trading.take_profit".into())),
                BarId::Trading,
                0,
            );
            t.backend.update(&mut t.cx, |b, cx| {
                assert!(b.install_bars(GROUP, PresetMode::Manual, Some(rows), cx));
            });
            v.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
            t.settle();
            assert_eq!(mode(t), selected, "a stale checkbox changed the exit mode");
            t.with_shell(|s, _, _| assert!(s.open_metric_popup.is_none()));
            assert!(bounds(v, "toolbar-tp").left() < trigger.left());
        },
    );
}

/// A surviving copy of TP must neither retain a popup nor claim its old focus.
#[test]
fn removing_the_clicked_take_profit_dismisses_only_its_popup() {
    run(
        concat!(
            module_path!(),
            "::removing_the_clicked_take_profit_dismisses_only_its_popup"
        ),
        |t, v| {
            let mut rows = bars::derive(&|key| key == TP, 1, 0);
            let copy = place(
                &mut rows,
                Source::Duplicate(PlaceId("trading.take_profit".into())),
                BarId::Trading,
                3,
            );
            install(t, &rows);
            let clicked = bounds(v, "toolbar-tp");
            v.simulate_click(clicked.center(), Modifiers::none());
            t.settle();
            let popup = bounds(v, "toolbar-tp-popover:popup");
            assert!(
                (popup.left() - clicked.left()).abs() <= px(2.),
                "{popup:?} {clicked:?}"
            );
            t.act(|s, w, cx| s.tp_input.update(cx, |input, cx| input.focus(w, cx)));
            edit::apply(&mut rows, &BarOp::Remove(copy), 0).unwrap();
            install(t, &rows);
            t.with_shell(|s, w, cx| {
                assert!(
                    s.open_metric_popup.is_none(),
                    "the other TP inherited a popup"
                );
                assert!(!s.tp_input.read(cx).focus_handle(cx).is_focused(w));
            });
            assert!(v.debug_bounds("toolbar-tp-popover:popup").is_none());
            assert!(v.debug_bounds("toolbar-tp").is_some());
        },
    );
}

/// Editing S2 or B2 on the second strip selects the same live slot. Removing that copy
/// drops an unsubmitted sell and keeps a size that was already applied on Change.
#[test]
fn duplicate_strips_share_the_selection_but_do_not_inherit_the_editor() {
    run(
        concat!(
            module_path!(),
            "::duplicate_strips_share_the_selection_but_do_not_inherit_the_editor"
        ),
        |t, v| {
            // Keep the two-cell copy on B1 and B2 while checking shared selection.
            t.backend
                .update(&mut t.cx, |b, _| b.set_order_size_sel(GROUP, 0));
            for sell in [false, true] {
                let mut rows = bars::derive(&|_| false, 4, 4);
                let (id, selector) = if sell {
                    ("trading.sell_buttons", "toolbar-sell-caption")
                } else {
                    ("trading.size_buttons", "toolbar-size-caption")
                };
                let copy = place(
                    &mut rows,
                    Source::Duplicate(PlaceId(id.into())),
                    BarId::Trading,
                    3,
                );
                edit::apply(
                    &mut rows,
                    &BarOp::SetCount {
                        place: copy.clone(),
                        count: 2,
                    },
                    0,
                )
                .unwrap();
                install(t, &rows);
                let second = bounds(v, selector);
                let old = t.backend.read_with(&t.cx, |b, _| {
                    b.write_aligned_group_exit(GROUP).fixed_sell_pcts
                });
                double_click(t, v, point(second.right() - px(12.), second.center().y));
                t.with_shell(|s, w, cx| {
                    let b = s.backend.read(cx);
                    let input = if sell {
                        assert_eq!(b.write_aligned_group_exit(GROUP).fixed_sell_slot, Some(2));
                        &s.sell_input
                    } else {
                        assert_eq!(b.write_aligned_order_sizes(GROUP).1, 1);
                        &s.size_input
                    };
                    assert!(input.read(cx).focus_handle(cx).is_focused(w));
                });
                v.simulate_input("37");
                t.settle();
                edit::apply(&mut rows, &BarOp::Remove(copy), 0).unwrap();
                install(t, &rows);
                t.with_shell(|s, w, cx| {
                    assert!(s.size_edit.is_none() && s.sell_edit.is_none());
                    for input in [&s.size_input, &s.sell_input] {
                        assert!(!input.read(cx).focus_handle(cx).is_focused(w));
                    }
                    let b = s.backend.read(cx);
                    assert_eq!(b.write_aligned_order_sizes(GROUP).0[1], 37.);
                    assert_eq!(b.write_aligned_group_exit(GROUP).fixed_sell_pcts, old);
                });
            }
        },
    );
}

/// A control can remain in the preset with a valid target while the row stops painting
/// its trigger. Reopening the window at full width must not restore the old edit.
#[test]
fn folding_a_placed_editor_releases_its_input_before_blur() {
    run(
        concat!(
            module_path!(),
            "::folding_a_placed_editor_releases_its_input_before_blur"
        ),
        |t, v| {
            let mut rows = bars::derive(&|k| k == TP, 1, 2);
            for n in 0..8 {
                place(
                    &mut rows,
                    Source::Duplicate(PlaceId("trading.stop_loss".into())),
                    BarId::Trading,
                    2 + n,
                );
            }
            install(t, &rows);
            let original = t.backend.read_with(&t.cx, |b, _| {
                b.write_aligned_group_exit(GROUP).fixed_sell_pcts
            });
            for sell in [true, false] {
                if sell {
                    let strip = bounds(v, "toolbar-sell-caption");
                    double_click(t, v, point(strip.right() - px(12.), strip.center().y));
                    v.simulate_input("37");
                } else {
                    let tp = bounds(v, "toolbar-tp");
                    v.simulate_click(tp.center(), Modifiers::none());
                    t.settle();
                    t.act(|s, w, cx| s.tp_input.update(cx, |input, cx| input.focus(w, cx)));
                }
                let held = t.with_shell(|s, w, cx| {
                    let input = if sell { &s.sell_input } else { &s.tp_input };
                    let handle = input.read(cx).focus_handle(cx);
                    assert!(handle.is_focused(w));
                    handle
                });
                v.simulate_resize(size(px(700.), px(900.)));
                t.settle();
                t.with_shell(|s, w, cx| {
                    assert!(!held.is_focused(w));
                    assert!(s.sell_edit.is_none() && s.open_metric_popup.is_none());
                    assert_eq!(
                        s.backend
                            .read(cx)
                            .write_aligned_group_exit(GROUP)
                            .fixed_sell_pcts,
                        original
                    );
                });
                v.simulate_resize(size(px(1800.), px(900.)));
                t.settle();
                assert!(v.debug_bounds("toolbar-tp-popover:popup").is_none());
                assert!(v.debug_bounds("toolbar-sell-caption").is_some());
            }
        },
    );
}

/// Fit whole controls, keep the prefix on screen, and make the hidden Live button operable.
#[test]
fn the_overflow_keeps_the_tail_accessible_at_both_zooms_in_every_language() {
    run(
        concat!(
            module_path!(),
            "::the_overflow_keeps_the_tail_accessible_at_both_zooms_in_every_language"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let mut rows = bars::derive(&|k| k == "toolbar.live", 4, 0);
            for n in 0..13 {
                place(
                    &mut rows,
                    Source::Duplicate(PlaceId("trading.stop_loss".into())),
                    BarId::Trading,
                    2 + n,
                );
            }
            install(t, &rows);
            v.simulate_resize(size(px(GROUP_WINDOW_MIN_W), px(GROUP_WINDOW_MIN_H)));
            for zoom in [1., 2.] {
                v.update(|w, app| {
                    moon_ui::MoonTheme::install_config(
                        crate::startup::moon_theme_config_for_presentation(
                            UiThemeMode::Light,
                            zoom,
                        ),
                        app,
                    );
                    w.set_content_zoom(zoom, app);
                });
                for language in Language::ALL {
                    rust_i18n::set_locale(language.code());
                    t.settle();
                    let first = bounds(v, "toolbar-size-caption");
                    let last = bounds(v, "toolbar-sl");
                    let more = bounds(v, "trading-overflow");
                    let right = v.update(|w, _| w.viewport_size().width);
                    assert!(first.left() >= px(0.) && first.right() <= last.left());
                    assert!(
                        last.right() <= more.left() && more.right() <= right,
                        "{last:?} {more:?} {right:?}"
                    );
                    assert!(v.debug_bounds("trade-place:trading.live").is_none());
                }
            }
            let more = bounds(v, "trading-overflow");
            let zoom = v.update(|w, _| w.content_zoom());
            v.simulate_click(more.center().map(|x| x * zoom), Modifiers::none());
            t.settle();
            let live = bounds(v, "trade-place:trading.live");
            let viewport = v.update(|w, _| w.viewport_size());
            assert!(live.bottom() <= viewport.height && live.right() <= viewport.width);
            let old = t.backend.read_with(&t.cx, |b, _| b.follow);
            v.simulate_click(live.center().map(|x| x * zoom), Modifiers::none());
            t.settle();
            assert_ne!(t.backend.read_with(&t.cx, |b, _| b.follow), old);
        },
    );
}
