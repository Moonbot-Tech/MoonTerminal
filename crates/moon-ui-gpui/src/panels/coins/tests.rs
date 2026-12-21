// Explicit imports (not `use super::*`): the panel module re-exports `gpui::*`, whose `test`
// macro would shadow the built-in `#[test]`.
use super::column_width;
use super::facts::{self, CellTone, CoinsState, Generation, Sort, SortKey};
use crate::design;
use crate::workspace::scope_marker::ScopeMarker;
use gpui::{
    Context, IntoElement, ParentElement, Render, Styled, TestAppContext, VisualTestContext, Window,
    px,
};
use moon_core::config::{UiThemeMode, WorkspaceMode};
use moon_core::market::ScreenerRow;
use moon_ui::MoonTheme;
use rust_i18n::t;

fn row(coin: &str, d15: f64, history: bool, h1: Option<f64>) -> ScreenerRow {
    ScreenerRow {
        market: format!("{coin}USDT"),
        coin: coin.into(),
        d_5m: d15 / 3.0,
        d_15m: d15,
        range_5m_measured: history,
        range_15m_measured: history,
        coin_delta_1h: h1,
        coin_delta_24h: h1.map(|v| v * 1.25),
        ..ScreenerRow::default()
    }
}

fn coins(rows: &[ScreenerRow]) -> Vec<&str> {
    rows.iter().map(|r| r.coin.as_str()).collect()
}

/// A fresh panel lists the widest 15-minute range first, coins without history last.
#[test]
fn default_sort_is_range_15m_desc() {
    assert_eq!(
        Sort::default(),
        Sort {
            key: SortKey::D15m,
            desc: true
        }
    );
    let mut rows = vec![
        row("XALPHA", 1.0, true, None),
        row("XBETA", 0.0, false, None),
        row("XGAMMA", 3.0, true, None),
    ];
    facts::sort_rows(&mut rows, Sort::default());
    assert_eq!(coins(&rows), ["XGAMMA", "XALPHA", "XBETA"]);
}

/// A NaN value must neither panic the sort nor sort as a number: it sinks with the dashes.
#[test]
fn sort_rows_with_nan_row() {
    let mut rows = vec![
        row("XNAN", f64::NAN, true, Some(f64::NAN)),
        row("XALPHA", 1.0, true, Some(1.0)),
        row("XBETA", 2.0, true, Some(-1.0)),
    ];
    facts::sort_rows(&mut rows, Sort::default());
    assert_eq!(coins(&rows), ["XBETA", "XALPHA", "XNAN"]);
    facts::sort_rows(
        &mut rows,
        Sort {
            key: SortKey::D1h,
            desc: false,
        },
    );
    assert_eq!(coins(&rows), ["XBETA", "XALPHA", "XNAN"]);
    assert_eq!(facts::cell(&rows[2], SortKey::D1h).0, "—");
}

/// A coin without history prints a dash in every numeric column, never a zero.
#[test]
fn no_history_renders_dash_never_zero() {
    let r = row("XALPHA", 0.0, false, None);
    for key in [SortKey::D5m, SortKey::D15m, SortKey::D1h, SortKey::D24h] {
        assert_eq!(
            facts::cell(&r, key),
            ("—".into(), CellTone::Muted),
            "{key:?}"
        );
    }
    // A real zero move with history is a number, not a dash.
    let flat = row("XBETA", 0.0, true, Some(0.0));
    assert_ne!(facts::cell(&flat, SortKey::D15m).0, "—");
}

/// Ranges carry no direction and print neutral; hour and day deltas are toned by their sign.
#[test]
fn range_cells_are_neutral_signed_cells_toned() {
    let r = row("XALPHA", 4.0, true, Some(-2.0));
    assert_eq!(facts::cell(&r, SortKey::D5m).1, CellTone::Neutral);
    assert_eq!(facts::cell(&r, SortKey::D15m).1, CellTone::Neutral);
    assert_eq!(facts::cell(&r, SortKey::D1h).1, CellTone::Negative);
    let up = row("XBETA", 4.0, true, Some(2.0));
    assert_eq!(facts::cell(&up, SortKey::D24h).1, CellTone::Positive);
}

/// The first click on any numeric header sorts it largest-first; a second click flips it.
#[test]
fn first_header_click_sorts_largest_first() {
    for key in [SortKey::D5m, SortKey::D1h, SortKey::D24h] {
        let s = facts::next_sort(Sort::default(), key);
        assert_eq!(s, Sort { key, desc: true });
        assert!(!facts::next_sort(s, key).desc);
    }
    assert!(!facts::next_sort(Sort::default(), SortKey::Coin).desc);
}

/// A preset capture and restore must leave each host's last choice intact across a restart.
/// Check the stored direction too, so two accidental inversions cannot cancel each other out.
#[test]
fn sort_survives_preset_columns_and_layout_round_trip() {
    use crate::persistence::table_persist;
    use crate::shell::presets::sections::columns;
    use moon_core::config::WindowLayout;

    let mut layout = WindowLayout::default();
    let dock = table_persist::ctx_id(super::TABLE_ID, false);
    let window = table_persist::ctx_id(super::TABLE_ID, true);
    let desc = facts::next_sort(Sort::default(), SortKey::D24h);
    let asc = facts::next_sort(desc, SortKey::D24h);
    layout.table_sorts.insert(dock.clone(), asc.preference());
    layout.table_sorts.insert(window.clone(), desc.preference());

    let mine = columns::saved(&layout, "GROUP_A", None);
    assert!(columns::update(&mut layout, "GROUP_A", &mine));
    let encoded = serde_json::to_string(&layout).expect("serialize layout");
    let mut restored: WindowLayout = serde_json::from_str(&encoded).expect("restore layout");
    assert_eq!(restored.table_sorts[&dock].column, "d24h");
    assert!(restored.table_sorts[&dock].ascending);
    assert!(!restored.table_sorts[&window].ascending);
    assert_eq!(Sort::restore(restored.table_sorts.remove(&dock)), asc);
    assert_eq!(Sort::restore(restored.table_sorts.remove(&window)), desc);
}

/// Missing and retired column keys must both keep the original range ranking.
#[test]
fn absent_or_stale_preference_keeps_default_sort() {
    let stale = moon_core::config::TableSortPreference {
        column: "removed".into(),
        ascending: true,
    };
    for saved in [None, Some(stale)] {
        let sort = Sort::restore(saved);
        assert_eq!(sort.key, SortKey::D15m);
        assert!(sort.desc);
    }
}

/// The chart coin highlight is keyed by (core, market), so it follows the coin through a re-sort
/// and never marks the same market on another core.
#[test]
fn single_highlight_after_resort() {
    let mut rows = vec![
        row("XALPHA", 1.0, true, None),
        row("XBETA", 2.0, true, None),
    ];
    for r in &mut rows {
        r.core = 7;
    }
    let chart = Some((7, "XALPHAUSDT"));
    for sort in [
        Sort::default(),
        facts::next_sort(Sort::default(), SortKey::Coin),
    ] {
        facts::sort_rows(&mut rows, sort);
        let marked: Vec<&str> = rows
            .iter()
            .filter(|r| facts::is_chart_row(r, chart))
            .map(|r| r.coin.as_str())
            .collect();
        assert_eq!(marked, ["XALPHA"]);
    }
    assert!(!facts::is_chart_row(&rows[0], Some((3, "XALPHAUSDT"))));
}

/// A row read through another core's catalog provider opens and highlights on the chart core.
#[test]
fn foreign_provider_rows_bind_to_chart_core() {
    let r = ScreenerRow {
        provider: 3,
        core: 7,
        market: "XALPHAUSDT".into(),
        ..ScreenerRow::default()
    };
    assert_eq!(facts::click_target(&r), (7, "XALPHAUSDT".to_string()));
    assert!(facts::is_chart_row(&r, Some((7, "XALPHAUSDT"))));
    assert!(!facts::is_chart_row(&r, Some((3, "XALPHAUSDT"))));
}

/// The panel follows the window's chart core; an empty or foreign Main falls back to the active
/// trade core, and a chart core without its own connection is offline whatever a provider has.
#[test]
fn disconnected_chart_core_is_offline() {
    assert_eq!(facts::chart_core(Some(7), true, Some(3)), Some(7));
    assert_eq!(facts::chart_core(Some(7), false, Some(3)), Some(3));
    assert_eq!(facts::chart_core(None, false, Some(3)), Some(3));
    assert_eq!(facts::chart_core(None, false, None), None);
    assert_eq!(
        facts::state(Some("CORE_A"), false, true),
        CoinsState::Offline("CORE_A".into())
    );
    assert_eq!(
        facts::state(Some("CORE_A"), true, false),
        CoinsState::Loading
    );
    assert_eq!(facts::state(Some("CORE_A"), true, true), CoinsState::Rows);
}

/// Hiding every core must not show a loading message for a scan that cannot start.
#[test]
fn no_visible_core_never_waits_for_a_scan() {
    let core = facts::chart_core(Some(7), false, None);
    let name = core.map(|_| "CORE_A");
    assert_eq!(facts::state(name, false, false), CoinsState::NoCore);
    assert_eq!(facts::state(name, false, true), CoinsState::NoCore);
}

/// A scan finished after the core switched or the catalog moved is dropped.
#[test]
fn stale_scan_result_is_dropped() {
    let scan = Generation {
        core: 7,
        revision: 1,
    };
    assert!(facts::accept_scan(Some(scan), scan));
    assert!(!facts::accept_scan(
        Some(Generation { core: 8, ..scan }),
        scan
    ));
    assert!(!facts::accept_scan(
        Some(Generation {
            revision: 2,
            ..scan
        }),
        scan
    ));
    assert!(!facts::accept_scan(None, scan));
}

/// MoonUI's header cell padding (`data_table/header.rs`: 10 px left, 8 px right); the sort mark
/// is part of the label it draws (" ↑" / " ↓"), measured below as that exact text.
const HEADER_PAD: f32 = 18.0;
/// MoonUI's header text size (`data_table/header.rs`: `tokens.font(9.5)`).
const HEADER_FONT: f32 = 9.5;
/// MoonUI's body cell text size, drawn in the mono family.
const CELL_FONT: f32 = 10.5;
/// Body cells use the same horizontal padding.
const CELL_PAD: f32 = 20.0;

/// The panel's empty body in a minimum-width dock, with no live connections.
struct EmptyProbe(ScopeMarker);

impl Render for EmptyProbe {
    /// Exercise the production message and its inherited typography at the dock minimum.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonTheme::active_tokens(cx).palette;
        moon_ui::v_flex()
            .w(px(330.0))
            .h(px(120.0))
            .child(super::no_core_message(self.0, p, cx))
    }
}

/// A hidden core must point to visibility, while a genuinely empty group needs a new core.
/// A longer translation that wraps the recovery path would displace it in a short dock.
fn check_empty_message(cx: &mut TestAppContext, total: usize, title_key: &str, action_key: &str) {
    let marker = ScopeMarker::new(Some(WorkspaceMode::Classic), 0, total);
    let (title, path) = facts::no_core_text(marker.hides_everything());
    assert_eq!(title, t!(title_key));
    assert_ne!(title, t!("dock.coins.loading"));
    assert!(path.contains(t!(action_key).as_ref()));
    let window = cx.add_window(|_, _| EmptyProbe(marker));
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    let line = visual.update(|window, app| {
        let _ = window.draw(app);
        let mut style = window.text_style();
        style.font_size = design::t_caption(app).into();
        style.line_height_in_pixels(window.rem_size())
    });
    let heading = visual.debug_bounds("coins-no-core-title").expect("title");
    let hint = visual.debug_bounds("coins-no-core-path").expect("path");
    assert!(heading.bottom() <= hint.top());
    assert!(
        (hint.size.height - line).abs() <= px(0.5),
        "wrapped path: {path}"
    );
    assert!(hint.right() <= px(330.0));
}

/// At the 330 px minimum every header (sorted or not) and every cell's text fits its column, in
/// every language and in both themes, for the Rows state sorted by 15m and by 24h; the Loading and
/// Offline sentences wrap in their own box and are checked only for being localized.
#[gpui::test]
fn coins_all_states_fit_at_330px_light_and_dark(cx: &mut TestAppContext) {
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    let total: f32 = SortKey::ALL.into_iter().map(column_width).sum();
    assert!(
        total <= 330.0,
        "columns {total} px exceed the 330 px minimum"
    );
    let rows = [
        row("XALPHA", 12.34, true, Some(-9.87)),
        // The mockup's widest day move.
        row("XOMEGA", 99.9, true, Some(114.0)),
        row("XBETA", 0.0, false, None),
    ];
    let mut misses = Vec::new();
    for mode in [UiThemeMode::Light, UiThemeMode::Dark] {
        cx.update(|app| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.0),
                app,
            )
        });
        for language in moon_core::config::Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            check_empty_message(cx, 2, "dock.coins.hidden", "conn.card.preset");
            check_empty_message(
                cx,
                0,
                "core_status.empty.no_cores_title",
                "conn.add_core_btn",
            );
            for sorted in SortKey::ALL {
                cx.update(|app| {
                    for key in SortKey::ALL {
                        let title = t!(key.title_key()).to_string();
                        // The exact label MoonUI draws for a sorted header.
                        let label = if key == sorted {
                            format!("{title} ↓")
                        } else {
                            title
                        };
                        let w = design::ui_text_width(app, &label, HEADER_FONT, 400.0, false)
                            + HEADER_PAD;
                        if w > column_width(key) {
                            misses.push(format!(
                                "{}: header {label:?} needs {w:.1} px of {}",
                                language.code(),
                                column_width(key)
                            ));
                        }
                    }
                    for r in &rows {
                        for key in SortKey::ALL {
                            let text = facts::cell(r, key).0;
                            let w = design::ui_text_width(app, &text, CELL_FONT, 400.0, true)
                                + CELL_PAD;
                            if w > column_width(key) {
                                misses.push(format!("cell {text:?} needs {w:.1} px"));
                            }
                        }
                        assert_eq!(super::row_cells(r).len(), SortKey::ALL.len());
                    }
                });
            }
            assert!(!t!("dock.coins.loading").starts_with("dock."));
            assert!(!t!("dock.coins.offline", core = "CORE_A").starts_with("dock."));
            let (count, exchange) = facts::footer(2, "");
            assert!(!count.contains("dock.") && exchange.contains("—"));
        }
    }
    misses.dedup();
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

/// The footer counts coins with the noun agreeing with the number (ru one/few/many).
#[test]
fn footer_noun_agrees_with_count() {
    crate::test_locale::warm();
    let _locale = crate::test_locale::force("ru");
    assert_eq!(facts::footer(1, "X").0, "1 монета");
    assert_eq!(facts::footer(3, "X").0, "3 монеты");
    assert_eq!(facts::footer(5, "X").0, "5 монет");
    assert_eq!(facts::footer(11, "X").0, "11 монет");
}

/// Percentages keep to five glyphs: one decimal under 10%, none from 10% on.
#[test]
fn compact_percentages_fit_five_glyphs() {
    let r = row("XALPHA", 142.5, true, Some(-12.3));
    for key in [SortKey::D5m, SortKey::D15m, SortKey::D1h, SortKey::D24h] {
        let text = facts::cell(&r, key).0;
        assert!(text.chars().count() <= 5, "{key:?}: {text}");
    }
    assert_eq!(facts::compact_decimals(9.9), 1);
    assert_eq!(facts::compact_decimals(-12.3), 0);
}

/// A fake router that records what it was asked and answers as authorized or not.
struct FakeRouter {
    allow: bool,
    asked: Vec<(String, (u64, String))>,
}

impl super::OpenOnMain for FakeRouter {
    fn open_on_main(&mut self, group: &str, target: (u64, String)) -> bool {
        self.asked.push((group.to_string(), target));
        self.allow
    }
}

/// A routed click wakes the backend (ChartTabs drains the request on that notify); a refused
/// one does not, and both reach the router with the clicked core and market.
#[test]
fn route_click_notifies_backend_when_routed() {
    let target = (7_u64, "XALPHA".to_string());
    let mut allowed = FakeRouter {
        allow: true,
        asked: Vec::new(),
    };
    let mut woke = false;
    assert!(super::route_click(
        &mut allowed,
        "G",
        target.clone(),
        || woke = true
    ));
    assert!(woke);
    assert_eq!(allowed.asked, vec![("G".to_string(), target.clone())]);

    let mut refused = FakeRouter {
        allow: false,
        asked: Vec::new(),
    };
    let mut woke = false;
    assert!(!super::route_click(&mut refused, "G", target, || woke = true));
    assert!(!woke);
    assert_eq!(refused.asked.len(), 1);
}
