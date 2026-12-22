//! Filtering regressions independent of the displayed market spelling.

use super::super::table::tests::sort_entries;
use super::{CoinQuery, Entry, matches_coin_filter};
use moon_core::market::ScreenerRow;

/// Measure the cached publication filter after the Market field gains a character.
#[test]
#[ignore = "bench: S-smooth"]
fn bench_s_screener_keystroke() {
    use super::super::prepared::Prepared;
    use crate::test_support::{
        bench,
        fixtures::{PanelFixture, core_store},
    };

    let fixture = PanelFixture::new(20, 100, 5000, 0, 0);
    let symbols = core_store(1, 0, 0, 3000, 0);
    let catalogue = &symbols.core(1).unwrap().assets.rows;
    let entries: Vec<_> = fixture
        .sessions
        .iter()
        .flat_map(|session| {
            catalogue.iter().enumerate().map(move |(i, symbol)| Entry {
                row: ScreenerRow {
                    provider: session.id,
                    core: session.id,
                    market: symbol.market.clone(),
                    coin: symbol.coin.clone(),
                    vol_24h: ((i * 7919) % 100_000) as f64,
                    ..Default::default()
                }
                .into(),
                core_name: session.name.clone().into(),
                market_uc: symbol.market.clone().into(),
                coin_uc: symbol.coin.clone().into(),
                venue: Default::default(),
            })
        })
        .collect();
    assert_eq!(entries.len(), 60_000);
    let publication = Prepared::new(entries, "vol24", true);
    let ranks: Vec<_> = (0..20).map(Some).collect();
    let query = CoinQuery::new("XA");
    bench::measure("screener_keystroke_warm_filtered_cached_sort", 24, || {
        let selection = publication.select(&ranks, &query, &[0.0; 20], "vol24", true, false);
        assert_eq!(selection.total, 60_000);
        assert_eq!(selection.shown, 59_980);
        assert_eq!(selection.rows.len(), selection.shown);
        selection
    });
}

/// The same revision reuses its snapshot; changing a core or replacing it retires that snapshot.
#[test]
fn order_count_memo_tracks_table_revision_and_fleet_epoch() {
    use std::sync::Arc;

    let mut memo = super::OrderCountMemo::default();
    let store = crate::test_support::fixtures::core_store(1, 0, 1, 0, 0);
    let orders = &store.core(1).unwrap().orders;
    let market = orders[0].market.as_str();
    let old = memo.counts(1, 1, orders);
    let other = memo.counts(2, 1, orders);
    assert_eq!(old[market], 1);
    assert!(Arc::ptr_eq(&old, &memo.counts(1, 1, orders)));
    let empty = memo.counts(1, 2, &[]);
    assert!(empty.is_empty());
    assert_eq!(old[market], 1);
    assert!(Arc::ptr_eq(&other, &memo.counts(2, 1, orders)));
    memo.update_fleet_epoch(1);
    assert_eq!(memo.counts(1, 2, orders)[market], 1);
}

/// Cached-only control handlers would miss market-only feed updates until another backend event.
/// Pin the refresh wiring as a source contract because these handlers require a native GPUI window.
#[test]
fn controls_resample_market_data_after_immediate_cached_selection() {
    let source = include_str!("../view.rs");
    let input = source
        .split_once("            &coin_input,\n")
        .unwrap()
        .1
        .split_once(".detach();")
        .unwrap()
        .0;
    assert!(input.contains("this.rebuild(cx);"));
    let sort = source
        .split_once("fn set_sort(")
        .unwrap()
        .1
        .split_once("fn toggle_core(")
        .unwrap()
        .0;
    assert!(sort.contains("self.rebuild(cx);"));
    // Every change of the core filter — one core, an exchange row, a saved group — lands in the
    // picker host's one hook, so that hook is where the resample must be.
    let core = source
        .split_once("fn after_core_selection_change(")
        .unwrap()
        .1
        .split_once("\n    }")
        .unwrap()
        .0;
    assert!(core.contains("self.rebuild(cx);"));
    for toggle in ["fn toggle_core(", "fn toggle_exchange_cores("] {
        let body = source
            .split_once(toggle)
            .unwrap()
            .1
            .split_once("\n    }")
            .unwrap()
            .0;
        assert!(body.contains("self.after_core_selection_change(cx);"));
    }
    let rebuild = source
        .split_once("fn rebuild(")
        .unwrap()
        .1
        .split_once("fn filter_cached(")
        .unwrap()
        .0;
    assert!(rebuild.find("self.filter_cached(cx);").unwrap() < rebuild.find("cx.spawn(").unwrap());
}

/// While another tab covers the table, no publisher of the feed may reach a rebuild: each of them
/// must pass the shown check, and hiding must drop what is already on its way.
///
/// Breakage this pins: a new observer calling `rebuild` straight, or `set_shown(false)` leaving
/// the one-second refresh armed, after which the hidden table walks every market once a second.
/// A source contract, like the one above: the view needs a live `Backend` and a native window.
#[test]
fn a_hidden_table_starts_no_rebuild() {
    let source = include_str!("../view.rs");
    let body = |from: &str, to: &str| {
        source
            .split_once(from)
            .unwrap_or_else(|| panic!("{from} is gone"))
            .1
            .split_once(to)
            .unwrap()
            .0
    };
    assert!(
        body("fn request_refresh(", "cx.spawn(").contains("!self.shown_on_screen"),
        "a feed event must arm no refresh of a hidden table"
    );
    let hide = body("fn set_shown(", "\n    }\n}");
    let (show, hide) = hide.split_once("} else {").unwrap();
    assert!(show.contains("self.rebuild(cx);") && show.contains("cx.notify();"));
    for task in ["refresh_task", "prepare_task", "scope_prime"] {
        assert!(hide.contains(&format!("self.{task} = None;")), "{task}");
    }
    // Every entity observer of the constructor either asks for a gated refresh or checks itself.
    let observers = body("pub(crate) fn new(", "\n    }\n\n    /// Publish");
    for observer in observers.split("cx.observe(&").skip(1) {
        let callback = observer.split_once(".detach();").unwrap().0;
        if callback.contains("this.rebuild(") {
            assert!(callback.contains("if this.shown_on_screen {"), "{callback}");
        }
    }
}

/// The controls of both tabs stand over what they filter, in one kind of row: with either undone, a
/// switch of the tab moves them. A source contract, like the ones above.
#[test]
fn both_tabs_have_their_controls_on_top_in_the_same_row() {
    let coins = include_str!("../view.rs");
    let levels = include_str!("../level/controls.rs");
    let (_, render) = coins
        .split_once("impl Render for ScreenerView {")
        .expect("the tab draws itself");
    let (bar, content) = (
        render.find("self.control_bar("),
        render.find("self.content("),
    );
    assert!(bar.is_some() && bar < content);
    for (row, of) in [("fn control_bar(", coins), ("fn controls(", levels)] {
        let body = of.split_once(row).expect(row).1;
        let body = body.split_once("\n    }\n").unwrap().0;
        assert!(body.contains("control_row(cx)"), "{row}");
    }
}

/// Every control of the bar must keep the bar after it changed, or its last state is lost
/// with a crash. A source contract, like the ones above.
#[test]
fn every_control_of_the_bar_remembers_its_change() {
    let view = include_str!("../view.rs");
    for control in [
        "            &coin_input,\n",
        "fn after_core_selection_change(",
        "fn toggle_type(",
        "fn toggle_listed(",
        "fn restore_default_view(",
        "fn settings_changed(",
    ] {
        let body = view.split_once(control).expect(control).1;
        let body = body.split_once("\n    }").unwrap().0;
        assert!(body.contains("remember(cx);"), "{control}");
    }
}

/// A core that is only away keeps its tick: at start-up no core has named its exchange yet, and
/// dropping the ticks then would open the table on every core and store that. A core of another
/// kind loses its tick as before.
#[test]
fn a_tick_is_dropped_only_for_a_core_known_to_be_of_another_kind() {
    use moon_core::venue::{CoreVenue, MarketKind};

    let venues = [
        (1, CoreVenue::identify(4, "", None)),
        (2, CoreVenue::identify(3, "", None)),
    ]
    .into();
    let ticked: HashSet<u64> = [1, 2, 3].into();

    let mut starting = ticked.clone();
    let futures: HashSet<_> = [Some(MarketKind::Futures)].into();
    super::drop_other_kinds(&mut starting, &futures, &std::collections::HashMap::new());
    assert_eq!(starting, ticked);

    let mut connected = ticked.clone();
    super::drop_other_kinds(&mut connected, &futures, &venues);
    assert_eq!(connected, [1, 3].into());

    let mut every_kind = ticked.clone();
    super::drop_other_kinds(&mut every_kind, &HashSet::new(), &venues);
    assert_eq!(every_kind, ticked);
}

/// The view constructor saves the result of the one-time layout migration.
#[test]
fn the_column_migration_records_its_completion() {
    let source = include_str!("../view.rs");
    let block = source
        .split_once("if migrate_layout(&mut b.layout, &widths_id) {")
        .expect("opening the Screener applies the migration")
        .1
        .split_once('}')
        .unwrap()
        .0;
    assert!(block.contains("b.layout_dirty = true;"));
}

/// Reset an already migrated layout whose visible columns, sort, widths, and order were edited.
#[test]
fn restore_default_view_resets_saved_layout() {
    use super::super::table::DEFAULT_COLS;
    use moon_core::config::{TableSortPreference, WindowLayout};

    let id = "screener-table:win";
    let mut layout = WindowLayout::default();
    super::super::table::migrate_layout(&mut layout, id);
    layout
        .table_visible_columns
        .insert(id.into(), vec!["market".into(), "ask".into()]);
    layout.table_sorts.insert(
        id.into(),
        TableSortPreference {
            column: "ask".into(),
            ascending: true,
        },
    );
    layout
        .table_column_widths
        .insert(id.into(), [("ask".into(), 150.0)].into());
    layout
        .table_column_order
        .insert(id.into(), vec!["ask".into(), "market".into()]);

    super::reset_layout_to_default(&mut layout, id);

    assert_eq!(layout.table_visible_columns[id], DEFAULT_COLS);
    let sort = &layout.table_sorts[id];
    assert_eq!((sort.column.as_str(), !sort.ascending), super::DEFAULT_SORT);
    assert!(!layout.table_column_widths.contains_key(id));
    assert!(!layout.table_column_order.contains_key(id));
}
use std::collections::HashSet;

/// Cached search forms must allow either market or coin matches without changing display text.
#[test]
fn filter_matches_uppercased_market_or_coin() {
    let entry = Entry {
        row: ScreenerRow {
            market: "alphaUsdt".into(),
            coin: "beta".into(),
            ..Default::default()
        }
        .into(),
        core_name: "synthetic".into(),
        market_uc: "ALPHAUSDT".into(),
        coin_uc: "BETA".into(),
        venue: Default::default(),
    };
    assert!(matches_coin_filter(&entry, &CoinQuery::new("ALPHA")));
    assert!(matches_coin_filter(&entry, &CoinQuery::new("BETA")));
    assert!(!matches_coin_filter(&entry, &CoinQuery::new("GAMMA")));
}

/// Treating an empty query as absent data would hide every market when the input is cleared.
#[test]
fn empty_filter_keeps_all() {
    let entry = Entry {
        row: ScreenerRow::default().into(),
        core_name: "synthetic".into(),
        market_uc: "".into(),
        coin_uc: "BETA".into(),
        venue: Default::default(),
    };
    assert!(matches_coin_filter(&entry, &CoinQuery::new("")));
}

/// Trimming before mode detection would retain substring coins and lose contract-tail semantics.
#[test]
fn trailing_space_selects_exact_ticker_or_contract_tail_in_either_search_string() {
    let entries = super::entries_for(
        ["WAG", "GMWAGMI", "WAGMI", "1000WAG", "WAG_0925", "WAG_RP"]
            .into_iter()
            .map(|coin| {
                ScreenerRow {
                    market: format!("USDT-{coin}"),
                    coin: coin.to_string(),
                    ..Default::default()
                }
                .into()
            })
            .chain(std::iter::once(
                ScreenerRow {
                    market: "WAG_1225".into(),
                    coin: "OTHER".into(),
                    ..Default::default()
                }
                .into(),
            ))
            .collect(),
        &Default::default(),
    );
    let selected = |raw: &str| {
        let query = CoinQuery::new(raw);
        entries
            .iter()
            .filter(|entry| matches_coin_filter(entry, &query))
            .map(|entry| entry.row.coin.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        selected("wag"),
        [
            "WAG", "GMWAGMI", "WAGMI", "1000WAG", "WAG_0925", "WAG_RP", "OTHER"
        ]
    );
    assert_eq!(selected("wAg "), ["WAG", "WAG_0925", "WAG_RP", "OTHER"]);
    assert_eq!(selected(" WAG"), selected("WAG"));
    assert!(selected("WA G").is_empty());
    assert_eq!(
        selected("USDT-"),
        ["WAG", "GMWAGMI", "WAGMI", "1000WAG", "WAG_0925", "WAG_RP"]
    );
    assert!(selected("USDT- ").is_empty());
    for raw in ["", " ", "   ", "\t"] {
        assert_eq!(selected(raw).len(), entries.len());
    }
}

/// Folding after trimming would turn Russian-layout exact IO into a substring that admits BIO.
#[test]
fn russian_layout_preserves_exact_mode() {
    let entries = super::entries_for(
        ["IO", "BIO", "IO_0925"]
            .into_iter()
            .map(|coin| {
                ScreenerRow {
                    market: format!("{coin}USDT"),
                    coin: coin.into(),
                    ..Default::default()
                }
                .into()
            })
            .collect(),
        &Default::default(),
    );
    let query = CoinQuery::new("шщ ");
    assert_eq!(
        entries
            .iter()
            .filter(|entry| matches_coin_filter(entry, &query))
            .map(|entry| entry.row.coin.as_str())
            .collect::<Vec<_>>(),
        ["IO", "IO_0925"]
    );
}

/// Folding every Cyrillic query to the Latin keys made a Russian coin name unreachable: `офз`
/// became `JAP` and missed `ОФЗ 26254` (#1303). Both spellings must find their own rows, and the
/// Russian-layout ticker must still find its Latin coin.
#[test]
fn cyrillic_query_matches_a_russian_coin_name_and_the_layout_fold_still_works() {
    let entries = super::entries_for(
        [("SU26254RMFS1", "ОФЗ 26254"), ("SBER", "SBER")]
            .into_iter()
            .map(|(market, coin)| {
                ScreenerRow {
                    market: market.into(),
                    coin: coin.into(),
                    ..Default::default()
                }
                .into()
            })
            .collect(),
        &Default::default(),
    );
    let selected = |raw: &str| {
        let query = CoinQuery::new(raw);
        entries
            .iter()
            .filter(|entry| matches_coin_filter(entry, &query))
            .map(|entry| entry.row.market.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(selected("офз"), ["SU26254RMFS1"]);
    assert_eq!(selected("ыиук"), ["SBER"]);
    assert_eq!(selected("su26254"), ["SU26254RMFS1"]);
}

/// Scale probe of one market rebuild's pure part — search forms, the coin count and the sort —
/// for 10 cores sharing 800 markets.
#[test]
#[ignore = "scale probe: run by hand with --ignored --nocapture"]
fn scale_probe_market_rebuild() {
    let rows: Vec<ScreenerRow> = (0..10)
        .flat_map(|core| {
            (0..800).map(move |m| ScreenerRow {
                market: format!("Xalpha{m}Usdt"),
                coin: format!("xalpha{m}"),
                vol_24h: f64::from((m * 7919 + core * 31) % 100_000),
                ..Default::default()
            })
        })
        .collect();
    let iters = 20;
    let start = std::time::Instant::now();
    for _ in 0..iters {
        let entries: Vec<Entry> = rows
            .iter()
            .cloned()
            .map(|row| Entry {
                market_uc: row.market.to_uppercase().into(),
                coin_uc: row.coin.to_uppercase().into(),
                venue: Default::default(),
                row: row.into(),
                core_name: "CORE_A".into(),
            })
            .collect();
        std::hint::black_box(filter_and_sort(
            entries,
            &CoinQuery::new(""),
            0.0,
            "vol24",
            true,
        ));
    }
    let ms = start.elapsed().as_secs_f64() * 1_000.0 / f64::from(iters);
    println!("[probe] screener rows={} rebuild={ms:.3}ms", rows.len());
}

/// The bar counts markets per provider; repeated core rows and filters must not change units.
#[test]
fn counts_keep_provider_identity_and_filter_semantics() {
    let entries = || {
        (0..6)
            .map(|i| Entry {
                row: ScreenerRow {
                    core: i,
                    provider: i / 3,
                    market: "XALPHA".into(),
                    vol_24h: i as f64,
                    ..Default::default()
                }
                .into(),
                core_name: "CORE_A".into(),
                market_uc: "XALPHA".into(),
                coin_uc: "XALPHA".into(),
                venue: Default::default(),
            })
            .collect()
    };
    let (rows, total, shown) = filter_and_sort(entries(), &CoinQuery::new(""), 0.0, "vol24", true);
    assert_eq!((rows.len(), total, shown), (6, 2, 2));
    let (rows, total, shown) =
        filter_and_sort(entries(), &CoinQuery::new("ALPHA"), 4.0, "vol24", true);
    assert_eq!((rows.len(), total, shown), (2, 2, 1));
    assert_eq!(
        rows.iter().map(|row| row.row.core).collect::<Vec<_>>(),
        [5, 4]
    );
    let (rows, total, shown) =
        filter_and_sort(entries(), &CoinQuery::new("XBETA"), 0.0, "vol24", true);
    assert_eq!((rows.len(), total, shown), (0, 2, 0));
}

/// Shared market halves must keep member account values, search text and chart identity separate.
#[test]
fn shared_entries_preserve_member_values_and_normalize_each_market_once() {
    use moon_core::market::SharedScreenerRow;
    use std::sync::Arc;
    let market = ScreenerRow {
        provider: 1,
        market: "xAlphaUSDT".into(),
        coin: "xAlpha".into(),
        vol_24h: 25.0,
        ..Default::default()
    };
    let first: SharedScreenerRow = market.into();
    let mut second = first.clone();
    second.core = 2;
    second.orders = 7;
    second.core_pnl = -3.0;
    second.session = Some(4.0);
    let names = std::collections::HashMap::from([(0, "CORE_A".into()), (2, "CORE_B".into())]);
    let entries = super::entries_for(vec![first, second], &names);
    assert!(Arc::ptr_eq(&entries[0].market_uc, &entries[1].market_uc));
    assert!(Arc::ptr_eq(&entries[0].coin_uc, &entries[1].coin_uc));
    assert_eq!(entries[0].market_uc.as_ref(), "XALPHAUSDT");
    assert_eq!(entries[1].row.market, "xAlphaUSDT");
    assert_eq!(
        (
            entries[0].row.core,
            entries[0].row.orders,
            entries[0].row.core_pnl
        ),
        (0, 0, 0.0)
    );
    assert_eq!(
        (
            entries[1].row.core,
            entries[1].row.orders,
            entries[1].row.core_pnl,
            entries[1].row.session
        ),
        (2, 7, -3.0, Some(4.0))
    );
    assert_eq!(entries[1].core_name.as_ref(), "CORE_B");
}

/// Time the synchronous shared-source rebuild at the same ten-member, 800-market scale.
#[test]
#[ignore = "scale probe: run by hand with --ignored --nocapture"]
fn scale_probe_shared_market_rebuild() {
    use moon_core::market::SharedScreenerRow;
    let markets: Vec<SharedScreenerRow> = (0..800)
        .map(|m| {
            ScreenerRow {
                market: format!("Xalpha{m}Usdt"),
                coin: format!("xalpha{m}"),
                vol_24h: f64::from((m * 7919) % 100_000),
                ..Default::default()
            }
            .into()
        })
        .collect();
    let rows: Vec<_> = (0..10)
        .flat_map(|core| {
            markets.iter().cloned().map(move |mut row| {
                row.core = core;
                row
            })
        })
        .collect();
    let names = (0..10).map(|core| (core, "CORE_A".into())).collect();
    let iters = 20;
    let start = std::time::Instant::now();
    for _ in 0..iters {
        let entries = super::entries_for(rows.clone(), &names);
        let (entries, total, shown) =
            filter_and_sort(entries, &CoinQuery::new(""), 0.0, "vol24", true);
        assert_eq!((entries.len(), total, shown), (8_000, 800, 800));
        std::hint::black_box(entries);
    }
    println!(
        "[probe] screener rows={} shared_rebuild={:.3}ms",
        rows.len(),
        start.elapsed().as_secs_f64() * 1_000.0 / f64::from(iters)
    );
}

/// Count the distinct markets among per-core rows, for the bar's coin count.
///
/// Rows on one exchange repeat every market once per core, and two exchanges may list the same
/// market name, so the key is the market together with its exchange — `row.provider`, the core
/// its market half was read from. That is what the bar counted before rows went per-core.
///
/// Args:
///     entries: The rows to count over.
///
/// Returns:
///     The number of distinct `(provider, market)` pairs across the entries.
fn distinct_markets(entries: &[Entry]) -> usize {
    entries
        .iter()
        .map(|e| (e.row.provider, e.row.market.as_str()))
        .collect::<HashSet<_>>()
        .len()
}

/// Apply the current filters and order, reusing the total when no filter can remove a market.
pub(in crate::screener) fn filter_and_sort(
    mut entries: Vec<Entry>,
    coin_filter: &super::CoinQuery,
    min_vol: f64,
    key: &str,
    desc: bool,
) -> (Vec<Entry>, usize, usize) {
    let total = distinct_markets(&entries);
    if !coin_filter.is_empty() {
        entries.retain(|entry| matches_coin_filter(entry, coin_filter));
    }
    if min_vol > 0.0 {
        entries.retain(|entry| entry.row.vol_24h >= min_vol);
    }
    let shown = if coin_filter.is_empty() && min_vol <= 0.0 {
        total
    } else {
        distinct_markets(&entries)
    };
    sort_entries(&mut entries, key, desc);
    (entries, total, shown)
}

/// A list's selection: a tick toggles, the All row clears, and every choice ticked IS "all".
///
/// Mutation: keep a complete selection as an explicit full set. The All row then stands unticked
/// over a table that shows everything, and the Filters button counts a filter that narrows nothing.
#[test]
fn a_choice_list_toggles_and_collapses_a_full_selection_to_all() {
    let mut selected: HashSet<u8> = HashSet::new();
    super::toggle_choice(&mut selected, Some(1), 3);
    assert_eq!(selected, HashSet::from([1]));
    super::toggle_choice(&mut selected, Some(2), 3);
    assert_eq!(selected, HashSet::from([1, 2]));
    super::toggle_choice(&mut selected, Some(1), 3);
    assert_eq!(selected, HashSet::from([2]), "a second click unticks");
    super::toggle_choice(&mut selected, Some(1), 3);
    super::toggle_choice(&mut selected, Some(3), 3);
    assert!(selected.is_empty(), "every choice ticked is all");
    super::toggle_choice(&mut selected, Some(2), 3);
    super::toggle_choice(&mut selected, None, 3);
    assert!(selected.is_empty(), "the All row clears");
}

/// A filter's tooltip line names what the list is narrowed to: "all", the one choice, or how many.
///
/// Mutation: print the count for a single tick, or the first caption for several. A list
/// narrowed to `Spot` would read `Type: 1`, and one narrowed to two answers would name only one
/// of them — a table missing half its rows under a Filters tooltip that does not say so.
#[test]
fn a_filter_tooltip_line_reads_all_one_caption_or_a_count() {
    let choices = [(1u8, "Spot".to_string()), (2, "Futures".to_string())];
    let summary = |ticked: &[u8]| {
        let selected: HashSet<u8> = ticked.iter().copied().collect();
        super::choice_summary("Type", "All", &choices, &selected)
    };
    assert_eq!(summary(&[]), "Type: All");
    assert_eq!(summary(&[2]), "Type: Futures");
    assert_eq!(summary(&[1, 2]), "Type: 2");
}

/// The Filters button says how many filters narrow the table, and reads bare when none does.
///
/// Mutation: count a list by its ticks rather than by being narrowed. Two Type ticks would then read
/// as two filters.
#[test]
fn the_filters_button_counts_the_filters_that_narrow_the_table() {
    let _locale = crate::test_locale::force("en");
    let none_type = HashSet::new();
    let none_listed = HashSet::new();
    let two_kinds: HashSet<_> = [
        Some(moon_core::venue::MarketKind::Spot),
        Some(moon_core::venue::MarketKind::Futures),
    ]
    .into();
    let futures_only: HashSet<_> = [moon_core::market::listing::Listing::FuturesOnly].into();
    let count = super::active_filter_count;
    assert_eq!(count(&none_type, &none_listed), 0);
    assert_eq!(count(&two_kinds, &none_listed), 1);
    assert_eq!(count(&two_kinds, &futures_only), 2);
    assert_eq!(super::filters_caption(0), "Filters");
    assert_eq!(super::filters_caption(2), "Filters: 2");
}

/// The Type list decides by market kind, and an exchange this build cannot name is a kind of
/// its own rather than a wildcard.
///
/// Mutation: let an unnamed exchange through every selection, or fold coin-margined contracts
/// into `Futures`. Ticking `Spot` would then still list every core of an unnamed exchange, and
/// the `Quarterly` tick would select nothing the `Futures` tick does not.
#[test]
fn the_type_list_admits_a_kind_only_by_its_own_tick() {
    use moon_core::venue::MarketKind;
    let ticked = |kinds: &[Option<MarketKind>]| -> HashSet<Option<MarketKind>> {
        kinds.iter().copied().collect()
    };
    let every_kind = [
        Some(MarketKind::Spot),
        Some(MarketKind::Futures),
        Some(MarketKind::Quarterly),
        None,
    ];
    for kind in every_kind {
        assert!(
            super::type_admits(&ticked(&[]), kind),
            "nothing ticked is all"
        );
        for other in every_kind {
            assert_eq!(
                super::type_admits(&ticked(&[other]), kind),
                kind == other,
                "{kind:?} under a list narrowed to {other:?}"
            );
        }
    }
    let derivatives = ticked(&[Some(MarketKind::Futures), Some(MarketKind::Quarterly)]);
    assert!(super::type_admits(
        &derivatives,
        Some(MarketKind::Quarterly)
    ));
    assert!(!super::type_admits(&derivatives, None));
}

/// The "still being collected" line counts whole seconds up, and never reaches zero.
///
/// Mutation: round down, or let it reach zero. The line is drawn while a row is still waiting,
/// and the book that settles it lands a few seconds after the moment the count runs out — the
/// table would read "0 s left" for those seconds, over rows that have not arrived.
#[test]
fn the_collecting_line_counts_whole_seconds_and_never_reads_zero() {
    let now = 5_000_000;
    assert_eq!(super::collecting_seconds(Some(now + 42_000), now), 42);
    assert_eq!(super::collecting_seconds(Some(now + 41_001), now), 42);
    assert_eq!(super::collecting_seconds(Some(now + 1), now), 1);
    assert_eq!(super::collecting_seconds(Some(now), now), 1);
    assert_eq!(super::collecting_seconds(Some(now - 4_000), now), 1);
    assert_eq!(super::collecting_seconds(None, now), 1);
}

/// The chosen coin's mark lights the row of its core and market and no other (#1424).
///
/// Mutation: match by market alone, and with several cores picked every core's row of the coin
/// is tinted. Mutation: tint with no mark, and a fresh Screener opens with a lit row.
#[test]
fn the_mark_names_one_core_and_market() {
    use super::is_chosen;

    let row = |core, market: &str| Entry {
        row: ScreenerRow {
            provider: core,
            core,
            market: market.into(),
            coin: "ETH".into(),
            ..Default::default()
        }
        .into(),
        core_name: "synthetic".into(),
        market_uc: market.to_uppercase().into(),
        coin_uc: "ETH".into(),
        venue: Default::default(),
    };
    let mark = (2, "ETHUSDT".to_string());
    let selected = super::SelectedRow {
        lead: 0,
        group: None,
    };

    assert!(is_chosen(Some(&mark), &selected, &[row(2, "ETHUSDT")]));
    assert!(!is_chosen(Some(&mark), &selected, &[row(1, "ETHUSDT")]));
    assert!(!is_chosen(Some(&mark), &selected, &[row(2, "ETHUSDC")]));
    assert!(!is_chosen(None, &selected, &[row(2, "ETHUSDT")]));
}

/// A chart on a visible non-lead member lights the group for that market only.
#[test]
fn the_mark_matches_any_group_member() {
    use super::super::prepared::Prepared;
    let entries = (0..3)
        .map(|core| Entry {
            row: ScreenerRow {
                core,
                provider: core,
                market: "XALPHAUSDT".into(),
                ..Default::default()
            }
            .into(),
            core_name: format!("CORE_{core}").into(),
            market_uc: "XALPHAUSDT".into(),
            coin_uc: "XALPHA".into(),
            venue: super::EntryVenue {
                label: "VENUE".into(),
                id: Some(moon_core::feed::ExchangeId::new(4)),
                ..Default::default()
            },
        })
        .collect();
    let prepared = Prepared::new(entries, "market", false);
    let selection = prepared.select(
        &[Some(0), Some(1), None],
        &super::CoinQuery::new(""),
        &[0.0; 20],
        "market",
        false,
        true,
    );
    let row = &selection.rows[0];
    let chosen =
        |core, market: &str| super::is_chosen(Some(&(core, market.into())), row, &prepared.entries);
    assert!(chosen(0, "XALPHAUSDT"));
    assert!(chosen(1, "XALPHAUSDT"));
    assert!(!chosen(2, "XALPHAUSDT"));
    assert!(!chosen(1, "XALPHAUSDC"));
}

/// Keep the multi-core suffix even when filters leave zero cores represented.
#[test]
fn market_counter_names_cores_on_multi_scope() {
    for (locale, grouped, empty, single) in [
        (
            "ru",
            "8 / 10 монет · 22 ядра",
            "0 / 10 монет · 0 ядер",
            "8 / 10 монет",
        ),
        (
            "en",
            "8 / 10 coins · 22 cores",
            "0 / 10 coins · 0 cores",
            "8 / 10 coins",
        ),
    ] {
        let _locale = crate::test_locale::force(locale);
        assert_eq!(super::market_counter(8, 10, Some(22)), grouped);
        assert_eq!(super::market_counter(0, 10, Some(0)), empty);
        assert_eq!(super::market_counter(8, 10, None), single);
    }
}

/// The per-core choice keeps a multi-core scope on one row per core: no row carries a group, so
/// its leverage, PnL and Session are that core's own and the bar counts no cores.
#[test]
fn per_core_choice_keeps_a_multi_core_scope_ungrouped() {
    use super::super::prepared::Prepared;

    let _locale = crate::test_locale::force("en");
    let prepared = Prepared::new(vec![filter_entry()], "market", false);
    let admitted = [(1, Some(0)), (2, Some(1))].into();
    let grouped = super::grouped_scope(&admitted, true);
    assert!(!grouped);
    let selection = prepared.select(
        &prepared.ranks_for(&admitted),
        &super::CoinQuery::new(""),
        &[0.0; 20],
        "market",
        false,
        grouped,
    );

    assert_eq!(selection.rows.len(), 1);
    assert!(selection.rows[0].group.is_none());
}

/// A second admitted core still activates grouping before publishing its first row.
#[test]
fn all_core_scope_groups_before_the_second_core_publishes() {
    use super::super::{prepared::Prepared, table::MarketTarget};

    let _locale = crate::test_locale::force("en");
    let prepared = Prepared::new(vec![filter_entry()], "market", false);
    let admitted = [(1, Some(0)), (2, Some(1))].into();
    let grouped = super::grouped_scope(&admitted, false);
    let selection = prepared.select(
        &prepared.ranks_for(&admitted),
        &super::CoinQuery::new(""),
        &[0.0; 20],
        "market",
        false,
        grouped,
    );

    assert!(selection.rows[0].group.is_some());
    assert_eq!(
        super::market_counter(
            selection.shown,
            selection.total,
            grouped.then_some(selection.cores_shown)
        ),
        "1 / 1 coins · 1 core"
    );
    let target = MarketTarget::new(&selection.rows[0], &prepared.entries);
    assert!(target.admits_core(1));
    assert!(!target.admits_core(2));
}

/// A single published market passes ticker filtering but fails the default volume threshold.
fn filter_entry() -> Entry {
    Entry {
        row: ScreenerRow {
            core: 1,
            provider: 1,
            market: "XALPHAUSDT".into(),
            coin: "XALPHA".into(),
            vol_24h: 100_000.0,
            ..Default::default()
        }
        .into(),
        core_name: "CORE_A".into(),
        market_uc: "XALPHAUSDT".into(),
        coin_uc: "XALPHA".into(),
        venue: Default::default(),
    }
}

/// Blame volume alone only if dropping the limit would actually show a row.
#[test]
fn empty_text_names_active_vol_filter() {
    use super::super::prepared::Prepared;
    use super::{CoinQuery, Spread, empty_filter_text, parse_vol};
    use rust_i18n::t;

    let prepared = Prepared::new(vec![filter_entry()], "market", false);
    let vol = super::DEFAULT_MIN_VOL;
    for (locale, combined, volume) in [
        (
            "ru",
            "Нет монет по запросу «XBETA» (Vol. от 1m)",
            "Нет монет с Vol. от 1m — очистите фильтр",
        ),
        (
            "en",
            "No coins match “XBETA” (Vol. from 1m)",
            "No coins with Vol. from 1m — clear the filter",
        ),
    ] {
        let _locale = crate::test_locale::force(locale);
        for grouped in [false, true] {
            for (query, expected) in [("XBETA", combined), ("XALPHA", volume)] {
                let selection = prepared.select(
                    &[Some(0)],
                    &CoinQuery::new(query),
                    &[parse_vol(vol)],
                    "market",
                    false,
                    grouped,
                );
                assert!(selection.rows.is_empty());
                let text = |floors| empty_filter_text(floors, query, &selection.filters);
                assert_eq!(text(Spread::Same(parse_vol(vol))), expected);
                assert_eq!(text(Spread::Same(0.0)), t!("screener.empty_filtered"));
                // No number to name where the exchanges have different ones.
                let differs = match query {
                    "XALPHA" => t!("screener.empty_vol_differs"),
                    _ => t!("screener.empty_query_and_vol_differs", query = query),
                };
                assert_eq!(text(Spread::Differ(0.0)), differs);
            }
        }
    }
}
