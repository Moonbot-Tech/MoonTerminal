//! Coins table preferences, single-core chart routing and narrow dock regressions.
use super::facts::{self, CoinsState, Generation, Sort};
use crate::design;
use crate::screener::{ColumnChoice, table};
use crate::workspace::scope_marker::ScopeMarker;
use gpui::{
    Context, IntoElement, ParentElement, Render, Styled, TestAppContext, VisualTestContext, Window,
    px,
};
use moon_core::config::{UiThemeMode, WorkspaceMode};
use moon_core::market::ScreenerRow;
use moon_ui::MoonTheme;
use rust_i18n::t;

impl super::CoinsPanel {
    /// Publish one scan result without relying on the background market catalogue.
    pub(crate) fn publish_lock_coin(&mut self, core: u64, cx: &mut Context<Self>) {
        self.publish_coins(core, ["XBETA".to_string()], cx);
    }

    /// Hold a refresh in flight while layout changes notify the panel. This fixture has
    /// no catalogue, so a real rescan would replace the measured rows with an empty list.
    pub(in crate::panels) fn publish_viewport_coins(
        &mut self,
        count: usize,
        cx: &mut Context<Self>,
    ) {
        let core = self.current.expect("viewport core").core;
        self.publish_coins(core, (0..count).map(|i| format!("XA{i}")), cx);
        self.scan = Some(gpui::Task::ready(()));
    }

    /// Publish a known scan result before a click or a resize.
    fn publish_coins(
        &mut self,
        core: u64,
        coins: impl IntoIterator<Item = String>,
        cx: &mut Context<Self>,
    ) {
        self.scan = None;
        self.rescan_pending = false;
        self.loaded_for = Some(core);
        self.rows = std::rc::Rc::new(
            coins
                .into_iter()
                .map(|coin| {
                    let market = ScreenerRow {
                        core,
                        provider: core,
                        market: format!("{coin}USDT"),
                        identity: coin.clone(),
                        coin,
                        ..ScreenerRow::default()
                    };
                    table::Entry::single(
                        market.into(),
                        "CORE_A".into(),
                        table::EntryVenue::default(),
                    )
                })
                .collect(),
        );
        self.order = std::rc::Rc::new((0..self.rows.len()).collect());
        cx.notify();
    }
}

/// A rail selection rebinds both retained scans immediately, before the next market tick.
#[test]
fn rail_drives_coin_scans_and_clicks() {
    use crate::panels::common::tests::with_panel;
    use crate::test_support::fixtures;
    const GROUP: &str = "UNIT_01";
    with_panel(
        concat!(module_path!(), "::rail_drives_coin_scans_and_clicks"),
        |t| {
            t.backend.update(&mut t.app, |b, c| {
                *b.session.store_mut() = fixtures::core_store(3, 0, 0, 0, 0);
                b.initialize_main_chart_target(GROUP, Some((1, "XALPHAUSDT".into())));
                assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c));
                assert!(b.select_auto_workspace_core(GROUP, Some(2), c));
            });
            let panels = ["Coins", "Coins~copy"].map(|name| t.detached::<super::CoinsPanel>(name));
            for (mode, rail, expected) in [
                (WorkspaceMode::AutoTrading, Some(2), 2),
                (WorkspaceMode::AutoTrading, None, 1),
                (WorkspaceMode::AutoTrading, Some(2), 2),
                (WorkspaceMode::Classic, None, 1),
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
                    panel.update(&mut t.app, |p, c| {
                        let core = p.current.expect("live scan").core;
                        assert_eq!(core, expected, "{mode:?} {rail:?}");
                        // Finish the scan with distinguishable data from its actual source.
                        let coin = if core == 1 { "XGAMMA" } else { "XBETA" };
                        p.publish_coins(core, [coin.into()], c);
                    });
                    let mut visual = t.draw_panel(panel.clone());
                    let x = visual
                        .debug_bounds("coins-table:header-title:coin")
                        .unwrap()
                        .center()
                        .x;
                    let y = visual
                        .debug_bounds("moon-table-cell-0-0")
                        .unwrap()
                        .center()
                        .y;
                    visual.simulate_click(gpui::point(x, y), gpui::Modifiers::none());
                    let coin = if expected == 2 {
                        "XBETAUSDT"
                    } else {
                        "XGAMMAUSDT"
                    };
                    t.backend.update(&mut t.app, |b, c| {
                        let target = (expected, coin.to_owned());
                        assert_eq!(b.pending_open_main_request_for_group(GROUP), Some(&target));
                        assert!(
                            b.take_open_main_request_if_matches(GROUP, &target, c)
                                .is_some()
                        );
                    });
                }
            }
        },
    );
}

/// Distinct core and provider catch chart routing through a shared feed.
fn row(coin: &str, range: f64, volume: f64) -> table::Entry {
    let market = ScreenerRow {
        core: 7,
        provider: 3,
        market: format!("{coin}USDT"),
        coin: coin.into(),
        identity: coin.into(),
        d_3h: range,
        d_24h: range * 2.0,
        vol_24h: volume,
        ..ScreenerRow::default()
    };
    table::Entry::single(market.into(), "CORE_A".into(), table::EntryVenue::default())
}

/// Resolve the same column descriptor the header sends to the panel.
fn click(sort: Sort, key: &str) -> Sort {
    facts::next_sort(
        sort,
        facts::columns().find(|c| c.0 == key).expect("known column"),
    )
}

/// A fresh layout ranks the widest three-hour ranges first, independent of daily volume.
#[test]
fn fresh_columns_and_sort_follow_the_three_hour_range() {
    let visible = facts::visible_columns(None);
    let columns: Vec<_> = facts::columns()
        .filter(|c| visible.contains(c.0))
        .map(|c| c.0)
        .collect();
    assert_eq!(columns, ["coin", "d3h", "d24h", "vol24"]);
    let sort = Sort::restore(None, &visible);
    let rows = [row("XALPHA", 2.0, 100.0), row("XBETA", 4.0, 10.0)];
    assert_eq!(facts::sorted_indices(&rows, sort), [1, 0]);
    assert_eq!(facts::sorted_indices(&rows, click(sort, "d3h")), [0, 1]);
    assert_eq!(facts::sorted_indices(&rows, click(sort, "vol24")), [0, 1]);
    assert_eq!(facts::sorted_indices(&rows, click(sort, "coin")), [0, 1]);
}

/// Unmeasured and non-finite ranges sort after real prices in either direction.
#[test]
fn missing_ranges_are_last_in_both_directions() {
    let rows = [
        row("XUNKNOWN", f64::NAN, 1.0),
        row("XBETA", 4.0, 10.0),
        row("XALPHA", 0.0, 100.0),
    ];
    let sort = Sort::default();
    assert_eq!(facts::sorted_indices(&rows, sort), [1, 2, 0]);
    assert_eq!(facts::sorted_indices(&rows, click(sort, "d3h")), [2, 1, 0]);
}

/// The chooser must expose the same live columns as the Screener, guard the last one and
/// restore a visible sort after the selected header disappears.
#[test]
fn chooser_cannot_empty_the_table_or_keep_an_invisible_sort() {
    let mut visible = facts::visible_columns(None);
    let default = visible.clone();
    assert!(!facts::needs_member_rows(&visible));
    facts::choose_columns(&mut visible, ColumnChoice::All);
    assert!(facts::needs_member_rows(&visible));
    assert_eq!(visible.len(), table::COLS.len());
    assert!(table::COLS.iter().all(|c| visible.contains(c.0)));
    for key in ["hvol", "vol5m", "d1h", "d15m", "funding", "orders"] {
        assert!(visible.contains(key));
    }
    facts::choose_columns(&mut visible, ColumnChoice::All);
    facts::choose_columns(&mut visible, ColumnChoice::Toggle("coin"));
    assert_eq!(visible.len(), 1);
    let sort = Sort::restore(Some(Sort::default().preference()), &visible);
    assert_eq!(sort.key, "coin");
    facts::choose_columns(&mut visible, ColumnChoice::Default);
    assert_eq!(visible, default);
    assert_eq!(
        facts::visible_columns(Some(vec!["retired".into()])),
        default
    );
}

/// Capturing and applying a preset must not reset a host's independent columns or sort.
#[test]
fn sort_survives_preset_columns_and_layout_round_trip() {
    use crate::persistence::table_persist;
    use crate::shell::presets::sections::columns;
    use moon_core::config::WindowLayout;
    let mut layout = WindowLayout::default();
    let dock = table_persist::ctx_id(super::TABLE_ID, false);
    let window = table_persist::ctx_id(super::TABLE_ID, true);
    let mut visible = facts::visible_columns(None);
    facts::choose_columns(&mut visible, ColumnChoice::Toggle("funding"));
    facts::choose_columns(&mut visible, ColumnChoice::Toggle("vol24"));
    let desc = click(Sort::default(), "d24h");
    let asc = click(click(desc, "funding"), "funding");
    layout.table_sorts.insert(dock.clone(), asc.preference());
    layout.table_sorts.insert(window.clone(), desc.preference());
    layout
        .table_visible_columns
        .insert(dock.clone(), visible.iter().cloned().collect());
    let mine = columns::saved(&layout, "GROUP_A", None);
    assert!(columns::update(&mut layout, "GROUP_A", &mine));
    let encoded = serde_json::to_string(&layout).expect("serialize layout");
    let mut restored: WindowLayout = serde_json::from_str(&encoded).expect("restore layout");
    let dock_cols = facts::visible_columns(restored.table_visible_columns.remove(&dock));
    let win_cols = facts::visible_columns(restored.table_visible_columns.remove(&window));
    assert_eq!(dock_cols, visible);
    assert!(!win_cols.contains("funding"));
    assert_eq!(restored.table_sorts[&dock].column, "funding");
    assert!(restored.table_sorts[&dock].ascending);
    assert!(!restored.table_sorts[&window].ascending);
    assert_eq!(
        Sort::restore(restored.table_sorts.remove(&dock), &dock_cols),
        asc
    );
    assert_eq!(
        Sort::restore(restored.table_sorts.remove(&window), &win_cols),
        desc
    );
}

/// A retired sort must not leave the table ordered on a header that no longer exists.
#[test]
fn absent_or_stale_preference_keeps_default_sort() {
    let stale = moon_core::config::TableSortPreference {
        column: "removed".into(),
        ascending: true,
    };
    for saved in [None, Some(stale)] {
        let sort = Sort::restore(saved, &facts::visible_columns(None));
        assert_eq!(sort.key, "d3h");
        assert!(sort.desc);
    }
}

/// A re-sort must carry the chart highlight and the click target together, never to the provider.
#[test]
fn single_highlight_after_resort() {
    let rows = [row("XALPHA", 1.0, 5.0), row("XBETA", 2.0, 2.0)];
    for sort in [Sort::default(), click(Sort::default(), "vol24")] {
        let order = facts::sorted_indices(&rows, sort);
        let marked: Vec<_> = order
            .iter()
            .map(|&ix| &rows[ix].row)
            .filter(|r| facts::is_chart_row(r, Some((7, "XALPHAUSDT"))))
            .map(facts::click_target)
            .collect();
        assert_eq!(marked, [(7, "XALPHAUSDT".to_string())]);
    }
    assert!(!facts::is_chart_row(&rows[0].row, Some((3, "XALPHAUSDT"))));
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
    let (title, page, path) = facts::no_core_text(marker.hides_everything());
    assert_eq!(title, t!(title_key));
    assert!(page.contains(t!("settings.nav.group.connections").as_ref()));
    assert!(page.contains(t!("settings.page.cores.title").as_ref()));
    assert_eq!(path.contains(t!("conn.card.advanced").as_ref()), total > 0);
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
    let page_box = visual.debug_bounds("coins-no-core-page").expect("page");
    let hint = visual.debug_bounds("coins-no-core-path").expect("path");
    assert!(heading.bottom() <= page_box.top());
    assert!(page_box.bottom() <= hint.top() || page_box.right() <= hint.left());
    assert!(page_box.right() <= px(330.0));
    assert!(
        (hint.size.height - line).abs() <= px(0.5),
        "wrapped path: {path}"
    );
    assert!(hint.right() <= px(330.0));
}

/// Render the default market cells and the real popup trigger in a narrow footer.
struct TableProbe;

impl Render for TableProbe {
    /// The table and menu share the same visible set, just as on a fresh panel.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let visible = facts::visible_columns(None);
        let defs: Vec<_> = facts::columns().filter(|c| visible.contains(c.0)).collect();
        let columns: Vec<_> = defs.iter().map(|def| super::column_def(def)).collect();
        let style = table::RowStyle::new(cx, false);
        let entry = row("XALPHA", 57.0, 1_234_567.0);
        let menu = crate::screener::columns_menu(
            "coins-columns",
            facts::columns(),
            &visible,
            [],
            |_, _, _| {},
            None,
            cx,
        );
        moon_ui::v_flex()
            .size_full()
            .child(
                moon_ui::MoonDataTable::new(super::TABLE_ID, 1, move |_, _, _| {
                    table::coins_row(&entry, &defs, &style)
                })
                .columns(columns)
                .style(design::table_style(moon_ui::MoonPalette::active(cx))),
            )
            .child(crate::panels::common::panel_band(cx).child(menu))
    }
}

/// At the dock minimum each default column needs room for its sort arrow and cell content.
fn check_default_table(cx: &mut TestAppContext) {
    let window = cx.open_window(gpui::size(px(330.0), px(156.0)), |_, _| TableProbe);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    for _ in 0..3 {
        visual.update(|window, _| window.refresh());
        visual.run_until_parked();
    }
    let mut right = px(0.0);
    for ((def, selector), value) in facts::columns()
        .zip([
            "moon-table-cell-0-0",
            "moon-table-cell-0-1",
            "moon-table-cell-0-2",
            "moon-table-cell-0-3",
        ])
        .zip(["XALPHA", "57.0%", "114.0%", "1.23M"])
    {
        let cell = visual.debug_bounds(selector).expect("default column");
        assert!(cell.left() >= right - px(0.5) && cell.right() <= px(330.5));
        right = cell.right();
        let header = format!("{} ↓", super::column_def(def).title);
        let needed = cx.update(|app| {
            let label = design::ui_text_width(app, &header, 9.5, 400.0, false) + 18.0;
            let number = design::ui_text_width(app, value, 10.5, 400.0, true) + 20.0;
            label.max(number)
        });
        assert!(
            cell.size.width + px(0.5) >= px(needed),
            "{header}: {cell:?} needs {needed}"
        );
    }
}

/// Narrow layout, empty recovery copy and numeric headers must work in every locale.
#[gpui::test]
fn coins_all_states_fit_at_330px_light_and_dark(cx: &mut TestAppContext) {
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
            check_empty_message(cx, 2, "dock.coins.hidden", "conn.card.preset");
            check_empty_message(
                cx,
                0,
                "core_status.empty.no_cores_title",
                "conn.add_core_btn",
            );
            check_default_table(cx);
            assert!(!t!("dock.coins.loading").starts_with("dock."));
            assert!(!t!("dock.coins.offline", core = "CORE_A").starts_with("dock."));
            let (count, exchange) = facts::footer(2, "");
            assert!(!count.contains("dock.") && exchange.contains("—"));
        }
    }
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

/// Dropping `common.rs:refit_on_resize` must fail: see the Orders test of the same name.
#[gpui::test]
fn a_first_start_fits_the_columns_to_the_tab(cx: &mut TestAppContext) {
    let _locale = crate::test_locale::force("en");
    let visible = facts::visible_columns(None);
    let columns = facts::columns()
        .filter(|def| visible.contains(def.0))
        .map(super::column_def)
        .collect();
    crate::panels::common::tests::assert_first_start(
        cx,
        columns,
        &Default::default(),
        &[1_902.0, 330.0, 500.0],
    );
}

/// A new live field must also survive import and export of this panel's columns.
#[test]
fn portable_columns_match_the_panel_catalogue() {
    use moon_core::config::presets::sections::columns::COIN_KEYS;
    assert_eq!(
        COIN_KEYS,
        super::facts::columns()
            .map(|column| column.0)
            .collect::<Vec<_>>()
            .as_slice()
    );
}

/// A header drag in a previously unconfigured copy must never change the bare table.
#[test]
fn tablefix_drag_in_copy() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::AppContext as _;
    with_panel(concat!(module_path!(), "::tablefix_drag_in_copy"), |t| {
        let (panel, state) = t.step(|b, _w, cx| {
            let panel = cx.new(|cx| {
                let mut panel = super::CoinsPanel::new(b.clone(), "UNIT_01".into(), false, cx);
                panel.set_block(instance("Coins~ab12"), cx);
                panel
            });
            let state = panel.read(cx).table_state.clone();
            (panel, state)
        });
        t.drag(
            "Coins~ab12",
            state,
            moon_core::config::presets::sections::columns::COIN_KEYS,
        );
        drop(panel);
    });
}

/// Hiding the sort header must also move the copy's arrow to a visible column.
#[test]
fn table_follow_coins_visibility() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::AppContext as _;
    with_panel(
        concat!(module_path!(), "::table_follow_coins_visibility"),
        |t| {
            let (first, copy) = t.step(|b, _, cx| {
                let first =
                    cx.new(|cx| super::CoinsPanel::new(b.clone(), "UNIT_01".into(), false, cx));
                let copy = cx.new(|cx| {
                    let mut p = super::CoinsPanel::new(b.clone(), "UNIT_01".into(), false, cx);
                    p.set_block(instance("Coins~ab12"), cx);
                    p
                });
                (first, copy)
            });
            first.update(&mut t.app, |p, cx| {
                p.choose_columns(ColumnChoice::Toggle("d3h"), cx)
            });
            copy.read_with(&t.app, |p, cx| {
                assert!(!p.visible.contains("d3h"));
                assert_eq!(p.sort.key, "coin");
                assert!(p.block.entry(p.backend.read(cx)).is_none());
            });
        },
    );
}

/// Bare Coins previously stored only visibility and sort, even on a header resize.
#[test]
fn tablefix_bare_coins_keeps_legacy_bytes() {
    use gpui::AppContext as _;
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::tablefix_bare_coins_keeps_legacy_bytes"),
        |t| {
            let panel = t.step(|b, _, cx| {
                cx.new(|cx| super::CoinsPanel::new(b.clone(), "UNIT_01".into(), false, cx))
            });
            t.step(|_, _, cx| {
                let state = panel.read(cx).table_state.clone();
                state.update(cx, |s, cx| {
                    s.column_widths.insert("coin".into(), 98.);
                    s.column_order = vec!["d3h".into(), "coin".into()];
                    cx.notify();
                });
            });
            t.step(|b, _, cx| {
                let b = b.read(cx);
                assert!(
                    b.layout.table_column_order.is_empty()
                        && b.layout.table_column_widths.is_empty()
                );
                assert!(!b.presets_dirty);
            });
        },
    );
}

/// Check real coins figures under every translated caption and clip edge.
#[test]
fn tablefix_whole_footer() {
    use gpui::AppContext as _;
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::tablefix_whole_footer"),
        |t| {
            let panel = t.step(|b, _w, cx| {
                cx.new(|cx| super::CoinsPanel::new(b.clone(), "UNIT_01".into(), false, cx))
            });
            t.publish(
                "Coins",
                serde_json::json!({"settings":{"kind":"table","cores":"all"}}),
            );
            t.backend.update(&mut t.app, |b, _| {
                let store = b.session.store_mut();
                store.ensure(1);
                store.core_mut(1).expect("configured").status = moon_core::feed::ConnStatus::Ready;
            });
            panel.update(&mut t.app, |p, _| {
                p.rows = std::rc::Rc::new(vec![row("XALPHA", 1., 1.)]);
                p.order = std::rc::Rc::new(vec![0]);
                p.loaded_for = Some(1);
            });
            t.check_figures(panel, Some("coins-total-count"), 1);
        },
    );
}

/// Dragging a column must not turn a dormant monitor filter into a fixed chart core.
#[test]
fn table_copy_coins_ignores_monitor() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::AppContext as _;
    with_panel(
        concat!(module_path!(), "::table_copy_coins_ignores_monitor"),
        |t| {
            t.backend
                .update(&mut t.app, |b, cx| b.set_core_filter([2].into(), cx));
            let panel = t.step(|b, _, cx| {
                cx.new(|cx| {
                    let mut p = super::CoinsPanel::new(b.clone(), "UNIT_01".into(), false, cx);
                    p.set_block(instance("Coins~ab12"), cx);
                    p
                })
            });
            let state = panel.read_with(&t.app, |p, _| p.table_state.clone());
            t.drag(
                "Coins~ab12",
                state,
                moon_core::config::presets::sections::columns::COIN_KEYS,
            );
            panel.read_with(&t.app, |p, cx| {
                assert_eq!(
                    p.block.table(p.backend.read(cx)).expect("settings").cores,
                    moon_core::config::presets::sections::blocks::TableCores::All
                );
            });
        },
    );
}

/// Cached rows from a previous scan must not advertise a count or exchange during a gap.
#[test]
fn table_regression_coins_footer() {
    use gpui::AppContext as _;
    crate::panels::common::tests::with_panel(
        concat!(module_path!(), "::table_regression_coins_footer"),
        |t| {
            let panel = t.step(|b, _, cx| {
                cx.new(|cx| super::CoinsPanel::new(b.clone(), "UNIT_01".into(), false, cx))
            });
            let core = panel.read_with(&t.app, |p, cx| {
                p.followed_core(p.backend.read(cx)).expect("scope")
            });
            for (ready, loaded) in [(false, true), (true, false), (true, true)] {
                if ready {
                    t.backend.update(&mut t.app, |b, _| {
                        let store = b.session.store_mut();
                        store.ensure(core);
                        store.core_mut(core).expect("configured").status =
                            moon_core::feed::ConnStatus::Ready;
                    });
                }
                panel.update(&mut t.app, |p, cx| {
                    p.rows = std::rc::Rc::new(vec![row("XALPHA", 1., 1.)]);
                    p.order = std::rc::Rc::new(vec![0]);
                    p.loaded_for = loaded.then_some(core);
                    cx.notify();
                });
                let mut visual = t.draw_panel(panel.clone());
                for id in ["coins-total-count", "coins-footer-exchange"] {
                    assert_eq!(
                        visual.debug_bounds(id).is_some(),
                        ready && loaded,
                        "{id} {ready} {loaded}"
                    );
                }
            }
        },
    );
}
