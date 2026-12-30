//! Exercise the real group window. All positions are observed after paint, including cached frames.

use gpui::{AppContext as _, Focusable as _, Modifiers, VisualTestContext, px, size};
use moon_core::{
    config::{
        GroupConfig, Language, UiThemeMode, WorkspaceMode,
        presets::{
            PresetMode,
            edit::bars::{self as edit, BarOp, Source},
            sections::bars::{self, BarId, BarsSection, PlaceId, controls::*},
        },
    },
    feed::{ExchangeId, FeedMsg},
    venue::CoreVenue,
};
use moon_ui::MoonPalette;

use crate::{
    chrome::{
        controls::{self, ControlHost},
        lite::LiteView,
    },
    shell::presets::tests::terminal::Terminal,
    test_support::fixtures,
    window::group_window::{GROUP_WINDOW_MIN_H, GROUP_WINDOW_MIN_W},
};

const GROUP: &str = "UNIT_01";

/// Two real fixture accounts give Overview a tempting fallback and enable every scoped face.
fn run(test: &str, check: fn(&mut Terminal)) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            let _locale = crate::test_locale::force("en");
            let mut cx = Terminal::app();
            let backend = cx.update(|app| fixtures::backend_with_cores(2, app));
            backend.update(&mut cx, |b, _| {
                *b.session.store_mut() = fixtures::core_store(2, 0, 0, 0, 0);
                for id in 1..=2 {
                    b.session
                        .seed_venue(id, CoreVenue::from_id(ExchangeId::new(id as _)), "USDT");
                    let core = b.session.store_mut().core_mut(id).expect("fixture core");
                    core.client_settings = Some(fixtures::client_settings(false, ""));
                    let mut strategy = fixtures::strategy_row(0);
                    strategy.kind = "Manual".into();
                    strategy.kind_ordinal = crate::backend::MANUAL_STRATEGY_KIND;
                    core.apply(FeedMsg::Strategies(vec![strategy]));
                }
                b.layout
                    .workspace_mode_by_group
                    .insert(GROUP.into(), WorkspaceMode::Classic);
                b.presets.group_mut(GROUP);
                b.presets_writable = true;
                b.config.groups = vec![GroupConfig::new(GROUP)];
            });
            check(&mut Terminal::open(cx, backend, GROUP, [2560., 900.], None));
        });
    });
}

/// Go through the same validated gesture that assigns identities to copies in a draft.
fn place(rows: &mut BarsSection, id: &str, duplicate: bool, row: BarId, index: usize) {
    let place = PlaceId(id.into());
    let source = if duplicate {
        Source::Duplicate(place)
    } else {
        Source::Move(place)
    };
    edit::apply(rows, &BarOp::Place { source, row, index }, 1).expect("valid placement");
}

/// Paint the stored version, letting the ordinary cache see a second frame.
fn install(t: &mut Terminal, rows: BarsSection) {
    t.backend.update(&mut t.cx, |b, cx| {
        b.install_bars(GROUP, PresetMode::Manual, Some(rows), cx);
    });
    t.settle();
}

/// Storing another strip must leave every original header edge and omission intact.
#[test]
fn editing_only_the_trading_row_preserves_the_native_header() {
    run(
        concat!(
            module_path!(),
            "::editing_only_the_trading_row_preserves_the_native_header"
        ),
        |t| {
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            t.backend.update(&mut t.cx, |b, cx| {
                b.edit_lite(GROUP, |cfg| cfg.on = false, cx)
            });
            let mut rows = bars::derive(&|_| true, 6, 6);
            place(&mut rows, "trading.take_profit", false, BarId::Trading, 0);
            for width in [960., 1094., 1280., 1600., 2560.] {
                v.simulate_resize(size(px(width), px(900.)));
                let mut measure = |t: &mut Terminal, list| {
                    t.backend.update(&mut t.cx, |b, cx| {
                        b.install_bars(GROUP, PresetMode::Manual, list, cx)
                    });
                    t.settle();
                    [
                        "edit-title",
                        "header-workspace-mode-pill",
                        "header-preset-pill",
                        "core",
                        "manual-strategies",
                        "header-ticker",
                        "header-more",
                        "window-controls",
                    ]
                    .map(|id| v.debug_bounds(id))
                };
                let original = measure(t, None);
                assert_eq!(
                    original.map(|bounds| bounds.is_some()),
                    [true, true, true, true, true, width >= 1280., false, true],
                    "native controls at {width}: {original:?}"
                );
                assert_eq!(measure(t, Some(rows.clone())), original, "width={width}");
            }
        },
    );
}

/// An unchanged visible set can still acquire a new order. A copy must not replace its original.
#[test]
fn the_cached_header_replays_the_new_order_and_both_copies() {
    run(
        concat!(
            module_path!(),
            "::the_cached_header_replays_the_new_order_and_both_copies"
        ),
        |t| {
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            let mut rows = bars::derive(&|_| true, 6, 6);
            install(t, rows.clone());
            assert!(
                v.debug_bounds("core").unwrap().right()
                    <= v.debug_bounds("header-ticker").unwrap().left()
            );
            place(&mut rows, "header.ticker", false, BarId::Header, 3);
            install(t, rows.clone());
            assert!(
                v.debug_bounds("header-ticker").unwrap().right()
                    <= v.debug_bounds("core").unwrap().left()
            );
            place(&mut rows, "header.clock", true, BarId::Header, 4);
            install(t, rows.clone());
            let copy = v
                .debug_bounds("header-place:header.clock~00000001")
                .expect("clock copy");
            let core = v.debug_bounds("core").unwrap();
            assert!(copy.right() <= core.left());
            assert!(
                core.right()
                    <= v.debug_bounds("header-place:header.clock")
                        .expect("original clock")
                        .left()
            );
            place(&mut rows, "header.clock", false, BarId::Trading, 0);
            install(t, rows);
            assert!(v.debug_bounds("header-place:header.clock").is_none());
            assert!(
                v.debug_bounds("header-place:header.clock~00000001")
                    .is_some()
            );
        },
    );
}

/// A moved strategy keeps its quick button and the slot's own right-click assignment menu.
/// Hiding this slot retires the menu even though the surrounding strategy toggle survives.
#[test]
fn a_moved_strategy_keeps_the_quick_slot_and_retires_its_menu() {
    run(
        concat!(
            module_path!(),
            "::a_moved_strategy_keeps_the_quick_slot_and_retires_its_menu"
        ),
        |t| {
            let mut rows = bars::derive(&|_| true, 6, 6);
            place(&mut rows, STRATEGY, false, BarId::Header, 3);
            let core = t.backend.update(&mut t.cx, |b, cx| {
                let core = b.scoped_trade_core(GROUP).expect("fixture account");
                b.set_manual_strat(core, true, 0);
                b.set_strat_slot_show(core, 0, false);
                cx.notify();
                core
            });
            install(t, rows);
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            let before = v
                .debug_bounds("manual-strategies")
                .expect("strategy toggle");
            t.backend.update(&mut t.cx, |b, cx| {
                b.set_strat_slot_strategy(core, 0, fixtures::strategy_row(0).name);
                b.set_strat_slot_show(core, 0, true);
                cx.notify();
            });
            t.settle();
            let row = v.debug_bounds("manual-strategies").expect("strategy row");
            assert!(
                row.size.width > before.size.width,
                "the assigned quick button never appeared: {before:?} -> {row:?}"
            );
            let at = gpui::point(row.right() - px(10.), row.center().y);
            v.simulate_mouse_down(at, gpui::MouseButton::Right, Modifiers::none());
            v.simulate_mouse_up(at, gpui::MouseButton::Right, Modifiers::none());
            t.settle();
            t.with_shell(|s, _, _| assert_eq!(s.strat_slot_menu, Some((core, 0))));
            t.backend.update(&mut t.cx, |b, cx| {
                b.set_strat_slot_show(core, 0, false);
                cx.notify();
            });
            t.settle();
            assert!(v.debug_bounds("manual-strategies").is_some());
            t.with_shell(|s, _, _| assert!(s.strat_slot_menu.is_none()));
        },
    );
}

/// The overflow is itself a popover. A click inside a child search must reach the field
/// without an outside press on the parent removing its trigger and closing the search.
#[test]
fn the_overflow_keeps_the_ticker_alive_while_typing() {
    run(
        concat!(
            module_path!(),
            "::the_overflow_keeps_the_ticker_alive_while_typing"
        ),
        |t| {
            let mut rows =
                bars::derive(&|key| matches!(key, "header.ticker" | "header.clock"), 6, 6);
            for _ in 0..12 {
                place(&mut rows, "header.clock", true, BarId::Header, 4);
            }
            install(t, rows);
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            v.simulate_resize(size(px(GROUP_WINDOW_MIN_W), px(900.)));
            t.settle();
            assert!(v.debug_bounds("header-ticker").is_none());
            let more = v.debug_bounds("header-more").expect("folded list");
            v.simulate_click(more.center(), Modifiers::none());
            t.settle();
            let ticker = v.debug_bounds("header-ticker").expect("ticker in overflow");
            v.simulate_click(ticker.center(), Modifiers::none());
            t.settle();
            let list = v
                .debug_bounds("header-ticker-list")
                .expect("search in overflow");
            let at = gpui::point(list.center().x, list.top() - px(16.));
            v.simulate_click(at, Modifiers::none());
            t.settle();
            t.with_shell(|s, w, cx| {
                assert!(
                    s.ticker_popup_open,
                    "the overflow dismissed its own nested search"
                );
                assert!(s.ticker_input.read(cx).focus_handle(cx).is_focused(w));
            });
            assert!(v.debug_bounds("header-more").is_some());
            assert!(v.debug_bounds("header-ticker-frame").is_some());
        },
    );
}

/// The legacy search started immediately below the entire title line. Its right inset
/// included every trailing cluster even when the ticker itself was shorter than the row.
#[test]
fn native_ticker_search_preserves_the_original_header_insets() {
    use crate::{
        chrome::{clock, quiet},
        design,
    };
    use moon_ui::MoonWindowFrame;

    run(
        concat!(
            module_path!(),
            "::native_ticker_search_preserves_the_original_header_insets"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, cx| {
                b.edit_lite(GROUP, |cfg| cfg.on = false, cx);
                b.header_ticker_default = None;
                b.layout.header_ticker = None;
            });
            t.settle();
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            let ticker = v.debug_bounds("header-ticker").expect("visible ticker");
            v.simulate_click(ticker.center(), Modifiers::none());
            t.settle();
            let popup = v
                .debug_bounds("header-ticker-frame")
                .expect("native picker");
            let expected = t.with_shell(|s, w, cx| {
                let gap = design::ui_px(cx, design::CHROME_GAP);
                let buttons = if design::show_custom_window_controls() {
                    gap + design::ui_px(
                        cx,
                        MoonWindowFrame::main("test-frame", 0.)
                            .show_controls(true)
                            .controls_width(),
                    )
                } else {
                    px(0.)
                };
                let right = design::ui_px(cx, design::HEADER_PAD_X)
                    + buttons
                    + px(clock::header_clock_width(&s.backend, cx) + quiet::header_quiet_width(cx))
                    + (gap * 2. + px(1.)) * 2.;
                gpui::point(
                    w.viewport_size().width - right,
                    design::header_height_px(cx),
                )
            });
            assert!(
                (popup.right() - expected.x).abs() <= px(1.),
                "{popup:?} {expected:?}"
            );
            assert!(
                (popup.top() - expected.y).abs() <= px(1.),
                "{popup:?} {expected:?}"
            );
        },
    );
}

/// A picker belongs to the clicked copy, even with another ticker still visible on the right.
#[test]
fn the_ticker_uses_its_own_bounds_and_releases_focus_on_removal() {
    run(
        concat!(
            module_path!(),
            "::the_ticker_uses_its_own_bounds_and_releases_focus_on_removal"
        ),
        |t| {
            let mut rows = bars::derive(&|_| true, 6, 6);
            place(&mut rows, "header.ticker", true, BarId::Header, 3);
            install(t, rows.clone());
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            let at = v
                .debug_bounds("header-place:header.ticker~00000001")
                .expect("left ticker");
            v.simulate_click(at.center(), Modifiers::none());
            t.settle();
            let popup = v
                .debug_bounds("header-ticker-frame")
                .expect("ticker search");
            assert!(
                (popup.right() - at.right()).abs() <= px(1.),
                "{at:?} {popup:?}"
            );
            assert!(
                (popup.top() - at.bottom()).abs() <= px(1.),
                "{at:?} {popup:?}"
            );
            let field = t.with_shell(|s, w, cx| {
                assert!(s.ticker_popup_open);
                s.ticker_input.update(cx, |input, cx| input.focus(w, cx));
                let field = s.ticker_input.read(cx).focus_handle(cx);
                assert!(field.is_focused(w));
                field
            });
            edit::apply(
                &mut rows,
                &BarOp::Remove(PlaceId("header.ticker~00000001".into())),
                2,
            )
            .unwrap();
            install(t, rows);
            assert!(v.debug_bounds("header-ticker").is_some());
            assert!(v.debug_bounds("header-ticker-frame").is_none());
            t.with_shell(|s, w, _| {
                assert!(!s.ticker_popup_open);
                assert!(!field.is_focused(w));
            });
        },
    );
}

/// A copy can fold while the required original stays on screen. Returning to the original
/// width must not restore the retired popup or transfer it to the other trigger.
#[test]
fn a_fold_retires_only_the_clicked_core_selector() {
    run(
        concat!(
            module_path!(),
            "::a_fold_retires_only_the_clicked_core_selector"
        ),
        |t| {
            let mut rows = bars::derive(&|_| true, 6, 6);
            for _ in 0..7 {
                place(&mut rows, "header.clock", true, BarId::Header, 4);
            }
            let last = rows.row(&BarId::Header).expect("header").len() - 1;
            place(&mut rows, CORE, true, BarId::Header, last);
            install(t, rows);
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            let at = v
                .debug_bounds("header-place:header.core~00000001")
                .expect("second core");
            v.simulate_click(at.center(), Modifiers::none());
            t.settle();
            t.with_shell(|s, _, _| assert!(s.header_core_selector_open));
            v.simulate_resize(size(px(GROUP_WINDOW_MIN_W), px(GROUP_WINDOW_MIN_H)));
            t.settle();
            assert!(v.debug_bounds("header-place:header.core").is_some());
            assert!(
                v.debug_bounds("header-place:header.core~00000001")
                    .is_none()
            );
            t.with_shell(|s, _, _| assert!(!s.header_core_selector_open));
            v.simulate_resize(size(px(2560.), px(900.)));
            t.settle();
            assert!(
                v.debug_bounds("header-place:header.core~00000001")
                    .is_some()
            );
            t.with_shell(|s, _, _| assert!(!s.header_core_selector_open));
        },
    );
}

/// Simulate the item queued by a chart or coin menu, without a click on the header.
fn request_gear(t: &mut Terminal) {
    use moon_core_settings::{SharedConfig, core_config_from_proto};

    let core = t.backend.update(&mut t.cx, |b, cx| {
        let core = b.scoped_trade_core(GROUP).expect("fixture account");
        assert!(b.core_belongs_to_group(GROUP, core));
        b.session.store_mut().core_mut(core).unwrap().core_config =
            Some(core_config_from_proto(&SharedConfig::default()));
        b.core_settings_goto = Some(crate::shell::CoreSettingsReveal {
            core,
            coin: "XALPHA".into(),
        });
        cx.notify();
        core
    });
    t.settle();
    t.with_shell(|s, _, cx| {
        assert!(s.core_settings_open && s.core_settings_bl_expanded);
        assert_eq!(
            s.core_settings_bl_highlight.as_ref().unwrap().coin,
            "XALPHA"
        );
        assert_eq!(s.backend.read(cx).scoped_trade_core(GROUP), Some(core));
    });
}

/// MoonPopover initially focuses its container. The requested field must receive the keyboard.
fn assert_blacklist_focus(t: &mut Terminal) -> gpui::FocusHandle {
    t.with_shell(|s, w, cx| {
        let field = s
            .core_settings_editors
            .input(crate::shell::core_settings_popup::BLACKLIST_FIELD)
            .expect("blacklist editor");
        let focus = field.read(cx).focus_handle(cx);
        assert!(focus.is_focused(w), "the shortcut lost field focus");
        focus
    })
}

/// A temporary trigger must never change the saved order, even while the draft is live.
fn external_gear(t: &mut Terminal, rows: &BarsSection) {
    let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
    assert!(v.debug_bounds("header-place:header.core_gear").is_none());
    request_gear(t);
    t.backend.read_with(&t.cx, |b, _| {
        assert_eq!(b.stored_bars(GROUP, PresetMode::Manual), Some(rows));
    });
    let gear = v
        .debug_bounds("header-place:header.core_gear")
        .expect("an unclaimed request needs a temporary header gear");
    assert!(v.debug_bounds("core-gear-popover:popup").is_some());
    assert!(v.debug_bounds("header-overflow:popup").is_none());
    let focus = assert_blacklist_focus(t);
    v.simulate_click(gear.center(), Modifiers::none());
    t.settle();
    assert!(v.debug_bounds("core-gear-popover:popup").is_none());
    assert!(v.debug_bounds("header-place:header.core_gear").is_none());
    t.with_shell(|s, w, cx| {
        assert!(!focus.is_focused(w), "the dismissed field kept focus");
        assert!(!s.core_settings_open && s.core_settings_target.is_none());
        assert_eq!(
            s.backend.read(cx).stored_bars(GROUP, PresetMode::Manual),
            Some(rows)
        );
    });
}

/// Only a request without a painted owner can reserve a temporary slot. A direct click that
/// subsequently loses its anchor must retire the popup even when the gear can be reached in More.
#[test]
fn an_external_request_reaches_the_gear_behind_more() {
    run(
        concat!(
            module_path!(),
            "::an_external_request_reaches_the_gear_behind_more"
        ),
        |t| {
            let mut rows = bars::derive(&|key| matches!(key, GEAR | "header.clock"), 6, 6);
            for _ in 0..12 {
                place(&mut rows, "header.clock", true, BarId::Header, 3);
            }
            install(t, rows.clone());
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            let gear = v
                .debug_bounds("header-place:header.core_gear")
                .expect("visible gear");
            v.simulate_click(gear.center(), Modifiers::none());
            t.settle();
            assert!(v.debug_bounds("core-gear-popover:popup").is_some());
            v.simulate_resize(size(px(GROUP_WINDOW_MIN_W), px(900.)));
            t.settle();
            assert!(v.debug_bounds("header-more").is_some());
            assert!(v.debug_bounds("core-gear-popover:popup").is_none());
            t.with_shell(|s, _, _| assert!(!s.core_settings_open));
            external_gear(t, &rows);

            // With More open the very same placement can now accept a request in the menu.
            let more = v.debug_bounds("header-more").expect("overflow");
            v.simulate_click(more.center(), Modifiers::none());
            t.settle();
            request_gear(t);
            let menu = v
                .debug_bounds("header-overflow:popup")
                .expect("open overflow");
            let gear = v
                .debug_bounds("header-place:header.core_gear")
                .expect("real gear");
            assert!(menu.contains(&gear.center()), "{gear:?} escaped {menu:?}");
            assert!(v.debug_bounds("core-gear-popover:popup").is_some());
            assert_blacklist_focus(t);
        },
    );
}

/// A coin can ask for settings while the only gear is on a different row. If that menu
/// is already open its real placement owns the popup instead of a temporary header gear.
#[test]
fn a_coin_finds_the_gear_folded_into_the_trading_row() {
    run(
        concat!(
            module_path!(),
            "::a_coin_finds_the_gear_folded_into_the_trading_row"
        ),
        |t| {
            let mut rows = bars::derive(&|key| key == GEAR, 6, 6);
            for _ in 0..5 {
                place(&mut rows, "trading.sell_buttons", true, BarId::Trading, 1);
            }
            let last = rows.row(&BarId::Trading).unwrap().len();
            place(&mut rows, GEAR, false, BarId::Trading, last);
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            v.simulate_resize(size(px(GROUP_WINDOW_MIN_W), px(900.)));
            install(t, rows.clone());
            assert!(v.debug_bounds("trade-place:header.core_gear").is_none());
            assert!(v.debug_bounds("trading-overflow").is_some());
            external_gear(t, &rows);
            assert!(v.debug_bounds("trade-overflow:popup").is_none());

            let more = v.debug_bounds("trading-overflow").unwrap();
            v.simulate_click(more.center(), Modifiers::none());
            t.settle();
            request_gear(t);
            assert_blacklist_focus(t);
            let menu = v
                .debug_bounds("trade-overflow:popup")
                .expect("open toolbar menu");
            let trigger = v
                .debug_bounds("trade-place:header.core_gear")
                .expect("moved gear");
            assert!(menu.contains(&trigger.center()));
            assert!(v.debug_bounds("core-gear-popover:popup").is_some());
            assert!(v.debug_bounds("header-place:header.core_gear").is_none());
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(b.stored_bars(GROUP, PresetMode::Manual), Some(&rows));
            });
        },
    );
}

/// Report covers the only chart strip. Opening the blacklist must leave that tab in front and
/// removing the temporary gear on close must leave the sole persisted copy in the chart.
#[test]
fn a_covered_chart_lends_the_header_a_gear_only_until_dismissal() {
    use moon_core::config::presets::{PresetNode, PresetTopology};

    run(
        concat!(
            module_path!(),
            "::a_covered_chart_lends_the_header_a_gear_only_until_dismissal"
        ),
        |t| {
            let tree = PresetTopology {
                center: PresetNode::Tabs {
                    panels: vec!["ChartTabs".into(), "Report".into()],
                    active: Some("ChartTabs".into()),
                },
                ..Default::default()
            };
            crate::shell::presets::tests::copies::choose(
                t,
                PresetMode::Manual,
                &tree,
                Default::default(),
            );
            let mut rows = bars::derive(&|_| true, 6, 6);
            place(&mut rows, GEAR, false, BarId::Chart, 0);
            install(t, rows.clone());
            assert!(t.activate_panel("Report"));
            let covered = |t: &Terminal| {
                t.backend.read_with(&t.cx, |b, _| {
                    !b.preset_charts[GROUP].by_name["ChartTabs"].visible
                })
            };
            assert!(covered(t));
            external_gear(t, &rows);
            assert!(covered(t));
        },
    );
}

/// Request visitors inside a real frame so discarded variants and their captured entities
/// belong to GPUI's draw arena. Both hosts borrow the same account snapshot under a shell lease.
struct Visitors(gpui::Entity<super::Shell>, Option<u64>);

impl gpui::Render for Visitors {
    /// Mount with and without a shell in distinct identity paths in the same frame.
    fn render(
        &mut self,
        w: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::ParentElement as _;
        self.0.update(cx, |s, cx| {
            let mut row = moon_ui::h_flex();
            let mut budgets = Vec::new();
            for key in [
                CORE,
                MARKET,
                TRADE_MODE,
                GEAR,
                BALANCE,
                STRATEGY,
                "header.clock",
                "header.quiet",
                "header.ticker",
            ] {
                for shell in [Some(cx.entity()), None] {
                    let face = controls::draw(
                        key,
                        ControlHost {
                            window: w.window_handle(),
                            group: GROUP,
                            row: &BarId::Trading,
                            host: if shell.is_some() {
                                "shell-trading"
                            } else {
                                "detached-trading"
                            },
                            place: key,
                            count: None,
                            tab: None,
                        },
                        &s.backend,
                        shell.as_ref(),
                        MoonPalette::active(cx),
                        cx,
                    );
                    let account = [MARKET, TRADE_MODE, GEAR, BALANCE, STRATEGY].contains(&key);
                    assert_eq!(
                        face.is_some(),
                        !account || self.1.is_some(),
                        "{key} {:?} shell={}",
                        self.1,
                        shell.is_some()
                    );
                    if let Some(face) = face {
                        budgets.push((key, px(face.width.ceil())));
                        row = row.child(face.mount(false).expect("visitor"));
                    }
                }
            }
            // Measure intrinsic widths before a real destination constrains each slot.
            row.on_children_prepainted(move |children, _, _| {
                assert_eq!(children.len(), budgets.len());
                for (bounds, (key, width)) in children.iter().zip(&budgets) {
                    assert!(
                        bounds.size.width <= *width + px(1.),
                        "{key} paints {bounds:?} outside its {width:?} slot"
                    );
                }
            })
        })
    }
}

/// A visited row must not borrow a leased shell, leak a fallback account or omit disabled faces.
#[test]
fn visiting_controls_follow_auto_overview_and_the_selected_account() {
    run(
        concat!(
            module_path!(),
            "::visiting_controls_follow_auto_overview_and_the_selected_account"
        ),
        |t| {
            for selected in [None, Some(2), None] {
                t.backend.update(&mut t.cx, |b, cx| {
                    b.layout
                        .workspace_mode_by_group
                        .insert(GROUP.into(), WorkspaceMode::AutoTrading);
                    b.select_auto_workspace_core(GROUP, selected, cx);
                    assert_eq!(b.scoped_trade_core(GROUP), selected);
                });
                let owner = t.shell.clone();
                let window = t.cx.open_window(size(px(4200.), px(180.)), |w, cx| {
                    let view = cx.new(|_| Visitors(owner, selected));
                    moon_ui::Root::new(view, w, cx)
                });
                let mut visual = VisualTestContext::from_window(window.into(), &t.cx);
                visual.update(|w, cx| {
                    w.refresh();
                    let _ = w.draw(cx);
                });
                if selected == Some(2) {
                    let before = t.backend.read_with(&t.cx, |b, _| {
                        (b.manual_strat_state(1), b.manual_strat_state(2).0)
                    });
                    let toggle = visual
                        .debug_bounds("manual-strategies")
                        .expect("core two strategy");
                    visual.simulate_click(toggle.center(), Modifiers::none());
                    t.backend.read_with(&t.cx, |b, _| {
                        assert_ne!(b.manual_strat_state(2).0, before.1);
                        assert_eq!(b.manual_strat_state(1), before.0);
                    });
                } else {
                    assert!(visual.debug_bounds("manual-strategies").is_none());
                }
                visual.update(|w, _| w.remove_window());
            }
        },
    );
}

/// The extra selector must change the active account and the strategy next to it must
/// follow that account. Both cores are deliberately on one venue, with one section label.
#[test]
fn a_copied_selector_redirects_the_neighbouring_strategy_to_the_chosen_core() {
    run(
        concat!(
            module_path!(),
            "::a_copied_selector_redirects_the_neighbouring_strategy_to_the_chosen_core"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                b.session
                    .seed_venue(2, CoreVenue::from_id(ExchangeId::new(1)), "USDT");
                b.set_active_trade_core(GROUP, 1);
                for core in [1, 2] {
                    b.set_manual_strat(core, false, 0);
                }
            });
            let mut rows = bars::derive(&|key| key == STRATEGY, 2, 0);
            place(&mut rows, CORE, true, BarId::Trading, 0);
            place(&mut rows, STRATEGY, false, BarId::Trading, 1);
            install(t, rows);
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            for (id, expected) in [
                ("header-core-menu:item:2", 2),
                ("header-core-menu:item:1", 1),
            ] {
                let at = v
                    .debug_bounds("trade-place:header.core~00000001")
                    .expect("copied selector");
                v.simulate_click(at.center(), Modifiers::none());
                t.settle();
                let account = v.debug_bounds(id).expect("account row");
                v.simulate_click(account.center(), Modifiers::none());
                t.settle();
                assert!(v.debug_bounds("header-core-selector:popup").is_none());
                let before = t.backend.read_with(&t.cx, |b, _| {
                    assert_eq!(b.scoped_trade_core(GROUP), Some(expected));
                    b.manual_strat_state(3 - expected)
                });
                let toggle = v
                    .debug_bounds("trade-place:header.manual_strategy")
                    .expect("MS");
                v.simulate_click(toggle.center(), Modifiers::none());
                t.settle();
                t.backend.read_with(&t.cx, |b, _| {
                    assert!(b.manual_strat_state(expected).0);
                    assert_eq!(b.manual_strat_state(3 - expected), before);
                });
            }
        },
    );
}

/// Two independent cache owners must each see changes to a visiting control.
#[test]
fn visiting_clock_and_sizes_invalidate_their_destination_keys() {
    run(
        concat!(
            module_path!(),
            "::visiting_clock_and_sizes_invalidate_their_destination_keys"
        ),
        |t| {
            let mut rows = bars::derive(&|_| true, 6, 6);
            place(&mut rows, "header.clock", false, BarId::Trading, 0);
            place(&mut rows, "trading.size_buttons", false, BarId::Header, 3);
            install(t, rows);
            let inputs = |t: &mut Terminal, row| {
                t.with_shell(|s, w, cx| {
                    let view = LiteView::resolve(s.backend.read(cx), GROUP, w.window_handle(), cx);
                    let facts = s
                        .foreign_facts(row, &view, w, cx)
                        .expect("cacheable closed controls");
                    assert_eq!(facts.len(), 1);
                    facts
                })
            };
            let sizes = inputs(t, BarId::Header);
            let clock = inputs(t, BarId::Trading);
            t.backend.update(&mut t.cx, |b, _| {
                b.layout.header_clock_zone = Some("Asia/Tokyo".into());
                b.set_order_size_value(GROUP, 0, 12345.);
            });
            assert!(clock != inputs(t, BarId::Trading));
            assert!(sizes != inputs(t, BarId::Header));
        },
    );
}

/// An extreme edited list keeps the required faces inline and folds the tail into an actual menu.
#[test]
fn the_minimum_window_keeps_required_faces_and_an_accessible_tail() {
    run(
        concat!(
            module_path!(),
            "::the_minimum_window_keeps_required_faces_and_an_accessible_tail"
        ),
        |t| {
            let mut rows = bars::derive(&|_| true, 6, 6);
            for _ in 0..18 {
                place(&mut rows, "header.clock", true, BarId::Header, 3);
            }
            install(t, rows);
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            v.simulate_resize(size(px(GROUP_WINDOW_MIN_W), px(GROUP_WINDOW_MIN_H)));
            for zoom in [1., 2.] {
                v.update(|w, cx| {
                    moon_ui::MoonTheme::install_config(
                        crate::startup::moon_theme_config_for_presentation(
                            UiThemeMode::Light,
                            zoom,
                        ),
                        cx,
                    );
                    w.set_content_zoom(zoom, cx);
                });
                for language in Language::ALL {
                    rust_i18n::set_locale(language.code());
                    t.settle();
                    let mut seen = Vec::new();
                    for id in [
                        "header-place:header.workspace_mode",
                        "header-place:header.preset",
                        "core",
                        "header-place:header.trade_mode",
                        "header-more",
                        "window-controls",
                    ] {
                        let bounds = v
                            .debug_bounds(id)
                            .unwrap_or_else(|| panic!("missing {id} at {zoom} in {language:?}"));
                        assert!(
                            bounds.left() >= px(0.)
                                && bounds.right() <= px(GROUP_WINDOW_MIN_W / zoom + 1.),
                            "{id}: {bounds:?} at {zoom} in {language:?}"
                        );
                        for (other, prior) in &seen {
                            assert!(
                                !bounds.intersects(prior),
                                "{other} {prior:?} overlaps {id} {bounds:?} at {zoom} in {language:?}"
                            );
                        }
                        seen.push((id, bounds));
                    }
                    assert!(v.debug_bounds("header-place:header.clock").is_none());
                }
            }
            // Platform pointer input includes the content zoom. The measured bounds do not.
            let zoom = v.update(|w, _| w.content_zoom());
            let more = v.debug_bounds("header-more").expect("overflow");
            v.simulate_click(more.center().map(|x| x * zoom), Modifiers::none());
            t.settle();
            let popup = v
                .debug_bounds("header-overflow:popup")
                .expect("open overflow");
            let position = popup.center().map(|x| x * zoom);
            v.simulate_mouse_move(position, None, Modifiers::none());
            v.simulate_event(gpui::ScrollWheelEvent {
                position,
                delta: gpui::ScrollDelta::Pixels(gpui::point(
                    px(0.),
                    -popup.size.height * zoom * 10.,
                )),
                ..Default::default()
            });
            t.settle();
            let last = v
                .debug_bounds("header-place:header.clock")
                .expect("open menu lost the last control");
            assert!(
                popup.contains(&last.center()),
                "last control unreachable: {last:?} in {popup:?}"
            );
        },
    );
}
