//! Adaptive-fit and manual-strategy target regressions for the trading toolbar.

use super::{
    ICON_BTN_W, LAUNCHER_FOLD_ORDER, LEV_W, LabelLadder, LabelWidths, Launcher, LauncherFoldWidths,
    LauncherLabels, RowShape, SL_W, TOOLBAR_LAUNCHER_BORDER_W, TOOLBAR_LAUNCHER_PAD_X, TP_W,
    TailHide, captioned_strip, gap_counts, label_ladder, launcher_fold, launcher_label_width,
    live_button_face, live_button_width, manual_strategy_core, own_trade_toggle_width,
    pin_overflow_section, resolve_row, sl_toggle_width, strip_caption,
};
use gpui::{App, Bounds, InteractiveElement, IntoElement, ParentElement, Pixels, Styled, div, px};
use moon_core::config::UiThemeMode;
use moon_ui::{MoonButtonSize, h_flex};
use rust_i18n::t;

use crate::design;

mod preset_scale;

thread_local! {
    /// Count extra scale probes separately from the row that the window actually paints.
    pub(crate) static SCALE_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
/// Regression target: `controls/toolbar/fit.rs:label_ladder` changing an inclusive boundary to a
/// strict comparison hides a complete caption that exactly fits or retains it after clipping.
///
/// The user-visible consequence is a toolbar caption disappearing at its exact fit width or
/// remaining after the trailing window controls begin to clip.
fn adaptive_label_ladder_honors_every_exact_boundary() {
    let widths = LabelWidths {
        icon_only: 100.0,
        size_unit: 10.0,
        size_noun: 20.0,
        settings: 30.0,
        strategies: 40.0,
        analytics: 50.0,
        sell: 60.0,
        max_order_caption: 70.0,
        screener: 80.0,
    };
    let expected = |rungs: usize| LabelLadder {
        size_unit: rungs >= 1,
        size_noun: rungs >= 2,
        settings: rungs >= 3,
        strategies: rungs >= 4,
        analytics: rungs >= 5,
        sell: rungs >= 6,
        max_order_caption: rungs >= 7,
        screener: rungs >= 8,
    };

    assert_eq!(label_ladder(100.0, widths), expected(0));
    for (index, boundary) in [110.0, 130.0, 160.0, 200.0, 250.0, 310.0, 380.0, 460.0]
        .into_iter()
        .enumerate()
    {
        assert_eq!(
            label_ladder(boundary - 1.0, widths),
            expected(index),
            "one pixel below boundary {boundary}"
        );
        assert_eq!(
            label_ladder(boundary, widths),
            expected(index + 1),
            "exact boundary {boundary}"
        );
    }
    assert_eq!(label_ladder(600.0, widths), expected(8));
}

#[test]
/// Regression target: preferring `active_core` over `hovered_core` makes TP/SL/S applicability
/// describe core A while a click or market hotkey submits through the hovered chart on core B.
fn hovered_chart_core_controls_manual_strategy_applicability() {
    assert_eq!(manual_strategy_core(Some(1), Some(2), true), Some(2));
    assert_eq!(manual_strategy_core(Some(1), Some(2), false), Some(1));
    assert_eq!(manual_strategy_core(None, Some(2), true), Some(2));
}

/// `controls/toolbar/fit.rs:launcher_label_width` must budget the same tier font and gap it draws.
///
/// Breakage: measuring launcher text with the old font channel or a stale icon gap makes the
/// window buttons overlap their labels before row-fit can shed a caption.
#[gpui::test]
fn launcher_label_width_matches_the_drawn_tier_geometry(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0),
            cx,
        );
    });
    let (actual, expected) = cx.update(|cx| {
        let tier = crate::design::CONTROL_TIER;
        let metrics = tier.control_metrics();
        let text =
            crate::design::ui_text_width_zoomed(cx, "Settings", metrics.font_size, 500.0, false);
        let chrome =
            crate::design::ui_value(cx, MoonButtonSize::tier_icon_size(tier) + metrics.gap)
                + crate::design::ui_value(cx, TOOLBAR_LAUNCHER_PAD_X) * 2.0
                + TOOLBAR_LAUNCHER_BORDER_W;
        (
            launcher_label_width(cx, "Settings"),
            (text + chrome).max(ICON_BTN_W),
        )
    });
    assert_eq!(
        actual, expected,
        "launcher budget must equal drawn geometry"
    );
}

/// Budget shared by the fold tests: a 400 px icon-only row, 30 px per launcher, 30 px overflow.
const FOLD_WIDTHS: LauncherFoldWidths = LauncherFoldWidths {
    icon_only: 400.0,
    launcher: 30.0,
    overflow: 30.0,
    section: 0.0,
};

/// Regression target: `controls/toolbar/fit.rs:launcher_fold` folding while the icon-only row still
/// fits would hide a launcher behind a menu for no reason, and draw an overflow button that
/// competes with the label ladder the row is still shedding.
#[test]
fn launcher_fold_is_empty_while_the_icon_only_row_fits() {
    // Everything fits, labels and all.
    let wide = launcher_fold(1000.0, FOLD_WIDTHS);
    assert_eq!(wide.folded, 0);
    // Labels shed, icons still fit exactly.
    let exact = launcher_fold(400.0, FOLD_WIDTHS);
    assert_eq!(
        exact.folded, 0,
        "no overflow button at the exact icon-only fit"
    );
    assert_eq!(exact.width, 400.0);
    assert!(LAUNCHER_FOLD_ORDER.iter().all(|&l| exact.shows(l)));
}

/// Regression target: a fold order other than the right-to-left clip order would pull a
/// launcher out of the middle of the cluster; Settings, Analytics, Strategies must go first.
#[test]
fn launcher_fold_takes_settings_then_analytics_then_strategies() {
    // One pixel short: folding Settings frees 30 and the overflow costs 30 — still short, so a
    // second launcher (Analytics) goes too.
    let one_short = launcher_fold(399.0, FOLD_WIDTHS);
    assert_eq!(one_short.folded, 2);
    assert!(!one_short.shows(Launcher::Settings));
    assert!(!one_short.shows(Launcher::Analytics));
    assert!(one_short.shows(Launcher::Strategies));

    let three = launcher_fold(340.0, FOLD_WIDTHS);
    assert_eq!(three.folded, 3);
    assert!(!three.shows(Launcher::Strategies));
    assert!(three.shows(Launcher::Screener));
    assert!(three.shows(Launcher::ProfitMonitor));
    assert_eq!(
        &LAUNCHER_FOLD_ORDER[..3],
        &[
            Launcher::Settings,
            Launcher::Analytics,
            Launcher::Strategies
        ]
    );
}

/// Regression target: at the group window's 520 px minimum every launcher must stay reachable —
/// drawn or in the menu — and the overflow button's right edge must stay inside the row.
#[test]
fn launcher_fold_keeps_every_launcher_reachable_at_the_minimum_window() {
    let min_w = 520.0;
    // A row whose trading controls alone take 400 px plus five 30 px launchers.
    let widths = LauncherFoldWidths {
        icon_only: 400.0 + 5.0 * 30.0,
        launcher: 30.0,
        overflow: 30.0,
        section: 0.0,
    };
    let fold = launcher_fold(min_w, widths);
    assert!(fold.folded > 0, "the 550 px row must fold at 520 px");
    assert!(
        fold.width <= min_w,
        "overflow button right edge {} is past the row's {min_w}",
        fold.width
    );
    let drawn = LAUNCHER_FOLD_ORDER
        .iter()
        .filter(|&&l| fold.shows(l))
        .count();
    assert_eq!(drawn + fold.folded, LAUNCHER_FOLD_ORDER.len());

    assert!(!fold.pinned, "a row that fits keeps the button in the flow");

    // The real 520 px case: the trading controls alone are wider than the window. Every launcher
    // sits in the menu, and the overflow button pins itself to the right edge because the end of
    // the flow is off-screen.
    let starved = launcher_fold(
        min_w,
        LauncherFoldWidths {
            icon_only: 700.0 + 5.0 * 30.0,
            ..widths
        },
    );
    assert_eq!(starved.folded, LAUNCHER_FOLD_ORDER.len());
    assert!(LAUNCHER_FOLD_ORDER.iter().all(|&l| !starved.shows(l)));
    assert!(
        starved.pinned,
        "an overflow button past the window edge must pin itself inside the row"
    );
}

/// `gap_counts` must stay equal to the old single gap total when nothing is omitted.
///
/// A split that under-counts lets a wide window keep a label after the row has already
/// outgrown it.
#[test]
fn live9_row_gap_counts_match_when_nothing_is_omitted() {
    for own in [false, true] {
        for lev in [false, true] {
            for tp in [false, true] {
                for sells in [false, true] {
                    for live in [false, true] {
                        for pm in 0..3 {
                            for strat in 0..3 {
                                let mut launchers = [false; 5];
                                launchers[0] = true;
                                if strat >= 1 {
                                    launchers[1] = true;
                                }
                                if strat >= 2 {
                                    launchers[2] = true;
                                }
                                if pm >= 1 {
                                    launchers[4] = true;
                                }
                                if pm >= 2 {
                                    launchers[3] = true;
                                }
                                let shape = RowShape {
                                    own_trade: own,
                                    leverage: lev,
                                    take_profit: tp,
                                    sells,
                                    live,
                                    launchers,
                                };
                                let (_, root, inner) = gap_counts(shape, TailHide::none(), true);
                                assert_eq!(
                                    root + inner,
                                    21.0 - shape.dropped_gaps(),
                                    "own {own} lev {lev} tp {tp} sells {sells} live {live} pm {pm} strat {strat}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Omitting from the tail never leaves a hole: a hidden control means everything to its right is gone.
#[test]
fn live9_row_tail_omission_is_a_suffix() {
    let shape = RowShape {
        own_trade: true,
        leverage: true,
        take_profit: true,
        sells: true,
        live: true,
        launchers: [true; 5],
    };
    let mut hide = TailHide::none();
    assert!(live9_omission_is_a_tail(hide, 6, 6));
    assert_eq!(gap_counts(shape, hide, true).0, 7.);
    while let Some(next) = hide.omit_next(shape, 6, 6) {
        hide = next;
        assert!(live9_omission_is_a_tail(hide, 6, 6), "{hide:?}");
        let rules = gap_counts(shape.after(hide, 6), hide, hide.size_drop < 6).0;
        let removed = [hide.live, hide.tp, hide.sl_toggle, hide.lev];
        assert_eq!(
            rules,
            7. - removed.into_iter().filter(|&gone| gone).count() as f32
        );
    }
    assert!(
        hide.own,
        "the pass must be able to clear the whole trading tail"
    );
}

/// The row must consume the resolved plan: gap, pin, and each tail gate.
#[test]
fn live9_row_toolbar_applies_the_resolved_plan() {
    let compose = include_str!("compose.rs");
    assert!(
        compose.contains("resolve_row("),
        "toolbar must fit through resolve_row"
    );
    assert!(
        compose.contains("resolved.inner_gap"),
        "the sections must use the resolved inner gap"
    );
    assert!(
        compose.contains("resolved.rule_gap"),
        "the row gap must be the resolved root gap"
    );
    assert!(
        compose.matches("pin_overflow_section(").count() >= 2,
        "the overflow pin must be the shared flush-edge section"
    );
    for gate in [
        "draws_own()",
        "draws_size()",
        "draws_lev()",
        "draws_max()",
        "draws_sl_section()",
        "draws_sl_toggle()",
        "draws_sl()",
        "draws_exit()",
        "draws_tp()",
        "draws_sells()",
        "draws_live()",
    ] {
        assert!(compose.contains(gate), "toolbar must gate on {gate}");
    }
}

/// A hide set is a suffix of Live, sells, TP, SL value, SL toggle, MAX, Lev, sizes, own-trade.
fn live9_omission_is_a_tail(hide: TailHide, size_n: usize, sell_n: usize) -> bool {
    let sell_all = hide.sell_drop >= sell_n;
    let size_all = hide.size_drop >= size_n;
    if hide.sell_drop > 0 && !hide.live {
        return false;
    }
    if hide.tp && !(hide.live && sell_all) {
        return false;
    }
    if hide.sl && !(hide.live && sell_all && hide.tp) {
        return false;
    }
    if hide.sl_toggle && !hide.sl {
        return false;
    }
    if hide.max && !hide.sl_toggle {
        return false;
    }
    if hide.lev && !hide.max {
        return false;
    }
    if hide.size_drop > 0 && !hide.lev {
        return false;
    }
    if hide.own && !size_all {
        return false;
    }
    hide.sell_drop <= sell_n && hide.size_drop <= size_n
}

/// Preset numbers and the MAX figure for the auto and manual row probes.
///
/// Manual uses the wider labels (`100%`, a longer MAX). Neither string is a real account name.
fn live9_row_values(manual: bool) -> ([f64; 6], [f64; 6], &'static str) {
    if manual {
        (
            [50.0, 100.0, 250.0, 500.0, 1_000.0, 2_500.0],
            [1.0, 2.0, 5.0, 10.0, 25.0, 100.0],
            "12.5k",
        )
    } else {
        (
            [10.0, 25.0, 50.0, 100.0, 250.0, 500.0],
            [0.5, 1.0, 2.0, 3.0, 5.0, 10.0],
            "800",
        )
    }
}

/// Widths from the group-window minimum through 1700 px, step 20, including both ends.
fn live9_row_widths() -> Vec<f32> {
    let min = crate::window::group_window::GROUP_WINDOW_MIN_W;
    let mut widths: Vec<f32> = (0..)
        .map(|step| min + step as f32 * 20.0)
        .take_while(|width| *width < 1_700.0)
        .collect();
    widths.push(1_700.0);
    widths
}

/// Every control of the row, as Full mode draws it.
const FULL_ROW: RowShape = RowShape {
    own_trade: true,
    leverage: true,
    take_profit: true,
    sells: true,
    live: true,
    launchers: [true; 5],
};

struct Live9RowProbe {
    width: f32,
    manual: bool,
    shape: RowShape,
}

impl gpui::Render for Live9RowProbe {
    fn render(
        &mut self,
        _window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        live9_row_stand_in(self.width, self.manual, self.shape, cx)
    }
}

/// Lay the resolved plan out with the real preset strips and the same button widths the row budgets.
fn live9_row_stand_in(width: f32, manual: bool, shape: RowShape, cx: &App) -> impl IntoElement {
    use moon_ui::{MoonAccent, MoonPalette, MoonSegmentedControl};

    let (sizes, sells, max_value) = live9_row_values(manual);
    let screener = t!("toolbar.screener").to_string();
    let analytics = t!("toolbar.analytics").to_string();
    let strategies = t!("toolbar.strategies").to_string();
    let settings = t!("shell.settings_btn").to_string();
    let max_caption = t!("toolbar.max_order_short").to_string();
    let resolved = resolve_row(
        cx,
        width,
        super::strips::size_labels(sizes),
        super::strips::sell_labels(sells),
        6,
        0,
        0,
        None,
        false,
        6,
        LauncherLabels {
            screener: &screener,
            analytics: &analytics,
            strategies: &strategies,
            settings: &settings,
        },
        &max_caption,
        max_value,
        shape,
    );
    let fit = &resolved.fit;
    let p = MoonPalette::active(cx);
    let mark = |sel: &'static str, w: f32| {
        div()
            .debug_selector(|| sel.into())
            .flex_none()
            .h(px(20.0))
            .w(px(w))
    };
    let strip = |sel: &'static str, cells: &super::strips::FittedCells, accent: MoonAccent| {
        div().flex_none().debug_selector(|| sel.into()).child(
            MoonSegmentedControl::new(sel)
                .accent(accent)
                .density(cells.density())
                .items(cells.drawn_items())
                .render(),
        )
    };
    let button = |launcher: Launcher| {
        let labeled = match launcher {
            Launcher::Screener => fit.screener_width,
            Launcher::Strategies => fit.strategies_width,
            Launcher::Analytics => fit.analytics_width,
            Launcher::Settings => fit.settings_width,
            Launcher::ProfitMonitor => None,
        };
        let sel = match launcher {
            Launcher::Screener => "trade-launch-screener",
            Launcher::Strategies => "trade-launch-strategies",
            Launcher::Analytics => "trade-launch-analytics",
            Launcher::Settings => "trade-launch-settings",
            Launcher::ProfitMonitor => "trade-launch-pm",
        };
        fit.launchers
            .shows(launcher)
            .then(|| mark(sel, labeled.unwrap_or_else(|| design::glyph_btn_w(cx))))
    };
    let inner_gap = resolved.inner_gap;
    let section = || design::chrome_section(cx).gap(design::ui_px(cx, inner_gap));
    let mut row = h_flex()
        .id("toolbar")
        .debug_selector(|| "toolbar".into())
        .relative()
        .w(px(width))
        .h(px(design::toolbar_height(cx)))
        .flex_none()
        .items_center()
        .gap(design::ui_px(cx, resolved.rule_gap))
        .px(design::ui_px(cx, design::HEADER_PAD_X));
    if resolved.draws_own() {
        row = row.child(mark("trade-own", own_trade_toggle_width(cx)));
    }
    if resolved.draws_size() {
        row = row.child(section().child(captioned_strip(
            "toolbar-size-caption",
            fit.size_caption.clone(),
            p,
            strip("toolbar-size-presets", &resolved.size, MoonAccent::Amber),
            None,
            inner_gap,
            cx,
        )));
    }
    if resolved.draws_lev() {
        let mut lev = section().child(mark("trade-lev", design::font_w(cx, LEV_W)));
        if resolved.draws_max() {
            if let Some(text) = fit.max_order_caption.clone() {
                lev = lev.child(strip_caption(text, p, cx));
            }
            let value_w =
                design::ui_text_width_zoomed(cx, max_value, design::BODY_TEXT, 400.0, true);
            lev = lev.child(mark("toolbar-max-order", value_w));
        }
        row = row.child(design::chrome_divider(cx, p)).child(lev);
    }
    if resolved.draws_sl_section() {
        let mut risk = section();
        if resolved.draws_sl_toggle() {
            risk = risk.child(mark("trade-sl-toggle", sl_toggle_width(cx)));
        }
        if resolved.draws_sl() {
            risk = risk.child(mark("trade-sl", design::font_w(cx, SL_W)));
        }
        row = row.child(design::chrome_divider(cx, p)).child(risk);
    }
    if resolved.draws_exit() {
        let mut exit = section();
        if resolved.draws_tp() {
            exit = exit.child(mark("trade-tp", design::font_w(cx, TP_W)));
        }
        if resolved.draws_sells() {
            exit = exit.child(captioned_strip(
                "toolbar-sell-caption",
                fit.sell_caption.clone(),
                p,
                strip("toolbar-sell-presets", &resolved.sell, MoonAccent::Blue),
                None,
                inner_gap,
                cx,
            ));
        }
        row = row.child(design::chrome_divider(cx, p)).child(exit);
    }
    if resolved.draws_live() {
        row = row
            .child(design::chrome_divider(cx, p))
            .child(section().child(mark("trade-live", live_button_width(cx))));
    }
    row = row.child(div().flex_1());
    let folds = fit.launchers;
    let shows_any = |set: &[Launcher]| set.iter().any(|&launcher| folds.shows(launcher));
    if shows_any(&[Launcher::ProfitMonitor, Launcher::Screener]) {
        row = row.child(design::chrome_divider(cx, p)).child(
            section()
                .children(button(Launcher::ProfitMonitor))
                .children(button(Launcher::Screener)),
        );
    }
    if shows_any(&[Launcher::Strategies, Launcher::Analytics]) {
        row = row.child(design::chrome_divider(cx, p)).child(
            section()
                .children(button(Launcher::Strategies))
                .children(button(Launcher::Analytics)),
        );
    }
    if folds.shows(Launcher::Settings) || folds.folded > 0 {
        let mut settings_section = section().children(button(Launcher::Settings));
        if folds.folded > 0 {
            settings_section =
                settings_section.child(mark("toolbar-overflow", design::glyph_btn_w(cx)));
        }
        if folds.pinned {
            settings_section = pin_overflow_section(settings_section, design::is_facet(cx), p, cx);
        }
        row = row
            .child(design::chrome_divider(cx, p))
            .child(settings_section);
    }
    row
}

/// At the minimum window the full trading set is on the row, in every language.
///
/// Wider UI scale may omit whole tail controls. No width from the minimum to 1700 leaves a
/// control partly outside the row or under the overflow button.
#[gpui::test]
fn live9_trading_row_keeps_whole_controls_across_widths(cx: &mut gpui::TestAppContext) {
    use gpui::size;
    use moon_core::config::{Language, UiThemeMode};

    crate::test_locale::warm();
    let min = crate::window::group_window::GROUP_WINDOW_MIN_W;
    // 2.0 is large enough that the unscaled minimum cannot hold the full set, so the tail pass runs.
    for scale in [1.0_f32, 2.0] {
        cx.update(|app| {
            moon_ui::MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, scale),
                app,
            )
        });
        let window = cx.open_window(size(px(1_800.0), px(80.0)), |_, _| Live9RowProbe {
            width: min,
            manual: false,
            shape: FULL_ROW,
        });
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        for language in Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            for manual in [false, true] {
                for width in live9_row_widths() {
                    window
                        .update(cx, |probe, _, app| {
                            probe.width = width;
                            probe.manual = manual;
                            app.notify();
                        })
                        .unwrap();
                    visual.update(|window, app| {
                        let _ = window.draw(app);
                    });
                    let at = format!(
                        "scale {scale} {} {} width {width}",
                        language.code(),
                        if manual { "manual" } else { "auto" }
                    );
                    let resolved = cx.update(|app| {
                        let (sizes, sells, max_value) = live9_row_values(manual);
                        let screener = t!("toolbar.screener").to_string();
                        let analytics = t!("toolbar.analytics").to_string();
                        let strategies = t!("toolbar.strategies").to_string();
                        let settings = t!("shell.settings_btn").to_string();
                        let max_caption = t!("toolbar.max_order_short").to_string();
                        resolve_row(
                            app,
                            width,
                            super::strips::size_labels(sizes),
                            super::strips::sell_labels(sells),
                            6,
                            0,
                            0,
                            None,
                            false,
                            6,
                            LauncherLabels {
                                screener: &screener,
                                analytics: &analytics,
                                strategies: &strategies,
                                settings: &settings,
                            },
                            &max_caption,
                            max_value,
                            FULL_ROW,
                        )
                    });
                    if scale == 1.0 {
                        assert!(resolved.inner_gap >= super::INNER_GAP_MIN, "{at}");
                    }
                    if scale == 1.0 && width == min {
                        assert_eq!(
                            resolved.hide,
                            TailHide::none(),
                            "full set must fit at the minimum ({at}); budgeted {} root {} inner {}",
                            resolved.fit.launchers.width,
                            resolved.rule_gap,
                            resolved.inner_gap,
                        );
                        assert_eq!(resolved.size.count(), 6, "{at}");
                        assert_eq!(resolved.sell.count(), 6, "{at}");
                    } else {
                        assert!(
                            live9_omission_is_a_tail(resolved.hide, 6, 6),
                            "{at} {:?}",
                            resolved.hide
                        );
                    }
                    let row = visual
                        .debug_bounds("toolbar")
                        .unwrap_or_else(|| panic!("row {at}"));
                    let overflow = visual.debug_bounds("toolbar-overflow");
                    let trading = [
                        ("trade-own", resolved.draws_own()),
                        (
                            "toolbar-size-presets",
                            resolved.draws_size() && resolved.size.count() > 0,
                        ),
                        ("trade-lev", resolved.draws_lev()),
                        ("toolbar-max-order", resolved.draws_max()),
                        ("trade-sl-toggle", resolved.draws_sl_toggle()),
                        ("trade-sl", resolved.draws_sl()),
                        ("trade-tp", resolved.draws_tp()),
                        ("toolbar-sell-presets", resolved.draws_sells()),
                        ("trade-live", resolved.draws_live()),
                    ];
                    for (sel, drawn) in trading {
                        let bounds = visual.debug_bounds(sel);
                        assert_eq!(bounds.is_some(), drawn, "{sel} {at}");
                        if let Some(bounds) = bounds {
                            assert!(
                                live9_inside(bounds, row),
                                "{sel} sticks out of the row {at} {bounds:?} {row:?}"
                            );
                            if let Some(overflow) = overflow {
                                assert!(
                                    !live9_overlaps(bounds, overflow),
                                    "{sel} is under the overflow button {at}"
                                );
                                assert!(
                                    bounds.origin.x + px(0.5) < overflow.right(),
                                    "{sel} paints past the overflow button {at}"
                                );
                            }
                        }
                    }
                    if let Some(overflow) = overflow {
                        assert!(
                            live9_inside(overflow, row),
                            "overflow button leaves the row {at} {overflow:?}"
                        );
                    }
                }
            }
        }
    }
}

/// Scalping starts from picking a coin, so its row draws the Screener even in the narrowest
/// window, with every trading control beside it whole.
#[gpui::test]
fn scalping_row_draws_the_screener_at_the_minimum_window(cx: &mut gpui::TestAppContext) {
    use crate::chrome::lite::LiteView;
    use gpui::size;
    use moon_core::config::presets::{PresetId, PresetMode, sections::lite::LiteSectionPayload};
    use moon_core::config::{Language, UiThemeMode, WindowLayout};

    crate::test_locale::warm();
    let preset = crate::presets::builtin::find(PresetMode::Manual, &PresetId::builtin("scalping"))
        .expect("Scalping");
    let lite: LiteSectionPayload =
        serde_json::from_value(preset.sections["lite"].clone()).expect("lite");
    let mut layout = WindowLayout::default();
    layout.lite_by_group.insert("GROUP_A".into(), lite.cfg);
    let shape = RowShape::of(&LiteView::for_group(&layout, "GROUP_A"));
    assert!(shape.shows(Launcher::Screener));

    cx.update(|app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0),
            app,
        )
    });
    let width = crate::window::group_window::GROUP_WINDOW_MIN_W;
    let window = cx.open_window(size(px(1_800.0), px(80.0)), |_, _| Live9RowProbe {
        width,
        manual: false,
        shape,
    });
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    for language in [Language::Ru, Language::En] {
        let _locale = crate::test_locale::force(language.code());
        for manual in [false, true] {
            window
                .update(cx, |probe, _, app| {
                    probe.manual = manual;
                    app.notify();
                })
                .unwrap();
            visual.update(|window, app| {
                let _ = window.draw(app);
            });
            let at = format!("{} manual {manual}", language.code());
            let row = visual.debug_bounds("toolbar").expect("row");
            let mut left = row.origin.x;
            for sel in [
                "toolbar-size-presets",
                "trade-tp",
                "toolbar-sell-presets",
                "trade-launch-screener",
            ] {
                let bounds = visual
                    .debug_bounds(sel)
                    .unwrap_or_else(|| panic!("{sel} is missing, {at}"));
                assert!(live9_inside(bounds, row), "{sel} {at} {bounds:?} {row:?}");
                assert!(bounds.origin.x + px(0.5) >= left, "{sel} overlaps, {at}");
                left = bounds.right();
            }
        }
    }
}

/// `child` lies within `parent` horizontally, with half a pixel of rounding slack.
fn live9_inside(child: Bounds<Pixels>, parent: Bounds<Pixels>) -> bool {
    child.origin.x + px(0.5) >= parent.origin.x && child.right() <= parent.right() + px(0.5)
}

/// `a` and `b` share no area beyond rounding slack.
fn live9_overlaps(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    a.origin.x + px(0.5) < b.right()
        && b.origin.x + px(0.5) < a.right()
        && a.origin.y + px(0.5) < b.bottom()
        && b.origin.y + px(0.5) < a.bottom()
}

/// Both states of the Live / Pause button at the width their text takes.
struct LiveFaces;

impl gpui::Render for LiveFaces {
    /// Draw each face in the mono family the toolbar inherits from the shell root.
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        let p = moon_ui::MoonPalette::active(cx);
        let face = |id: &'static str, follow| {
            div()
                .debug_selector(move || id.into())
                .flex_none()
                .child(live_button_face(follow, p).render())
        };
        h_flex()
            .items_start()
            .font_family(design::mono())
            .child(face("live-face", true))
            .child(face("pause-face", false))
    }
}

/// One width holds both labels whole, so the button neither cuts one nor moves when switched.
#[gpui::test]
fn live_button_holds_both_labels_in_every_language(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    for language in moon_core::config::Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        for scale in crate::test_scale::DISPLAY_SCALES {
            let mut visual = crate::test_scale::draw_at(cx, (600.0, 80.0), scale, LiveFaces);
            let width = visual.update(|_, cx| live_button_width(cx));
            for id in ["live-face", "pause-face"] {
                let face = crate::test_scale::bounds_of(&mut visual, id.into());
                assert!(
                    f32::from(face.size.width) <= width + 0.01,
                    "{id} needs {:?} of {width} ({} x{scale})",
                    face.size.width,
                    language.code()
                );
            }
            visual.update(|window, _| window.remove_window());
        }
    }
}

/// Least distance between two neighbouring groups from 1110 px up, in pixels, with every control
/// drawn: what the row can afford there once everything else has given way.
const GROUPS_APART_MIN: f32 = 4.0;

/// Every control stays on the row from 1110 px up, in every language, and no group closes up on the
/// next one. A wide row keeps its full gap. Dropping Live to pay for the gap, or closing the gaps
/// between groups before those inside them, must fail.
#[gpui::test]
fn trading_groups_stay_whole_and_apart_at_every_width(cx: &mut gpui::TestAppContext) {
    use gpui::size;
    use moon_core::config::{Language, UiThemeMode};

    crate::test_locale::warm();
    cx.update(|app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0),
            app,
        )
    });
    // The gap, the rule, the gap.
    let wide = cx.update(|app| design::ui_value(app, design::CHROME_GAP)) * 2.0 + 1.0;
    let no_leverage = RowShape {
        leverage: false,
        ..FULL_ROW
    };
    let window = cx.open_window(size(px(2_700.0), px(80.0)), |_, _| Live9RowProbe {
        width: 2_600.0,
        manual: false,
        shape: FULL_ROW,
    });
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    for language in Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        for shape in [FULL_ROW, no_leverage] {
            for manual in [false, true] {
                for width in [
                    1_110.0, 1_111.0, 1_134.0, 1_154.0, 1_174.0, 1_300.0, 2_600.0,
                ] {
                    window
                        .update(cx, |probe, _, app| {
                            probe.width = width;
                            probe.manual = manual;
                            probe.shape = shape;
                            app.notify();
                        })
                        .unwrap();
                    visual.update(|window, app| {
                        let _ = window.draw(app);
                    });
                    let at = format!(
                        "{} manual {manual} leverage {} width {width}",
                        language.code(),
                        shape.leverage
                    );
                    let row = visual.debug_bounds("toolbar").expect("row");
                    let mut bounds = |id: &'static str| {
                        let bounds = visual.debug_bounds(id);
                        let bounds = bounds.unwrap_or_else(|| panic!("{id} is missing, {at}"));
                        assert!(live9_inside(bounds, row), "{id} {bounds:?} {row:?}, {at}");
                        bounds
                    };
                    bounds("trade-own");
                    // Each group from its first control to its last.
                    let mut groups = vec![bounds("toolbar-size-presets")];
                    if shape.leverage {
                        groups.push(bounds("trade-lev").union(&bounds("toolbar-max-order")));
                    }
                    groups.push(bounds("trade-sl-toggle").union(&bounds("trade-sl")));
                    groups.push(bounds("trade-tp").union(&bounds("toolbar-sell-presets")));
                    groups.push(bounds("trade-live"));
                    let least = groups
                        .windows(2)
                        .map(|pair| f32::from(pair[1].left() - pair[0].right()))
                        .fold(f32::MAX, f32::min);
                    assert!(
                        least >= GROUPS_APART_MIN,
                        "groups stand {least} apart, {at}: {groups:?}"
                    );
                    if width >= 1_300.0 {
                        assert!((least - wide).abs() <= 1.0, "{least} is not {wide}, {at}");
                    }
                }
            }
        }
    }
}

#[test]
fn an_unresolved_strategy_target_never_displays_the_saved_group_percentage() {
    use crate::test_support::fixtures;
    use moon_core_settings::{SharedConfig, core_config_from_proto};
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::an_unresolved_strategy_target_never_displays_the_saved_group_percentage"
        ),
        1,
        |backend, cx| {
            backend.update(cx, |b, _| {
                let read = |b: &crate::Backend| {
                    super::compose::RowState::read(b, "UNIT_01", Some(1), Some(1))
                };
                b.session.store_mut().ensure(1);
                let data = b.session.store_mut().core_mut(1).unwrap();
                let mut config = core_config_from_proto(&SharedConfig::default());
                config.manual.ignore_strat_sell_price = false;
                data.core_config = Some(config);
                let mut row = fixtures::strategy_row(0);
                row.kind_ordinal = moon_app::manual_trading::MANUAL_STRATEGY_KIND;
                row.fields = vec![("SellPrice".into(), "0".into())];
                data.strategies = vec![row];
                data.schema = None;
                b.set_manual_strat(1, true, 1);
                assert_eq!(read(b).tp_value, "—");
                b.session.store_mut().core_mut(1).unwrap().schema = Some(Default::default());
                assert_eq!(read(b).tp_value, t!("toolbar.tp_core"));
                let data = b.session.store_mut().core_mut(1).unwrap();
                data.strategies[0]
                    .fields
                    .push(("UseHookStrategy".into(), "Missing".into()));
                assert_eq!(read(b).tp_value, "—");
                let data = b.session.store_mut().core_mut(1).unwrap();
                data.core_config
                    .as_mut()
                    .unwrap()
                    .manual
                    .ignore_strat_sell_price = true;
                assert!(read(b).tp_value.ends_with('%'));
            })
        },
    );
}
