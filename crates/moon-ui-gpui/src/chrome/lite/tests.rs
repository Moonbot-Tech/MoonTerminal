use std::collections::HashSet;
use std::time::{Duration, Instant};

use moon_core::config::{LiteCfg, WindowLayout};

use crate::Backend;

use super::{BarLayout, LiteControl, LiteSection, LiteView};

/// Empty window settings draw the same Full row as an inherited, absent layout.
impl Default for LiteView {
    /// Keep synthetic reveal fixtures independent of an application or mutable backend.
    fn default() -> Self {
        Self::from_rows(inherited(None))
    }
}

/// Project the supplied legacy fixture once, just as a real group first opening would.
fn inherited(cfg: Option<&LiteCfg>) -> std::rc::Rc<BarLayout> {
    std::rc::Rc::new(BarLayout::inherited(cfg, 0))
}

/// Flash cases supply only the departing legacy layout.
fn hidden_mask(cfg: Option<&LiteCfg>) -> u64 {
    super::hidden_mask(&inherited(cfg))
}

/// Exercise both selector labels and a full account without opening a session.
struct FundedHeader {
    width: f32,
    auto: bool,
    /// The longest ticker text instead of an ordinary six-digit dollar price.
    cheap: bool,
}

impl gpui::Render for FundedHeader {
    /// Build the same rigid sections as the shell with a long account and nine-digit amounts.
    fn render(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use crate::chrome::terminal_chrome as chrome;
        use crate::design;
        use gpui::*;
        use moon_ui::{MoonPalette, MoonTag, MoonWindowFrame, h_flex};
        let width = self.width;
        let p = MoonPalette::active(cx);
        let mode = if self.auto {
            "workspace.mode.auto"
        } else {
            "workspace.mode.classic"
        };
        let name = "CORE_A".repeat(12);
        let preset = "UNIT_01".repeat(5);
        let mode = rust_i18n::t!(mode).to_string();
        let (last, currency) = if self.cheap {
            (0.000000012346, "XQUOTE")
        } else {
            (123456., "USDT")
        };
        let ticker = chrome::Ticker {
            base: "XALPHA".into(),
            currency: currency.into(),
            quote: Some(moon_core::market::MarketTickerReadout {
                last,
                delta_1h_pct: -12.3,
                delta_24h_pct: 145.6,
            }),
        };
        let balance = Some((
            moon_core::session::BalanceState::Live,
            123_456_789.12,
            987_654_321.98,
        ));
        let market = || MoonTag::new().outline().rounded_full().label("USDT");
        let state = if self.auto {
            crate::update::UpdateState::Available(moon_core::update::ReleaseVersion {
                major: 1,
                minor: 2,
                patch: 3,
            })
        } else {
            crate::update::UpdateState::Hidden
        };
        let fixed = chrome::fixed_faces(
            (mode.clone(), preset.clone()),
            chrome::header_core_pill(&name, p.accent, self.auto, width, p, cx).into_any_element(),
            Some(false),
            &state,
            width,
            cx,
        );
        let clock = design::mono_body_text_width(cx, "23:59:59", 600.)
            + 5.
            + design::mono_body_text_width(cx, "UTC", 400.);
        let mut needs = chrome::HeaderNeeds::measure(
            fixed,
            Some(market().into_any_element()),
            Some(balance),
            &ticker,
            clock,
            window,
            cx,
        );
        // Keep the 1300 px regression free of strategies. Exercise the strategy floor
        // alongside an update on the other workspace.
        if self.auto {
            needs.manual = crate::controls::manual_strategy_min_width(Some("UNIT_01"), true, cx);
        }
        let shown = needs.fit(width, &LiteView::default(), cx);
        let wrap = |id: &'static str, face: AnyElement| {
            h_flex()
                .flex_none()
                .debug_selector(move || id.into())
                .child(face)
        };
        let mut trading = design::chrome_section(cx).child(chrome::header_core_pill(
            &name, p.accent, self.auto, width, p, cx,
        ));
        if shown.badges {
            trading = trading.child(wrap("market", market().into_any_element()));
        }
        trading = trading
            .child(wrap(
                "trade",
                chrome::header_trade_mode_tag(Some(false)).unwrap(),
            ))
            .child(wrap(
                "gear",
                chrome::gear_trigger().render().into_any_element(),
            ));
        if shown.balance {
            trading = trading.child(design::chrome_divider(cx, p)).child(wrap(
                if shown.total {
                    "balance-full"
                } else {
                    "balance"
                },
                chrome::balance_label(balance, shown.total, p, cx).into_any_element(),
            ));
        }
        let mut ambient = Vec::new();
        if shown.ticker {
            ambient.push(
                wrap(
                    if shown.deltas {
                        "ticker-full"
                    } else {
                        "ticker"
                    },
                    chrome::ticker_readout(&ticker, shown.deltas, p, cx).into_any_element(),
                )
                .into_any_element(),
            );
        }
        if shown.quiet {
            if !ambient.is_empty() {
                ambient.push(design::chrome_divider(cx, p).into_any_element());
            }
            ambient.push(
                div()
                    .debug_selector(|| "quiet".into())
                    .flex_none()
                    .w(px(crate::chrome::quiet::header_quiet_width(cx)))
                    .h_full()
                    .into_any_element(),
            );
        }
        if shown.clock {
            if !ambient.is_empty() {
                ambient.push(design::chrome_divider(cx, p).into_any_element());
            }
            ambient.push(
                div()
                    .debug_selector(|| "clock".into())
                    .flex_none()
                    .whitespace_nowrap()
                    .flex()
                    .gap(px(5.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("23:59:59"))
                    .child("UTC")
                    .into_any_element(),
            );
        }
        let row = chrome::HeaderRow {
            ordered: false,
            edit_frame: None,
            brand: chrome::header_brand(
                MoonWindowFrame::main("header-brand", 0.).drag_handle(),
                shown.wordmark,
                p,
                cx,
            )
            .debug_selector(|| "plane".into())
            .into_any_element(),
            selectors: design::chrome_section(cx)
                .child(chrome::workspace_pill(
                    "header-workspace-mode-pill",
                    mode,
                    p,
                    cx,
                ))
                .child(super::preset_trigger(preset, false, false, width, cx)),
            trading,
            room: chrome::strategy_stretch(&needs, &shown)
                .debug_selector(|| "stretch".into())
                .children(shown.manual.then(|| {
                    div()
                        .debug_selector(|| "strategy".into())
                        .flex_none()
                        .h_full()
                        .w(px(needs.manual))
                })),
            update: chrome::update_button::update_button_label(&state).map(|label| {
                chrome::update_button::cluster(
                    label,
                    &state,
                    String::new(),
                    p,
                    cx,
                    width,
                    |_, _, _| {},
                )
            }),
            ambient,
        }
        .render(
            h_flex()
                .w(px(width))
                .font_family(design::mono())
                .text_size(design::t_body(cx))
                .h(design::header_height_px(cx))
                .flex_none(),
            shown.stacked,
            p,
            cx,
        );
        // The lower row in a stacked header takes the shell's full width.
        moon_ui::v_flex().w(px(width)).child(row)
    }
}

/// A fixed window breakpoint lets the preset and a long balance push Close off screen.
#[gpui::test]
fn funded_header_keeps_window_buttons(cx: &mut gpui::TestAppContext) {
    use crate::window::group_window::GROUP_WINDOW_MIN_W;
    use gpui::{px, size};
    use moon_core::config::{Language, UiThemeMode};
    crate::test_locale::warm();
    for zoom in [1., 2.] {
        cx.update(|app| {
            moon_ui::MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, zoom),
                app,
            )
        });
        for language in Language::ALL {
            if zoom == 2. && !matches!(language.code(), "ru" | "en") {
                continue;
            }
            let _locale = crate::test_locale::force(language.code());
            for (auto, cheap) in [(false, false), (true, false), (false, true), (true, true)] {
                // Wide enough for every readout whole. The longer price needs a wider row.
                let widest = if cheap { 3000 } else { 2600 };
                let win = cx.open_window(size(px(widest as f32), px(110.)), |_, _| FundedHeader {
                    width: 1300.,
                    auto,
                    cheap,
                });
                let mut visual = gpui::VisualTestContext::from_window(win.into(), cx);
                let mut readouts = std::collections::HashMap::new();
                let mut full_width = None;
                for outer in [1300, widest, 1110, 1111]
                    .into_iter()
                    .chain((GROUP_WINDOW_MIN_W as usize..=widest).step_by(20))
                {
                    let width = outer as f32 / zoom;
                    win.update(cx, |probe, _, cx| {
                        probe.width = width;
                        cx.notify();
                    })
                    .unwrap();
                    visual.update(|window, app| {
                        let _ = window.draw(app);
                    });
                    let controls = visual.debug_bounds("window-controls").expect("frame");
                    assert!(
                        controls.right() <= px(width),
                        "{outer} {zoom} {} {auto} {controls:?}",
                        language.code()
                    );
                    if crate::design::show_custom_window_controls() {
                        let group =
                            moon_ui::MoonWindowFrame::main("test-frame", 0.).show_controls(true);
                        assert_eq!(controls.size.width, px(group.controls_width()));
                    }
                    let mut visible = Vec::new();
                    for id in [
                        "plane",
                        "header-workspace-mode-pill",
                        "header-preset-pill",
                        "core",
                        "market",
                        "trade",
                        "gear",
                        "balance",
                        "balance-full",
                        "strategy",
                        "terminal-update",
                        "ticker",
                        "ticker-full",
                        "quiet",
                        "clock",
                        "window-controls",
                    ] {
                        let Some(rect) = visual.debug_bounds(id) else {
                            assert!(
                                !matches!(
                                    id,
                                    "plane"
                                        | "header-workspace-mode-pill"
                                        | "header-preset-pill"
                                        | "core"
                                        | "gear"
                                        | "trade"
                                ),
                                "missing {id}"
                            );
                            continue;
                        };
                        assert!(
                            rect.left() >= px(0.) && rect.right() <= px(width),
                            "{outer} {zoom} {id} {rect:?}"
                        );
                        // A readout can switch faces, but neither face can shrink or wrap.
                        if matches!(
                            id,
                            "clock" | "ticker" | "ticker-full" | "balance" | "balance-full"
                        ) {
                            let reference = readouts.entry(id).or_insert(rect.size);
                            assert!(
                                (reference.width - rect.size.width).abs() <= px(1.)
                                    && (reference.height - rect.size.height).abs() <= px(1.),
                                "{outer} {zoom} {id} {rect:?} vs {reference:?}"
                            );
                        }
                        for (other, prior) in &visible {
                            assert!(
                                !rect.intersects(prior),
                                "{outer} {zoom} {id} {rect:?} overlaps {other} {prior:?}"
                            );
                        }
                        visible.push((id, rect));
                    }
                    let has = |name| visible.iter().any(|(id, _)| *id == name);
                    assert!(!has("ticker-full") || has("balance-full"));
                    assert!(!has("ticker") || has("balance-full"));
                    assert!(!has("balance-full") || has("clock"));
                    assert!(!has("clock") || has("balance") || has("balance-full"));
                    assert!(!has("balance") || has("market"));
                    assert_eq!(has("market"), has("quiet"));
                    let stretch = visual.debug_bounds("stretch").expect("strategy space");
                    let strategy = visual.debug_bounds("strategy");
                    if auto && width >= GROUP_WINDOW_MIN_W {
                        assert!(strategy.is_some(), "no strategy at {width}");
                    }
                    if let Some(ms) = strategy {
                        assert!(
                            ms.right() <= stretch.right(),
                            "strategy clipped at {width}: {ms:?} in {stretch:?}"
                        );
                    }
                    // Measure the full row once, independently of the fit calculation.
                    // Even with both names at their ceiling it must remain complete
                    // everywhere the wide layout's rigid children and strategy floor fit.
                    if outer == widest && zoom == 1. {
                        full_width = Some(
                            width - stretch.size.width.as_f32()
                                + strategy.map_or(0., |ms| ms.size.width.as_f32())
                                + 4.,
                        );
                    }
                    if (outer == widest && zoom == 1.)
                        || full_width.is_some_and(|minimum| width >= minimum)
                    {
                        let brand = visual.debug_bounds("plane").expect("brand");
                        let extra =
                            visual.update(|_, app| crate::design::header_wordmark_width(app));
                        assert!(brand.size.width > px(extra), "wordmark missing at {width}");
                        for id in ["ticker-full", "balance-full", "clock"] {
                            assert!(
                                visual.debug_bounds(id).is_some(),
                                "missing {id} at {width} with full row needing {full_width:?}"
                            );
                        }
                    }
                }
                visual.update(|window, _| window.remove_window());
            }
        }
    }
}

/// Feed synthetic names and a failed update into the production header layout.
struct PresetHeader(f32, String, bool);

impl gpui::Render for PresetHeader {
    /// Use the real pills, trading status, updater and frame controls without starting services.
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use crate::chrome::terminal_chrome as chrome;
        use crate::design;
        use gpui::{IntoElement, ParentElement, Styled, px};
        use moon_ui::{MoonPalette, MoonWindowFrame, h_flex};
        let p = MoonPalette::active(cx);
        let state = crate::update::UpdateState::Failed {
            version: moon_core::update::ReleaseVersion {
                major: 1,
                minor: 2,
                patch: 3,
            },
            message: "synthetic".into(),
        };
        let row = chrome::HeaderRow {
            ordered: false,
            edit_frame: None,
            brand: chrome::header_brand(
                MoonWindowFrame::main("header-brand", 0.).drag_handle(),
                !design::header_stacked(cx, self.0),
                p,
                cx,
            )
            .into_any_element(),
            selectors: design::chrome_section(cx)
                .child(chrome::workspace_pill(
                    "header-workspace-mode-pill",
                    rust_i18n::t!("workspace.mode.classic").to_string(),
                    p,
                    cx,
                ))
                .child(super::preset_trigger(
                    self.1.clone(),
                    self.2,
                    false,
                    self.0,
                    cx,
                )),
            trading: design::chrome_section(cx)
                .child(chrome::header_core_pill(
                    &self.1, p.accent, false, self.0, p, cx,
                ))
                .children(chrome::header_trade_mode_tag(Some(false)))
                .child(chrome::gear_trigger().render()),
            room: h_flex().flex_1().min_w_0(),
            update: Some(chrome::update_button::cluster(
                chrome::update_button::update_button_label(&state).expect("retry"),
                &state,
                String::new(),
                p,
                cx,
                self.0,
                |_, _, _| {},
            )),
            ambient: Vec::new(),
        };
        row.render(
            h_flex()
                .w(px(self.0))
                .h(design::header_height_px(cx))
                .flex_none(),
            design::header_stacked(cx, self.0),
            p,
            cx,
        )
    }
}

/// The label and arrow are one centered row with the same spacing in both pickers.
fn assert_selector_spacing(visual: &mut gpui::VisualTestContext) {
    let mut previous = None;
    for (pill, label, caret) in [
        (
            "header-workspace-mode-pill",
            "header-workspace-mode-pill-label",
            "header-workspace-mode-pill-caret",
        ),
        (
            "header-preset-pill",
            "header-preset-pill-label",
            "header-preset-pill-caret",
        ),
    ] {
        let pill = visual.debug_bounds(pill).expect("pill");
        let label = visual.debug_bounds(label).expect("label");
        let caret = visual.debug_bounds(caret).expect("caret");
        let close = |a: gpui::Pixels, b: gpui::Pixels| {
            assert!((a - b).abs() <= gpui::px(1.), "{a:?} vs {b:?}")
        };
        close(label.center().y, caret.center().y);
        close(pill.center().y, caret.center().y);
        let gap = caret.left() - label.right();
        let pad = label.left() - pill.left();
        assert!(gap > gpui::px(0.) && gap <= pad);
        close(pad, pill.right() - caret.right());
        if let Some((other_pad, other_gap)) = previous {
            close(pad, other_pad);
            close(gap, other_gap);
        }
        previous = Some((pad, gap));
    }
}

/// A long preset keeps a readable label budget while the ring leaves both hitboxes unchanged.
#[gpui::test]
fn preset_header_pills_fit_with_and_without_highlight(cx: &mut gpui::TestAppContext) {
    use crate::design::COMPACT_HEADER_W;
    use crate::window::group_window::GROUP_WINDOW_MIN_W;
    use gpui::px;
    use moon_core::config::UiThemeMode;
    crate::test_locale::warm();
    for theme in [
        UiThemeMode::Light,
        UiThemeMode::Dark,
        UiThemeMode::Graphite,
        UiThemeMode::Obsidian,
        UiThemeMode::LightExperimental,
        UiThemeMode::DarkExperimental,
    ] {
        cx.update(|app| {
            moon_ui::MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(theme, 1.),
                app,
            )
        });
        for code in ["en", "ru", "es", "uk", "tr", "pt", "vi", "zh"] {
            let _locale = crate::test_locale::force(code);
            for (width, stacked) in [
                (COMPACT_HEADER_W / 2., true),
                (COMPACT_HEADER_W / 1.25, true),
                (COMPACT_HEADER_W, true),
                (GROUP_WINDOW_MIN_W, false),
                (2090., false),
            ] {
                let mut plain = None;
                for highlighted in [false, true] {
                    let window = cx.open_window(gpui::size(px(width), px(110.)), move |_, _| {
                        PresetHeader(width, "W".repeat(64), highlighted)
                    });
                    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
                    visual.update(|window, app| {
                        let _ = window.draw(app);
                    });
                    let mode = visual
                        .debug_bounds("header-workspace-mode-pill")
                        .expect("mode");
                    let preset = visual.debug_bounds("header-preset-pill").expect("preset");
                    assert!(preset.left() > mode.right() && preset.right() <= px(width));
                    let core = visual.debug_bounds("core").expect("core");
                    let controls = visual
                        .debug_bounds("window-controls")
                        .expect("window controls");
                    let update = visual
                        .debug_bounds("terminal-update")
                        .expect("retry update");
                    assert!(
                        controls.right() <= px(width)
                            && (!crate::design::show_custom_window_controls()
                                || controls.size.width > px(0.)),
                        "{width} {code} {controls:?}"
                    );
                    assert!(
                        update.size.width > px(0.)
                            && update.right() <= px(width)
                            && update.left() >= core.right(),
                        "{width} {code} {update:?} {core:?}"
                    );
                    assert_eq!(
                        core.top() >= preset.bottom(),
                        stacked,
                        "{width} {code} {theme:?}"
                    );
                    if stacked {
                        assert!(
                            controls.left() >= preset.right() && update.top() >= preset.bottom(),
                            "{width} {code} {controls:?} {preset:?} {update:?}"
                        );
                    } else {
                        assert!(
                            core.left() > preset.right() && controls.left() > update.right(),
                            "{width} {code} {controls:?} {update:?}"
                        );
                    }
                    assert_eq!(preset.size.height, mode.size.height);
                    let minimum = if width < COMPACT_HEADER_W {
                        30.
                    } else if width == COMPACT_HEADER_W {
                        55.
                    } else {
                        120.
                    };
                    assert!(
                        preset.size.width >= px(minimum) && preset.size.width < px(210.),
                        "{code} {width} {preset:?}"
                    );
                    assert_selector_spacing(&mut visual);
                    if let Some(bounds) = plain {
                        assert_eq!(preset, bounds);
                    }
                    plain = Some(preset);
                    visual.update(|window, _| window.remove_window());
                }
            }
        }
    }
}

/// Protects the persisted ids: two controls sharing a key would share one saved choice, so hiding
/// one would silently hide the other on the next start.
#[test]
fn every_control_has_its_own_stable_key_and_label() {
    for (index, control) in LiteControl::ALL.into_iter().enumerate() {
        assert_eq!(control.bit(), 1_u64 << index, "{control:?}");
    }
    let keys: HashSet<_> = LiteControl::ALL.iter().map(|c| c.key()).collect();
    assert_eq!(keys.len(), LiteControl::ALL.len());
    let labels: HashSet<_> = LiteControl::ALL.iter().map(|c| c.label_key()).collect();
    assert_eq!(labels.len(), LiteControl::ALL.len());
    // These keys reach t! indirectly. Locale parity checks the other dictionaries against English.
    let _locale = crate::test_locale::force("en");
    for key in labels {
        let text = rust_i18n::t!(key);
        assert!(!text.trim().is_empty() && text != key, "{key}");
    }
}

/// Required controls survive all inherited visibility overrides. The size strip keeps
/// at least one slot, and the pinned mode selector ignores even an explicit false.
#[test]
fn the_never_hidden_controls_survive_any_stored_choice() {
    let keys: Vec<_> = LiteControl::ALL.iter().map(|c| c.key()).collect();
    for never in ["header.core", "header.trade_mode", "toolbar.stop_loss"] {
        assert!(!keys.contains(&never), "{never} must not be a Lite control");
    }
    let mut cfg = LiteCfg {
        on: true,
        ..LiteCfg::default()
    };
    for control in LiteControl::ALL {
        cfg.set_shown(control.key(), control.lite_default(), false);
    }
    cfg.size_buttons = 0;
    let view = LiteView {
        bars: inherited(Some(&cfg)),
        reveal: None,
        ..LiteView::default()
    };
    assert!(view.shows(LiteControl::WorkspaceMode));
    assert!(view.shows(LiteControl::SizeButtons));
    assert_eq!(view.size_buttons(), 1);
    assert!(
        !view.shows(LiteControl::Clock),
        "a toggle control obeys the stored choice"
    );
}

/// Protects the newcomer set the developer specified: what a fresh Lite profile shows.
#[test]
fn the_newcomer_set_matches_the_specification() {
    let view = LiteView {
        bars: inherited(Some(&LiteCfg {
            on: true,
            ..LiteCfg::default()
        })),
        reveal: None,
        ..LiteView::default()
    };
    let shown: Vec<_> = LiteControl::ALL
        .into_iter()
        .filter(|&c| view.shows(c))
        .collect();
    assert_eq!(
        shown,
        vec![
            LiteControl::WorkspaceMode,
            LiteControl::MarketBadge,
            LiteControl::Balance,
            LiteControl::SizeButtons,
            LiteControl::Leverage,
            LiteControl::SellButtons,
            LiteControl::Live,
            LiteControl::Screener,
            LiteControl::Strategies,
            LiteControl::Settings,
            LiteControl::ChartCoinSearch,
            LiteControl::ChartScale,
        ]
    );
    assert_eq!(view.size_buttons(), 3);
    assert_eq!(view.sell_buttons(), 3);
}

/// Protects Full mode: the per-control set describes Lite only and must hide nothing in Full.
#[test]
fn full_mode_shows_everything_whatever_lite_stores() {
    let view = LiteView::default();
    for control in LiteControl::ALL {
        assert!(view.shows(control), "{control:?} hidden in Full");
    }
    assert_eq!(view.size_buttons(), 6);
    assert_eq!(view.sell_buttons(), 6);
}

/// A hidden control is drawn while it flashes and hidden again once the flash is
/// over, and a flashing count strip shows all of its buttons.
#[test]
fn a_hidden_control_is_drawn_only_while_it_flashes() {
    let cfg = Some(LiteCfg {
        on: true,
        ..LiteCfg::default()
    });
    let flashing = LiteView {
        bars: inherited(cfg.as_ref()),
        reveal: Some((LiteControl::Ticker.bit(), Instant::now())),
        ..LiteView::default()
    };
    assert!(flashing.shows(LiteControl::Ticker));
    assert!(
        !flashing.shows(LiteControl::Quiet),
        "only the flashing control is revealed"
    );

    let over = LiteView {
        bars: inherited(cfg.as_ref()),
        reveal: Some((
            LiteControl::Ticker.bit(),
            Instant::now() - crate::pulse::FLASH - Duration::from_millis(1),
        )),
        ..LiteView::default()
    };
    assert!(!over.shows(LiteControl::Ticker));

    let sells = LiteView {
        bars: inherited(cfg.as_ref()),
        reveal: Some((LiteControl::SellButtons.bit(), Instant::now())),
        ..LiteView::default()
    };
    assert!(sells.shows(LiteControl::SellButtons));
    assert_eq!(sells.sell_buttons(), 6);
}

/// The strip's repaint key must cover every chart control, including placement changes.
#[test]
fn the_chart_strip_list_is_exactly_the_chart_strip_section() {
    let section: Vec<_> = LiteControl::ALL
        .into_iter()
        .filter(|c| c.section() == LiteSection::ChartStrip)
        .collect();
    assert_eq!(section, LiteControl::CHART_STRIP.to_vec());
}

/// A shared layout lookup would give both windows the same number of visible buttons.
#[test]
fn lite_views_and_hidden_slot_shortcuts_follow_their_group() {
    let mut layout = WindowLayout::default();
    for (group, sizes) in [("A", 2), ("B", 4)] {
        layout.lite_by_group.insert(
            group.into(),
            LiteCfg {
                on: true,
                size_buttons: sizes,
                ..Default::default()
            },
        );
    }
    layout.lite_silence_by_group.insert("B".into(), false);
    assert_eq!(LiteView::for_group(&layout, "A").size_buttons(), 2);
    assert_eq!(LiteView::for_group(&layout, "B").size_buttons(), 4);
    let allowed = |group, index| {
        !Backend::layout_hotkey_silenced(
            &layout,
            group,
            crate::hotkeys::HotkeyAction::OrderSize(index),
        )
    };
    assert!(allowed("A", 1));
    assert!(!allowed("A", 2));
    assert!(!allowed("A", 4));
    assert!(allowed("B", 4), "the hidden fifth slot still has a hotkey");
}

/// Protects the manual-strategy hotkey rule: silent exactly while Lite is on and hides the
/// cluster.
#[test]
fn a_hotkey_is_silenced_only_by_lite_hiding_its_control() {
    let silenced = |cfg: Option<&LiteCfg>| {
        let mut layout = WindowLayout::default();
        if let Some(cfg) = cfg {
            layout.lite_by_group.insert("A".into(), cfg.clone());
        }
        Backend::layout_hotkey_silenced(
            &layout,
            "A",
            crate::hotkeys::HotkeyAction::ManualStrategy(0),
        )
    };
    let mut cfg = LiteCfg {
        on: true,
        ..LiteCfg::default()
    };
    assert!(silenced(Some(&cfg)));
    assert!(!silenced(None), "no section is Full");
    cfg.set_shown(LiteControl::ManualStrategy.key(), false, true);
    assert!(!silenced(Some(&cfg)));
    cfg.on = false;
    cfg.set_shown(LiteControl::ManualStrategy.key(), false, false);
    assert!(!silenced(Some(&cfg)));
}

/// Protects popups opened from another entry point (core settings from a chart's filter line):
/// a control whose popup is open is drawn while Lite hides it, and only that control.
#[test]
fn a_hidden_control_is_drawn_while_its_popup_is_open() {
    let mut view = LiteView {
        bars: inherited(Some(&LiteCfg {
            on: true,
            ..LiteCfg::default()
        })),
        ..LiteView::default()
    };
    assert!(!view.shows(LiteControl::CoreGear));
    view.pin(LiteControl::CoreGear);
    assert!(view.shows(LiteControl::CoreGear));
    assert!(
        !view.shows(LiteControl::Quiet),
        "only the pinned control is drawn"
    );
}

/// Protects the flash on the switch to Full: exactly what Lite kept off screen flashes — the
/// toggles it hid and a count strip it cut short — and nothing when Lite was not on.
#[test]
fn switching_to_full_flashes_exactly_what_lite_hid() {
    let mut cfg = LiteCfg {
        on: true,
        ..LiteCfg::default()
    };
    let flashing = |mask: u64| -> Vec<LiteControl> {
        LiteControl::ALL
            .into_iter()
            .filter(|c| mask & c.bit() != 0)
            .collect()
    };
    let newcomer = flashing(hidden_mask(Some(&cfg)));
    assert!(newcomer.contains(&LiteControl::Ticker));
    assert!(newcomer.contains(&LiteControl::DetectsGear));
    assert!(newcomer.contains(&LiteControl::ChartVolumes));
    assert!(
        newcomer.contains(&LiteControl::SizeButtons),
        "three of six size buttons: the strip grows"
    );
    assert!(
        newcomer.contains(&LiteControl::SellButtons),
        "three of six S buttons: the strip grows"
    );
    assert!(newcomer.contains(&LiteControl::Clock));
    assert!(
        !newcomer.contains(&LiteControl::Balance),
        "a control Lite already showed does not flash"
    );
    assert!(!newcomer.contains(&LiteControl::Screener));

    cfg.set_size_buttons(6);
    cfg.set_shown(LiteControl::Ticker.key(), false, true);
    let tuned = flashing(hidden_mask(Some(&cfg)));
    assert!(!tuned.contains(&LiteControl::SizeButtons));
    assert!(!tuned.contains(&LiteControl::Ticker));

    cfg.on = false;
    assert_eq!(hidden_mask(Some(&cfg)), 0, "already Full: nothing appears");
    assert_eq!(hidden_mask(None), 0, "no section is Full");
}

/// Protects the one flash of the switch to Full: several hidden controls flash at once from one
/// reveal, each drawn for the flash, and a control outside the set stays as it was.
#[test]
fn one_reveal_flashes_several_controls_at_once() {
    let view = LiteView {
        bars: inherited(Some(&LiteCfg {
            on: true,
            ..LiteCfg::default()
        })),
        reveal: Some((
            LiteControl::Ticker.bit() | LiteControl::Quiet.bit(),
            Instant::now(),
        )),
        ..LiteView::default()
    };
    assert!(view.flashing(LiteControl::Ticker) && view.shows(LiteControl::Ticker));
    assert!(view.flashing(LiteControl::Quiet) && view.shows(LiteControl::Quiet));
    assert!(!view.flashing(LiteControl::CoreGear));
    assert!(!view.shows(LiteControl::CoreGear));
}
