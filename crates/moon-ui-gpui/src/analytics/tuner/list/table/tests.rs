//! Layout probe for the batch auto-pick's pieces of the strategy list: the "Auto" cell in
//! every class, the toolbar filter in every state and the filter's empty state.
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    Styled, Window, div, px,
};
use moon_core::config::{Language, UiThemeMode};
use moon_ui::{MoonCheckbox, MoonPalette, MoonTheme, h_flex, v_flex};
use rust_i18n::t;

use super::super::super::STRAT_MODES;
use super::super::super::StratMode;
use super::super::super::auto_picks::{AutoClass, AutoFilter};
use super::super::super::ready::{ReadyClass, ReadyFilter};
use super::super::{
    auto_filter_el, auto_filter_on_axis, manual_refresh_on_axis, ready_filter_el,
    ready_filter_on_axis,
};
use super::{
    auto_cell_el, auto_cell_text, auto_computing_el, auto_empty_el, progress_row, ready_cell_el,
    ready_cell_text, ready_computing_el, ready_empty_el, strat_list_frame,
};
use crate::design;

/// Exercise the production column sizing with long core labels and the screenshot's metric set.
struct IdentityWidthProbe {
    with_core: bool,
    all_metrics: bool,
    long_name: bool,
}

/// Stable synthetic values cover grouped money, signs, large tails and coin-list counts.
fn strategy_geometry_group() -> moon_core::db::analytics::GroupStat {
    moon_core::db::analytics::GroupStat {
        core: "CORE_A / VENUE_A / ACCOUNT_ALPHA / INSTRUMENTS".into(),
        name: "ALPHA LONG / MEDIUM VOLUME".into(),
        n: 173,
        profit: 819.13,
        avg_order: 3174.67,
        quote: moon_core::db::QuoteScope::Single(moon_core::db::QuoteCurrency::usdt()),
        best: 12345.67,
        worst: -12345.67,
        bl: 999,
        wl: 999,
        pf: 1.16,
        ..Default::default()
    }
}

impl Render for IdentityWidthProbe {
    /// Draw the same width owners as the sortable header and the strategy body.
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut group = strategy_geometry_group();
        if self.long_name {
            group.core = "CORE_A / VENUE_A / UNIT_01".into();
            group.name = "ALPHA LONG / MEDIUM VOLUME / ".repeat(3);
        }
        let scale = design::font_scale(cx);
        let core_w = super::core_col_w(std::slice::from_ref(&group), scale, cx);
        let widths = super::metric_col_widths(std::slice::from_ref(&group), cx);
        let p = MoonPalette::active(cx);
        // The real totals row under the same columns, so its geometry is checked against the
        // header and the body exactly as theirs are against each other.
        let drawn_metrics = (0..super::METRIC_COLS.len())
            .filter(|i| self.all_metrics || [0, 1, 2, 3, 5, 6].contains(i))
            .fold(0u16, |mask, i| mask | super::metric_bit(i));
        let drawn = if self.with_core {
            drawn_metrics | super::COL_BIT_CORE
        } else {
            drawn_metrics
        };
        let totals = super::super::StratTotals::of(std::slice::from_ref(&group), &[0], false);
        let footer = super::totals_row(drawn, &totals, 1, p, core_w, &widths, cx);
        v_flex()
            .w_full()
            .font_family(design::mono())
            .text_size(design::t_body(cx))
            .children([true, false].map(|header| {
                let prefix = if header {
                    "identity-header"
                } else {
                    "identity-row"
                };
                let mut columns = super::fixed_columns(cx);
                if self.with_core {
                    columns = columns.child(
                        super::column_width(
                            div(),
                            super::SORT_CORE,
                            Some((core_w, super::CORE_MIN_W)),
                            cx,
                        )
                        .debug_selector(move || format!("{prefix}-core"))
                        .truncate()
                        .child(if header {
                            t!("analytics.col.core").to_string()
                        } else {
                            group.core.clone()
                        }),
                    );
                }
                h_flex()
                    .debug_selector(move || format!("{prefix}-bounds"))
                    .w_full()
                    .pl(design::ui_px(cx, 8.0))
                    .pr(design::ui_px(cx, moon_ui::MOON_SCROLLBAR_TRACK + 8.0))
                    .gap(design::ui_px(cx, 8.0))
                    .items_center()
                    .justify_between()
                    .child(
                        super::column_width(div(), super::SORT_NAME, None, cx)
                            .debug_selector(move || format!("{prefix}-name"))
                            .truncate()
                            .child(if header {
                                t!("analytics.col.strategy").to_string()
                            } else {
                                group.name.clone()
                            }),
                    )
                    .child(
                        columns.children(
                            (0..super::METRIC_COLS.len())
                                .filter(|i| self.all_metrics || [0, 1, 2, 3, 5, 6].contains(i))
                                .map(|i| {
                                    let cell = if header {
                                        super::column_width(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "{prefix}-metric-{i}"
                                                )))
                                                .flex_none(),
                                            super::METRIC_COLS[i].key,
                                            Some((widths[i] / scale, 0.0)),
                                            cx,
                                        )
                                        .truncate()
                                        .text_right()
                                        .child(t!(super::METRIC_COLS[i].key).to_string())
                                    } else {
                                        super::strategy_metric_cell(
                                            &super::METRIC_COLS[i],
                                            &group,
                                            p,
                                            widths[i],
                                        )
                                    };
                                    cell.debug_selector(move || format!("{prefix}-metric-{i}"))
                                }),
                        ),
                    )
            }))
            .child(footer)
    }
}

/// The totals row's cell under metric `i` of [`IdentityWidthProbe`]. Every drawn column has
/// one, an empty total included: the empty cell still holds its column's box.
fn footer_cell(visual: &mut gpui::VisualTestContext, i: usize) -> gpui::Bounds<gpui::Pixels> {
    visual
        .debug_bounds(leak(format!(
            "an-strat-total-{}",
            super::METRIC_COLS[i].key
        )))
        .expect("totals cell")
}

/// Identity cells must fit their labels before the name receives all remaining row space.
#[gpui::test]
fn strategy_and_core_share_spare_width_without_stretching_metrics(cx: &mut gpui::TestAppContext) {
    for theme in [
        UiThemeMode::Light,
        UiThemeMode::Dark,
        UiThemeMode::Graphite,
        UiThemeMode::Obsidian,
    ] {
        cx.update(|cx| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(theme, 1.0),
                cx,
            )
        });
        for language in Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            for zoom in [1.0, 1.25] {
                for with_core in [true, false] {
                    for long_name in [false, true] {
                        for width in [740.0, 2000.0] {
                            let window =
                                cx.open_window(gpui::size(px(width * zoom), px(150.0)), |_, _| {
                                    IdentityWidthProbe {
                                        with_core,
                                        all_metrics: false,
                                        long_name,
                                    }
                                });
                            let mut visual =
                                gpui::VisualTestContext::from_window(window.into(), cx);
                            visual.update(|window, cx| window.set_content_zoom(zoom, cx));
                            for _ in 0..3 {
                                visual.update(|window, cx| {
                                    let _ = window.draw(cx);
                                });
                            }
                            let name = visual.debug_bounds("identity-row-name").expect("name");
                            let row = visual.debug_bounds("identity-row-bounds").expect("row");
                            for i in [0, 1, 2, 3, 5, 6] {
                                let cell = visual
                                    .debug_bounds(leak(format!("identity-row-metric-{i}")))
                                    .expect("metric");
                                let header = visual
                                    .debug_bounds(leak(format!("identity-header-metric-{i}")))
                                    .expect("heading");
                                assert!(
                                    (cell.left() - header.left()).abs() <= px(0.5),
                                    "header drift: {language:?} {theme:?} width {width}"
                                );
                                assert!(
                                    cell.right() <= row.right(),
                                    "metric escaped: {language:?} {theme:?} width {width}"
                                );
                                // The totals row squeezes with the rows at every width: each
                                // figure stays under its own column and inside the card.
                                let total = footer_cell(&mut visual, i);
                                assert!(
                                    (total.left() - cell.left()).abs() <= px(0.5)
                                        && (total.size.width - cell.size.width).abs() <= px(0.5),
                                    "totals drift: {language:?} {theme:?} width {width}"
                                );
                            }
                            let label = visual
                                .debug_bounds("an-strat-totals-label")
                                .expect("totals label");
                            let first = footer_cell(&mut visual, 0);
                            assert!(
                                label.right() <= first.left(),
                                "totals label ran into the figures: {language:?} width {width}"
                            );
                            if with_core {
                                let core = visual.debug_bounds("identity-row-core").expect("core");
                                assert!(name.right() <= core.left(), "identity columns overlap");
                                let header = visual
                                    .debug_bounds("identity-header-core")
                                    .expect("core header");
                                assert!((core.left() - header.left()).abs() <= px(0.5));
                                assert!((core.size.width - header.size.width).abs() <= px(0.5));
                                if width == 2000.0 {
                                    let (required, name_required) = visual.update(|_, cx| {
                                        let mut group = strategy_geometry_group();
                                        if long_name {
                                            group.core = "CORE_A / VENUE_A / UNIT_01".into();
                                            group.name = "ALPHA LONG / MEDIUM VOLUME / ".repeat(3);
                                        }
                                        (
                                            design::mono_body_text_width(cx, &group.core, 400.0),
                                            design::mono_body_text_width(cx, &group.name, 400.0),
                                        )
                                    });
                                    assert!(
                                        f32::from(core.size.width) >= required,
                                        "core still clipped beside spare space"
                                    );
                                    assert!(
                                        f32::from(core.size.width) <= required + 1.0,
                                        "core absorbed space beyond its content: {:?}, needs {required}",
                                        core.size.width
                                    );
                                    assert!(
                                        f32::from(name.size.width) >= name_required,
                                        "strategy name clipped: {language:?} {theme:?} zoom {zoom}, long_name {long_name}: {:?}, needs {name_required}",
                                        name.size.width
                                    );
                                    let first = visual
                                        .debug_bounds("identity-row-metric-0")
                                        .expect("first metric");
                                    assert!(
                                        (first.left() - core.right() - px(8.0)).abs() <= px(0.5),
                                        "fixed group retained empty space after the core"
                                    );
                                }
                            } else {
                                let first = visual
                                    .debug_bounds("identity-row-metric-0")
                                    .expect("first metric");
                                assert!(
                                    (first.left() - name.right() - px(8.0)).abs() <= px(0.5),
                                    "hidden core left an empty column"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Translated headings must invalidate cached numeric widths without a report reload.
#[gpui::test]
fn strategy_metric_width_cache_follows_language_changes(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0),
            cx,
        )
    });
    let groups = [moon_core::db::analytics::GroupStat::default()];
    let mut cache = None;
    let english = {
        let _locale = crate::test_locale::force("en");
        let first = cx.update(|cx| super::cached_metric_widths(&mut cache, Some(&groups), cx));
        let again = cx.update(|cx| super::cached_metric_widths(&mut cache, Some(&groups), cx));
        assert!(
            std::sync::Arc::ptr_eq(&first, &again),
            "idle renders must reuse glyph measurements"
        );
        first
    };
    let _locale = crate::test_locale::force("pt");
    let portuguese = cx.update(|cx| super::cached_metric_widths(&mut cache, Some(&groups), cx));
    assert!(!std::sync::Arc::ptr_eq(&english, &portuguese));
    assert!(
        portuguese[5] > english[5],
        "Taxa de acerto must have room after switching from English"
    );
    cx.update(|cx| {
        for (i, column) in super::METRIC_COLS.iter().enumerate() {
            let heading = format!("{} · ▼", t!(column.key));
            let required = design::mono_body_text_width(cx, &heading, 400.0);
            assert!(
                portuguese[i] >= required,
                "translated heading clipped: {}",
                column.key
            );
        }
    });
}

/// Every numeric column must retain header alignment and fit its full value on a wide host.
#[gpui::test]
fn all_strategy_metrics_fit_and_align(cx: &mut gpui::TestAppContext) {
    for theme in [
        UiThemeMode::Light,
        UiThemeMode::Dark,
        UiThemeMode::Graphite,
        UiThemeMode::Obsidian,
    ] {
        cx.update(|cx| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(theme, 1.0),
                cx,
            )
        });
        for language in Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            let window = cx.open_window(gpui::size(px(2600.0), px(150.0)), |_, _| {
                IdentityWidthProbe {
                    with_core: true,
                    all_metrics: true,
                    long_name: false,
                }
            });
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            for _ in 0..3 {
                visual.update(|window, cx| {
                    let _ = window.draw(cx);
                });
            }
            let mut previous = visual.debug_bounds("identity-row-core").expect("core");
            for (i, column) in super::METRIC_COLS.iter().enumerate() {
                let row = visual
                    .debug_bounds(leak(format!("identity-row-metric-{i}")))
                    .expect("metric");
                let header = visual
                    .debug_bounds(leak(format!("identity-header-metric-{i}")))
                    .expect("heading");
                assert!((row.left() - header.left()).abs() <= px(0.5));
                assert!((row.size.width - header.size.width).abs() <= px(0.5));
                assert!(
                    previous.right() <= row.left(),
                    "columns overlap: {}",
                    column.key
                );
                let required = visual.update(|_, cx| {
                    let value = (column.text)(&strategy_geometry_group());
                    let heading = format!("{} · ▼", t!(column.key));
                    design::mono_body_text_width(cx, &value, 400.0)
                        .max(design::mono_body_text_width(cx, &heading, 400.0))
                });
                assert!(
                    f32::from(row.size.width) >= required,
                    "value or heading clipped on a wide host: {}",
                    column.key
                );
                let gutter = visual.update(|_, cx| f32::from(design::font_w_px(cx, 12.0)));
                assert!(
                    f32::from(row.size.width) <= required + gutter + 1.0,
                    "numeric column absorbed spare row space: {}",
                    column.key
                );
                let total = footer_cell(&mut visual, i);
                assert!((total.left() - row.left()).abs() <= px(0.5));
                let total_required = visual.update(|_, cx| {
                    let group = strategy_geometry_group();
                    super::super::StratTotals::of(std::slice::from_ref(&group), &[0], false)
                        .cell(column)
                        .map_or(0.0, |(text, _)| {
                            design::mono_body_text_width(cx, &text, 400.0)
                        })
                });
                assert!(
                    f32::from(total.size.width) >= total_required,
                    "total clipped on a wide host: {}",
                    column.key
                );
                previous = row;
            }
        }
    }
}

/// Force status cells to the floors reached beside many visible strategy columns.
struct StatusFloorProbe;

impl Render for StatusFloorProbe {
    /// Render production chips in the same mono face as the strategy table.
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        v_flex()
            .font_family(design::mono())
            .child(
                h_flex()
                    .w(design::font_w_px(cx, super::AUTO_MIN_W))
                    .child(auto_cell_el(
                        "floor-auto".into(),
                        AutoClass::Useful { n: 50, white: true },
                        None,
                        p,
                        cx,
                    )),
            )
            .children(
                [
                    ReadyClass::Can { fit: usize::MAX },
                    ReadyClass::Few { fit: 10 },
                ]
                .into_iter()
                .enumerate()
                .map(|(i, class)| {
                    h_flex()
                        .w(design::font_w_px(cx, super::READY_MIN_W))
                        .child(ready_cell_el(
                            format!("floor-ready-{i}").into(),
                            class,
                            None,
                            p,
                            cx,
                        ))
                }),
            )
    }
}

/// Long localized status labels must never paint into the preceding numeric column.
#[gpui::test]
fn strategy_status_chips_stay_inside_compressed_columns(cx: &mut gpui::TestAppContext) {
    for theme in [
        UiThemeMode::Light,
        UiThemeMode::Dark,
        UiThemeMode::Graphite,
        UiThemeMode::Obsidian,
    ] {
        cx.update(|cx| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(theme, 1.0),
                cx,
            )
        });
        for language in Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            let window = cx.open_window(gpui::size(px(300.0), px(150.0)), |_, _| StatusFloorProbe);
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            for _ in 0..3 {
                visual.update(|window, cx| {
                    let _ = window.draw(cx);
                });
            }
            for id in ["floor-auto", "floor-ready-0", "floor-ready-1"] {
                let cell = visual
                    .debug_bounds(leak(format!("{id}-cell")))
                    .expect("cell");
                let text = visual
                    .debug_bounds(leak(format!("{id}-txt")))
                    .expect("text");
                assert!(
                    text.left() >= cell.left() - px(0.5) && text.right() <= cell.right() + px(0.5),
                    "{id} overlaps its neighbour: {language:?} {theme:?}"
                );
            }
        }
    }
}

/// Exercise the production fixed-column cluster and date inset for both text alignments.
struct ColumnSpacingProbe {
    mode: StratMode,
}

impl Render for ColumnSpacingProbe {
    /// Render the mode's visible numeric columns at their measured widths, then LastEdit.
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let group = moon_core::db::analytics::GroupStat {
            pf: 0.63,
            lastedit: "2026-10-08 23:27".into(),
            ..Default::default()
        };
        let widths = super::metric_col_widths(std::slice::from_ref(&group), cx);
        let mask = self.mode.drawn_cols(self.mode.default_cols());
        let p = MoonPalette::active(cx);
        v_flex()
            .w_full()
            .font_family(design::mono())
            .children([true, false].map(|header| {
                let prefix = if header {
                    "spacing-header"
                } else {
                    "spacing-row"
                };
                h_flex().w_full().child(div().flex_1().min_w_0()).child(
                    super::fixed_columns(cx)
                        .children(
                            super::METRIC_COLS
                                .iter()
                                .enumerate()
                                .filter(|(i, _)| mask & super::metric_bit(*i) != 0)
                                .map(|(i, column)| {
                                    let selector = format!("{prefix}-metric-{i}");
                                    let cell = div()
                                        .debug_selector(move || selector)
                                        .w(px(widths[i]))
                                        .min_w(px(widths[i]))
                                        .flex_none()
                                        .text_right();
                                    if header {
                                        cell.child(t!(column.key).to_string()).into_any_element()
                                    } else {
                                        cell.child(super::strategy_metric_cell(
                                            column, &group, p, widths[i],
                                        ))
                                        .into_any_element()
                                    }
                                }),
                        )
                        .child(
                            super::lastedit_spacing(div(), cx)
                                .debug_selector(move || format!("{prefix}-date"))
                                .w(design::font_w_px(cx, super::LASTEDIT_W))
                                .min_w(design::font_w_px(cx, super::LASTEDIT_MIN_W))
                                .flex_shrink_1()
                                .truncate()
                                .child(if header {
                                    t!("analytics.col.lastedit").to_string()
                                } else {
                                    group.lastedit.clone()
                                }),
                        ),
                )
            }))
    }
}

/// The date must retain the same minimum whitespace as measured right-aligned numeric cells.
#[gpui::test]
fn pf_and_lastedit_have_visible_separation_in_every_mode(cx: &mut gpui::TestAppContext) {
    for theme in [
        UiThemeMode::Light,
        UiThemeMode::Dark,
        UiThemeMode::Graphite,
        UiThemeMode::Obsidian,
    ] {
        cx.update(|cx| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(theme, 1.0),
                cx,
            )
        });
        for language in Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            for zoom in [1.0, 1.25] {
                for width in [740.0, 2269.0] {
                    for mode in STRAT_MODES {
                        let window = cx
                            .open_window(gpui::size(px(width * zoom), px(150.0)), |_, _| {
                                ColumnSpacingProbe { mode }
                            });
                        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
                        visual.update(|window, cx| window.set_content_zoom(zoom, cx));
                        for _ in 0..3 {
                            visual.update(|window, cx| {
                                let _ = window.draw(cx);
                            });
                        }
                        let header_pf = visual
                            .debug_bounds("spacing-header-metric-6")
                            .expect("header PF");
                        let header_date = visual
                            .debug_bounds("spacing-header-date")
                            .expect("header date");
                        let row_pf = visual.debug_bounds("spacing-row-metric-6").expect("row PF");
                        let row_date = visual.debug_bounds("spacing-row-date").expect("row date");
                        // Derive the minimum numeric whitespace from its independent width
                        // consumer, rather than copying the date inset's gutter formula.
                        let numeric_gap = visual.update(|_, cx| {
                            let group = moon_core::db::analytics::GroupStat {
                                pf: 0.63,
                                ..Default::default()
                            };
                            let column = &super::METRIC_COLS[6];
                            let heading = format!("{} · \u{25BC}", t!(column.key));
                            let content =
                                design::mono_body_text_width(cx, &(column.text)(&group), 400.0)
                                    .max(design::mono_body_text_width(cx, &heading, 400.0));
                            super::metric_col_widths(std::slice::from_ref(&group), cx)[6] - content
                                + 8.0
                        });
                        let next_metric = (7..super::METRIC_COLS.len()).find(|i| {
                            mode.drawn_cols(mode.default_cols()) & super::metric_bit(*i) != 0
                        });
                        if let Some(i) = next_metric {
                            for (prefix, pf) in
                                [("spacing-header", header_pf), ("spacing-row", row_pf)]
                            {
                                let next = visual
                                    .debug_bounds(leak(format!("{prefix}-metric-{i}")))
                                    .expect("next metric");
                                assert!(next.left() - pf.right() >= px(7.5));
                            }
                        }
                        for (pf, date) in [(header_pf, header_date), (row_pf, row_date)] {
                            assert!(
                                // Bounds use content pixels; the width consumer above rounds
                                // its measured columns up by at most one layout pixel.
                                date.left() - pf.right() >= px(numeric_gap - 1.0),
                                "PF/date gap lost: {} {theme:?} zoom {zoom} width {width}: {pf:?} {date:?}",
                                language.code()
                            );
                        }
                        assert!((header_pf.right() - row_pf.right()).abs() <= px(0.5));
                        assert!((header_date.left() - row_date.left()).abs() <= px(0.5));
                    }
                }
            }
        }
    }
}

/// The strategy-list header and readiness progress at the card's actual available width.
struct HeaderLayoutProbe {
    text: String,
}

impl Render for HeaderLayoutProbe {
    /// Draw the header controls and a single-line ETA caption inside the available width.
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        v_flex()
            .w_full()
            .debug_selector(|| "header-list".into())
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .gap(design::ui_px(cx, 6.0))
                    .child(
                        div()
                            .debug_selector(|| "header-search".into())
                            .flex_1()
                            .min_w(design::ui_px(cx, 120.0))
                            .h(design::ui_px(cx, 22.0)),
                    )
                    .child(
                        div()
                            .debug_selector(|| "header-type".into())
                            .flex_none()
                            .w(design::ui_px(cx, 116.0))
                            .h(design::ui_px(cx, 22.0)),
                    )
                    .child(
                        div()
                            .debug_selector(|| "header-lists".into())
                            .flex_none()
                            .w(design::ui_px(cx, 96.0))
                            .h(design::ui_px(cx, 22.0)),
                    )
                    .child(ready_filter_el(ReadyFilter::Can, Rc::new(|_, _| {}), cx))
                    .child(
                        div().debug_selector(|| "header-active".into()).child(
                            MoonCheckbox::new("header-active-box")
                                .label(t!("analytics.strat.active_only").to_string()),
                        ),
                    )
                    .child(
                        div()
                            .debug_selector(|| "header-cols".into())
                            .flex_none()
                            .w(design::ui_px(cx, 30.0))
                            .h(design::ui_px(cx, 22.0)),
                    ),
            )
            .child(super::progress_row(
                self.text.clone(),
                false,
                Some(0.5),
                true,
                p,
                cx,
            ))
    }
}

/// A long ETA remains one line while filter controls wrap inside the card.
///
/// Dropping the pick-best button and its top-N menu must not be what makes this fit: the
/// remaining controls and the readiness line still have to stay inside the card.
#[gpui::test]
fn header_and_eta_fit_every_language_theme_zoom_and_list_width(cx: &mut gpui::TestAppContext) {
    for mode in [UiThemeMode::Light, UiThemeMode::Dark] {
        cx.update(|cx| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.0),
                cx,
            )
        });
        for language in Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            for zoom in [1.0, 1.25] {
                for width in [LIST_W, CARD_WIDTHS[0], CARD_WIDTHS[1], CARD_WIDTHS[2]] {
                    let text = t!(
                        "analytics.ready.progress_eta",
                        k = 123,
                        m = 641,
                        eta = super::super::super::ticks::estimate::duration_text(
                            std::time::Duration::from_secs(7200)
                        )
                    )
                    .to_string();
                    let window = cx.open_window(gpui::size(px(width * zoom), px(400.0)), |_, _| {
                        HeaderLayoutProbe { text }
                    });
                    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
                    visual.update(|window, cx| window.set_content_zoom(zoom, cx));
                    for _ in 0..3 {
                        visual.update(|window, cx| {
                            let _ = window.draw(cx);
                        });
                    }
                    let list = visual.debug_bounds("header-list").expect("list");
                    for sel in [
                        "header-search",
                        "header-type",
                        "header-lists",
                        "header-active",
                        "header-cols",
                        "an-strat-ready-tip",
                        "an-ready-progress-txt",
                    ] {
                        let b = visual.debug_bounds(sel).expect(sel);
                        assert!(
                            b.left() >= list.left() - px(0.5)
                                && b.right() <= list.right() + px(0.5),
                            "{sel} escaped: {} {mode:?} {zoom} {width}",
                            language.code()
                        );
                    }
                    let caption = visual
                        .debug_bounds("an-ready-progress-txt")
                        .expect("caption");
                    assert!(
                        caption.size.height <= px(24.0 * zoom),
                        "ETA wrapped: {} {mode:?} {zoom} {width}",
                        language.code()
                    );
                }
            }
        }
    }
}

/// Render the exact readiness tooltip factory instead of a hand-built substitute for its text.
struct ReadyTipProbe;

impl Render for ReadyTipProbe {
    /// Use full exclusion counts and an actionable fetchable line to exercise the longest tip.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = super::super::super::ready::cell_tip(
            &super::super::super::ticks::readiness::Readiness {
                deals: 999,
                no_tape: 100,
                short_tail: 100,
                holed: 100,
                missed: 100,
                unjudged: 100,
                fit: 499,
                covered: 899,
                fetchable: 100,
            },
        );
        let tip = crate::panels::common::text_tooltip(text)(window, cx);
        v_flex().w_full().child(
            div()
                .debug_selector(|| "ready-tip".into())
                .flex()
                .self_start()
                .child(tip),
        )
    }
}

/// Losing MoonTooltip's width cap or wrapping would overflow the readiness pill's breakdown.
#[gpui::test]
fn readiness_breakdown_tooltip_wraps_inside_its_max_width(cx: &mut gpui::TestAppContext) {
    for mode in [UiThemeMode::Light, UiThemeMode::Dark] {
        cx.update(|cx| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.0),
                cx,
            )
        });
        for language in Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            for zoom in [1.0, 1.25] {
                let window = cx.open_window(gpui::size(px(LIST_W * zoom), px(900.0)), |_, _| {
                    ReadyTipProbe
                });
                let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
                visual.update(|window, cx| window.set_content_zoom(zoom, cx));
                for _ in 0..3 {
                    visual.update(|window, cx| {
                        let _ = window.draw(cx);
                    });
                }
                let tip = visual.debug_bounds("ready-tip").expect("tooltip");
                assert!(
                    tip.size.width <= px(260.0 * zoom + 0.5),
                    "tooltip exceeds max width: {} {mode:?} {zoom}",
                    language.code()
                );
                // Four explicit lines plus a wrapped breakdown must occupy more than four caption lines.
                assert!(
                    tip.size.height > px(4.0 * 14.0 * zoom),
                    "tooltip failed to wrap: {} {mode:?} {zoom}",
                    language.code()
                );
            }
        }
    }
}

/// Width of the probe window, in font px: a narrow strategy list.
const LIST_W: f32 = 340.0;

/// Every class the column draws, with two-digit counts (the widest a chip gets in practice).
const CLASSES: [AutoClass; 8] = [
    AutoClass::Useful {
        n: 12,
        white: false,
    },
    AutoClass::Useful { n: 12, white: true },
    AutoClass::Noise {
        n: 12,
        white: false,
    },
    AutoClass::Noise { n: 12, white: true },
    AutoClass::Nothing,
    AutoClass::Few,
    AutoClass::Pending,
    AutoClass::Unread,
];

/// Draws one cell per class, the filter in one state, and the empty state.
struct AutoLayoutProbe {
    filter: AutoFilter,
}

impl Render for AutoLayoutProbe {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let cells: Vec<AnyElement> = CLASSES
            .iter()
            .enumerate()
            .map(|(i, class)| {
                h_flex()
                    .w_full()
                    .child(div().flex_1())
                    .child(auto_cell_el(
                        SharedString::from(format!("probe-auto-{i}")),
                        *class,
                        None,
                        p,
                        cx,
                    ))
                    .into_any_element()
            })
            .collect();
        v_flex()
            .w_full()
            .debug_selector(|| "probe-list".into())
            .children(cells)
            .child(h_flex().child(auto_filter_el(self.filter, Rc::new(|_, _| {}), cx)))
            .child(auto_empty_el(5, 30, |_, _, _| {}, p, cx))
            .child(auto_computing_el(p, cx))
    }
}

/// `debug_bounds` takes a `'static` selector; the probe's selectors are built per run.
fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

/// Every chip and mark of the Auto column is drawn whole inside its cell, the filter's trigger
/// is never narrower than its label, and the empty state stays inside the list, in both themes,
/// every language and both zooms. A longer translation, a wider count or a narrower column
/// breaks it.
#[gpui::test]
fn the_auto_column_filter_and_empty_state_fit_every_language(cx: &mut gpui::TestAppContext) {
    for mode in [UiThemeMode::Light, UiThemeMode::Dark] {
        cx.update(|cx| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.0),
                cx,
            )
        });
        for language in Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            for zoom in [1.0, 1.25] {
                for filter in AutoFilter::ALL {
                    let window = cx
                        .open_window(gpui::size(px(LIST_W * zoom), px(900.0)), |_, _| {
                            AutoLayoutProbe { filter }
                        });
                    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
                    visual.update(|window, cx| window.set_content_zoom(zoom, cx));
                    for _ in 0..3 {
                        visual.update(|window, cx| {
                            let _ = window.draw(cx);
                        });
                    }
                    let at = format!(
                        "{} {mode:?} zoom {zoom} filter {}",
                        language.code(),
                        filter.key()
                    );
                    let list = visual.debug_bounds("probe-list").expect("list laid out");
                    let inside = |b: gpui::Bounds<gpui::Pixels>,
                                  outer: gpui::Bounds<gpui::Pixels>,
                                  what: &str| {
                        assert!(
                            b.origin.x + px(0.5) >= outer.origin.x
                                && b.right() <= outer.right() + px(0.5),
                            "{what} escaped its box ({at})"
                        );
                    };
                    for (i, class) in CLASSES.iter().enumerate() {
                        let cell = visual
                            .debug_bounds(leak(format!("probe-auto-{i}-cell")))
                            .unwrap_or_else(|| panic!("cell {i} not laid out ({at})"));
                        inside(cell, list, "auto cell");
                        let Some((text, _)) = auto_cell_text(*class) else {
                            continue;
                        };
                        let txt = visual
                            .debug_bounds(leak(format!("probe-auto-{i}-txt")))
                            .unwrap_or_else(|| panic!("cell {i} text not laid out ({at})"));
                        inside(txt, cell, &format!("auto cell text {text:?}"));
                        let need =
                            visual.update(|_, cx| design::ui_caption_text_width(cx, &text, 400.0));
                        assert!(
                            f32::from(txt.size.width) + 0.1 >= need,
                            "auto cell text {text:?} narrower than itself ({at})"
                        );
                    }
                    let trigger = visual.debug_bounds("an-strat-auto-tip").expect("filter");
                    inside(trigger, list, "auto filter");
                    let label = t!("analytics.auto.filter_lbl", value = filter.label()).to_string();
                    let need = visual.update(|_, cx| design::ui_body_text_width(cx, &label, 400.0));
                    assert!(
                        f32::from(trigger.size.width) >= need,
                        "auto filter trigger narrower than {label:?} ({at})"
                    );
                    let computing = visual.debug_bounds("an-auto-computing").expect("computing");
                    inside(computing, list, "computing note");
                    let empty = visual.debug_bounds("an-auto-empty").expect("empty state");
                    inside(empty, list, "empty state");
                    for sel in [
                        "an-auto-empty-title",
                        "an-auto-empty-body",
                        "an-auto-empty-reset",
                    ] {
                        inside(visual.debug_bounds(sel).expect(sel), empty, sel);
                    }
                    let reset = visual.debug_bounds("an-auto-empty-reset").expect("reset");
                    let label = t!("analytics.auto.show_all").to_string();
                    let need = visual.update(|_, cx| design::ui_body_text_width(cx, &label, 400.0));
                    assert!(
                        f32::from(reset.size.width) >= need,
                        "reset button narrower than {label:?} ({at})"
                    );
                }
            }
        }
    }
}

/// The narrowest strategy list the user works with, in font px.
const PROGRESS_LIST_W: f32 = 1000.0;

/// Draws the auto-pick progress line with one sentence, inside a list-width box.
struct ProgressProbe {
    text: String,
    warn: bool,
    fraction: Option<f32>,
}

impl Render for ProgressProbe {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        v_flex()
            .w_full()
            .debug_selector(|| "probe-list".into())
            .child(progress_row(
                self.text.clone(),
                self.warn,
                self.fraction,
                false,
                p,
                cx,
            ))
    }
}

/// The auto-pick progress line shows its whole sentence on one line at the list widths the
/// user has, in every language and both zooms. Squeezed back beside the mode buttons and the
/// row counter it rendered as a bare "…", which is what this catches.
#[gpui::test]
fn the_auto_progress_line_is_never_clipped(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0),
            cx,
        )
    });
    for language in Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        let sentences = [
            (
                t!("analytics.auto.progress", k = 641, m = 641).to_string(),
                false,
                Some(0.5),
            ),
            (
                t!("analytics.auto.done", n = 593, m = 641).to_string(),
                false,
                None,
            ),
            (t!("analytics.auto.busy").to_string(), true, None),
            (t!("analytics.auto.failed").to_string(), true, None),
        ];
        for zoom in [1.0, 1.25] {
            for (text, warn, fraction) in &sentences {
                let probe = ProgressProbe {
                    text: text.clone(),
                    warn: *warn,
                    fraction: *fraction,
                };
                let window = cx.open_window(
                    gpui::size(px(PROGRESS_LIST_W * zoom), px(200.0)),
                    move |_, _| probe,
                );
                let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
                visual.update(|window, cx| window.set_content_zoom(zoom, cx));
                for _ in 0..3 {
                    visual.update(|window, cx| {
                        let _ = window.draw(cx);
                    });
                }
                let at = format!("{} zoom {zoom} {text:?}", language.code());
                let list = visual.debug_bounds("probe-list").expect("list laid out");
                let row = visual
                    .debug_bounds("an-auto-progress")
                    .unwrap_or_else(|| panic!("progress row not laid out ({at})"));
                let txt = visual
                    .debug_bounds("an-auto-progress-txt")
                    .unwrap_or_else(|| panic!("progress text not laid out ({at})"));
                assert!(
                    row.right() <= list.right() + px(0.5) && txt.right() <= row.right() + px(0.5),
                    "progress line escaped the list ({at})"
                );
                let need = visual.update(|_, cx| design::ui_caption_text_width(cx, text, 400.0));
                assert!(
                    f32::from(txt.size.width) + 0.1 >= need,
                    "progress sentence clipped ({at})"
                );
            }
        }
    }
}

/// Card widths the strategy list is used at, in font px. 1330 is the width where the live
/// card wrapped the progress line one glyph per line.
const CARD_WIDTHS: [f32; 3] = [900.0, 1330.0, 1800.0];

/// The strategy card in the same column the strategies tab uses: the list shares the column
/// with a detail pane, and the column is a flex child. A window-sized box around the progress
/// line alone is what let the previous probe pass.
struct CardProgressProbe {
    mode: StratMode,
    text: String,
    warn: bool,
    fraction: Option<f32>,
}

impl Render for CardProgressProbe {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let progress = (self.mode.shows_auto() || self.mode.shows_ready()).then(|| {
            progress_row(
                self.text.clone(),
                self.warn,
                self.fraction,
                self.mode.shows_ready(),
                p,
                cx,
            )
        });
        let toolbar = super::strat_toolbar(
            |id, mode, label| {
                moon_ui::MoonButton::new(id)
                    .label(label)
                    .selected(mode == self.mode)
                    .render()
                    .into_any_element()
            },
            progress,
            Some((
                t!("analytics.strat.shown_compact", shown = 9, total = 140).to_string(),
                t!("analytics.strat.shown", shown = 9, total = 140).to_string(),
                p.text_muted,
            )),
            p,
            cx,
        );
        let filter = div()
            .debug_selector(|| "an-strat-filter".into())
            .w_full()
            .flex_none()
            .h(design::ui_px(cx, 32.0));
        let header = div()
            .debug_selector(|| "an-strat-header".into())
            .w_full()
            .flex_none()
            .h(design::ui_px(cx, 28.0));
        let table_row = div()
            .debug_selector(|| "an-strat-probe-row".into())
            .w_full()
            .flex_none()
            .h(design::ui_px(cx, 28.0))
            .child("row");
        let card = strat_list_frame(p, toolbar, filter, header, table_row, None, cx);
        div().size_full().child(
            h_flex()
                .size_full()
                .p(design::ui_px(cx, 10.0))
                .gap(design::ui_px(cx, 8.0))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .min_h_0()
                        .gap(design::ui_px(cx, 8.0))
                        .child(card)
                        .child(div().flex_none().w_full().h(design::ui_px(cx, 160.0))),
                )
                .child(
                    // Out of flow, so it does not steal width from the card. One caption line,
                    // the same face the progress row uses, is the height the row must match.
                    div()
                        .absolute()
                        .top(px(0.0))
                        .left(px(0.0))
                        .debug_selector(|| "probe-line".into())
                        .flex_none()
                        .whitespace_nowrap()
                        .font_family(design::ui_font())
                        .text_size(design::t_caption(cx))
                        .child("Ag"),
                ),
        )
    }
}

/// The auto-pick line is one caption line tall and as wide as the strategy card, on every
/// tab that shows the list. The toolbar stays above it and the first strategy row stays
/// inside the card below it.
///
/// A text child with `min_w_0` and no nowrap, inside this card, wraps one glyph per line.
/// At 1330 px that strip is hundreds of pixels tall and pushes the table out of the card.
/// The standalone probe at 1000 px never built this column, so it stayed green.
#[gpui::test]
fn the_auto_progress_line_is_one_row_of_the_strategy_card(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0),
            cx,
        )
    });
    let (pad, window_h) = cx.update(|cx| {
        (
            f32::from(design::ui_px(cx, 10.0)),
            f32::from(design::ui_px(cx, 560.0)),
        )
    });
    for language in Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        let sentences = [
            (
                t!("analytics.auto.progress", k = 5, m = 595).to_string(),
                false,
                Some(0.4),
            ),
            (
                t!("analytics.auto.done", n = 5, m = 595).to_string(),
                false,
                None,
            ),
            (t!("analytics.auto.busy").to_string(), true, None),
            (t!("analytics.auto.failed").to_string(), true, None),
        ];
        for card_w in CARD_WIDTHS {
            for (text, warn, fraction) in &sentences {
                let probe = CardProgressProbe {
                    mode: StratMode::Coins,
                    text: text.clone(),
                    warn: *warn,
                    fraction: *fraction,
                };
                let window = cx.open_window(
                    gpui::size(px(card_w + pad * 2.0), px(window_h)),
                    move |_, _| probe,
                );
                let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
                for _ in 0..3 {
                    visual.update(|window, cx| {
                        let _ = window.draw(cx);
                    });
                }
                let at = format!("{} card {card_w} {text:?}", language.code());
                let card = visual.debug_bounds("an-strat-card").expect("card");
                let row = visual
                    .debug_bounds("an-auto-progress")
                    .unwrap_or_else(|| panic!("progress row not laid out ({at})"));
                let txt = visual
                    .debug_bounds("an-auto-progress-txt")
                    .unwrap_or_else(|| panic!("progress text not laid out ({at})"));
                let toolbar = visual.debug_bounds("an-strat-toolbar").expect("toolbar");
                let table = visual
                    .debug_bounds("an-strat-probe-row")
                    .expect("first row");
                let line = visual.debug_bounds("probe-line").expect("caption line");
                let h = |b: gpui::Bounds<gpui::Pixels>| f32::from(b.size.height);
                let w = |b: gpui::Bounds<gpui::Pixels>| f32::from(b.size.width);
                assert!(
                    (w(card) - card_w).abs() <= 2.0,
                    "card width {} is not {card_w} ({at})",
                    w(card)
                );
                assert!(
                    (h(txt) - h(line)).abs() <= 1.0,
                    "progress text is not one line: text {} line {} row {} ({at})",
                    h(txt),
                    h(line),
                    h(row)
                );
                assert!(
                    (h(row) - h(line)).abs() <= 1.0,
                    "progress row is not one line: row {} line {} ({at})",
                    h(row),
                    h(line)
                );
                let filter = visual.debug_bounds("an-strat-filter").expect("filter");
                assert!(
                    (filter.top() - toolbar.bottom()).abs() <= px(0.5),
                    "filter must immediately follow toolbar ({at})"
                );
                let inside = |b: gpui::Bounds<gpui::Pixels>, what: &str| {
                    assert!(
                        b.origin.y + px(0.5) >= card.origin.y
                            && b.bottom() <= card.bottom() + px(0.5)
                            && b.origin.x + px(0.5) >= card.origin.x
                            && b.right() <= card.right() + px(0.5)
                            && h(b) > 1.0,
                        "{what} is not visible inside the card ({at}) card={card:?} item={b:?}"
                    );
                };
                inside(toolbar, "toolbar");
                inside(table, "first strategy row");
                assert!(
                    row.top() >= toolbar.top() && row.bottom() <= toolbar.bottom(),
                    "progress line must sit inside the toolbar ({at})"
                );
                assert!(
                    table.origin.y + px(0.5) >= row.bottom(),
                    "first strategy row must sit below the progress line ({at})"
                );
            }
        }
    }
}

/// Switching modes must never insert a status strip or push the filter bar down.
#[gpui::test]
fn toolbar_and_filter_share_an_edge_in_every_mode(cx: &mut gpui::TestAppContext) {
    for theme in [
        UiThemeMode::Light,
        UiThemeMode::Dark,
        UiThemeMode::Graphite,
        UiThemeMode::Obsidian,
        UiThemeMode::LightExperimental,
        UiThemeMode::DarkExperimental,
    ] {
        cx.update(|cx| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(theme, 1.0),
                cx,
            )
        });
        for language in Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            for width in [740.0, 900.0, 1330.0] {
                let mut baseline = None;
                for mode in STRAT_MODES {
                    let probe = CardProgressProbe {
                        mode,
                        text: t!("analytics.ready.progress_eta", k = 5, m = 595, eta = "2h")
                            .to_string(),
                        warn: false,
                        fraction: Some(0.4),
                    };
                    let window =
                        cx.open_window(gpui::size(px(width + 20.0), px(560.0)), |_, _| probe);
                    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
                    for _ in 0..3 {
                        visual.update(|window, cx| {
                            let _ = window.draw(cx);
                        });
                    }
                    let toolbar = visual.debug_bounds("an-strat-toolbar").expect("toolbar");
                    let filter = visual.debug_bounds("an-strat-filter").expect("filter");
                    assert!((filter.top() - toolbar.bottom()).abs() <= px(0.5));
                    if let Some(y) = baseline {
                        assert!(
                            (filter.top() - y).abs() <= px(0.5),
                            "mode switch moved the filter bar"
                        );
                    }
                    baseline = Some(filter.top());
                    let counter = visual.debug_bounds("an-strat-counter").expect("counter");
                    assert!(
                        counter.right() <= toolbar.right() + px(0.5),
                        "counter overflow {} {width}",
                        language.code()
                    );
                    if mode.shows_auto() || mode.shows_ready() {
                        let selector = if mode.shows_auto() {
                            "an-auto-progress-txt"
                        } else {
                            "an-ready-progress-txt"
                        };
                        let text = visual.debug_bounds(selector).expect("caption");
                        assert!(
                            text.right() <= counter.left()
                                && text.top() >= toolbar.top()
                                && text.bottom() <= toolbar.bottom(),
                            "caption overflow {} {width}",
                            language.code()
                        );
                    }
                }
            }
        }
    }
}

/// Width of the toolbar probe, in font px: the narrowest strategy card ([`CARD_WIDTHS`]).
const TOOLBAR_W: f32 = CARD_WIDTHS[0];

/// Stretching a short caption leaves its glyphs and progress bar stranded beside the mode tabs.
#[gpui::test]
fn short_progress_caption_sits_against_the_counter(cx: &mut gpui::TestAppContext) {
    let _locale = crate::test_locale::force("en");
    cx.update(|cx| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0),
            cx,
        )
    });
    for mode in [StratMode::Coins, StratMode::Ticks] {
        let window = cx.open_window(gpui::size(px(1350.0), px(560.0)), |_, _| {
            CardProgressProbe {
                mode,
                text: "12/140".into(),
                warn: false,
                fraction: Some(0.4),
            }
        });
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        for _ in 0..3 {
            visual.update(|window, cx| {
                let _ = window.draw(cx);
            });
        }
        let selector = if mode.shows_auto() {
            "an-auto-progress-txt"
        } else {
            "an-ready-progress-txt"
        };
        let caption = visual.debug_bounds(selector).expect("caption");
        let counter = visual.debug_bounds("an-strat-counter").expect("counter");
        // GPUI's TextLayout rounds intrinsic widths up to whole layout pixels.
        let needed =
            visual.update(|_, cx| design::ui_caption_text_width(cx, "12/140", 400.0).ceil());
        assert!(
            f32::from(caption.size.width) <= needed + 0.5,
            "the caption must retain its intrinsic width on a wide card: {:?}, need {needed}",
            caption.size.width
        );
        assert!(
            (counter.left() - caption.right() - px(8.0)).abs() <= px(0.5),
            "short progress must hug the counter across the toolbar gap"
        );
    }
}

/// Omitting the condition marker from sizing hides it when a short numeric column is sorted.
#[gpui::test]
fn numeric_headers_fit_filter_markers_and_sort_arrows(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0),
            cx,
        )
    });
    for language in Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        cx.update(|cx| {
            let widths = super::metric_col_widths(&[], cx);
            for (column, width) in super::METRIC_COLS.iter().zip(widths) {
                for arrow in ["▲", "▼"] {
                    let heading = format!("{} · {arrow}", t!(column.key));
                    let needed = design::mono_body_text_width(cx, &heading, 400.0);
                    assert!(
                        needed <= width,
                        "filtered sorted header clipped: {} {}",
                        language.code(),
                        column.key
                    );
                }
            }
        });
    }
}

/// The strategy list's filter bar as `strat_filter_bar` lays it out on one axis: the search
/// box takes the rest, then the type and coin-list pickers, the auto-pick filter on "By coin"
/// only, the "Tuning" filter on "Entry/Exit" only, the enabled-only toggle, "Recount on
/// request only" on "Entry/Exit" only — both drawn, as with the switch off — and the column
/// selector.
struct ToolbarProbe {
    mode: StratMode,
    filter: AutoFilter,
}

impl Render for ToolbarProbe {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fixed = |id: &'static str, w: f32, cx: &App| {
            div()
                .debug_selector(move || id.into())
                .flex_none()
                .w(design::ui_px(cx, w))
                .h(design::ui_px(cx, 22.0))
        };
        h_flex()
            .debug_selector(|| "probe-bar".into())
            .w_full()
            .px(design::ui_px(cx, 8.0))
            .gap(design::ui_px(cx, 6.0))
            .items_center()
            .child(
                div()
                    .debug_selector(|| "probe-search".into())
                    .flex_1()
                    .min_w_0()
                    .h(design::ui_px(cx, 22.0)),
            )
            .child(fixed("probe-type", 116.0, cx))
            .child(fixed("probe-lists", 96.0, cx))
            .children(auto_filter_on_axis(
                self.mode,
                self.filter,
                Rc::new(|_, _| {}),
                cx,
            ))
            .children(ready_filter_on_axis(
                self.mode,
                ReadyFilter::Can,
                Rc::new(|_, _| {}),
                cx,
            ))
            .child(
                div().debug_selector(|| "probe-active".into()).child(
                    MoonCheckbox::new("probe-active-box")
                        .label(t!("analytics.strat.active_only").to_string()),
                ),
            )
            .children(manual_refresh_on_axis(self.mode, false, Rc::new(|_, _| {})))
            .child(fixed("probe-cols", 30.0, cx))
    }
}

/// The auto-pick filter is in the strategy filter bar on "By coin" only; on the three other
/// axes it is absent. Either way every control sits inside the bar, left to right, without
/// overlapping its neighbour, in every language and both zooms.
#[gpui::test]
fn the_auto_filter_is_in_the_bar_on_by_coin_only(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0),
            cx,
        )
    });
    for language in Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        for zoom in [1.0, 1.25] {
            for mode in STRAT_MODES {
                let filter = AutoFilter::Confirmed;
                let window = cx.open_window(gpui::size(px(TOOLBAR_W * zoom), px(120.0)), |_, _| {
                    ToolbarProbe { mode, filter }
                });
                let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
                visual.update(|window, cx| window.set_content_zoom(zoom, cx));
                for _ in 0..3 {
                    visual.update(|window, cx| {
                        let _ = window.draw(cx);
                    });
                }
                let at = format!("{} zoom {zoom} {}", language.code(), mode.shows_auto());
                let bar = visual.debug_bounds("probe-bar").expect("bar laid out");
                let auto = visual.debug_bounds("an-strat-auto-tip");
                assert_eq!(
                    auto.is_some(),
                    mode == StratMode::Coins,
                    "auto filter presence ({at})"
                );
                let ready = visual.debug_bounds("an-strat-ready-tip");
                assert_eq!(
                    ready.is_some(),
                    mode == StratMode::Ticks,
                    "tuning filter presence ({at})"
                );
                let mut row = vec!["probe-search", "probe-type", "probe-lists"];
                if auto.is_some() {
                    row.push("an-strat-auto-tip");
                }
                if ready.is_some() {
                    row.push("an-strat-ready-tip");
                }
                row.push("probe-active");
                let manual = visual.debug_bounds("an-strat-manual-refresh-tip");
                assert_eq!(
                    manual.is_some(),
                    mode == StratMode::Ticks,
                    "recount-on-request toggle presence ({at})"
                );
                if manual.is_some() {
                    row.push("an-strat-manual-refresh-tip");
                }
                row.push("probe-cols");
                let mut prev: Option<gpui::Bounds<gpui::Pixels>> = None;
                for sel in row {
                    let b = visual
                        .debug_bounds(sel)
                        .unwrap_or_else(|| panic!("{sel} not laid out ({at})"));
                    assert!(
                        b.origin.x + px(0.5) >= bar.origin.x && b.right() <= bar.right() + px(0.5),
                        "{sel} escaped the bar ({at})"
                    );
                    if let Some(p) = prev {
                        assert!(b.origin.x + px(0.5) >= p.right(), "{sel} overlaps ({at})");
                    }
                    prev = Some(b);
                }
                if let Some(trigger) = ready {
                    let label = t!(
                        "analytics.ready.filter_lbl",
                        value = ReadyFilter::Can.label()
                    )
                    .to_string();
                    let need = visual.update(|_, cx| design::ui_body_text_width(cx, &label, 400.0));
                    assert!(
                        f32::from(trigger.size.width) >= need,
                        "tuning filter narrower than {label:?} ({at})"
                    );
                }
                if let Some(trigger) = auto {
                    let label = t!("analytics.auto.filter_lbl", value = filter.label()).to_string();
                    let need = visual.update(|_, cx| design::ui_body_text_width(cx, &label, 400.0));
                    assert!(
                        f32::from(trigger.size.width) >= need,
                        "auto filter narrower than {label:?} ({at})"
                    );
                }
            }
        }
    }
}

/// Every class the "Tuning" column draws, with two-digit counts.
const READY_CLASSES: [ReadyClass; 5] = [
    ReadyClass::Can { fit: 34 },
    ReadyClass::Few { fit: 10 },
    ReadyClass::NoTape,
    ReadyClass::Pending,
    ReadyClass::Unread,
];

/// Draw one cell per class, the filter and all pending and settled empty states.
struct ReadyLayoutProbe {
    filter: ReadyFilter,
}

impl Render for ReadyLayoutProbe {
    /// Render waiting and running messages together in the same locale and theme.
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let cells: Vec<AnyElement> = READY_CLASSES
            .iter()
            .enumerate()
            .map(|(i, class)| {
                h_flex()
                    .w_full()
                    .child(div().flex_1())
                    .child(ready_cell_el(
                        SharedString::from(format!("probe-ready-{i}")),
                        *class,
                        None,
                        p,
                        cx,
                    ))
                    .into_any_element()
            })
            .collect();
        v_flex()
            .w_full()
            .debug_selector(|| "probe-list".into())
            .children(cells)
            .child(h_flex().child(ready_filter_el(self.filter, Rc::new(|_, _| {}), cx)))
            .child(ready_empty_el(|_, _, _| {}, p, cx))
            .child(ready_computing_el(false, p, cx))
            .child(ready_computing_el(true, p, cx))
            .child(h_flex().w_full().child(progress_row(
                t!("analytics.ready.waiting_tape").to_string(),
                false,
                None,
                true,
                p,
                cx,
            )))
    }
}

/// Every "Tuning" cell is drawn whole inside its column, the filter's trigger is never
/// narrower than its label, and the waiting and empty faces stay inside the list, in both
/// themes, every language and both zooms.
#[gpui::test]
fn the_ready_column_filter_and_empty_state_fit_every_language(cx: &mut gpui::TestAppContext) {
    for mode in [UiThemeMode::Light, UiThemeMode::Dark] {
        cx.update(|cx| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.0),
                cx,
            )
        });
        for language in Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            for zoom in [1.0, 1.25] {
                for filter in ReadyFilter::ALL {
                    let window = cx
                        .open_window(gpui::size(px(LIST_W * zoom), px(900.0)), |_, _| {
                            ReadyLayoutProbe { filter }
                        });
                    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
                    visual.update(|window, cx| window.set_content_zoom(zoom, cx));
                    for _ in 0..3 {
                        visual.update(|window, cx| {
                            let _ = window.draw(cx);
                        });
                    }
                    let at = format!(
                        "{} {mode:?} zoom {zoom} filter {}",
                        language.code(),
                        filter.key()
                    );
                    let list = visual.debug_bounds("probe-list").expect("list laid out");
                    let inside = |b: gpui::Bounds<gpui::Pixels>,
                                  outer: gpui::Bounds<gpui::Pixels>,
                                  what: &str| {
                        assert!(
                            b.origin.x + px(0.5) >= outer.origin.x
                                && b.right() <= outer.right() + px(0.5),
                            "{what} escaped its box ({at})"
                        );
                    };
                    for (i, class) in READY_CLASSES.iter().enumerate() {
                        let cell = visual
                            .debug_bounds(leak(format!("probe-ready-{i}-cell")))
                            .unwrap_or_else(|| panic!("cell {i} not laid out ({at})"));
                        inside(cell, list, "ready cell");
                        let Some((text, _)) = ready_cell_text(*class) else {
                            continue;
                        };
                        let txt = visual
                            .debug_bounds(leak(format!("probe-ready-{i}-txt")))
                            .unwrap_or_else(|| panic!("cell {i} text not laid out ({at})"));
                        inside(txt, cell, &format!("ready cell text {text:?}"));
                        let need =
                            visual.update(|_, cx| design::ui_caption_text_width(cx, &text, 400.0));
                        assert!(
                            f32::from(txt.size.width) + 0.1 >= need,
                            "ready cell text {text:?} narrower than itself ({at})"
                        );
                    }
                    let trigger = visual.debug_bounds("an-strat-ready-tip").expect("filter");
                    inside(trigger, list, "ready filter");
                    let label =
                        t!("analytics.ready.filter_lbl", value = filter.label()).to_string();
                    let need = visual.update(|_, cx| design::ui_body_text_width(cx, &label, 400.0));
                    assert!(
                        f32::from(trigger.size.width) >= need,
                        "ready filter trigger narrower than {label:?} ({at})"
                    );
                    let computing = visual
                        .debug_bounds("an-ready-computing")
                        .expect("computing");
                    inside(computing, list, "computing note");
                    for sel in [
                        "an-ready-waiting",
                        "an-ready-progress",
                        "an-ready-progress-txt",
                    ] {
                        inside(visual.debug_bounds(sel).expect(sel), list, sel);
                    }
                    let empty = visual.debug_bounds("an-ready-empty").expect("empty state");
                    inside(empty, list, "empty state");
                    for sel in [
                        "an-ready-empty-title",
                        "an-ready-empty-body",
                        "an-ready-empty-reset",
                    ] {
                        inside(visual.debug_bounds(sel).expect(sel), empty, sel);
                    }
                }
            }
        }
    }
}

/// The totals row inside the real card frame, under the live "By coin" columns: the frame and
/// the kind/auto spacers are what the bare geometry probe above does not draw.
struct CardFooterProbe;

impl Render for CardFooterProbe {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let group = strategy_geometry_group();
        let scale = design::font_scale(cx);
        let core_w = super::core_col_w(std::slice::from_ref(&group), scale, cx);
        let widths = super::metric_col_widths(std::slice::from_ref(&group), cx);
        let drawn =
            StratMode::Coins.drawn_cols(StratMode::Coins.default_cols() | super::metric_bit(3));
        let totals = super::super::StratTotals::of(std::slice::from_ref(&group), &[0], false);
        let footer = super::totals_row(drawn, &totals, 1, p, core_w, &widths, cx);
        let block = |sel: &'static str, h: f32| {
            div()
                .debug_selector(move || sel.to_string())
                .w_full()
                .flex_none()
                .h(design::ui_px(cx, h))
        };
        div()
            .size_full()
            .font_family(design::mono())
            .text_size(design::t_body(cx))
            .child(strat_list_frame(
                p,
                block("card-toolbar", 32.0),
                block("card-filter", 32.0),
                block("card-header", 22.0),
                div().size_full().debug_selector(|| "card-list".into()),
                Some(footer),
                cx,
            ))
    }
}

/// Every drawn totals cell lies inside the card and is wide enough for its figure, at a narrow
/// and a wide card. Breaks if the footer's fixed group collapses or slides out of the frame.
#[gpui::test]
fn the_totals_row_draws_its_figures_inside_the_card(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0),
            cx,
        )
    });
    let _locale = crate::test_locale::force("ru");
    for (width, zoom) in [
        (1400.0, 1.0),
        (2600.0, 1.0),
        (2000.0, 1.375),
        (2752.0, 1.375),
    ] {
        let window = cx.open_window(gpui::size(px(width), px(400.0)), |_, _| CardFooterProbe);
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        visual.update(|window, cx| window.set_content_zoom(zoom, cx));
        for _ in 0..3 {
            visual.update(|window, cx| {
                let _ = window.draw(cx);
            });
        }
        let card = visual.debug_bounds("an-strat-card").expect("card");
        let row = visual.debug_bounds("an-strat-totals").expect("totals row");
        assert!(row.right() <= card.right() && row.bottom() <= card.bottom());
        let totals = super::super::StratTotals::of(&[strategy_geometry_group()], &[0], false);
        for i in [0usize, 1, 5] {
            let cell = footer_cell(&mut visual, i);
            let text = totals.cell(&super::METRIC_COLS[i]).expect("a figure").0;
            let need = visual.update(|_, cx| design::mono_body_text_width(cx, &text, 400.0));
            assert!(
                cell.left() >= row.left() && cell.right() <= row.right(),
                "totals cell {i} outside its row at width {width}: {cell:?} in {row:?}"
            );
            assert!(
                f32::from(cell.size.width) >= need,
                "totals cell {i} too narrow at width {width}: {cell:?}, needs {need}"
            );
        }
    }
}
