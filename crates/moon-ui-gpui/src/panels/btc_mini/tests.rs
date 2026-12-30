// Explicit imports (not `use super::*`): the panel module re-exports `gpui::*`, whose `test`
// macro would shadow the built-in `#[test]`.
use super::facts::{self, Candidate, Held, RefChange};
use crate::design;
use gpui::{
    AppContext, Context, IntoElement, ParentElement, Render, Styled, TestAppContext,
    VisualTestContext, Window, div, px, size,
};
use moon_core::config::UiThemeMode;
use moon_core::config::layout::{MiniCoin, WindowLayout};
use moon_ui::{MoonTheme, Panel};
use rust_i18n::t;

/// A synthetic core may retain a stale catalog while disconnected.
fn cand(core: u64, connected: bool, market: Option<&str>) -> Candidate {
    Candidate {
        core,
        connected,
        market: market.map(str::to_string),
    }
}

/// The chart core wins when it is connected and lists BTC; otherwise the first such core in
/// workspace order; otherwise nothing.
#[test]
fn pick_prefers_chart_core_then_first_allowed_core_then_none() {
    let cores = [
        cand(1, false, Some("BTCUSDT")),
        cand(2, true, None),
        cand(3, true, Some("BTC-USDT")),
        cand(4, true, Some("BTCUSDC")),
    ];
    assert_eq!(
        facts::pick_market(Some(4), &cores),
        Some((4, "BTCUSDC".to_string()))
    );
    // A disconnected or BTC-less chart core falls through to workspace order.
    assert_eq!(
        facts::pick_market(Some(1), &cores),
        Some((3, "BTC-USDT".to_string()))
    );
    assert_eq!(
        facts::pick_market(Some(2), &cores),
        Some((3, "BTC-USDT".to_string()))
    );
    assert_eq!(
        facts::pick_market(
            None,
            &[cand(1, false, Some("BTCUSDT")), cand(2, true, None)]
        ),
        None
    );
}

/// One retain per pick: a switch releases the old and retains the new, an unchanged pick does
/// nothing, no BTC releases, and the panel's teardown gives back what it holds.
#[test]
fn retain_lifecycle_switch_none_and_drop() {
    let a = (1, "BTCUSDT".to_string());
    let b = (2, "BTCUSDT".to_string());
    let mut held = Held::default();
    assert_eq!(
        held.switch(Some(a.clone())),
        RefChange {
            release: None,
            retain: Some(a.clone())
        }
    );
    assert_eq!(held.switch(Some(a.clone())), RefChange::default());
    assert_eq!(
        held.switch(Some(b.clone())),
        RefChange {
            release: Some(a),
            retain: Some(b.clone())
        }
    );
    assert_eq!(
        held.switch(None),
        RefChange {
            release: Some(b.clone()),
            retain: None
        }
    );
    assert_eq!(held.take(), None);
    held.switch(Some(b.clone()));
    assert_eq!(held.take(), Some(b));
    assert_eq!(held.take(), None);
}

/// At 240 px the one-line caption fits with a large BTC price and wide deltas, in every language
/// and both themes. The unavailable market must be identified in every locale.
#[gpui::test]
fn btc_mini_states_fit_at_240px_light_and_dark(cx: &mut TestAppContext) {
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    for mode in [UiThemeMode::Light, UiThemeMode::Dark] {
        cx.update(|app| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.0),
                app,
            )
        });
        for language in moon_core::config::Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            let window = cx.add_window(|_, _| CaptionProbe);
            let mut visual = VisualTestContext::from_window(window.into(), cx);
            visual.update(|window, app| {
                let _ = window.draw(app);
            });
            let row = visual.debug_bounds("btc-mini-caption").expect("caption");
            let line = visual
                .debug_bounds("btc-mini-caption-price")
                .expect("price");
            assert!(
                line.size.height > px(0.0)
                    && row.top() <= line.top()
                    && row.bottom() >= line.bottom(),
                "caption {row:?} clips the price line {line:?}"
            );
            let window = cx.open_window(size(px(240.), px(92.)), |_, _| MiniProbe(false));
            let mut view = gpui::VisualTestContext::from_window(window.into(), cx);
            view.update(|window, app| {
                let _ = window.draw(app);
            });
            let price = view.debug_bounds("btc-mini-caption-price").expect("price");
            let end = view.debug_bounds("btc-caption-end").expect("24h change");
            let caption = view.debug_bounds("btc-mini-caption").expect("caption");
            assert!(price.origin.x >= caption.origin.x && end.right() <= caption.right());
            assert!(price.origin.y < end.bottom() && end.origin.y < price.bottom());
            view.update(|_, app| {
                assert!(
                    design::mono_caption_text_width(app, "123456.78", 600.)
                        <= f32::from(price.size.width) + 1.
                );
            });
            for (coin, expected) in [(MiniCoin::Btc, "BTC"), (MiniCoin::Eth, "ETH-USDT")] {
                let empty = super::empty_text(coin);
                assert!(empty.contains(expected) && !empty.contains("%{"));
                assert!(coin == MiniCoin::Btc || !empty.contains("BTC"));
            }
        }
    }
}

/// A switch on the same core must move the subscription even if the core ID is unchanged.
#[test]
fn btc_mini_switch_releases_old_pair_and_restores_the_choice() {
    let mut layout = WindowLayout::default();
    let mut held = Held::restore(&layout, "A");
    let mut dirty = false;
    let pick = |coin| {
        let candidate = Candidate::resolve(7, true, coin, |symbol, quote| match (symbol, quote) {
            ("BTC", None) => Some("BTCUSDT".into()),
            ("ETH", Some("USDT")) => Some("ETH-USDT".into()),
            _ => None,
        });
        facts::pick_market(Some(7), &[candidate])
    };
    let btc = (7, "BTCUSDT".to_owned());
    let eth = (7, "ETH-USDT".to_owned());
    let initial = held.coin;
    assert_eq!(
        held.select(initial, pick(initial), "A", &mut layout, &mut dirty)
            .retain,
        Some(btc.clone())
    );
    assert!(!dirty);
    assert_eq!(
        held.select(
            MiniCoin::Eth,
            pick(MiniCoin::Eth),
            "A",
            &mut layout,
            &mut dirty
        ),
        RefChange {
            release: Some(btc),
            retain: Some(eth.clone()),
        }
    );
    assert!(dirty);
    let restored: WindowLayout =
        serde_json::from_slice(&serde_json::to_vec(&layout).expect("save")).expect("restore");
    assert_eq!(pick(Held::restore(&restored, "A").coin), Some(eth.clone()));
    assert_eq!(restored.mini_coin("B"), MiniCoin::Btc);
    dirty = false;
    let unavailable = held.select(MiniCoin::Btc, None, "A", &mut layout, &mut dirty);
    assert_eq!(unavailable.release, Some(eth));
    assert_eq!(unavailable.retain, None);
    assert!(dirty);
    assert_eq!(layout.mini_coin("A"), MiniCoin::Btc);
}

/// A rail change must rebind both interests even when the price repaint gate is closed.
#[test]
fn rail_replaces_mini_market_in_both_panels() {
    use crate::{panels::common::tests::with_panel, test_support::fixtures};
    use moon_core::{
        config::WorkspaceMode,
        feed::{Level, OrderBook},
        market::{MarketQuantityUnit, OrderSizeRules},
    };
    const GROUP: &str = "UNIT_01";
    with_panel(
        concat!(module_path!(), "::rail_replaces_mini_market_in_both_panels"),
        |t| {
            t.backend.update(&mut t.app, |b, c| {
                *b.session.store_mut() = fixtures::core_store(3, 0, 0, 0, 0);
                b.layout
                    .mini_coin_by_group
                    .insert(GROUP.into(), MiniCoin::Eth);
                let source = b.session.market_source();
                for (core, price) in [(1, 100.), (2, 200.)] {
                    source.seed_market(
                        core,
                        "ETHUSDT",
                        core as f64,
                        OrderSizeRules {
                            unit: MarketQuantityUnit::Coins,
                            min_order_usd: Some(1.),
                        },
                        &OrderBook {
                            bids: vec![Level { price, qty: 1. }],
                            asks: vec![Level {
                                price: price + 2.,
                                qty: 1.,
                            }],
                        },
                    );
                    assert_eq!(
                        source
                            .catalog_lookup(core)
                            .unwrap()
                            .exact_pair("ETH", "USDT")
                            .as_deref(),
                        Some("ETHUSDT")
                    );
                }
                b.initialize_main_chart_target(GROUP, Some((1, "XALPHAUSDT".into())));
                assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c));
                assert!(b.select_auto_workspace_core(GROUP, Some(2), c));
            });
            let panels =
                ["BtcMini", "BtcMini~copy"].map(|name| t.detached::<super::BtcMiniPanel>(name));
            for (mode, rail, expected) in [
                (WorkspaceMode::AutoTrading, Some(2), Some(2)),
                (WorkspaceMode::AutoTrading, Some(3), None),
                (WorkspaceMode::AutoTrading, None, Some(1)),
                (WorkspaceMode::AutoTrading, Some(2), Some(2)),
                (WorkspaceMode::Classic, None, Some(1)),
            ] {
                t.backend.update(&mut t.app, |b, c| {
                    b.set_workspace_mode(GROUP, mode, c);
                    if mode == WorkspaceMode::AutoTrading {
                        b.select_auto_workspace_core(GROUP, rail, c);
                    }
                    assert_eq!(b.main_chart_target_ref(GROUP), Some((1, "XALPHAUSDT")));
                });
                t.app.run_until_parked();
                for panel in &panels {
                    panel.read_with(&t.app, |p, c| {
                        assert_eq!(
                            p.held.current().cloned(),
                            expected.map(|id| (id, "ETHUSDT".to_owned())),
                            "{mode:?} {rail:?}"
                        );
                        if let Some((id, market)) = p.held.current() {
                            assert_eq!(
                                p.backend
                                    .read(c)
                                    .session
                                    .market_source()
                                    .price_tick(*id, market),
                                Some(*id as f64)
                            );
                        }
                    });
                    assert_eq!(
                        t.draw_panel(panel.clone())
                            .debug_bounds("btc-mini-empty")
                            .is_some(),
                        expected.is_none()
                    );
                }
            }
        },
    );
}

/// Exercise MoonUI's real dock controls with the same selector as the mini chart.
struct HeaderProbe(MiniCoin, super::RenderGate);

impl gpui::EventEmitter<moon_ui::PanelEvent> for HeaderProbe {}

impl Panel for HeaderProbe {
    /// Keep the registry ID independent of the displayed coin.
    fn panel_name(&self) -> &'static str {
        super::PANEL_NAME
    }

    /// Use the same tab caption and activation state as the live panel.
    fn tab_name(&self, _: &gpui::App) -> Option<gpui::SharedString> {
        Some(super::dock_label(self.0, &self.1))
    }

    /// Mirror the live panel's ticker even when the inline tab is empty.
    fn overflow_label(&self, _: &gpui::App) -> Option<gpui::SharedString> {
        Some(self.0.symbol().into())
    }

    /// Let MoonUI own the activation transition, as in the real dock.
    fn set_active(&mut self, active: bool, _: &mut Window, _: &mut Context<Self>) {
        self.1.set_active(active);
    }

    /// Reserve the detach button too.
    fn detachable(&self, _: &gpui::App) -> bool {
        true
    }

    /// Run real pointer events through the production selector without a live backend.
    fn toolbar_buttons(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Vec<gpui::AnyElement>> {
        let panel = cx.weak_entity();
        let tabs = super::selector(self.0, cx, move |coin, window, cx| {
            panel.update(cx, |p, _| p.0 = coin).expect("panel");
            window.refresh();
        });
        Some(vec![tabs.into_any_element()])
    }
}

impl Render for HeaderProbe {
    /// The body starts below the header, so no header cell may extend into it.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        use gpui::InteractiveElement;
        div().size_full().debug_selector(|| "mini-body".into())
    }
}

/// Own the panel independently of the dock's short-lived render elements.
struct DockProbe(gpui::Entity<HeaderProbe>);

impl Render for DockProbe {
    /// Include the standard overflow, detach, zoom and close controls.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        moon_ui::TabPanel::new("mini-dock", vec![std::rc::Rc::new(self.0.clone())])
    }
}

/// The live panel needs a session. Pin both labels to the fixture's rules so the
/// active ticker is neither repeated on the tab nor missing from the menu.
#[test]
fn btc_mini_header_uses_the_tested_dock_label() {
    let (_, panel) = include_str!("mod.rs")
        .split_once("impl Panel for BtcMiniPanel")
        .expect("live panel");
    for (method, expected) in [
        (
            "fn tab_name(",
            "Some(dock_label(self.held.coin, &self.gate))",
        ),
        ("fn overflow_label(", "Some(self.held.coin.symbol().into())"),
    ] {
        let (_, label) = panel.split_once(method).expect(method);
        let (_, body) = label.split_once('{').expect("label body");
        let (body, _) = body.split_once('}').expect("end of label");
        assert_eq!(body.trim(), expected, "{method}");
    }
}

/// Reusing the empty active tab caption in the overflow menu leaves its checked row blank.
/// Check both picks with the narrow and wide dock controls present.
#[gpui::test]
fn btc_mini_header_names_each_coin_once(cx: &mut TestAppContext) {
    cx.update(moon_ui::init);
    for width in [178., 340.] {
        for (selected, ticker) in [(MiniCoin::Btc, "BTC"), (MiniCoin::Eth, "ETH")] {
            let panel = cx.new(|_| HeaderProbe(selected, Default::default()));
            let win = cx.open_window(size(px(width), px(205.)), |_, _| DockProbe(panel.clone()));
            let mut view = VisualTestContext::from_window(win.into(), cx);
            view.update(|window, app| {
                let _ = window.draw(app);
            });
            let btc = view.debug_bounds("moon-segment-cell:0").expect("BTC");
            let eth = view.debug_bounds("moon-segment-cell:1").expect("ETH");
            let handle = view.debug_bounds("mini-dock:tab-host:0").expect("drag tab");
            // The empty drag tab retains only MoonUI's two 8 px insets.
            assert_eq!(handle.size.width, px(16.), "{width}: {handle:?}");
            assert!(view.debug_bounds("moon-segment-cell:2").is_none());
            assert!(btc.left() >= px(0.) && btc.right() <= eth.left() && eth.right() <= px(width));
            view.update(|window, app| {
                let tab = panel.read(app).tab_name(app).expect("no panel ID fallback");
                assert!(tab.is_empty(), "{width}: {tab} repeats a switch label");
                assert_eq!(panel.read(app).overflow_label(app).as_deref(), Some(ticker));
                panel.update(app, |p, cx| {
                    p.set_active(false, window, cx);
                    assert_eq!(p.tab_name(cx).as_deref(), Some(selected.symbol()));
                    assert_eq!(p.overflow_label(cx).as_deref(), Some(ticker));
                });
                window.remove_window();
            });
        }
    }
}

/// Tickers are locale-independent. Check both choices at the requested width, dock floor
/// and preset column width, with the full header present.
#[gpui::test]
fn btc_mini_header_fits_and_switches_at_205px(cx: &mut TestAppContext) {
    cx.update(moon_ui::init);
    for mode in [
        UiThemeMode::Light,
        UiThemeMode::Dark,
        UiThemeMode::Graphite,
        UiThemeMode::Obsidian,
        UiThemeMode::LightExperimental,
        UiThemeMode::DarkExperimental,
    ] {
        cx.update(|app| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.),
                app,
            )
        });
        for width in [205., 220., 340.] {
            let panel = cx.new(|_| HeaderProbe(MiniCoin::Btc, Default::default()));
            let win = cx.open_window(size(px(width), px(205.)), |_, _| DockProbe(panel.clone()));
            let mut view = VisualTestContext::from_window(win.into(), cx);
            for coin in [MiniCoin::Eth, MiniCoin::Btc] {
                view.update(|window, app| {
                    // MoonUI caches the panel body. Repopulate its selectors on this frame.
                    window.refresh();
                    let _ = window.draw(app);
                });
                let tab = view.debug_bounds("mini-dock:tab-host:0").expect("dock tab");
                let btc = view.debug_bounds("moon-segment-cell:0").expect("BTC");
                let eth = view.debug_bounds("moon-segment-cell:1").expect("ETH");
                let body = view.debug_bounds("mini-body").expect("panel body");
                assert_eq!(btc.top(), eth.top());
                assert!(
                    btc.top() >= px(0.) && eth.bottom() <= body.top(),
                    "{btc:?} {body:?}"
                );
                assert!(
                    tab.left() >= px(0.)
                        && tab.right() + px(20.) <= btc.left()
                        && btc.right() <= eth.left()
                        && eth.right() <= px(width),
                    "{width} {mode:?} {tab:?} {btc:?} {eth:?}"
                );
                view.update(|_, app| {
                    for (label, cell) in [("BTC", btc), ("ETH", eth)] {
                        assert!(
                            design::mono_caption_text_width(app, label, 600.)
                                <= f32::from(cell.size.width)
                        );
                    }
                });
                let target = if coin == MiniCoin::Eth { eth } else { btc };
                view.simulate_click(target.center(), gpui::Modifiers::none());
                assert_eq!(view.update(|_, app| panel.read(app).0), coin);
            }
            view.update(|window, _| window.remove_window());
        }
    }
}

/// An unmeasured delta prints a dash, never a zero, by the same rule the Coins panel reads.
#[test]
fn caption_shows_unmeasured_delta_as_dash() {
    crate::test_locale::warm();
    let (_, d1h, d24h) = facts::caption(
        100.0,
        None,
        moon_core::market::measured_signed_delta(5.0, 0.0),
        moon_core::market::measured_signed_delta(5.0, 1.5),
    );
    assert_eq!(d1h, None);
    assert!(d24h.is_some());
    let text = super::caption_text("100", &d1h, &d24h);
    assert!(text.contains("—"));
}

/// Exercise the production plot and both captions with a short, irregular tape.
struct MiniProbe(bool);

impl gpui::Render for MiniProbe {
    /// Include a six-digit price, both signed changes and a distinct day reference.
    fn render(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        let line = super::history::Line {
            samples: (0..240)
                .map(|i| {
                    let x = i as f32;
                    (
                        i * 30_000,
                        if self.0 {
                            123_800. + (x / 239. * std::f32::consts::TAU).sin() * 85.
                        } else {
                            123_800. - x * 1.6 + (x * 0.1).sin() * 85. + (x * 3.4).sin() * 21.
                        },
                    )
                })
                .collect(),
            day: Some(if self.0 { 150_000. } else { 123_700. }),
        };
        let ticker = moon_core::market::MeasuredTicker {
            last: 123_456.7,
            delta_1h: Some(-12.34),
            delta_24h: Some(45.6),
        };
        super::body(
            "BTC-USDT".into(),
            Some(ticker),
            std::rc::Rc::new(line),
            Some(0.01),
            moon_ui::MoonPalette::active(cx).red,
            window,
            cx,
        )
    }
}

/// The actual preset slot must leave at least 160 pixels of plot after both captions.
#[gpui::test]
fn btc_mini_two_hour_tape_is_centered(cx: &mut TestAppContext) {
    crate::test_locale::warm();
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.),
            app,
        )
    });
    let window = cx.open_window(size(px(338.), px(210.)), |_, _| MiniProbe(true));
    let mut view = gpui::VisualTestContext::from_window(window.into(), cx);
    view.update(|window, app| {
        let _ = window.draw(app);
    });
    let plot = view.debug_bounds("btc-plot").expect("plot");
    let last = view.debug_bounds("btc-last").expect("price");
    assert!(plot.size.height >= px(160.), "{plot:?}");
    assert!((last.center().y - plot.center().y).abs() <= plot.size.height / 6.);
    let day = view
        .debug_bounds("btc-day")
        .expect("off-scale day reference");
    assert!(day.bottom() <= last.top() && day.center().y <= plot.top() + px(1.));
}

/// At the preset minimum the plot and gutter are disjoint, and both captions are visible in full.
#[gpui::test]
fn btc_mini_plot_at_300px(cx: &mut TestAppContext) {
    crate::test_locale::warm();
    for mode in [
        UiThemeMode::Light,
        UiThemeMode::Dark,
        UiThemeMode::Graphite,
        UiThemeMode::Obsidian,
        UiThemeMode::LightExperimental,
        UiThemeMode::DarkExperimental,
    ] {
        cx.update(|app| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.0),
                app,
            )
        });
        for language in moon_core::config::Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            let window = cx.open_window(size(px(300.), px(118.)), |_, _| MiniProbe(false));
            let mut view = gpui::VisualTestContext::from_window(window.into(), cx);
            view.update(|window, app| {
                let _ = window.draw(app);
            });
            let mut bounds = |id| view.debug_bounds(id).expect(id);
            let caption = bounds("btc-mini-caption");
            let pair = bounds("btc-pair");
            let price = bounds("btc-mini-caption-price");
            let end = bounds("btc-caption-end");
            let chart = bounds("btc-plot");
            let axis = bounds("btc-axis");
            let last = bounds("btc-last");
            let legend = bounds("btc-legend");
            assert!(pair.right() <= price.origin.x);
            assert!(
                price.right() <= end.origin.x && end.right() <= caption.right(),
                "{language:?} {caption:?} {end:?}"
            );
            assert!(price.origin.y < end.bottom() && end.origin.y < price.bottom());
            assert!(chart.size.height >= px(74.), "{chart:?}");
            assert!(chart.size.width >= px(180.) && chart.right() <= axis.origin.x);
            assert!(last.origin.x >= chart.right() && last.right() <= px(300.));
            assert!(last.origin.y >= caption.bottom() && last.bottom() <= legend.origin.y);
            assert!(legend.bottom() <= px(118.) && legend.right() <= px(300.));
            let levels: Vec<_> = ["btc-level-0", "btc-level-1", "btc-level-2", "btc-level-3"]
                .into_iter()
                .filter_map(|id| view.debug_bounds(id))
                .collect();
            assert!(levels.len() >= 2);
            for level in levels {
                assert!(level.origin.x >= chart.right() && level.right() <= px(300.));
                assert!(
                    level.bottom() <= last.origin.y || level.origin.y >= last.bottom(),
                    "price tag overlaps a label: {last:?}, {level:?}"
                );
            }
            view.update(|_, app| {
                assert!(
                    design::mono_caption_text_width(app, "BTC-USDT", 400.)
                        <= f32::from(pair.size.width) + 1.,
                    "{language:?} {pair:?}"
                );
                let full = format!(
                    "{} · {}",
                    t!("dock.btc_mini.ticks"),
                    t!("dock.btc_mini.reference")
                );
                assert!(
                    design::ui_caption_text_width(app, &full, 400.) <= 288.,
                    "{language:?} {full}"
                );
                assert!(
                    design::mono_caption_text_width(app, "123456.78", 400.)
                        <= f32::from(last.size.width)
                );
            });
        }
    }
}

/// Lay out the real caption with the panel's padding and fractional losses.
struct CaptionProbe;

impl Render for CaptionProbe {
    /// Keep the natural height of the price as the reference for a complete line.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonTheme::active_tokens(cx).palette;
        let (price, hour, day) = facts::caption(45_376.0, None, Some(-0.5), Some(-2.0));
        div().w(px(240.0)).px_1p5().child(super::caption_row(
            "BTC-USDT".into(),
            price,
            hour,
            day,
            p,
            window,
            cx,
        ))
    }
}

/// A copy's selector must update its journal entry even with no market catalogue.
#[test]
fn mini_coin_override_leaves_group_layout_alone() {
    use crate::test_support::fixtures;
    use moon_core::config::presets::sections::blocks::{BlockEntry, BlockSettings, BtcBlock};
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::mini_coin_override_leaves_group_layout_alone"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
                backend.update(&mut app, |backend, _| {
                    backend.presets_writable = true;
                    backend
                        .presets
                        .group_mut("A")
                        .live_manual
                        .blocks
                        .entries
                        .insert(
                            "BtcMini~ab12".into(),
                            BlockEntry {
                                settings: Some(BlockSettings::BtcMini(BtcBlock {
                                    coin: MiniCoin::Eth,
                                })),
                                ..Default::default()
                            },
                        );
                });
                app.open_window(size(px(400.), px(180.)), |window, cx| {
                    let panel = cx.new(|cx| {
                        super::BtcMiniPanel::new(backend.clone(), "A".into(), window, cx)
                    });
                    panel.update(cx, |panel, cx| {
                        panel.set_block(
                            super::BlockCx {
                                preview: None,
                                group: "A".into(),
                                name: "BtcMini~ab12".into(),
                            },
                            cx,
                        );
                        assert_eq!(panel.held.coin, MiniCoin::Eth);
                        panel.select(MiniCoin::Btc, cx);
                        assert_eq!(panel.selected_coin(backend.read(cx)), MiniCoin::Btc);
                    });
                    assert!(!backend.read(cx).layout.mini_coin_by_group.contains_key("A"));
                    moon_ui::Root::new(panel, window, cx)
                });
            });
        },
    );
}

/// Editing an inherited choice in a second tab must not publish it to the whole group.
#[test]
fn tablefix_first_edit_is_local() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::AppContext as _;
    with_panel(
        concat!(module_path!(), "::tablefix_first_edit_is_local"),
        |t| {
            t.step(|b, w, cx| {
                let panel =
                    cx.new(|cx| super::BtcMiniPanel::new(b.clone(), "UNIT_01".into(), w, cx));
                panel.update(cx, |p, cx| {
                    p.set_block(instance("BtcMini~ab12"), cx);
                    p.select(moon_core::config::layout::MiniCoin::Eth, cx);
                });
                let b = b.read(cx);
                assert!(!b.layout.mini_coin_by_group.contains_key("UNIT_01"));
                assert!(
                    b.block("UNIT_01", "BtcMini~ab12")
                        .and_then(|e| e.settings.as_ref())
                        .is_some()
                );
            });
        },
    );
}
