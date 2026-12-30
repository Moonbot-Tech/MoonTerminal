//! Report column formatting and persisted quote-identity regression tests.

// Explicit imports on purpose: the parent re-exports `gpui::*`, whose `test` would
// shadow the built-in attribute and make `#[test]` expand recursively.
use super::{
    DateForm, basecurrency_text, cell, cell_display_text, date_text, effective_visible_columns,
    header_for, header_label, is_numeric_report_column, report_columns, toggled_all_columns,
    value_to_string,
};
use crate::panels::common::side_word;
use jiff::tz::TimeZone;
use moon_core::db::ReportAxis;
use moon_ui::MoonPalette;
use rusqlite::types::Value;
use std::collections::{HashMap, HashSet};

thread_local! {
    static STAMPS: std::cell::RefCell<[Option<gpui::TextLayout>; 2]> = const {
        std::cell::RefCell::new([None, None])
    };
}

/// Keep the actual GPUI layouts so the assertions see truncation as well as the chosen form.
pub(super) fn track_stamp(col: &str, text: gpui::SharedString) -> gpui::StyledText {
    let label = gpui::StyledText::new(text);
    if let Some(ix) = super::SECOND_DATE_COLUMNS
        .iter()
        .position(|key| *key == col)
    {
        STAMPS.with_borrow_mut(|layouts| layouts[ix] = Some(label.layout().clone()));
    }
    label
}

/// Keep the production Report table mounted while changing only its slot and synthetic page.
struct DateTable {
    panel: gpui::Entity<super::ReportPanel>,
    data: std::sync::Arc<super::ReportData>,
    width: f32,
    draws: usize,
}

impl gpui::Render for DateTable {
    /// Catch synchronous invalidation loops before they can hang the test dispatcher.
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        self.draws += 1;
        assert!(self.draws <= 8, "Report table never settled");
        STAMPS.set([None, None]);
        let table = self.panel.update(cx, |panel, cx| {
            panel.table_el(self.data.clone(), &[0, 1], MoonPalette::active(cx), cx)
        });
        moon_ui::v_flex()
            .w(gpui::px(self.width))
            .h_full()
            .child(table)
    }
}

/// A stored-width decision hides seconds after expansion. A clip-based decision hides them
/// during horizontal scrolling. Repeated width notifications keep the idle window rendering.
#[test]
fn dates_follow_drawn_width_and_stop_redrawing() {
    use crate::test_support::fixtures;
    use gpui::{AppContext as _, FontWeight, VisualTestContext, point, px, size};
    use std::sync::Arc;

    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::dates_follow_drawn_width_and_stop_redrawing"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
                let page = |rows: Vec<Vec<Value>>| {
                    Arc::new(super::ReportData {
                        filter: Default::default(),
                        core_uids: vec![1; rows.len()],
                        row_keys: vec![None; rows.len()],
                        rows,
                        epochs: Default::default(),
                        open: Default::default(),
                        totals: Default::default(),
                        valuation: Default::default(),
                        full_summary: false,
                        enabled_filter_bypassed: false,
                    })
                };
                let handle = app.open_window(size(px(900.), px(180.)), |w, cx| {
                    let panel =
                        cx.new(|cx| super::ReportPanel::new(backend, "UNIT_01".into(), w, cx));
                    panel.update(cx, |p, _| {
                        p.cols = std::rc::Rc::new(vec!["buydate".into(), "closedate".into()]);
                        p.axis = Arc::new(ReportAxis::identity_core_local());
                    });
                    DateTable {
                        panel,
                        data: page(Vec::new()),
                        width: 800.,
                        draws: 0,
                    }
                });
                let host = handle.root(&mut app).expect("date table");
                let mut view = VisualTestContext::from_window(handle.into(), &app);
                view.run_until_parked();
                assert!(STAMPS.take().iter().all(Option::is_none));
                let state = host.update(&mut view, |host, cx| {
                    host.data = page(vec![vec![
                        Value::Integer(1_700_000_000),
                        Value::Integer(1_700_000_061),
                    ]]);
                    let data = &host.data;
                    host.panel.update(cx, |p, _| {
                        p.natural_widths.publish(
                            super::widths::row_identities(&data.rows, &data.core_uids),
                            true,
                        );
                        p.table_state.clone()
                    })
                });
                let scroll = state.read_with(&view, |s, _| s.horizontal_scroll_handle());
                let full = ["2023-11-14 22:13:20", "2023-11-14 22:14:21"];
                let short = ["2023-11-14 22:13", "2023-11-14 22:14"];
                for locale in ["en", "ru", "es", "uk", "tr", "pt", "vi", "zh"] {
                    let _locale = crate::test_locale::force(locale);
                    let narrow = view.update(|_, cx| {
                        let delta = if locale == "ru" { 6. } else { 0. };
                        moon_ui::MoonTheme::install_config(
                            crate::startup::moon_theme_config_for_presentation(
                                moon_core::config::UiThemeMode::Light,
                                1.,
                            )
                            .with_font_delta(crate::design::DESIGN_FONT_DELTA + delta),
                            cx,
                        );
                        let mut measure = crate::design::MonoBodyTextMeasurer::new(cx);
                        measure.text_width(short[0], FontWeight::NORMAL).ceil() + 24.
                    });
                    let wide = narrow + 80.;
                    // The table builds only the cells in sight, so a column scrolled away has none.
                    for (width, saved, offset, expected) in [
                        (800., Some([narrow, narrow]), 0., full.map(Some)),
                        (2. * narrow, Some([narrow, narrow]), 0., short.map(Some)),
                        (narrow, Some([wide, narrow]), 0., [Some(full[0]), None]),
                        (narrow, Some([wide, narrow]), wide, [None, Some(short[1])]),
                        (narrow, Some([narrow, wide]), 0., [Some(short[0]), None]),
                        (narrow, Some([narrow, wide]), narrow, [None, Some(full[1])]),
                        (narrow, None, 0., [Some(full[0]), None]),
                        (narrow, None, narrow, full.map(Some)),
                    ] {
                        host.update(&mut view, |host, cx| {
                            host.width = width;
                            host.draws = 0;
                            state.update(cx, |s, _| {
                                s.column_widths = saved
                                    .map(|[a, b]| {
                                        HashMap::from([
                                            ("buydate".into(), a),
                                            ("closedate".into(), b),
                                        ])
                                    })
                                    .unwrap_or_default();
                            });
                            scroll.set_offset(point(px(-offset), px(0.)));
                            cx.notify();
                        });
                        view.run_until_parked();
                        assert_eq!(scroll.offset().x, px(-offset));
                        let draws = host.read_with(&view, |host, _| host.draws);
                        assert!((1..=2).contains(&draws), "{draws} draws at {width}");
                        let requests = view.frame_request_count(handle.into());
                        for _ in 0..3 {
                            view.simulate_frame();
                        }
                        assert_eq!(view.frame_request_count(handle.into()), requests);
                        assert_eq!(host.read_with(&view, |host, _| host.draws), draws);
                        let layouts = STAMPS.take();
                        for (ix, selector) in
                            ["moon-table-cell-0-0-content", "moon-table-cell-0-1-content"]
                                .into_iter()
                                .enumerate()
                        {
                            let Some(expected) = expected[ix] else {
                                assert!(view.debug_bounds(selector).is_none(), "{selector}");
                                continue;
                            };
                            let cell = view.debug_bounds(selector).expect("date content");
                            let layout = layouts[ix].as_ref().expect("drawn date");
                            let text = layout.bounds();
                            assert_eq!(layout.text(), expected, "{locale} {width} {cell:?}");
                            assert!(
                                cell.left() <= text.left() && text.right() <= cell.right(),
                                "{text:?} in {cell:?}"
                            );
                        }
                    }
                }
            });
        },
    );
}

/// Missing closes stay blank before offset conversion, while real closes keep their local time.
#[test]
fn open_position_close_is_blank_in_grid_and_exports_before_clock_projection() {
    for offset_secs in [-10_800, 10_800] {
        let axis = ReportAxis::from_measured(
            HashMap::from([(
                7,
                vec![moon_core::db::report_axis::OffsetSegment {
                    from_utc: 0,
                    offset_secs,
                }],
            )]),
            jiff::tz::TimeZone::get("Europe/Warsaw").unwrap(),
        );
        for value in [
            Value::Null,
            Value::Integer(0),
            Value::Real(0.0),
            Value::Integer(-1),
        ] {
            assert_eq!(
                cell(
                    "closedate",
                    &value,
                    None,
                    MoonPalette::default(),
                    &axis,
                    7,
                    &TimeZone::UTC
                )
                .0,
                ""
            );
            assert_eq!(
                crate::panels::report::export::field_text(
                    "closedate",
                    &value,
                    &axis,
                    7,
                    &TimeZone::UTC
                ),
                ""
            );
        }
        // 2026-09-10 12:00 UTC is 14:00 in Warsaw, regardless of the source core's clock.
        let closed = Value::Integer(1_789_041_600 + i64::from(offset_secs));
        assert_eq!(
            cell(
                "closedate",
                &closed,
                None,
                MoonPalette::default(),
                &axis,
                7,
                &TimeZone::UTC
            )
            .0,
            "2026-09-10 14:00:00"
        );
        assert_eq!(
            crate::panels::report::export::field_text(
                "closedate",
                &closed,
                &axis,
                7,
                &TimeZone::UTC
            ),
            "2026-09-10 14:00:00"
        );
    }
}

// REPAIRED at the PROVE task, by removal: `cell_tooltip` -- the free-text-column-gated tooltip
// this test probed (`valuation_source_tooltip_keeps_complete_provenance`) -- no longer exists.
// The fix barrier deliberately superseded it: `report_data_cell`'s own docstring now states
// "every non-empty cell now truncates and tooltips its complete text, not only the free-text
// columns", so the exact distinction this test drew (VALUATION_SOURCE_COLUMN tooltips, "coin"
// does not) is not a narrowed contract that regressed -- it is a contract that was intentionally
// widened and has no equivalent function left to call. `report_data_cell` is a private fn
// returning an opaque `MoonDataCell` (no accessor reaches its built tooltip text without a
// `gpui::TestAppContext` render pass), so there is no cheap unit-level successor; the widened
// claim is covered structurally by
// `tests/theme_contract/report.rs::the_date_cell_builds_display_and_tooltip_from_one_resolved_zone_in_the_right_order`
// for the date branch, which is the one branch this PROVE task's ranked list calls out as
// unreviewed production code.

/// A generic text cell uses the shared flattener and trims its edges.
#[test]
fn drawn_cells_fold_breaks_and_trim_edges() {
    let raw = Value::Text(" a\r\nb ".to_string());
    assert_eq!(cell_display_text(&raw), "a ¶ b");
}

/// Text used as an identity remains verbatim.
#[test]
fn identity_values_are_not_reshaped() {
    let raw = Value::Text(" SPKUSDT ".to_string());
    assert_eq!(value_to_string(&raw), " SPKUSDT ");
}

/// Non-text values use the raw conversion formatting.
#[test]
fn non_text_values_are_untouched() {
    assert_eq!(cell_display_text(&Value::Null), "");
    assert_eq!(cell_display_text(&Value::Integer(42)), "42");
    assert_eq!(cell_display_text(&Value::Real(1.5)), "1.5");
}

/// Removing the synthetic Profit % header or numeric classification must fail these assertions;
/// otherwise the new column either exposes its internal key or aligns unlike its values.
#[test]
fn profit_percent_has_a_readable_numeric_column_contract() {
    assert_eq!(header_for("profitpct"), "profit %");
    assert!(is_numeric_report_column("profitpct"));
}

/// MoonBot's technical labels must reach both the table and the Columns menu without changing the
/// raw schema names used by export and clipboard copy.
#[test]
fn moonbot_technical_headers_match_in_every_language() {
    let expected = [
        ("takeprofitlag", "LagTP"),
        ("btc1hdelta", "dBTC"),
        ("btc24hdelta", "d24BTC"),
        ("exchange1hdelta", "dMarket"),
        ("exchange24hdelta", "dM24"),
        ("btc5mdelta", "dBTC5m"),
        ("bvsvratio", "bvsv"),
        ("lev", "Lev"),
        ("hvolf", "HVolFast"),
        ("hvol", "H. Vol"),
        ("dvol", "D. Vol"),
        (moon_core::db::PROFIT_ABS_COLUMN, "ProfitAbs"),
    ];
    for language in ["en", "es", "pt", "ru", "tr", "uk", "vi", "zh"] {
        let _locale = crate::test_locale::force(language);
        for (column, label) in expected {
            assert_eq!(header_label(column), label, "{language}: {column}");
            assert_eq!(
                super::column_menu_label(column),
                format!("{label} — {column}"),
                "{language}: Columns menu entry for {column}"
            );
            assert_eq!(header_for(column), column, "raw header for {column}");
        }
    }
}

/// Profit % follows the same translated noun as its neighbouring profit columns in every locale.
#[test]
fn profit_percent_label_follows_the_locales_profit_neighbour() {
    for (language, label) in [
        ("en", "Profit %"),
        ("es", "Beneficio %"),
        ("pt", "Lucro %"),
        ("ru", "Профит %"),
        ("tr", "Kâr %"),
        ("uk", "Прибуток %"),
        ("vi", "Lãi %"),
        ("zh", "盈利 %"),
    ] {
        let _locale = crate::test_locale::force(language);
        assert_eq!(header_label("profitpct"), label);
    }
}

/// ProfitAbs uses Profit %'s signed two-decimal percent display and empty no-value cell.
#[test]
fn profit_abs_formats_like_profit_percent() {
    let axis = ReportAxis::identity_core_local();
    let palette = MoonPalette::default();
    let column = moon_core::db::PROFIT_ABS_COLUMN;
    assert!(is_numeric_report_column(column));
    assert_eq!(header_for(column), column);
    assert_eq!(
        cell(
            column,
            &Value::Real(5.0),
            None,
            palette,
            &axis,
            0,
            &TimeZone::UTC
        )
        .0,
        "+5.00%"
    );
    assert_eq!(
        cell(
            column,
            &Value::Real(-2.5),
            None,
            palette,
            &axis,
            0,
            &TimeZone::UTC
        )
        .0,
        "-2.50%"
    );
    assert_eq!(
        cell(
            column,
            &Value::Null,
            None,
            palette,
            &axis,
            0,
            &TimeZone::UTC
        )
        .0,
        ""
    );
}

/// Persisted quote ordinals must display as exact tickers rather than opaque integers.
///
/// Removing `columns.rs:basecurrency_text` makes a USDC report row show `8`, hiding the identity
/// that makes its profit and totals meaningfully different from USDT.
#[test]
fn basecurrency_column_decodes_known_quote_ordinals() {
    assert_eq!(basecurrency_text(&Value::Integer(8)), "USDC");
    assert_eq!(basecurrency_text(&Value::Integer(0)), "BTC");
    assert_eq!(
        basecurrency_text(&Value::Integer(26)),
        "26",
        "unknown persisted ordinals must not be guessed"
    );
}

/// `columns.rs:effective_visible_columns` must remove only `core_name` when its AutoCore
/// flag is true. Filtering by saved-set cardinality instead would also reveal the user-hidden
/// `comment` column or hide `core_name` in Overview and Classic.
#[test]
fn auto_core_lens_removes_only_core_name_from_the_saved_visible_set() {
    let cols = ["closedate", "core_name", "coin", "comment"]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    let visible = HashSet::from(["core_name".to_string(), "coin".to_string()]);

    assert_eq!(
        effective_visible_columns(&cols, &visible, false)
            .map(|(index, _)| index)
            .collect::<Vec<_>>(),
        vec![1, 2],
        "Classic, Overview, and standalone use the raw saved preference"
    );
    assert_eq!(
        effective_visible_columns(&cols, &visible, true)
            .map(|(index, _)| index)
            .collect::<Vec<_>>(),
        vec![2],
        "AutoCore hides core_name but must not reveal another saved-hidden column"
    );
}

/// `columns.rs:toggled_all_columns` must modify only columns available in the current context.
/// Rebuilding the set from available names would erase dormant `core_name`, so returning to
/// Overview would lose the user's prior preference.
#[test]
fn auto_core_all_toggle_preserves_the_dormant_core_name_preference() {
    let cols = ["closedate", "core_name", "coin"]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    let partial = HashSet::from(["core_name".to_string(), "coin".to_string()]);

    let all_on = toggled_all_columns(&cols, &partial, true);
    assert_eq!(
        all_on,
        HashSet::from([
            "closedate".to_string(),
            "core_name".to_string(),
            "coin".to_string(),
        ])
    );
    assert_eq!(
        toggled_all_columns(&cols, &all_on, true),
        HashSet::from(["closedate".to_string(), "core_name".to_string()]),
        "turning available columns off keeps the first available and dormant core_name"
    );

    let core_name_hidden = HashSet::from(["coin".to_string()]);
    assert_eq!(
        toggled_all_columns(&cols, &core_name_hidden, true),
        HashSet::from(["closedate".to_string(), "coin".to_string()]),
        "All must not re-enable a dormant preference that the user saved hidden"
    );
}

/// Breakage: `report_columns` passes `header_label(col)` as the `MoonDataTableColumn` KEY as well
/// as its title, instead of only its title. Consequence: every user's persisted column widths and
/// sort column are stored under the raw name, so a switch to the localized key orphans every saved
/// layout silently on upgrade and the table resets.
#[test]
fn report_columns_key_stays_the_raw_name_while_the_title_is_the_label() {
    let _locale = crate::test_locale::force("en");
    let cols = vec!["profitbtc".to_string(), "coin".to_string()];
    let vis = vec![0usize, 1usize];
    let widths: HashMap<String, f32> = HashMap::new();
    let built = report_columns(&cols, &vis, &widths);

    assert_eq!(
        built[0].key.to_string(),
        "profitbtc",
        "the persisted key must stay the raw DB name"
    );
    assert_eq!(
        built[0].title.to_string(),
        header_label("profitbtc"),
        "the visible title is the human label"
    );
    assert_eq!(built[1].key.to_string(), "coin");
}

/// Breakage: `header_label`'s fallback for a runtime column outside `DISPLAY_COLUMNS` implemented
/// as a bare `t!(format!("report.col.{col}"))`. `t!` returns the literal key text on a miss, and the
/// runtime schema genuinely carries columns outside `DISPLAY_COLUMNS`
/// (`moon-core/src/db/report_read.rs`), so an unknown core column's header would render as the raw
/// text `report.col.whatever` instead of falling back to the column's own name.
#[test]
fn header_label_falls_back_to_the_raw_name_for_an_unkeyed_column() {
    let unkeyed = "a_core_column_outside_display_columns";
    let label = header_label(unkeyed);
    assert_eq!(
        label,
        header_for(unkeyed),
        "an unkeyed column must fall back to the same raw text header_for uses"
    );
    assert!(
        !label.starts_with("report.col."),
        "a locale miss must never leak the raw key text: got {label:?}"
    );
}

/// Breakage: compacting the date INSIDE `cell()` instead of in the render path.
/// `widths.rs::natural_width` measures `cell()`'s own output, so on a page where every visible row
/// is from today the date column would be measured at clock width and then clip the full
/// timestamps that appear the instant an older row scrolls into view -- a width that jitters with
/// the data. `cell()` must therefore always return the LONG form; only the render path may compact.
#[test]
fn cell_keeps_the_long_date_form_even_for_a_row_from_today() {
    let now = moon_core::util::time::now_unix_secs() as i64;
    let axis = ReportAxis::identity_core_local();
    let p = MoonPalette::default();

    let (text, _) = cell(
        "closedate",
        &Value::Integer(now),
        None,
        p,
        &axis,
        0,
        &TimeZone::UTC,
    );

    assert_eq!(
        text,
        moon_core::util::display_time::format_second(now, axis.zone()),
        "cell() must always render the full timestamp; compaction belongs to the render path"
    );
}

/// Breakage: printing seconds on every date column, on none of them, or letting the grid and the
/// files disagree (#1391). Opened and Closed carry the second MoonBot's own report prints;
/// `sellsetdate` and `last_update_at` stay on minutes, because seconds there would only widen two
/// columns nobody asked about. The minute form is what a too-narrow cell paints, so it must be the
/// same stamp with the seconds dropped, not a different instant.
#[test]
fn only_opened_and_closed_print_seconds_and_the_exports_follow_the_grid() {
    let axis = ReportAxis::identity_core_local();
    let p = MoonPalette::default();
    // 2023-11-14 22:13:20 UTC.
    let stamp = Value::Integer(1_700_000_000);
    let grid = |col: &str| cell(col, &stamp, None, p, &axis, 0, &TimeZone::UTC).0;
    let file = |col: &str| {
        crate::panels::report::export::field_text(col, &stamp, &axis, 0, &TimeZone::UTC)
    };

    for col in ["buydate", "closedate"] {
        assert_eq!(grid(col), "2023-11-14 22:13:20", "{col} in the grid");
        assert_eq!(
            file(col),
            "2023-11-14 22:13:20",
            "{col} in CSV, XLSX and the copy"
        );
        assert_eq!(
            date_text(col, &stamp, &axis, 0, &TimeZone::UTC, DateForm::Minute),
            "2023-11-14 22:13",
            "{col} in a column too narrow for seconds"
        );
    }
    for col in ["sellsetdate", "last_update_at"] {
        assert_eq!(grid(col), "2023-11-14 22:13", "{col} in the grid");
        assert_eq!(
            file(col),
            "2023-11-14 22:13",
            "{col} in CSV, XLSX and the copy"
        );
    }
}

/// Breakage: formatting the second form without `format_minute`'s unknown rule. A zero open time
/// would paint `1970-01-01 00:00:00` in the grid and in every exported file, where the minute form
/// it replaces printed nothing.
#[test]
fn an_unknown_open_time_stays_blank_in_the_second_form() {
    let axis = ReportAxis::identity_core_local();
    for value in [Value::Null, Value::Integer(0), Value::Integer(-5)] {
        assert_eq!(
            cell(
                "buydate",
                &value,
                None,
                MoonPalette::default(),
                &axis,
                0,
                &TimeZone::UTC
            )
            .0,
            ""
        );
        assert_eq!(
            crate::panels::report::export::field_text("buydate", &value, &axis, 0, &TimeZone::UTC),
            ""
        );
    }
}

/// Breakage: the shared badge word changes (`common::side_word`) without `cell()`'s `"isshort"`
/// arm changing to match. Consequence: `widths.rs::natural_width` measures `cell()`'s text for a
/// column that is actually painted through the dedicated side badge cell, so the column is sized
/// for text it never paints.
#[test]
fn cell_isshort_text_matches_the_shared_side_word() {
    let axis = ReportAxis::identity_core_local();
    let p = MoonPalette::default();

    let (short_text, _) = cell(
        "isshort",
        &Value::Integer(1),
        None,
        p,
        &axis,
        0,
        &TimeZone::UTC,
    );
    let (long_text, _) = cell(
        "isshort",
        &Value::Integer(0),
        None,
        p,
        &axis,
        0,
        &TimeZone::UTC,
    );

    assert_eq!(short_text, side_word(true));
    assert_eq!(long_text, side_word(false));
}

/// The market-delta family prints at most two places, trailing zeros dropped, and a move under
/// half a hundredth prints `0` with no sign (#1338). Prices and BTC profit keep their precision.
///
/// Breakage this pins: dropping the delta arm brings back the eight-place `424.19039569`;
/// widening it to every numeric column flattens a `0.00001234` price to `0`; a plain `{:.2}`
/// prints `-0` for a tiny negative delta.
#[test]
fn market_deltas_print_at_most_two_places() {
    let axis = ReportAxis::identity_core_local();
    let text = |col: &str, value: Value| {
        cell(
            col,
            &value,
            None,
            MoonPalette::default(),
            &axis,
            0,
            &TimeZone::UTC,
        )
        .0
    };
    for (raw, shown) in [
        (424.19039569, "424.19"),
        (2.68740006, "2.69"),
        (0.29641743, "0.3"),
        (-0.00990112, "-0.01"),
        (0.00442328, "0"),
        (-0.00442328, "0"),
        (87.80095977, "87.8"),
    ] {
        assert_eq!(text("d3h", Value::Real(raw)), shown, "{raw}");
    }
    assert_eq!(text("exchange1hdelta", Value::Real(0.31388810)), "0.31");
    assert_eq!(text("vd1m", Value::Integer(17)), "17");
    assert_eq!(text("pricebug", Value::Text("n/a".into())), "n/a");
    assert_eq!(text("buyprice", Value::Real(0.00001234)), "0.00001234");
    assert_eq!(text("quantity", Value::Real(12.3456)), "12.3456");
}

/// H. Vol, HVolFast and D. Vol print MoonBot's report ladder in the table (#1390), and nothing else
/// is shortened with them.
///
/// Breakage this pins: dropping the volume arm brings back the generic `188790000`; widening it to
/// every numeric column turns a `0.001` quantity into `0.0`; a text value must keep the generic
/// path rather than print as an empty cell.
#[test]
fn turnover_columns_print_moonbots_report_ladder() {
    let axis = ReportAxis::identity_core_local();
    let text = |col: &str, value: Value| {
        cell(
            col,
            &value,
            None,
            MoonPalette::default(),
            &axis,
            0,
            &TimeZone::UTC,
        )
        .0
    };
    for col in ["hvol", "hvolf", "dvol"] {
        assert_eq!(text(col, Value::Real(188_790_000.0)), "188.8 m", "{col}");
        assert_eq!(text(col, Value::Real(12_345.0)), "12.3 k", "{col}");
        assert_eq!(text(col, Value::Real(1_234.56)), "1234.6", "{col}");
        assert_eq!(text(col, Value::Real(3.456)), "3.46", "{col}");
        assert_eq!(text(col, Value::Integer(9)), "9.0", "{col}");
        assert_eq!(text(col, Value::Text("n/a".into())), "n/a", "{col}");
    }
    assert_eq!(text("quantity", Value::Real(0.001)), "0.001");
    assert_eq!(text("spentbtc", Value::Real(188_790_000.0)), "188790000.00");
}

/// Unknown ordinals cannot label a fallback as USDT, but a visible native amount still
/// supports its percentage. Hiding that amount must hide the otherwise orphaned percentage.
#[test]
fn dock_report_unknown_quote_never_masquerades_as_usdt() {
    let columns = ["profitbtc", "valuation_profit_usdt", "profitpct"].map(str::to_string);
    let row = [Value::Real(12.34), Value::Null, Value::Real(4.5)];
    let profits = super::ProfitColumns::new(&columns);
    let p = MoonPalette::default();
    let visible = profits.read(&row, None, Some(&[0, 1, 2]));
    assert_eq!(visible.display("valuation_profit_usdt", p).unwrap().0, "—");
    assert_eq!(visible.display("profitpct", p), None);
    let hidden = profits.read(&row, None, Some(&[1, 2]));
    assert_eq!(hidden.display("profitpct", p).unwrap().0, "—");
}
