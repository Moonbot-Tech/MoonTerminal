//! Unit regressions for Mini App targeting, ordering and safe entry-notional display.

pub(super) mod scale;
mod trades;

/// Old chart jobs must release their transferred slots without accepting a stale response or
/// releasing the new service's still-running reader when completions interleave.
#[test]
fn retired_live_chart_jobs_release_preserved_admission() {
    use super::charts::{claim_pending, finish_live_read};
    use moon_core::telegram::web::MiniAppApiError;
    let config = moon_core::config::TelegramConfig::default();
    let mut state = crate::TelegramState::new(&config, crate::HostKind::Station);
    let old = state.mini_chart_jobs.clone();
    for _ in 0..4 {
        assert!(claim_pending(&mut state.mini_live_pending, 4));
    }
    state.restart();
    state.start_saved(&config);
    assert_eq!(state.mini_live_pending, 4);
    assert!(matches!(
        finish_live_read(&mut state, &old),
        Err(MiniAppApiError::Rejected)
    ));
    assert!(claim_pending(&mut state.mini_live_pending, 4));
    let current = state.mini_chart_jobs.clone();
    for _ in 0..3 {
        assert!(matches!(
            finish_live_read(&mut state, &old),
            Err(MiniAppApiError::Rejected)
        ));
    }
    assert_eq!(state.mini_live_pending, 1);
    assert!(finish_live_read(&mut state, &current).is_ok());
    assert_eq!(state.mini_live_pending, 0);
    for _ in 0..4 {
        assert!(claim_pending(&mut state.mini_live_pending, 4));
    }
}

/// Dropping peer or market filtering leaks levels from another market or an invisible core.
#[test]
fn coin_chart_two_core_overlays_exclude_other_markets_and_venues() {
    use moon_core::session::CoreStore;
    use moon_core::telegram::web::dto::{CoinTicksDto, LevelKindDto};
    use moon_core::venue::CoreVenue;
    let mut store = CoreStore::default();
    for id in 1..=4 {
        store.ensure(id);
    }
    let mut alpha = resting_order(100.0, 110.0);
    alpha.coin = "XALPHA".into();
    alpha.market = "XALPHAUSDT".into();
    alpha.pending = false;
    alpha.filled = true;
    alpha.take_profit = Some(120.0);
    // The exit line is the exit order's own price, as the terminal's Sell line.
    alpha.sell_price = 120.0;
    alpha.stop_loss = Some(90.0);
    store.core_mut(1).unwrap().orders.push(alpha.clone());
    let mut pending = alpha.clone();
    pending.pending = true;
    pending.filled = false;
    pending.take_profit = None;
    pending.stop_loss = None;
    store.core_mut(2).unwrap().orders.push(pending.clone());
    let mut beta = pending;
    beta.market = "XBETAUSDT".into();
    beta.coin = "XBETA".into();
    store.core_mut(2).unwrap().orders.push(beta);
    store.core_mut(3).unwrap().orders.push(alpha.clone());
    store.core_mut(4).unwrap().orders.push(alpha.clone());
    alpha.job_is_done = true;
    store.core_mut(2).unwrap().orders.push(alpha);
    let venues = [
        (1, CoreVenue::identify(1, "", None)),
        (2, CoreVenue::identify(1, "", None)),
        (3, CoreVenue::identify(2, "", None)),
        (4, CoreVenue::identify(1, "", None)),
    ]
    .into_iter()
    .collect();
    let listed = vec![
        (1, "CORE_A".into(), String::new()),
        (2, "CORE_B".into(), String::new()),
        (3, "CORE_C".into(), String::new()),
    ];
    let snapshot =
        super::charts::coin_snapshot(&mut Default::default(), &store, &listed, &venues, 1)
            .project("XALPHAUSDT");
    assert_eq!(snapshot.ids, vec![1, 2]);
    assert_eq!(snapshot.orders.len(), 2);
    let source =
        moon_core::market::MarketDataSource::new(moon_core::market::MarketStore::shared(0.0));
    let mut dto = CoinTicksDto::default();
    // A viewer's chart carries no order uid: only the owner may move an order by it.
    let mut viewer = CoinTicksDto::default();
    use super::charts::LineControl;
    let owner = LineControl {
        manage: true,
        online: true,
    };
    let viewing = LineControl {
        manage: false,
        online: true,
    };
    let offline = LineControl {
        manage: true,
        online: false,
    };
    let mut cut_off = CoinTicksDto::default();
    for (id, name, row) in snapshot.orders {
        super::charts::coin_overlays(&source, id, &name, &row, 110.0, owner, &mut dto);
        super::charts::coin_overlays(&source, id, &name, &row, 110.0, viewing, &mut viewer);
        super::charts::coin_overlays(&source, id, &name, &row, 110.0, offline, &mut cut_off);
    }
    assert!(!viewer.levels.is_empty());
    assert!(
        viewer
            .levels
            .iter()
            .all(|level| level.uid.is_none() && !level.movable)
    );
    assert!(
        cut_off.levels.iter().all(|level| !level.movable),
        "a core not connected"
    );
    assert!(dto.levels.iter().all(|level| level.uid.is_some()));
    // Core 1's order is filled with a take and a stop: its take and stop move, its entry is
    // history. Core 2's is a pending entry, not filled at all: its entry moves.
    assert_eq!(
        dto.levels
            .iter()
            .map(|level| (level.core.as_str(), level.kind, level.movable))
            .collect::<Vec<_>>(),
        vec![
            ("1", LevelKindDto::Take, true),
            ("1", LevelKindDto::Entry, false),
            ("1", LevelKindDto::Stop, true),
            ("2", LevelKindDto::Buy, true)
        ]
    );
    let mut frozen = CoinTicksDto::default();
    for (id, name) in [(1, "CORE_A"), (2, "CORE_B")] {
        for row in &store.core(id).unwrap().orders {
            if !row.job_is_done && row.market == "XALPHAUSDT" {
                frozen_coin_overlays(&source, id, name, row, 110.0, &mut frozen);
            }
        }
    }
    assert_eq!(format!("{dto:?}"), format!("{frozen:?}"));
    assert_eq!(
        dto.levels
            .iter()
            .map(|level| (level.core.as_str(), level.kind, level.price))
            .collect::<Vec<_>>(),
        vec![
            ("1", LevelKindDto::Take, 120.0),
            ("1", LevelKindDto::Entry, 100.0),
            ("1", LevelKindDto::Stop, 90.0),
            ("2", LevelKindDto::Buy, 100.0)
        ]
    );
    assert_eq!(
        dto.positions
            .iter()
            .map(|row| (row.core_name.as_str(), row.pending))
            .collect::<Vec<_>>(),
        vec![("CORE_A", false), ("CORE_B", true)]
    );
}

/// `control.rs:shown_leg` — an order is cancelled or moved only while it is in the phase the page
/// showed: the uid of a bought entry already names its take, that of a triggered one a live limit.
///
/// Mutation: drop the phase comparison. The cancel a phone sent for an entry then takes down the
/// take of the position it filled into.
#[test]
fn an_order_answers_only_in_the_phase_the_page_showed() {
    let leg = |now: &moon_core::feed::OrderRow, shown: &str| {
        let mut store = moon_core::session::CoreStore::default();
        store.ensure(1);
        store.core_mut(1).unwrap().orders.push(now.clone());
        crate::control::shown_leg(&store, 1, 1, shown).map(|order| order.uid())
    };
    let mut row = resting_order(100.0, 110.0);
    row.status = "BuySet".into();
    // Repriced and partly filled is still the entry the page showed.
    row.buy_price = 101.0;
    row.fill_pct = 40.0;
    assert_eq!(leg(&row, "BuySet"), Some(1));
    // It waited for its condition when the page read it.
    assert_eq!(leg(&row, "None"), None);
    row.status = "SellSet".into();
    assert_eq!(leg(&row, "BuySet"), None, "the entry filled into its take");
    assert_eq!(
        leg(&row, "SellSet"),
        Some(1),
        "the take itself can be acted on"
    );
    row.uid = 2;
    assert_eq!(leg(&row, "SellSet"), None, "the order is gone");
}

/// Frozen pre-projection overlay mapping catches omitted levels, quantity gates and quote fields.
/// The level kinds come from `live_levels` as they are (the entry's state is already in its kind
/// there, pinned by `a_pending_entry_is_the_buy_level_until_it_fills` and
/// `a_plain_unfilled_limit_is_the_placed_buy_level_until_it_fills`).
fn frozen_coin_overlays(
    source: &moon_core::market::MarketDataSource,
    core: u64,
    name: &str,
    row: &moon_core::feed::OrderRow,
    mark: f64,
    dto: &mut moon_core::telegram::web::dto::CoinTicksDto,
) {
    use moon_core::telegram::web::dto::{CoinLevelDto, CoinPositionDto, LevelKindDto};
    dto.levels.extend(
        super::charts::live_levels(row)
            .into_iter()
            .map(|level| CoinLevelDto {
                kind: level.kind,
                price: level.price,
                core: core.to_string(),
                core_name: name.to_string(),
                is_short: row.is_short,
                pending: row.pending,
                uid: Some(row.uid.to_string()),
                phase: row.status.clone(),
                movable: crate::control::line_open(
                    row.filled,
                    row.fill_pct,
                    row.stop_loss.is_some(),
                    match level.kind {
                        LevelKindDto::Take => moon_core::telegram::web::dto::OrderLineDto::Take,
                        LevelKindDto::Stop => moon_core::telegram::web::dto::OrderLineDto::Stop,
                        _ => moon_core::telegram::web::dto::OrderLineDto::Buy,
                    },
                ) && level.kind != LevelKindDto::TrailTake,
            }),
    );
    let volume = source
        .currency_usd_rate(core, &super::dto::order_quote(&row.quote, &row.market))
        .map(|rate| row.size * row.buy_price * rate)
        .filter(|value| value.is_finite() && *value > 0.0);
    let mut marked = row.clone();
    marked.price = mark as f32;
    let pnl_pct = if row.pending {
        moon_core::feed::order_math::pct_to_entry(row, mark)
    } else {
        moon_core::feed::order_math::order_pnl_pct(&marked).filter(|value| value.is_finite())
    };
    dto.positions.push(CoinPositionDto {
        core: core.to_string(),
        core_name: name.to_string(),
        is_short: row.is_short,
        pending: row.pending,
        qty: moon_core::feed::order_math::position_qty(row).filter(|_| row.filled),
        entry: row.buy_price,
        take: super::charts::drawn_take(row),
        stop: super::charts::drawn_stop(row),
        strategy: row.strat_name.clone(),
        volume_usd: volume,
        pnl_pct,
    });
}

/// Building a delta-only candle or resampling with the wrong bucket loses OHLCV history.
#[test]
fn coin_chart_candles_use_ticks_without_cache_and_resample() {
    use moon_core::feed::{Side, Tick};
    use moon_core::telegram::web::dto::CoinTfDto;
    let source =
        moon_core::market::MarketDataSource::new(moon_core::market::MarketStore::shared(0.0));
    let ticks: Vec<_> = [
        (1000., 10., 2.),
        (2000., 12., 3.),
        (61000., 9., 4.),
        (301000., 15., 1.),
    ]
    .into_iter()
    .map(|(time_ms, price, qty)| Tick {
        time_ms,
        price,
        qty,
        side: Side::Buy,
    })
    .collect();
    assert_eq!(
        super::charts::coin_candles(&source, 1, "XALPHAUSDT", CoinTfDto::M1, 400000, &ticks),
        vec![
            [0., 10., 12., 10., 12., 5.],
            [60000., 9., 9., 9., 9., 4.],
            [300000., 15., 15., 15., 15., 1.]
        ]
    );
    assert_eq!(
        super::charts::coin_candles(&source, 1, "XALPHAUSDT", CoinTfDto::M5, 400000, &ticks),
        vec![
            [0., 10., 12., 9., 9., 9.],
            [300000., 15., 15., 15., 15., 1.]
        ]
    );
}

/// Advancing a tick cursor must not discard older candle buckets or impose the live print cap.
#[test]
fn coin_candles_ignore_incremental_cursor_and_live_payload_cap() {
    use moon_core::feed::{Side, Tick};
    use moon_core::telegram::web::dto::CoinTfDto;
    let source =
        moon_core::market::MarketDataSource::new(moon_core::market::MarketStore::shared(0.0));
    let mut ticks = vec![Tick {
        time_ms: 120001.,
        price: 10.,
        qty: 1.,
        side: Side::Buy,
    }];
    ticks.extend((0..4500).map(|_| Tick {
        time_ms: 7000000.,
        price: 12.,
        qty: 1.,
        side: Side::Buy,
    }));
    ticks.push(Tick {
        time_ms: 7199000.,
        price: 15.,
        qty: 1.,
        side: Side::Buy,
    });
    let series = super::charts::coin_series(
        &source,
        1,
        "XALPHAUSDT",
        CoinTfDto::M1,
        7200000,
        Some(7198000),
        &ticks,
    );
    assert!(series.ticks.is_empty(), "candles never carry a second tape");
    let tape = super::charts::coin_series(
        &source,
        1,
        "XALPHAUSDT",
        CoinTfDto::Ticks,
        7200000,
        Some(7198000),
        &ticks,
    );
    assert_eq!(tape.ticks, vec![(7199000, 15., 1., 1)]);
    assert_eq!(
        series.candles,
        vec![
            [120000., 10., 10., 10., 10., 1.],
            [6960000., 12., 12., 12., 12., 4500.],
            [7140000., 15., 15., 15., 15., 1.]
        ]
    );
}

/// Nearby four-digit prices must be distinguishable, even before market metadata arrives.
#[test]
fn axis_prices_keep_the_market_fraction() {
    for (step, expected) in [(None, "1000.10"), (Some(0.125), "1000.100")] {
        let dp = super::charts::coin_decimals(1000.1, step) as usize;
        assert_eq!(format!("{:.*}", dp, 1000.1), expected);
        assert_ne!(format!("{:.*}", dp, 1000.2), expected);
    }
}

/// A cache prefix must retain full mode-specific history while newer live buckets win overlaps.
#[test]
fn coin_candles_merge_cache_and_tail_over_fixed_bar_windows() {
    use moon_core::market::candles::ChartCandle;
    use moon_core::telegram::web::dto::CoinTfDto;
    for (tf, width, bars) in [
        (CoinTfDto::M1, 60000, 120),
        (CoinTfDto::M5, 300000, 100),
        (CoinTfDto::M15, 900000, 100),
    ] {
        let now = (bars + 5) * width;
        let cached: Vec<_> = (0..=bars + 5)
            .map(|index| ChartCandle {
                t_open_ms: (index * width) as f64,
                open: 10.,
                high: 10.,
                low: 10.,
                close: 10.,
                volume: 2.,
                quote_volume: 20.,
            })
            .collect();
        let ticks = [moon_core::feed::Tick {
            time_ms: (now - width) as f64,
            price: 15.,
            qty: 3.,
            side: moon_core::feed::Side::Buy,
        }];
        let candles = super::charts::merge_coin_candles(
            &cached,
            &ticks,
            Some(now - width),
            super::charts::coin_candle_window(tf, now),
            now,
        );
        assert_eq!(candles.len(), bars as usize);
        assert_eq!(candles[0][0], (6 * width) as f64);
        assert_eq!(
            candles[candles.len() - 2],
            [(now - width) as f64, 15., 15., 15., 15., 3.]
        );
        assert_eq!(
            candles.last().unwrap(),
            &[now as f64, 10., 10., 10., 10., 2.]
        );
    }
}

/// Removing the raw cap or reading the cached prefix wastes work and can overwhelm candle reads.
#[test]
fn coin_candle_tail_is_capped_and_skips_the_cached_prefix() {
    use moon_core::feed::{Side, Tick};
    use moon_core::market::candles::ChartCandle;
    let cached = [ChartCandle {
        t_open_ms: 60000.,
        open: 10.,
        high: 10.,
        low: 10.,
        close: 10.,
        volume: 1.,
        quote_volume: 10.,
    }];
    let candles = super::charts::coin_candle_tail(&cached, &[], (0, 60000), 300000, |window| {
        assert_eq!(window, (60000, 300000, 200000));
        let ticks = (0..200010)
            .map(|index| Tick {
                time_ms: 60000. + f64::from(index),
                price: if index < 10 { 1. } else { 12. },
                qty: 1.,
                side: Side::Buy,
            })
            .collect();
        let data = super::charts::recorder_delta(ticks, window.0, window.1, window.2);
        assert!(data.truncated);
        assert_eq!(data.ticks.len(), 200000);
        assert_eq!(data.ticks.first().unwrap().time_ms, 60010.);
        assert_eq!(data.ticks.last().unwrap().time_ms, 260009.);
        Some((data, Some(window.0)))
    });
    assert_eq!(candles[0], [60000., 10., 10., 10., 10., 1.]);
    assert_eq!(
        candles.last().unwrap(),
        &[240000., 12., 12., 12., 12., 20010.]
    );
}

/// A partial first live bucket must not erase a cached bar's earlier extremes or volume.
#[test]
fn coin_candles_keep_complete_cache_when_live_tail_starts_mid_bucket() {
    use moon_core::feed::{Side, Tick};
    use moon_core::market::candles::ChartCandle;
    use moon_core::telegram::web::dto::CoinTfDto;
    for (tf, width) in [
        (CoinTfDto::M1, 60000),
        (CoinTfDto::M5, 300000),
        (CoinTfDto::M15, 900000),
    ] {
        let cached = [ChartCandle {
            t_open_ms: 0.,
            open: 10.,
            high: 20.,
            low: 5.,
            close: 12.,
            volume: 100.,
            quote_volume: 1000.,
        }];
        let ticks = [
            Tick {
                time_ms: 1000.,
                price: 15.,
                qty: 1.,
                side: Side::Buy,
            },
            Tick {
                time_ms: width as f64,
                price: 16.,
                qty: 2.,
                side: Side::Buy,
            },
        ];
        let candles = super::charts::merge_coin_candles(
            &cached,
            &ticks,
            Some(1000),
            super::charts::coin_candle_window(tf, width),
            width,
        );
        assert_eq!(candles[0], [0., 10., 20., 5., 12., 100.]);
        assert_eq!(candles[1], [width as f64, 16., 16., 16., 16., 2.]);
    }
}

/// Applying the cap to a full window before its cursor incorrectly reports truncated deltas.
#[test]
fn coin_tick_delta_is_read_before_capping_its_payload() {
    use moon_core::feed::{Side, Tick};
    let ticks: Vec<_> = (0..5000)
        .map(|time| Tick {
            time_ms: f64::from(time),
            price: 10.,
            qty: 1.,
            side: Side::Buy,
        })
        .collect();
    let mut cursors = Vec::new();
    let read = super::charts::read_coin_market(Some(4990), |since| {
        cursors.push(since);
        (
            Some(super::charts::recorder_delta(
                ticks.clone(),
                since.unwrap_or(0),
                5000,
                4000,
            )),
            "recorder",
        )
    });
    assert_eq!(cursors, vec![Some(4990)]);
    let data = read.data.unwrap();
    assert!(!data.truncated);
    assert_eq!(data.ticks.len(), 10);
    assert_eq!(data.ticks.first().unwrap().time_ms, 4990.);
    assert_eq!(data.ticks.last().unwrap().time_ms, 4999.);
    assert_eq!(read.open_price, None);
}

/// Re-reading the whole window on every cursor poll only to repeat the opening wastes the read.
#[test]
fn coin_tick_first_read_alone_carries_the_opening() {
    use moon_core::feed::{Side, Tick};
    let ticks = vec![Tick {
        time_ms: 100.,
        price: 7.,
        qty: 1.,
        side: Side::Buy,
    }];
    let mut cursors = Vec::new();
    let read = super::charts::read_coin_market(None, |since| {
        cursors.push(since);
        (
            Some(super::charts::recorder_delta(ticks, 0, 200, 10)),
            "recorder",
        )
    });
    assert_eq!(cursors, vec![None]);
    assert_eq!(read.open_price, Some(7.));
}

/// Judging a forming bucket by its first print keeps a stale cached bar the source fully covers.
#[test]
fn coin_candles_use_source_coverage_not_the_first_print() {
    use moon_core::feed::{Side, Tick};
    use moon_core::market::candles::ChartCandle;
    let cached = [ChartCandle {
        t_open_ms: 60000.,
        open: 10.,
        high: 10.,
        low: 10.,
        close: 10.,
        volume: 1.,
        quote_volume: 10.,
    }];
    let ticks = [Tick {
        time_ms: 80000.,
        price: 14.,
        qty: 3.,
        side: Side::Buy,
    }];
    let covered =
        super::charts::merge_coin_candles(&cached, &ticks, Some(60000), (0, 60000), 90000);
    assert_eq!(covered, vec![[60000., 14., 14., 14., 14., 3.]]);
    let partial =
        super::charts::merge_coin_candles(&cached, &ticks, Some(75000), (0, 60000), 90000);
    assert_eq!(partial, vec![[60000., 10., 10., 10., 10., 1.]]);
}

/// A 15-minute deals bound hides a real close 40 minutes ago from the tick chart.
#[test]
fn coin_tick_deals_include_a_close_forty_minutes_ago() {
    use moon_core::db::{ReportFilter, RowScope};
    use moon_core::telegram::web::dto::CoinTfDto;
    let now = 7200000;
    let from = super::charts::coin_deal_from(CoinTfDto::Ticks, now);
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER, core_name TEXT, newrecid INTEGER, coin TEXT, buydate INTEGER, closedate INTEGER, profitbtc REAL, spentbtc REAL, basecurrency INTEGER);
        INSERT INTO orders_rep VALUES (1,'CORE_A',1,'XALPHA',4000,4800,1,100,1),
        (1,'CORE_A',2,'XALPHA',3000,3500,1,100,1);").unwrap();
    let filter = ReportFilter {
        core_uids: vec![1],
        exact_coins: Some(vec!["XALPHA".into()]),
        date_from: Some(from.div_euclid(1000)),
        date_to: Some(now.div_euclid(1000)),
        rows: RowScope::Closed,
        ..Default::default()
    };
    let table = moon_core::db::query_mini_trades(&conn, &filter, 50).unwrap();
    let close = table
        .cols
        .iter()
        .position(|column| column == "closedate")
        .unwrap();
    assert_eq!(table.rows.len(), 1);
    assert_eq!(table.rows[0][close], rusqlite::types::Value::Integer(4800));
}

/// Same-coin closes from another quote must not appear on this chart or occupy its SQL limit.
#[test]
fn coin_deals_exclude_same_coin_on_another_quote() {
    let quotes = [(1, "USDT".into()), (2, "BTC".into()), (3, "USDT".into())]
        .into_iter()
        .collect();
    let ids = super::charts::coin_deal_cores(&[1, 2, 4], &quotes, "USDT");
    assert_eq!(ids, vec![1]);
    let lower = [(1, " usdt".into())].into_iter().collect();
    assert_eq!(
        super::charts::coin_deal_cores(&[1], &lower, "USDT"),
        vec![1]
    );
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER, core_name TEXT, newrecid INTEGER, coin TEXT, closedate INTEGER);
        INSERT INTO orders_rep VALUES (1,'CORE_A',1,'XALPHA',100),(2,'CORE_B',2,'XALPHA',200),(3,'CORE_C',3,'XALPHA',300);").unwrap();
    let filter = moon_core::db::ReportFilter {
        core_uids: ids,
        exact_coins: Some(vec!["XALPHA".into()]),
        rows: moon_core::db::RowScope::Closed,
        ..Default::default()
    };
    let table = moon_core::db::query_mini_trades(&conn, &filter, 1).unwrap();
    assert_eq!(table.rows.len(), 1);
    assert_eq!(table.core_uids, vec![1]);
}

/// An empty first read must request recorder demand, and admission must refuse a fifth read.
#[test]
fn coin_chart_empty_source_and_busy_admission() {
    let source =
        moon_core::market::MarketDataSource::new(moon_core::market::MarketStore::shared(0.0));
    source.set_provider_map(&[(1, 1)].into_iter().collect());
    source.set_provider_exchanges(
        &[(1, moon_core::feed::ExchangeId::with_dex(1, ""))]
            .into_iter()
            .collect(),
    );
    let mut watch = None;
    let (data, stage) = super::charts::read_market_with_watch(
        &source,
        1,
        "XALPHAUSDT",
        None,
        10000,
        |exchange, market, until| watch = Some((exchange.to_string(), market.to_string(), until)),
    );
    assert_eq!(
        watch,
        Some(("1:00000000".into(), "XALPHAUSDT".into(), 40000))
    );
    assert!(data.is_none());
    assert_eq!(stage, "none");
    assert_eq!(
        super::charts::live_state(10000, None),
        moon_core::telegram::web::dto::ChartStateDto::NoTape
    );
    let mut pending = 4;
    assert!(!super::charts::claim_pending(&mut pending, 4));
    assert_eq!(pending, 4);
}

/// Strategy coins must match the frozen active-row scan without including completed or other cores.
#[test]
fn strategies_coin_index_is_per_core_sorted_and_live_only() {
    use moon_core::telegram::web::dto::CoinRefDto;

    /// Frozen pre-index implementation used as the independent row-set and ordering oracle.
    fn frozen(orders: &[OrderRow]) -> HashMap<u64, Vec<CoinRefDto>> {
        let mut coins: HashMap<u64, Vec<CoinRefDto>> = HashMap::new();
        for order in orders.iter().filter(|order| !order.job_is_done) {
            coins.entry(order.strat_id).or_default().push(CoinRefDto {
                coin: order.coin.clone(),
                market: order.market.clone(),
            });
        }
        for values in coins.values_mut() {
            values.sort_by(|a, b| a.market.cmp(&b.market).then(a.coin.cmp(&b.coin)));
            values.dedup_by(|a, b| a.market == b.market);
            values.sort_by(|a, b| a.coin.cmp(&b.coin).then(a.market.cmp(&b.market)));
        }
        coins
    }

    let mut store = moon_core::session::CoreStore::default();
    store.ensure(1);
    store.ensure(2);
    let mut row = resting_order(100.0, 100.0);
    row.strat_id = 7;
    row.coin = "XBETA".into();
    row.market = "XBETAUSDT".into();
    let beta = row.clone();
    row.coin = "XALPHA".into();
    row.market = "XALPHAUSDT".into();
    let alpha = row.clone();
    row.coin = "XGAMMA".into();
    row.job_is_done = true;
    store
        .core_mut(1)
        .unwrap()
        .apply(moon_core::feed::FeedMsg::Orders(
            vec![beta, alpha.clone(), alpha, row.clone()].into(),
        ));
    row.job_is_done = false;
    store
        .core_mut(2)
        .unwrap()
        .apply(moon_core::feed::FeedMsg::Orders(vec![row].into()));
    let data = store.core(1).unwrap();
    let coins = super::reads::strategy_coins(data);
    assert_eq!(coins, frozen(&data.orders));
    assert_eq!(
        coins[&7],
        vec![
            CoinRefDto {
                coin: "XALPHA".into(),
                market: "XALPHAUSDT".into()
            },
            CoinRefDto {
                coin: "XBETA".into(),
                market: "XBETAUSDT".into()
            }
        ]
    );
    assert!(!coins.contains_key(&8));
    assert!(super::reads::strategy_coins(&moon_core::session::store::CoreData::new()).is_empty());
}

/// Replacing linear folder searches with a map must preserve first-folder and strategy order.
#[test]
fn strategies_folder_map_matches_frozen_linear_grouping() {
    let mut store = moon_core::session::CoreStore::default();
    store.ensure(1);
    store.core_mut(1).unwrap().strategies = ["B", "A", "B", "C", "A"]
        .into_iter()
        .enumerate()
        .map(|(index, folder_path)| moon_core::feed::StrategyRow {
            id: index as u64 + 1,
            name: format!("UNIT_{index:02}"),
            kind: String::new(),
            kind_ordinal: 0,
            folder_path: folder_path.into(),
            last_edit_ms: 0,
            active: Some(true),
            checked: true,
            is_short: false,
            fields: Vec::new(),
        })
        .collect();
    let data = store.core(1).unwrap();
    let mut expected = Vec::new();
    for row in &data.strategies {
        // Every folder here is one plain name, so its path, its only name and its only key are
        // that name.
        let path = row.folder_path.clone();
        let strategy = moon_core::telegram::web::dto::StrategyDto {
            id: row.id,
            name: row.name.clone(),
            kind: row.kind.clone(),
            checked: row.checked,
            active: Some(true),
            wanted: None,
            pending: None,
            coins: Vec::new(),
        };
        match expected.iter_mut().find(
            |folder: &&mut moon_core::telegram::web::dto::StrategyFolderDto| folder.path == path,
        ) {
            Some(folder) => folder.strategies.push(strategy),
            None => expected.push(moon_core::telegram::web::dto::StrategyFolderDto {
                names: vec![path.clone()],
                keys: vec![path.clone()],
                path,
                strategies: vec![strategy],
            }),
        }
    }
    let listed = vec![(1, "CORE_A".into(), "EX-XX".into())];
    let actual =
        super::reads::build_strategies(&store, &listed, &HashMap::new(), true, Instant::now());
    assert_eq!(actual.cores[0].folders, expected);
}

/// The page draws folder names and nests them by the keys the host sends, and no longer parses a
/// path itself. Names split on every slash would turn the quoted `EMA/USDT` into two folders; keys
/// joined from decoded names with a bare slash would collide `"EMA/USDT"` with `EMA` holding
/// `USDT`; and a plain `A/B` from a pre-F6 core must stay two nested folders, keyed as before so a
/// folder the user folded stays folded.
#[test]
fn strategies_send_moonproto_decoded_folder_names_and_keys() {
    let mut store = moon_core::session::CoreStore::default();
    store.ensure(1);
    store.core_mut(1).unwrap().strategies = [r#""EMA/USDT"/"UNIT ""X""""#, "A/B", "", "a//b"]
        .into_iter()
        .enumerate()
        .map(|(index, folder_path)| moon_core::feed::StrategyRow {
            id: index as u64 + 1,
            name: format!("UNIT_{index:02}"),
            kind: String::new(),
            kind_ordinal: 0,
            folder_path: folder_path.into(),
            last_edit_ms: 0,
            active: None,
            checked: false,
            is_short: false,
            fields: Vec::new(),
        })
        .collect();
    let listed = vec![(1, "CORE_A".into(), "EX-XX".into())];
    let actual =
        super::reads::build_strategies(&store, &listed, &HashMap::new(), true, Instant::now());
    let folders: Vec<(&str, Vec<&str>, Vec<&str>)> = actual.cores[0]
        .folders
        .iter()
        .map(|folder| {
            (
                folder.path.as_str(),
                folder.names.iter().map(String::as_str).collect(),
                folder.keys.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        folders,
        vec![
            (
                r#""EMA/USDT"/"UNIT ""X""""#,
                vec!["EMA/USDT", r#"UNIT "X""#],
                vec![r#""EMA/USDT""#, r#""EMA/USDT"/"UNIT ""X""""#],
            ),
            ("A/B", vec!["A", "B"], vec!["A", "A/B"]),
            ("", vec![], vec![]),
            // Text MoonProto rejects is one folder under its raw text, never guessed into two.
            (r#""a//b""#, vec!["a//b"], vec![r#""a//b""#]),
        ]
    );
}

/// Omitting a rate, panic flag or order revision from the cache key would serve stale order rows.
#[test]
fn orders_cache_inputs_track_live_values_and_order_revision() {
    let mut store = moon_core::session::CoreStore::default();
    store.ensure(1);
    let order = resting_order(100.0, 101.0);
    store
        .core_mut(1)
        .unwrap()
        .apply(moon_core::feed::FeedMsg::Orders(vec![order.clone()].into()));
    let listed = vec![(1, "CORE_A".into(), "EX-XX".into())];
    let inputs = |rate, panic| {
        super::reads::orders_inputs(&store, &listed, move |_, _| Some(rate), move |_, _| panic)
    };
    let base = inputs(1.0, false);
    assert_eq!(base, inputs(1.0, false));
    assert_ne!(base, inputs(2.0, false));
    assert_ne!(base, inputs(1.0, true));
    store
        .core_mut(1)
        .unwrap()
        .apply(moon_core::feed::FeedMsg::Orders(vec![order].into()));
    let revised = super::reads::orders_inputs(&store, &listed, |_, _| Some(1.0), |_, _| false);
    assert_ne!(base, revised);
}

/// A cached pending chip must not remain Pending after its 45-second confirmation window.
#[test]
fn strategies_cache_inputs_cross_the_pending_deadline() {
    let store = moon_core::session::CoreStore::default();
    let listed = vec![(1, "CORE_A".into(), "EX-XX".into())];
    let sent = Instant::now();
    let wanted = HashMap::from([((1, 7), (true, sent, 0, 0))]);
    let at = |seconds| sent + Duration::from_secs(seconds);
    let base = super::reads::strategies_inputs(&store, &listed, &wanted, at(10));
    assert_eq!(
        base,
        super::reads::strategies_inputs(&store, &listed, &wanted, at(44))
    );
    assert_ne!(
        base,
        super::reads::strategies_inputs(&store, &listed, &wanted, at(45))
    );
}

/// The Mini App shows what the core RUNS, not the checkbox, and a start or stop on the core
/// reaches a cached answer.
///
/// Mutation: build `active` from `checked`, or drop `activity_revision` from the cache key — a
/// N12 core starting a strategy moves neither the list nor the acknowledgement revision, so the
/// cached rows would keep their old marker. Oracle: the ids the core reports, written by hand.
#[test]
fn strategies_carry_core_activity_and_its_revision() {
    let mut store = moon_core::session::CoreStore::default();
    store.ensure(1);
    store.core_mut(1).unwrap().strategies = [(1, true), (2, true), (3, false)]
        .into_iter()
        .map(|(id, checked)| moon_core::feed::StrategyRow {
            id,
            name: format!("UNIT_{id:02}"),
            kind: String::new(),
            kind_ordinal: 0,
            folder_path: String::new(),
            last_edit_ms: 0,
            active: None,
            checked,
            is_short: false,
            fields: Vec::new(),
        })
        .collect();
    let listed = vec![(1, "CORE_A".into(), "EX-XX".into())];
    let now = Instant::now();
    let wanted = HashMap::new();
    let active_of = |store: &moon_core::session::CoreStore| {
        super::reads::build_strategies(store, &listed, &wanted, true, now).cores[0].folders[0]
            .strategies
            .iter()
            .map(|strategy| strategy.active)
            .collect::<Vec<_>>()
    };
    assert_eq!(active_of(&store), vec![None, None, None]);
    let before = super::reads::strategies_inputs(&store, &listed, &wanted, now);
    // Checked 1 and 2, but the core runs only 2.
    store
        .core_mut(1)
        .unwrap()
        .apply(moon_core::feed::FeedMsg::StrategiesRunning(
            true,
            Some(std::sync::Arc::from([2_u64])),
        ));
    assert_ne!(
        before,
        super::reads::strategies_inputs(&store, &listed, &wanted, now)
    );
    assert_eq!(
        active_of(&store),
        vec![Some(false), Some(true), Some(false)]
    );
}

/// A panicking read maps to ReadFailed, so control returns to Finish instead of unwinding.
#[test]
fn chart_read_maps_panic_to_read_failed() {
    let mut pending = 0;
    assert!(super::charts::claim_pending(&mut pending, 1));
    let result = super::charts::chart_read::<()>(|| panic!("synthetic chart read"));
    pending -= 1;
    assert!(matches!(
        result,
        Err(moon_core::telegram::web::MiniAppApiError::ReadFailed)
    ));
    assert!(super::charts::claim_pending(&mut pending, 1));
}

/// A short fresh tail must not mask an earlier contiguous stretch covering the whole trade.
#[test]
fn chart_trade_accepts_full_stretch_before_gapped_tail() {
    let covered = [(1000, 100000), (200000, 201000)];
    assert!(super::charts::covers_trade(&covered, 2000, 99000));
    assert!(!super::charts::covers_trade(&covered, 99000, 200500));
}

/// Unlisted tape must survive recorder priority and a recorder miss without a venue catalog.
#[test]
fn unlisted_stored_trade_uses_recorder_then_terminal() {
    use moon_core::fixture::unlisted;
    use moon_core::market::{tape_recorder, trade_replay};
    use moon_core::telegram::web::dto::ChartStateDto;
    let trade = crate::report::MiniTrade {
        new_rec_id: 901,
        report_uid: None,
        sell_reason: None,
        core_uid: 200,
        rec_id: 1,
        coin: "XALPHA".into(),
        core_name: unlisted::CORE_NAME.into(),
        is_short: false,
        profit_usdt: None,
        pct: None,
        buy_utc: Some(100),
        close_utc: 150,
        buy_utc_ms: Some(100_000),
        close_utc_ms: 150_000,
        buy_price: 10.0,
        sell_price: 12.0,
        quantity: 2.0,
        bought_quantity: None,
        entry_volume_rate: None,
        strategy_id: None,
        channel_name: String::new(),
    };
    let ticks = vec![moon_core::feed::Tick {
        time_ms: 110_000.0,
        price: 11.0,
        qty: 2.0,
        side: moon_core::feed::Side::Buy,
    }];
    let (recorded, stage) = super::charts::stored_trade(
        &trade,
        unlisted::CAPTION,
        Ok(tape_recorder::RecorderSpan {
            ticks: ticks.clone(),
            covered: vec![(100_000, 150_000)],
            settled: true,
            sized: false,
        }),
        || panic!("recorder hit must not query terminal tiles"),
    )
    .unwrap();
    assert_eq!(stage, "recorder");
    assert_eq!(recorded.state, ChartStateDto::Ok);
    let (held, stage) = super::charts::stored_trade(
        &trade,
        unlisted::CAPTION,
        Err(tape_recorder::TapeMiss::Unknown),
        || {
            Some(trade_replay::TickAnswer {
                ticks,
                covered: trade_replay::Coverage::one((100_000, 150_000)),
                settled: true,
                sized: false,
            })
        },
    )
    .unwrap();
    assert_eq!(stage, "terminal");
    assert_eq!(held.state, ChartStateDto::Ok);
    assert_eq!(recorded.ticks.as_ref().unwrap().len(), 1);
    assert_eq!(held.ticks.as_ref().unwrap().len(), 1);
    assert!(recorded.volume.is_none());
    assert!(held.volume.is_none());
}

/// The closed-trade sheet draws its arrows at the trade's millisecond fills, not at the whole
/// seconds the list shows.
#[test]
fn closed_trade_sheet_marks_use_millisecond_fills() {
    use moon_core::fixture::unlisted;
    use moon_core::market::tape_recorder;
    let trade = crate::report::MiniTrade {
        new_rec_id: 901,
        report_uid: None,
        sell_reason: None,
        core_uid: 200,
        rec_id: 1,
        coin: "XALPHA".into(),
        core_name: unlisted::CORE_NAME.into(),
        is_short: false,
        profit_usdt: None,
        pct: None,
        buy_utc: Some(100),
        close_utc: 149,
        buy_utc_ms: Some(100_420),
        close_utc_ms: 149_870,
        buy_price: 10.0,
        sell_price: 12.0,
        quantity: 2.0,
        bought_quantity: None,
        entry_volume_rate: None,
        strategy_id: None,
        channel_name: String::new(),
    };
    let ticks = vec![moon_core::feed::Tick {
        time_ms: 110_000.0,
        price: 11.0,
        qty: 2.0,
        side: moon_core::feed::Side::Buy,
    }];
    let (dto, _) = super::charts::stored_trade(
        &trade,
        unlisted::CAPTION,
        Ok(tape_recorder::RecorderSpan {
            ticks,
            covered: vec![(100_000, 150_000)],
            settled: true,
            sized: false,
        }),
        || panic!("recorder hit must not query terminal tiles"),
    )
    .unwrap();
    assert_eq!((dto.open_ms, dto.close_ms), (100_420, 149_870));
}

/// Recorder and replay paths must send the same quote turnover for the same prints.
#[test]
fn chart_quote_volume_matches_replay_slots() {
    use moon_core::feed::{Side, Tick};
    let ticks = [
        Tick {
            time_ms: 1001.0,
            price: 10.0,
            qty: 10.0,
            side: Side::Buy,
        },
        Tick {
            time_ms: 1999.0,
            price: 12.0,
            qty: 15.0,
            side: Side::Sell,
        },
    ];
    let recorder = super::charts::quote_slots(&ticks);
    let replay = vec![(1000, 100.0, 180.0)];
    assert_eq!(recorder, replay);
    assert_eq!(
        super::charts::volume(Some(&recorder)),
        super::charts::volume(Some(&replay))
    );
}

/// Accepting candle-only Ready or treating ContextUnavailable as failure hides native tape.
#[test]
fn chart_replay_states_follow_tick_status_and_actual_points() {
    use moon_core::market::trade_replay::*;
    use moon_core::telegram::web::dto::ChartStateDto as State;
    let mut series = TradeReplaySeries {
        source: TradeReplaySource::Ticks,
        venue: None,
        window: ReplayWindow {
            from_ms: 1,
            to_ms: 20,
            open_ms: 2,
            close_ms: 19,
            margin_ms: 1,
            long_position_ms: 300000,
            over_budget: false,
        },
        tf_ms: 60000,
        candles: Vec::new(),
        ticks: vec![moon_core::feed::Tick {
            time_ms: 5.0,
            price: 10.0,
            qty: 1.0,
            side: moon_core::feed::Side::Buy,
        }],
        identity: 1,
        tick_status: TickStatus::Served,
        thinning: TickThinning::Raw,
        partial: false,
        side_slots: Vec::new(),
        covered: Coverage::one((1, 20)),
    };
    for (status, state, retry) in [
        (TickStatus::Served, State::Ok, None),
        (TickStatus::ContextUnavailable, State::Ok, None),
        (TickStatus::Pending, State::Loading, None),
        (TickStatus::Streaming, State::Loading, None),
        (TickStatus::AwaitingCore, State::Loading, None),
        (
            TickStatus::ArchivePending { retry_at_ms: 12345 },
            State::ArchivePending,
            Some(12345),
        ),
        (TickStatus::NoTrades, State::NoTape, None),
        (TickStatus::NoRoute, State::NoTape, None),
        (TickStatus::Disabled, State::NoTape, None),
        (
            TickStatus::OutOfRetention { retention_ms: 100 },
            State::NoTape,
            None,
        ),
        (
            TickStatus::RateLimited { retry_in_s: 1 },
            State::CatchingUp,
            None,
        ),
        (TickStatus::Failed, State::Error, None),
    ] {
        series.tick_status = status;
        assert_eq!(
            super::charts::replay_state(Some(&TradeReplayOutcome::Ready(series.clone()))),
            (state, retry)
        );
    }
    series.tick_status = TickStatus::Served;
    series.ticks.clear();
    series.source = TradeReplaySource::Klines1m;
    assert_eq!(
        super::charts::replay_state(Some(&TradeReplayOutcome::Ready(series))),
        (State::NoTape, None)
    );
    for (reason, state) in [
        (TradeReplayEmpty::NoDataInWindow, State::NoTape),
        (TradeReplayEmpty::CoreNotConnected, State::CatchingUp),
        (TradeReplayEmpty::DegenerateWindow, State::NoTape),
        (
            TradeReplayEmpty::NoEndpoint {
                brand: moon_core::venue::Brand::Bybit,
            },
            State::NoTape,
        ),
    ] {
        assert_eq!(
            super::charts::replay_state(Some(&TradeReplayOutcome::Empty(reason))),
            (state, None)
        );
    }
    assert_eq!(
        super::charts::replay_state(Some(&TradeReplayOutcome::Failed(
            TradeReplayFailure::RateLimited { retry_in_s: 3 }
        ))),
        (State::CatchingUp, None)
    );
    for failure in [
        TradeReplayFailure::UnknownSymbol,
        TradeReplayFailure::Transient {
            diagnostic: "UNIT_01".into(),
        },
    ] {
        assert_eq!(
            super::charts::replay_state(Some(&TradeReplayOutcome::Failed(failure))),
            (State::Error, None)
        );
    }
}

/// Removing eviction cancellation or pruning leaks venue jobs after sheets are forgotten.
#[test]
fn chart_jobs_evict_oldest_cancel_and_expire() {
    use super::charts::{ChartJob, ChartJobs};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering as AtomicOrdering},
        mpsc,
    };
    let mut jobs = ChartJobs::default();
    let mut flags = Vec::new();
    for id in 0..5 {
        let (_, receiver) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        flags.push(cancel.clone());
        jobs.insert(
            (1, id, 0),
            ChartJob {
                receiver,
                at: Instant::now() - Duration::from_secs(10 - id as u64),
                cancel,
                latest: None,
            },
        );
        assert!(jobs.0.len() <= 4);
    }
    assert!(flags[0].load(AtomicOrdering::Acquire));
    assert!(!flags[1].load(AtomicOrdering::Acquire));
    jobs.0.get_mut(&(1, 1, 0)).unwrap().at = Instant::now() - Duration::from_secs(301);
    let (_, receiver) = mpsc::channel();
    jobs.insert(
        (1, 9, 0),
        ChartJob {
            receiver,
            at: Instant::now(),
            cancel: Arc::new(AtomicBool::new(false)),
            latest: None,
        },
    );
    assert!(!jobs.0.contains_key(&(1, 1, 0)));
    assert!(flags[1].load(AtomicOrdering::Acquire));
    drop(jobs);
    assert!(flags.iter().all(|flag| flag.load(AtomicOrdering::Acquire)));
}

/// Computing volume after fitting would discard most of these 10000 distinct prints.
#[test]
fn chart_volume_sums_raw_prints_and_keeps_bucket_bound() {
    use moon_core::feed::{Side, Tick};
    let ticks: Vec<_> = (0..10000)
        .map(|i| Tick {
            time_ms: (1000 * i) as f64,
            price: 10.0,
            qty: 2.0,
            side: if i % 2 == 0 { Side::Buy } else { Side::Sell },
        })
        .collect();
    let slots = super::charts::quote_slots(&ticks);
    let (_, buckets) = super::charts::volume(Some(&slots));
    assert!(buckets.len() <= 600);
    assert_eq!(buckets.iter().map(|(_, buy, _)| buy).sum::<f64>(), 100000.0);
    assert_eq!(
        buckets.iter().map(|(_, _, sell)| sell).sum::<f64>(),
        100000.0
    );
    let (fitted, _) = moon_core::market::trade_replay::fit_for_chart(ticks, 100000, 200000, 6000);
    assert!(fitted.len() <= 6000);
    assert!(fitted.iter().map(|tick| f64::from(tick.qty)).sum::<f64>() < 20000.0);
}

/// Excluding the cursor millisecond loses late prints; empty deltas must preserve freshness.
#[test]
fn chart_live_cursor_freshness_levels_and_mark_are_independent() {
    use moon_core::telegram::web::dto::{ChartStateDto as State, LevelKindDto};
    assert_eq!(super::charts::live_from(1000000, None), 100000);
    assert_eq!(super::charts::live_from(1000000, Some(200000)), 200000);
    assert_eq!(super::charts::live_from(1000000, Some(0)), 100000);
    assert_eq!(super::charts::live_from(1000000, Some(2000000)), 1000000);
    assert_eq!(super::charts::live_state(10000, Some(4999)), State::Stale);
    assert_eq!(super::charts::live_state(10000, Some(5000)), State::Live);
    assert_eq!(super::charts::live_state(10000, None), State::NoTape);
    let mut row = resting_order(100.0, 100.0);
    row.market = "XALPHAUSDT".into();
    row.coin = "XALPHA".into();
    row.filled = true;
    row.fill_pct = 100.0;
    row.sell_price = 120.0;
    row.take_profit = Some(120.0);
    row.stop_loss = Some(90.0);
    assert_eq!(
        super::dto::order_at_mark(&row, 110.0),
        (Some(100.0), Some(10.0))
    );
    let levels = super::charts::live_levels(&row);
    assert_eq!(
        levels
            .iter()
            .map(|level| (level.kind, level.price))
            .collect::<Vec<_>>(),
        vec![
            (LevelKindDto::Take, 120.0),
            (LevelKindDto::Entry, 100.0),
            (LevelKindDto::Stop, 90.0)
        ]
    );
}

/// The first chat's displayed id must resolve after a different chat replaces the list cache.
#[test]
fn chart_report_lookup_uses_display_id_and_carries_recorder_identity() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER, newrecid INTEGER, id INTEGER, core_name TEXT, coin TEXT, buydate INTEGER, closedate INTEGER, buyprice REAL, sellprice REAL, quantity REAL, reportuid INTEGER, sellreason TEXT);
        INSERT INTO orders_rep VALUES (7, 901, 11, 'CORE_A', 'XALPHA', 100, 200, 10, 12, 2, 101, 'TakeProfit');
        INSERT INTO orders_rep VALUES (8, 902, 11, 'CORE_B', 'XALPHA', 100, 300, 10, 12, 2, 102, 'Stop');
        INSERT INTO orders_rep VALUES (7, 903, 12, 'CORE_A', 'XALPHA', 200, 400, 10, 12, 2, 103, 'TakeProfit');").unwrap();
    let read = |core, identity| {
        crate::report::read_mini_chart_trade_on(
            &conn,
            &jiff::tz::TimeZone::UTC,
            moon_core::db::CoreNames::default(),
            core,
            identity,
        )
        .unwrap()
    };
    let display = |rec_id| crate::report::TradeKey {
        rec_id,
        new_rec_id: 0,
    };
    let trade = read(7, Ok(display(11))).unwrap();
    assert_eq!(
        (
            trade.core_uid,
            trade.rec_id,
            trade.new_rec_id,
            trade.report_uid
        ),
        (7, 11, 901, Some(101))
    );
    assert_eq!(super::charts::recorder_id(&trade).rec_id, 901);
    assert_eq!(trade.sell_reason.as_deref(), Some("TakeProfit"));
    let mut execution = trade.clone();
    execution.sell_price = 1000.4;
    let dto = super::dto::trade_row_dto(
        &execution,
        &jiff::tz::TimeZone::UTC,
        300,
        "UNIT_01".into(),
        None,
        true,
    );
    assert_eq!(dto.exit_price, Some(1000.4));
    assert_eq!(dto.close_ms, Some(200000));
    assert_eq!(dto.closed_day, "1970-01-01");
    assert_eq!(dto.closed_time_text, "00:03");
    let west = jiff::tz::TimeZone::fixed(jiff::tz::offset(-5));
    let local = super::dto::trade_row_dto(&execution, &west, 300, String::new(), None, true);
    assert_eq!(local.closed_day, "1969-12-31");
    assert_eq!(local.closed_time_text, "19:03");
    // The sheet's clocks follow the list's zone, and carry a date on any day but today.
    assert_eq!(
        (&*dto.opened_clock_text, &*dto.closed_clock_text),
        ("00:01:40", "00:03:20")
    );
    assert_eq!(local.closed_clock_text, "19:03:20");
    let later = super::dto::trade_row_dto(&execution, &west, 200_000, String::new(), None, true);
    assert_eq!(
        (&*later.opened_clock_text, &*later.closed_clock_text),
        ("31.12 19:01:40", "31.12 19:03:20")
    );
    execution.buy_utc = None;
    let unknown = super::dto::trade_row_dto(&execution, &west, 300, String::new(), None, true);
    assert!(unknown.opened_clock_text.is_empty());
    assert!(super::dto::deal_clock(0, &west, 300_000).is_empty());
    let replay = |slots| {
        super::charts::trade_ok(
            moon_core::telegram::web::dto::TradeTicksDto::default(),
            &trade,
            vec![moon_core::feed::Tick {
                time_ms: 100000.0,
                price: 10.0,
                qty: 1.0,
                side: moon_core::feed::Side::Buy,
            }],
            Some(slots),
            "exchange",
            "UNIT_01".into(),
            moon_core::market::trade_replay::TickThinning::Whole { bucket_ms: 100 },
        )
    };
    assert!(replay(Vec::new()).volume.is_none());
    let supplied = replay(vec![(100000, 40.0, 20.0)]);
    assert_eq!(
        supplied
            .volume
            .unwrap()
            .iter()
            .map(|(_, buy, sell)| buy + sell)
            .sum::<f64>(),
        60.0
    );
    assert!(read(9, Ok(display(11))).is_none());
    assert_eq!(read(7, Err(("XALPHA".into(), 100000))).unwrap().rec_id, 11);
    assert!(read(7, Err(("XALPHA".into(), 300000))).is_none());
    let closed = read(7, Err(("XALPHA".into(), 200000))).unwrap();
    assert_eq!(closed.rec_id, 12);
    assert!(read(7, Err(("XALPHA".into(), 500000))).is_none());
    assert!(read(7, Err(("XALPHA".into(), 0))).is_none());
    assert_eq!(read(7, Err(("XALPHA".into(), 100500))).unwrap().rec_id, 11);
    conn.execute_batch("UPDATE orders_rep SET buydate=101.9, closedate=200.9 WHERE newrecid=901")
        .unwrap();
    assert_eq!(read(7, Err(("XALPHA".into(), 100000))).unwrap().rec_id, 11);
    conn.execute_batch("CREATE TABLE core_time_offset (core_uid INTEGER, from_utc INTEGER, offset_secs INTEGER, observed_at INTEGER, source TEXT);
        INSERT INTO core_time_offset VALUES (7, 0, 3600, 0, 'fixture')").unwrap();
    conn.execute_batch(
        "UPDATE orders_rep SET buydate=buydate+3600, closedate=closedate+3600 WHERE core_uid=7",
    )
    .unwrap();
    assert_eq!(read(7, Err(("XALPHA".into(), 100000))).unwrap().rec_id, 11);
}

/// A station replica has no displayed `id` column, so its list rows carry `rec_id` 0. If the
/// chart lookup went back to the displayed id only, such a row could never be charted; the
/// recorder `newrecid` the row carries must resolve it, on its own core only.
#[test]
fn station_row_without_display_id_resolves_by_recorder_id() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE orders_rep (core_uid INTEGER, newrecid INTEGER, core_name TEXT, coin TEXT, buydate INTEGER, closedate INTEGER, buyprice REAL, sellprice REAL, quantity REAL, reportuid INTEGER, sellreason TEXT);
        INSERT INTO orders_rep VALUES (7, 901, 'CORE_A', 'XALPHA', 100, 200, 10, 12, 2, 101, 'TakeProfit');
        INSERT INTO orders_rep VALUES (8, 902, 'CORE_B', 'XALPHA', 100, 300, 10, 12, 2, 102, 'Stop');").unwrap();
    let read = |core, rec_id, new_rec_id| {
        crate::report::read_mini_chart_trade_on(
            &conn,
            &jiff::tz::TimeZone::UTC,
            moon_core::db::CoreNames::default(),
            core,
            Ok(crate::report::TradeKey { rec_id, new_rec_id }),
        )
        .unwrap()
    };
    let trade = read(7, 0, 901).expect("the recorder id names the row");
    assert_eq!(
        (trade.core_uid, trade.rec_id, trade.new_rec_id),
        (7, 0, 901)
    );
    let row = super::dto::trade_row_dto(
        &trade,
        &jiff::tz::TimeZone::UTC,
        300,
        "UNIT_01".into(),
        None,
        true,
    );
    assert_eq!((row.rec_id, row.new_rec_id), (0, 901));
    assert!(
        crate::report::TradeKey {
            rec_id: row.rec_id,
            new_rec_id: row.new_rec_id
        }
        .matches(&trade)
    );
    assert!(read(7, 0, 902).is_none(), "another core's recorder id");
    assert!(read(7, 0, 0).is_none(), "an empty key reads nothing");
}

/// Finishing with an old grant discloses revoked data, and pending over-admission overloads hosts.
#[test]
fn chart_grants_and_pending_caps_reject_without_reading() {
    use moon_core::config::telegram_access::TelegramReportAccess as Access;
    use moon_core::telegram::web::MiniAppApiError as Error;
    let captured = Access::Viewer(vec![7]);
    assert!(matches!(
        super::charts::finish_grant(&captured, None, false),
        Err(Error::Rejected)
    ));
    assert!(matches!(
        super::charts::finish_grant(&captured, Some(Access::Viewer(vec![8])), false),
        Err(Error::Rejected)
    ));
    assert!(matches!(
        super::charts::finish_grant(&captured, Some(captured.clone()), false),
        Err(Error::NotFound)
    ));
    assert!(super::charts::finish_grant(&captured, Some(captured.clone()), true).is_ok());
    for cap in [2, 4] {
        let mut count = 0;
        for _ in 0..cap {
            assert!(super::charts::claim_pending(&mut count, cap));
        }
        assert!(!super::charts::claim_pending(&mut count, cap));
        assert_eq!(count, cap);
    }
}

/// Vanished known rows wait for final details; a never-observed UID must never guess a trade.
#[test]
fn chart_closing_handoff_preserves_known_identity_only() {
    use moon_core::telegram::web::dto::ChartStateDto as State;
    let mut row = resting_order(100.0, 101.0);
    assert!(!super::charts::order_closing(Some(&row)));
    row.job_is_done = true;
    assert!(super::charts::order_closing(Some(&row)));
    assert!(super::charts::order_closing(None));
    assert_eq!(super::charts::handoff_state(true, false), State::Closing);
    assert_eq!(super::charts::handoff_state(true, true), State::Closed);
    assert_eq!(super::charts::handoff_state(false, false), State::Closing);
    let mut bare = super::charts::live_base(None, 10000);
    bare.state = super::charts::handoff_state(false, false);
    assert!(bare.trade.is_none());
    assert!(bare.ticks.is_empty());
    assert_eq!(bare.state, State::Closing);
}

/// Keeping oldest prints or dropping freshness with an empty delta breaks live follow polling.
#[test]
fn chart_recorder_delta_keeps_newest_and_reports_overflow() {
    use moon_core::feed::{Side, Tick};
    let ticks = |count| {
        (0..count)
            .map(|i| Tick {
                time_ms: i as f64,
                price: 10.0,
                qty: 1.0,
                side: Side::Buy,
            })
            .collect()
    };
    let exact = super::charts::recorder_delta(ticks(4000), 0, 5000, 4000);
    assert_eq!(exact.ticks.len(), 4000);
    assert!(!exact.truncated);
    let capped = super::charts::recorder_delta(ticks(4001), 0, 5000, 4000);
    assert_eq!(capped.ticks.len(), 4000);
    assert!(capped.truncated);
    assert_eq!(capped.ticks[0].time_ms, 1.0);
    assert_eq!(capped.last_tick_ms, Some(4000));
    let empty = super::charts::recorder_delta(ticks(4001), 4001, 5000, 4000);
    assert!(empty.ticks.is_empty());
    assert_eq!(empty.last_tick_ms, Some(4000));
    let filtered = super::charts::recorder_delta(ticks(10), 6, 8, 4000);
    assert_eq!(
        filtered
            .ticks
            .iter()
            .map(|tick| tick.time_ms as i64)
            .collect::<Vec<_>>(),
        vec![6, 7, 8]
    );
    let since = super::charts::live_from(5000, Some(6));
    assert_eq!(
        super::charts::recorder_delta(ticks(10), since, 8, 4000).ticks[0].time_ms,
        6.0
    );
}

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

use moon_core::telegram::notify::{
    ChatNotify, CoreScope, NotifyFile, NotifyLedger, NotifySettings,
};
use moon_core::telegram::runtime::NotifyStore;
use moon_core::venue::CoreVenue;

use super::settings::{
    SaveFault, SaveResult, keep_stored_bot_fields, prepare_settings, save_fault_text,
    store_settings,
};

use std::time::{Duration, Instant};

use moon_core::telegram::web::dto::StrategyPendingDto;

use moon_core::feed::{
    AssetRow, AssetsSnapshot, OrderRow, TransferAssetRow, TransferAssetsSnapshot,
};
use moon_core::session::BalanceState;
use moon_core::session::balances::BalanceFigures;
use moon_core::telegram::web::dto::BalanceStateDto;

use super::dto::{
    balance_state_dto, distance_text, entry_volume_text, order_quote, order_to_entry_pct, pnl_sign,
    pnl_text, pnl_usd, strategy_pending, trade_strategy, trade_volume_text,
};
use super::reads::coin_rows;
use super::{by_section, natural_cmp, scope_targets};

#[test]
fn core_list_distinguishes_silence_from_unrecognized_packets() {
    use super::reads::core_list_fault;
    use moon_core::feed::{ConnFault, ConnFaultKind, ConnStatus};
    let _locale = crate::test_locale::force("en");
    let mut core = moon_core::session::store::CoreData::new();
    core.status = ConnStatus::Connecting;
    assert_eq!(core_list_fault(&core), None);
    core.status = ConnStatus::Failed("timeout".into());
    core.fault = Some(ConnFault {
        kind: ConnFaultKind::ConnectTimedOut { timeout_ms: 500 },
        identity: Default::default(),
        startup: Default::default(),
    });
    assert_eq!(
        core_list_fault(&core),
        Some(crate::t!("core_status.fault.short.no_response").to_string())
    );
    core.fault
        .as_mut()
        .unwrap()
        .startup
        .current_port_received_packets = 2;
    assert_eq!(
        core_list_fault(&core),
        Some(crate::t!("core_status.fault.short.unparsed").to_string())
    );
    core.status = ConnStatus::Ready;
    assert_eq!(core_list_fault(&core), None);
}

/// The core list prints a named build as `7.71 R3`. `mini_cores` fills that cell through
/// [`super::reads::core_list_version`].
#[test]
fn core_list_shows_a_named_build_letter() {
    let mut core = moon_core::session::store::CoreData::new();
    core.server_version = Some(771);
    core.server_version_suffix = Some("R3".to_string());
    assert_eq!(
        super::reads::core_list_version(&core).as_deref(),
        Some("7.71 R3")
    );
    core.server_version_suffix = Some(String::new());
    assert_eq!(
        super::reads::core_list_version(&core).as_deref(),
        Some("7.71")
    );
    core.server_version_suffix = None;
    assert_eq!(
        super::reads::core_list_version(&core).as_deref(),
        Some("7.71")
    );
}

/// `mini_app/mod.rs:scope_targets` keeps only visible cores, in visible order, once each.
///
/// Mutation: return the requested ids unfiltered or skip the dedupe. A mass
/// trading switch then commands a core the owner does not see, or the same core
/// twice. Oracle: requested [3, 99, 1, 3] against visible [1, 2, 3] is [1, 3].
#[test]
fn scope_targets_drops_unknown_and_duplicate_cores() {
    assert_eq!(scope_targets(&[3, 99, 1, 3], &[1, 2, 3]), vec![1, 3]);
    assert_eq!(scope_targets(&[99], &[1, 2, 3]), Vec::<u64>::new());
}

/// `mini_app/mod.rs:natural_cmp` reads digit runs as numbers and ignores letter case.
///
/// Mutation: compare the raw strings. "Account № 10" then sorts before "№ 9".
#[test]
fn natural_cmp_orders_numbers_by_value() {
    assert_eq!(natural_cmp("Account № 9", "Account № 10"), Ordering::Less);
    assert_eq!(natural_cmp("core 21", "core 3"), Ordering::Greater);
    assert_eq!(natural_cmp("alpha", "Beta"), Ordering::Less);
    assert_eq!(natural_cmp("core 007", "core 7"), Ordering::Less);
    assert_eq!(natural_cmp("core", "core 1"), Ordering::Less);
    assert_eq!(natural_cmp("x", "x"), Ordering::Equal);
}

/// `mini_app/mod.rs:by_section` groups by the terminal's exchange sections and natural-sorts names.
///
/// Mutation: skip the in-section sort, or keep the input order across sections. Oracle: the
/// unidentified core leads (the terminal's unknown-first rule), each venue's cores stay together,
/// and "№ 9" precedes "№ 10" inside its section.
#[test]
fn by_section_groups_by_exchange_then_natural_name() {
    let venues = HashMap::from([
        (1, CoreVenue::identify(6, "", None)),
        (2, CoreVenue::identify(2, "", None)),
        (3, CoreVenue::identify(6, "", None)),
        (4, CoreVenue::identify(2, "", None)),
    ]);
    let rows = vec![
        (1u64, "№ 10".to_string()),
        (2, "b".to_string()),
        (3, "№ 9".to_string()),
        (5, "lost".to_string()),
        (4, "A".to_string()),
    ];
    let ordered = by_section(rows, &venues, |(id, _)| *id, |(_, name)| name);
    let ids: Vec<u64> = ordered.iter().map(|(_, (id, _))| *id).collect();
    assert_eq!(ids[0], 5, "the unidentified core leads, as in the terminal");
    // Section order oracle: the terminal's own partition of the two venues.
    let terminal = moon_core::session::core_order::exchange_sections([
        (2, venues.get(&2)),
        (6, venues.get(&1)),
    ]);
    let first_is_code_2 = terminal[0].1 == [2];
    let expected: [u64; 4] = if first_is_code_2 {
        [4, 2, 3, 1]
    } else {
        [3, 1, 4, 2]
    };
    assert_eq!(
        &ids[1..],
        &expected,
        "terminal section order, natural names inside"
    );
    assert_eq!(ordered[1].0, ordered[2].0);
    assert_ne!(ordered[2].0, ordered[3].0);
}

/// `mini_app/dto.rs:strategy_pending` keeps a toggle Pending inside the 45 s window, then TimedOut
/// only while the row disagrees AND no fresh strategy list arrived.
///
/// Mutation: `if checked == wanted || rev_now != rev_before {` -> `if checked == wanted {`.
/// A core that rebuilt its strategy list without flipping the row then keeps the timed-out chip
/// forever. Oracle: the documented window (45 s) and the settle rule, not the function's output.
#[test]
fn strategy_pending_times_out_until_row_agrees_or_list_moves() {
    let sent = Instant::now();
    let entry = (true, sent, 5, 7);
    let at = |secs| sent + Duration::from_secs(secs);
    assert_eq!(
        strategy_pending(entry, 5, 7, false, at(44)),
        Some(StrategyPendingDto::Pending)
    );
    assert_eq!(
        strategy_pending(entry, 5, 7, false, at(46)),
        Some(StrategyPendingDto::TimedOut)
    );
    assert_eq!(strategy_pending(entry, 5, 7, true, at(46)), None);
    assert_eq!(
        strategy_pending(entry, 5, 8, false, at(46)),
        None,
        "a fresh strategy list after the window is the truth"
    );
}

/// Build a resting long entry at `entry` with the mark at `mark`, no fill yet.
pub(super) fn resting_order(entry: f64, mark: f32) -> OrderRow {
    OrderRow {
        market: "LINKUSDT".into(),
        market_display: "LINKUSDT".into(),
        coin: "LINK".into(),
        quote: "USDT".into(),
        is_short: false,
        size: 10.0,
        remaining_size: 0.0,
        sl_on: false,
        ts_on: false,
        vstop_on: false,
        sl_fixed: false,
        ts_fixed: false,
        vstop_fixed: false,
        vstop_level: 0.0,
        vstop_vol: 0.0,
        buy_price: entry,
        sell_price: 0.0,
        create_time_ms: 0.0,
        sell_create_time_ms: 0.0,
        entry_fill_time_ms: 0.0,
        exit_close_time_ms: 0.0,
        price: mark,
        fill_pct: 0.0,
        strat: "test".into(),
        strat_name: String::new(),
        strat_id: 1,
        status: String::new(),
        uid: 1,
        target: 1u64.into(),
        emulator: false,
        job_is_done: false,
        pending: true,
        filled: false,
        stop_loss: None,
        trailing: None,
        take_profit: None,
        vstop: None,
        pending_cond: None,
        liq: None,
        panic_sell: false,
        immune_for_clicks: false,
        is_moon_shot: false,
        corridor_price_down: 0.0,
        corridor_price_up: 0.0,
        buy_trace: None,
        sell_trace: None,
    }
}

/// `mini_app/dto.rs:order_to_entry_pct` states the distance to a resting entry, by side, and only
/// while the order holds no position.
///
/// Mutation: drop the position gate, or ignore the side. A filled order then shows a distance
/// beside its PnL, or a short's entry above the market reads as already passed.
/// Oracle: long entry 100 at mark 110 is +10 %, short entry 100 at mark 80 is +20 %.
#[test]
fn order_to_entry_pct_measures_resting_entries_only() {
    let long = resting_order(100.0, 110.0);
    assert_eq!(order_to_entry_pct(&long), Some(10.0));

    let mut short = resting_order(100.0, 80.0);
    short.is_short = true;
    assert_eq!(order_to_entry_pct(&short), Some(20.0));

    let mut filled = resting_order(100.0, 110.0);
    filled.filled = true;
    filled.fill_pct = 100.0;
    assert_eq!(order_to_entry_pct(&filled), None);

    assert_eq!(order_to_entry_pct(&resting_order(100.0, 0.0)), None);
}

#[test]
fn the_telegram_log_prefix_still_matches_this_module() {
    // moon-core raises this prefix to `info` by default but cannot verify it from its own side;
    // renaming the crate would mute the owner-command lines again.
    let prefix = moon_core::diagnostics::TELEGRAM_TARGET;
    assert!(
        module_path!().starts_with(prefix),
        "the default filter raises {prefix:?}, but this module logs as {:?}",
        module_path!()
    );
}

#[test]
fn distance_to_entry_text_carries_no_sign() {
    assert_eq!(distance_text(1.5).as_deref(), Some("1.50%"));
    assert_eq!(distance_text(-1.5).as_deref(), Some("1.50%"));
}

/// Replacing size-times-entry with coin quantity, hard-coding dollars, or rounding BTC to cents
/// misstates a position on the phone. The independent notionals are 2 * 617 = 1234 and 3 * .004.
#[test]
fn entry_volume_uses_entry_notional_and_native_quote() {
    assert_eq!(
        entry_volume_text(2.0, 617.0, 1.0, "USDT").as_deref(),
        Some("1 234.0$")
    );
    assert_eq!(
        entry_volume_text(3.0, 0.004, 1.0, "BTC").as_deref(),
        Some("0.012 BTC")
    );
    assert_eq!(
        entry_volume_text(2.0, 240.0, 1.0, "USDC").as_deref(),
        Some("480 USDC")
    );
    assert_eq!(
        entry_volume_text(2.0, 250.0, 1.0, "USD").as_deref(),
        Some("500.0$")
    );
    assert_eq!(
        entry_volume_text(3.0, 0.004, 50_000.0, "USDT").as_deref(),
        Some("600.0$")
    );
}

/// Defaulting a missing entry/rate to zero or an unknown quote to dollars fabricates a figure;
/// overflow must also stay absent. Known COIN-M USD quotes are covered by the positive case.
#[test]
fn entry_volume_withholds_unavailable_or_invalid_inputs() {
    for invalid in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(entry_volume_text(2.0, invalid, 1.0, "USDT"), None);
        assert_eq!(entry_volume_text(invalid, 100.0, 1.0, "USDT"), None);
        assert_eq!(entry_volume_text(2.0, 100.0, invalid, "USDT"), None);
    }
    assert_eq!(entry_volume_text(f64::MAX, 2.0, 1.0, "USDT"), None);
    assert_eq!(entry_volume_text(2.0, 250.0, 1.0, ""), None);
    assert_eq!(entry_volume_text(2.0, 250.0, 1.0, "   "), None);
}

/// Using exit quantity or omitting the historical rate would show 1125 or 500 dollars instead
/// of the independently calculated 2 * 250 * .5 = 250; unavailable conversion shows no figure.
#[test]
fn closed_volume_uses_bought_quantity_and_safe_rate() {
    let mut trade = crate::report::MiniTrade {
        new_rec_id: 1001,
        report_uid: None,
        sell_reason: None,
        core_uid: 2,
        rec_id: 1,
        coin: "DEMO".into(),
        core_name: "Demo".into(),
        is_short: true,
        profit_usdt: Some(10.0),
        pct: Some(2.0),
        buy_utc: Some(100),
        close_utc: 150,
        buy_utc_ms: Some(100_000),
        close_utc_ms: 150_000,
        buy_price: 250.0,
        sell_price: 260.0,
        quantity: 9.0,
        bought_quantity: Some(2.0),
        entry_volume_rate: Some(0.5),
        strategy_id: Some(0),
        channel_name: String::new(),
    };
    assert_eq!(trade_volume_text(&trade).as_deref(), Some("250.0$"));
    trade.entry_volume_rate = None;
    assert_eq!(trade_volume_text(&trade), None);
    trade.entry_volume_rate = Some(0.5);
    trade.bought_quantity = None;
    assert_eq!(trade_volume_text(&trade), None);
    trade.bought_quantity = Some(2.0);
    trade.buy_price = 0.0;
    assert_eq!(trade_volume_text(&trade), None);
}

/// `mini_app/dto.rs:trade_strategy` names strategy trades, marks only `0` manual, and leaves a missing
/// id unknown.
///
/// Mutation: drop negative ids (`u64::try_from`), treat a missing id as manual, or skip the stored
/// name. A strategy whose Delphi-signed id is negative then shows as manual in the trade sheet, or
/// one the core no longer lists shows as a bare id. Oracle: id `-7` names the strategy listed
/// under `(-7i64) as u64`; an unlisted id with a stored name shows that name.
#[test]
fn trade_strategy_names_signed_ids_and_separates_manual_from_unknown() {
    let names = |sid: u64| match sid {
        5 => Some("Demo Alpha".to_string()),
        sid if sid == (-7i64) as u64 => Some("Demo Beta".to_string()),
        _ => None,
    };
    assert_eq!(
        trade_strategy(Some(5), "Demo Old", names),
        (Some("Demo Alpha".to_string()), false)
    );
    assert_eq!(
        trade_strategy(Some(-7), "", names),
        (Some("Demo Beta".to_string()), false)
    );
    assert_eq!(
        trade_strategy(Some(9), " Demo Gone ", names),
        (Some("Demo Gone".to_string()), false)
    );
    assert_eq!(
        trade_strategy(Some(9), "", names),
        (Some("#9".to_string()), false)
    );
    assert_eq!(trade_strategy(Some(0), "Demo Alpha", names), (None, true));
    assert_eq!(trade_strategy(None, "", names), (None, false));
}

/// One synthetic asset row. Unused position fields stay at zero.
fn asset_row(
    coin: &str,
    qty_full: f64,
    value_usdt: f64,
    min_lot_usd: f64,
    is_quote_asset: bool,
) -> AssetRow {
    AssetRow {
        market: format!("{coin}USDT"),
        coin: coin.to_string(),
        quote: "USDT".to_string(),
        listed: 1,
        qty: qty_full,
        qty_full,
        price: 1.0,
        value_usdt,
        min_lot_usd,
        is_quote_asset,
        mark_price: 0.0,
        pos_size: 0.0,
        pos_price: 0.0,
        liq_price: 0.0,
        leverage: 0,
        pnl_usdt: 0.0,
        pnl_live: false,
    }
}

fn reading(state: BalanceState, free: f64, total: f64) -> BalanceFigures {
    BalanceFigures { state, free, total }
}

/// `reads::coin_rows` prices a stale core's coins and withholds value when the reading is not usable.
///
/// Mutation: treat Stale as unusable, or attach a number while the core is Awaiting or Unpriced.
/// A stale finite figure is still a number the account total counts, and its state stays stale.
/// An awaiting or unpriced reading is not usable, so its coins contribute no value and the core
/// adds nothing to a total. Oracle: hardcoded `unpriced` and `12.50$`, plus [`BalanceFigures::usable`]
/// on the same inputs.
#[test]
fn coin_rows_prices_a_stale_core_and_withholds_an_unusable_one() {
    let _locale = crate::test_locale::force("en");
    let assets = AssetsSnapshot {
        rows: vec![asset_row("AAA", 1.5, 12.5, 1.0, false)],
        ..AssetsSnapshot::default()
    };
    let stale = reading(BalanceState::Stale, 10.0, 20.0);
    assert!(stale.usable());
    let rows = coin_rows(&assets, &TransferAssetsSnapshot::default(), "", stale);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].value, Some(12.5));
    assert_eq!(rows[0].value_text, "12.50$");
    assert_ne!(
        balance_state_dto(BalanceState::Stale),
        BalanceStateDto::Live
    );

    for state in [BalanceState::Unpriced, BalanceState::Awaiting] {
        let held = reading(state, 10.0, 20.0);
        assert!(!held.usable(), "{state:?} must not enter a total");
        let rows = coin_rows(&assets, &TransferAssetsSnapshot::default(), "", held);
        assert_eq!(rows[0].value, None);
        assert_eq!(rows[0].value_text, "unpriced");
    }

    let broken = reading(BalanceState::Stale, f64::NAN, 20.0);
    assert!(!broken.usable());
    assert_eq!(
        coin_rows(&assets, &TransferAssetsSnapshot::default(), "", broken)[0].value,
        None
    );
}

/// `reads::coin_rows` drops a row only when its USDT value is strictly below the min lot.
///
/// Mutation: drop the equal case, keep dust, hide quote-currency market rows, or treat a zero
/// value as dust. A holding exactly at the lot stays; a smaller priced one does not. A
/// quote-currency market row above the lot stays, because this list is the core's coins. A
/// zero value means the rate is unknown, so the row stays unpriced even when the lot is
/// positive. Oracle: input coins KEEP, DUST, USDT, ZERO; DUST is the only one absent.
#[test]
fn coin_rows_drops_dust_below_the_min_lot() {
    let _locale = crate::test_locale::force("en");
    let assets = AssetsSnapshot {
        rows: vec![
            asset_row("KEEP", 2.0, 2.0, 2.0, false),
            asset_row("DUST", 0.1, 0.5, 1.0, false),
            asset_row("USDT", 9.0, 9.0, 1.0, true),
            asset_row("ZERO", 3.0, 0.0, 5.0, false),
        ],
        ..AssetsSnapshot::default()
    };
    let rows = coin_rows(
        &assets,
        &TransferAssetsSnapshot::default(),
        "",
        reading(BalanceState::Live, 1.0, 1.0),
    );
    let coins: Vec<&str> = rows.iter().map(|row| row.coin.as_str()).collect();
    assert_eq!(coins, vec!["USDT", "KEEP", "ZERO"]);
    assert_eq!(rows[0].value, Some(9.0));
    assert_eq!(rows[0].value_text, "9.00$");
    assert_eq!(rows[1].value, Some(2.0));
    assert_eq!(rows[2].value, None);
    assert_eq!(rows[2].value_text, "unpriced");
}

/// `reads::coin_rows` carries a usable core's coin values, largest first, unpriced last.
///
/// Mutation: sort ascending, drop a positive value, or price a zero. Equal priced values keep
/// input order. Oracle: 40, then 12.5, then the two 7s in input order, then the zero row.
/// Quantity text for 1.5 is `1.5` and for 35483 is `35483.0`.
#[test]
fn coin_rows_sorts_priced_coins_ahead_of_unpriced() {
    let _locale = crate::test_locale::force("en");
    let assets = AssetsSnapshot {
        rows: vec![
            asset_row("SMALL", 1.5, 12.5, 0.0, false),
            asset_row("NONE", 1.0, 0.0, 0.0, false),
            asset_row("BIG", 35483.0, 40.0, 1.0, false),
            asset_row("TIEA", 7.0, 7.0, 0.0, false),
            asset_row("TIEB", 7.0, 7.0, 0.0, false),
        ],
        ..AssetsSnapshot::default()
    };
    let rows = coin_rows(
        &assets,
        &TransferAssetsSnapshot::default(),
        "",
        reading(BalanceState::Live, 100.0, 200.0),
    );
    let coins: Vec<&str> = rows.iter().map(|row| row.coin.as_str()).collect();
    assert_eq!(coins, vec!["BIG", "SMALL", "TIEA", "TIEB", "NONE"]);
    assert_eq!(rows[0].value, Some(40.0));
    assert_eq!(rows[0].value_text, "40.00$");
    assert_eq!(rows[0].qty_text, "35483.0");
    assert_eq!(rows[1].value, Some(12.5));
    assert_eq!(rows[1].value_text, "12.50$");
    assert_eq!(rows[1].qty_text, "1.5");
    assert_eq!(rows[4].value, None);
    assert_eq!(rows[4].value_text, "unpriced");
}

fn transfer_row(currency: &str, amount: f64, total: f64, value_usdt: f64) -> TransferAssetRow {
    TransferAssetRow {
        currency: currency.to_string(),
        amount,
        total,
        value_usdt,
    }
}

/// `reads::coin_rows` collapses duplicate coin-margined wallets of one coin into a single row.
///
/// Mutation: emit every market row, or add the duplicate values together. A COIN-M core lists
/// the same wallet once per contract, so the coin list would repeat the coin or triple its
/// value. Oracle: rows `BTC` and `btc`, each quantity 1 and value 10, become one `BTC` row
/// whose quantity text is `1.0` and whose value is 10, not `2.0` and 20.
#[test]
fn coin_rows_collapses_duplicate_coin_wallets() {
    let _locale = crate::test_locale::force("en");
    let assets = AssetsSnapshot {
        rows: vec![
            asset_row("BTC", 1.0, 10.0, 1.0, false),
            asset_row("btc", 1.0, 10.0, 1.0, false),
        ],
        ..AssetsSnapshot::default()
    };
    let rows = coin_rows(
        &assets,
        &TransferAssetsSnapshot::default(),
        "",
        reading(BalanceState::Live, 1.0, 1.0),
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].coin, "BTC");
    assert_eq!(rows[0].qty_text, "1.0");
    assert_eq!(rows[0].value, Some(10.0));
    assert_eq!(rows[0].value_text, "10.00$");
}

/// `reads::coin_rows` shows the larger of the full and free quantities.
///
/// Mutation: format `qty_full` only. A wallet whose full field is missing would show no
/// quantity while 5 coins are free. Oracle: `qty_full` 0 and `qty` 5 render `5.0`. That text
/// is what [`moon_core::util::fmt::qty`] produces for 5, because it keeps one fractional digit.
#[test]
fn coin_rows_uses_free_quantity_when_full_is_missing() {
    let _locale = crate::test_locale::force("en");
    let mut row = asset_row("SOL", 0.0, 8.0, 1.0, false);
    row.qty = 5.0;
    row.qty_full = 0.0;
    let assets = AssetsSnapshot {
        rows: vec![row],
        ..AssetsSnapshot::default()
    };
    let rows = coin_rows(
        &assets,
        &TransferAssetsSnapshot::default(),
        "",
        reading(BalanceState::Live, 1.0, 1.0),
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].qty_text, "5.0");
    assert_eq!(rows[0].value, Some(8.0));
    assert_eq!(rows[0].value_text, "8.00$");
}

/// `reads::coin_rows` adds a spot holding that exists only on the transfer wallet.
///
/// Mutation: ignore `transfer_assets.spot`, add the second wallet of the same coin, keep the
/// account-quote wallet, or add spot wallets on a futures core. A spot coin that the exchange
/// reports only as a transfer balance would be missing, a duplicated wallet would double, the
/// quote balance would show as a purchased coin, and a futures margin wallet would show too.
/// Oracle: DOGE is only on the spot wallet (total 4, free 1, value 6) and renders `4.0` and
/// `6.00$`; the second DOGE wallet is ignored; USDT matching the quote is absent; ADA already
/// on a market row stays one row; the same DOGE is absent when `futures_account` is set. A
/// priced dust market row stays hidden when that coin is also on a spot transfer wallet.
#[test]
fn coin_rows_adds_a_spot_transfer_holding_once() {
    let _locale = crate::test_locale::force("en");
    let assets = AssetsSnapshot {
        rows: vec![asset_row("ADA", 1.0, 4.0, 1.0, false)],
        base_currency: "USDT".to_string(),
        ..AssetsSnapshot::default()
    };
    let wallets = TransferAssetsSnapshot {
        spot: vec![
            transfer_row("DOGE", 1.0, 4.0, 6.0),
            transfer_row("DOGE", 9.0, 9.0, 20.0),
            transfer_row("USDT", 50.0, 50.0, 50.0),
            transfer_row("ADA", 3.0, 3.0, 12.0),
        ],
        ..TransferAssetsSnapshot::default()
    };
    let rows = coin_rows(
        &assets,
        &wallets,
        "USDC",
        reading(BalanceState::Live, 1.0, 1.0),
    );
    let coins: Vec<&str> = rows.iter().map(|row| row.coin.as_str()).collect();
    assert_eq!(coins, vec!["DOGE", "ADA"]);
    assert_eq!(rows[0].qty_text, "4.0");
    assert_eq!(rows[0].value, Some(6.0));
    assert_eq!(rows[0].value_text, "6.00$");
    assert_eq!(rows[1].value, Some(4.0));

    let mut futures = assets.clone();
    futures.futures_account = true;
    let futures_rows = coin_rows(
        &futures,
        &wallets,
        "USDC",
        reading(BalanceState::Live, 1.0, 1.0),
    );
    let futures_coins: Vec<&str> = futures_rows.iter().map(|row| row.coin.as_str()).collect();
    assert_eq!(futures_coins, vec!["ADA"]);

    let dust_market = AssetsSnapshot {
        rows: vec![asset_row("DOGE", 0.1, 0.2, 1.0, false)],
        base_currency: "USDT".to_string(),
        ..AssetsSnapshot::default()
    };
    let rescued = coin_rows(
        &dust_market,
        &wallets,
        "",
        reading(BalanceState::Live, 1.0, 1.0),
    );
    let rescued_coins: Vec<&str> = rescued.iter().map(|row| row.coin.as_str()).collect();
    assert_eq!(rescued_coins, vec!["ADA"]);
    assert_eq!(rescued[0].qty_text, "3.0");
    assert_eq!(rescued[0].value, Some(12.0));
}

/// `reads::coin_rows` keeps an unpriced coin whose lot is positive.
///
/// Mutation: drop every row with `value_usdt < min_lot_usd`, including a zero. A coin with no
/// rate would disappear instead of showing the unpriced word. Oracle: quantity 3, value 0,
/// lot 5 stays one row with no number and the text `unpriced`.
#[test]
fn coin_rows_keeps_an_unpriced_coin_when_the_lot_is_positive() {
    let _locale = crate::test_locale::force("en");
    let assets = AssetsSnapshot {
        rows: vec![asset_row("ZERO", 3.0, 0.0, 5.0, false)],
        ..AssetsSnapshot::default()
    };
    let rows = coin_rows(
        &assets,
        &TransferAssetsSnapshot::default(),
        "",
        reading(BalanceState::Live, 1.0, 1.0),
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].coin, "ZERO");
    assert_eq!(rows[0].value, None);
    assert_eq!(rows[0].value_text, "unpriced");
    assert_eq!(rows[0].qty_text, "3.0");
}

/// `reads::coin_rows` keeps a priced dust market coin hidden when that coin is also on spot.
///
/// Mutation: record the seen set after dust is dropped. The transfer loop would add the
/// dust coin back and show a holding the market list already rejected. Oracle: DOGE at
/// value 0.2 under lot 1, plus a DOGE spot wallet of value 6, produces no DOGE row. ADA,
/// present only on the spot wallet (quantity 3, value 12), is the only row.
#[test]
fn coin_rows_hides_priced_dust_also_held_on_spot() {
    let _locale = crate::test_locale::force("en");
    let assets = AssetsSnapshot {
        rows: vec![asset_row("DOGE", 0.1, 0.2, 1.0, false)],
        base_currency: "USDT".to_string(),
        ..AssetsSnapshot::default()
    };
    let wallets = TransferAssetsSnapshot {
        spot: vec![
            transfer_row("DOGE", 1.0, 4.0, 6.0),
            transfer_row("ADA", 3.0, 3.0, 12.0),
            transfer_row("USDT", 50.0, 50.0, 50.0),
        ],
        ..TransferAssetsSnapshot::default()
    };
    let rows = coin_rows(&assets, &wallets, "", reading(BalanceState::Live, 1.0, 1.0));
    let coins: Vec<&str> = rows.iter().map(|row| row.coin.as_str()).collect();
    assert_eq!(coins, vec!["ADA"]);
    assert_eq!(rows[0].qty_text, "3.0");
    assert_eq!(rows[0].value, Some(12.0));
    assert_eq!(rows[0].value_text, "12.00$");
}

/// `reads::coin_rows` treats a non-finite USDT value as unpriced.
///
/// Mutation: accept infinity because `value > 0` is true, or let infinity beat a finite
/// value of the same quantity. The row would show an impossible figure, and input order
/// would decide which wallet wins. Oracle: one infinity row stays, with no number and the
/// text `unpriced`. Two `MIX` rows of quantity 2, values infinity and 15, become value 15
/// and `15.00$` in both orders. A NaN value stays unpriced the same way.
#[test]
fn coin_rows_treats_a_non_finite_value_as_unpriced() {
    let _locale = crate::test_locale::force("en");
    let infinite = AssetsSnapshot {
        rows: vec![asset_row("INF", 1.0, f64::INFINITY, 1.0, false)],
        ..AssetsSnapshot::default()
    };
    let rows = coin_rows(
        &infinite,
        &TransferAssetsSnapshot::default(),
        "",
        reading(BalanceState::Live, 1.0, 1.0),
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].coin, "INF");
    assert_eq!(rows[0].value, None);
    assert_eq!(rows[0].value_text, "unpriced");

    let nan_value = AssetsSnapshot {
        rows: vec![asset_row("NAN", 1.0, f64::NAN, 1.0, false)],
        ..AssetsSnapshot::default()
    };
    let nan_rows = coin_rows(
        &nan_value,
        &TransferAssetsSnapshot::default(),
        "",
        reading(BalanceState::Live, 1.0, 1.0),
    );
    assert_eq!(nan_rows.len(), 1);
    assert_eq!(nan_rows[0].value, None);
    assert_eq!(nan_rows[0].value_text, "unpriced");

    for (first, second) in [(f64::INFINITY, 15.0), (15.0, f64::INFINITY)] {
        let mixed = AssetsSnapshot {
            rows: vec![
                asset_row("MIX", 2.0, first, 1.0, false),
                asset_row("MIX", 2.0, second, 1.0, false),
            ],
            ..AssetsSnapshot::default()
        };
        let rows = coin_rows(
            &mixed,
            &TransferAssetsSnapshot::default(),
            "",
            reading(BalanceState::Live, 1.0, 1.0),
        );
        assert_eq!(rows.len(), 1, "order {first} then {second}");
        assert_eq!(rows[0].coin, "MIX");
        assert_eq!(rows[0].value, Some(15.0));
        assert_eq!(rows[0].value_text, "15.00$");
    }
}

/// `reads::coin_rows` turns a non-finite quantity into zero before it compares.
///
/// Mutation: pass NaN into `max` or `>`. Which row wins then depends on input order, and
/// a NaN full quantity would hide a real free quantity. Oracle: one row with `qty_full`
/// NaN and `qty` 5 renders `5.0` and value `8.00$`. Two SOL rows, one with both
/// quantities NaN and value 100 and one with quantity 2 and value 5, render `2.0` and
/// `5.00$` in both orders. A spot wallet whose total is NaN and whose amount is 3 renders
/// `3.0`.
#[test]
fn coin_rows_treats_a_non_finite_quantity_as_zero() {
    let _locale = crate::test_locale::force("en");
    let mut partial = asset_row("SOL", 0.0, 8.0, 1.0, false);
    partial.qty = 5.0;
    partial.qty_full = f64::NAN;
    let one = coin_rows(
        &AssetsSnapshot {
            rows: vec![partial],
            ..AssetsSnapshot::default()
        },
        &TransferAssetsSnapshot::default(),
        "",
        reading(BalanceState::Live, 1.0, 1.0),
    );
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].qty_text, "5.0");
    assert_eq!(one[0].value, Some(8.0));
    assert_eq!(one[0].value_text, "8.00$");

    let mut blank = asset_row("SOL", 0.0, 100.0, 1.0, false);
    blank.qty = f64::NAN;
    blank.qty_full = f64::NAN;
    let finite = asset_row("SOL", 2.0, 5.0, 1.0, false);
    for (label, rows_in) in [
        ("nan then finite", vec![blank.clone(), finite.clone()]),
        ("finite then nan", vec![finite, blank]),
    ] {
        let rows = coin_rows(
            &AssetsSnapshot {
                rows: rows_in,
                ..AssetsSnapshot::default()
            },
            &TransferAssetsSnapshot::default(),
            "",
            reading(BalanceState::Live, 1.0, 1.0),
        );
        assert_eq!(rows.len(), 1, "{label}");
        assert_eq!(rows[0].coin, "SOL");
        assert_eq!(rows[0].qty_text, "2.0", "{label}");
        assert_eq!(rows[0].value, Some(5.0), "{label}");
        assert_eq!(rows[0].value_text, "5.00$", "{label}");
    }

    let wallets = TransferAssetsSnapshot {
        spot: vec![transfer_row("XRP", 3.0, f64::NAN, 9.0)],
        ..TransferAssetsSnapshot::default()
    };
    let transferred = coin_rows(
        &AssetsSnapshot::default(),
        &wallets,
        "",
        reading(BalanceState::Live, 1.0, 1.0),
    );
    assert_eq!(transferred.len(), 1);
    assert_eq!(transferred[0].coin, "XRP");
    assert_eq!(transferred[0].qty_text, "3.0");
    assert_eq!(transferred[0].value, Some(9.0));
    assert_eq!(transferred[0].value_text, "9.00$");
}

/// `reads::coin_rows` skips a market row that holds no coins.
///
/// Mutation: keep a futures market whose quantity is zero because it has a position, or
/// record that coin as seen so its spot wallet is dropped. A position is not a held coin,
/// and a transfer of the same coin is. Oracle: POS with qty 0, qty_full 0, value 0 and
/// pos_size 3 is absent beside KEEP. The same POS on a spot wallet of quantity 2 and
/// value 7 appears, and KEEP stays.
#[test]
fn coin_rows_skips_a_position_only_market_row() {
    let _locale = crate::test_locale::force("en");
    let mut position = asset_row("POS", 0.0, 0.0, 1.0, false);
    position.pos_size = 3.0;
    let assets = AssetsSnapshot {
        rows: vec![position, asset_row("KEEP", 2.0, 4.0, 1.0, false)],
        ..AssetsSnapshot::default()
    };
    let held = coin_rows(
        &assets,
        &TransferAssetsSnapshot::default(),
        "",
        reading(BalanceState::Live, 1.0, 1.0),
    );
    let held_coins: Vec<&str> = held.iter().map(|row| row.coin.as_str()).collect();
    assert_eq!(held_coins, vec!["KEEP"]);

    let wallets = TransferAssetsSnapshot {
        spot: vec![transfer_row("POS", 2.0, 2.0, 7.0)],
        ..TransferAssetsSnapshot::default()
    };
    let rows = coin_rows(&assets, &wallets, "", reading(BalanceState::Live, 1.0, 1.0));
    let coins: Vec<&str> = rows.iter().map(|row| row.coin.as_str()).collect();
    assert_eq!(coins, vec!["POS", "KEEP"]);
    assert_eq!(rows[0].qty_text, "2.0");
    assert_eq!(rows[0].value, Some(7.0));
    assert_eq!(rows[0].value_text, "7.00$");
    assert_eq!(rows[1].coin, "KEEP");
    assert_eq!(rows[1].value, Some(4.0));
}

/// Isolated temp root for a notifications file. Removed on drop, including on panic.
struct NotifyTemp(PathBuf);

impl NotifyTemp {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "moon-tg-mini-notify-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("temp root");
        Self(root)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for NotifyTemp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Open an isolated store through the same receipt recovery path as production.
fn empty_store(path: PathBuf) -> NotifyStore {
    NotifyStore::open(path).expect("open notifications")
}

/// Initial rules must record an enable boundary once and preserve even an empty stored row.
#[test]
fn create_chat_settings_preserves_old_rows_and_enable_time() {
    let root = NotifyTemp::new("initial-rules");
    let path = root.path("notifications.json");
    let mut store = empty_store(path.clone());
    let legacy = root.path("legacy.json");
    std::fs::write(&legacy, r#"{"chats":{"7":{"revision":3}}}"#).unwrap();
    store.file = NotifyFile::load(&legacy).unwrap();
    super::settings::create_chat_settings(&mut store, 8, 1_000, &jiff::tz::TimeZone::UTC).unwrap();
    assert_eq!(store.file.chats[&8].settings, NotifySettings::new_chat());
    assert_eq!(store.file.chats[&8].ledger.trades_enabled_utc, Some(1_000));
    let bytes = std::fs::read(&path).unwrap();
    super::settings::create_chat_settings(&mut store, 8, 2_000, &jiff::tz::TimeZone::UTC).unwrap();
    super::settings::create_chat_settings(&mut store, 7, 2_000, &jiff::tz::TimeZone::UTC).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(store.file.chats[&7].settings, NotifySettings::default());
    assert_eq!(store.file.chats[&7].revision, 3);
    assert_eq!(NotifyFile::load(&path).unwrap(), store.file);

    store.path = root.path("directory");
    std::fs::create_dir(&store.path).unwrap();
    let before = store.file.clone();
    assert!(
        super::settings::create_chat_settings(&mut store, 9, 3_000, &jiff::tz::TimeZone::UTC)
            .is_err()
    );
    assert_eq!(
        store.file, before,
        "a failed initial save must not publish enabled rules"
    );
}

/// First settings drafts share pairing defaults, but viewing a sparse stored row must not opt in.
#[test]
fn initial_settings_draft_saves_without_changing_sparse_chats() {
    let root = NotifyTemp::new("initial-draft");
    let mut store = empty_store(root.path("notifications.json"));
    let legacy = root.path("legacy.json");
    std::fs::write(&legacy, r#"{"chats":{"7":{"revision":3}}}"#).unwrap();
    store.file = NotifyFile::load(&legacy).unwrap();
    let old = super::settings::settings_row(&store.file, 7);
    assert_eq!(old.settings, NotifySettings::default());
    assert_eq!(old.revision, 3);
    let draft = super::settings::settings_row(&store.file, 8);
    assert!(draft.settings.trades.on);
    assert!(draft.settings.down.on);
    assert_eq!(draft.settings.trades.profit_at_least_usd, Some(100.0));
    assert_eq!(draft.settings.trades.loss_at_least_usd, Some(100.0));
    assert_eq!(draft.revision, 0);
    assert!(
        !store.path.exists(),
        "opening a draft must not create settings"
    );
    assert_eq!(
        store_settings(
            &mut store,
            8,
            draft.settings,
            &[],
            1_000,
            &jiff::tz::TimeZone::UTC,
            draft.revision
        ),
        SaveResult::Saved
    );
    assert_eq!(store.file.chats[&8].ledger.trades_enabled_utc, Some(1_000));
    assert_eq!(store.file.chats[&7].settings, NotifySettings::default());
}

/// Save with the revision currently stored for `chat`, in UTC.
///
/// An absent chat is revision 0. Tests that must send a different revision call
/// [`store_settings`] themselves.
fn save_known(
    store: &mut NotifyStore,
    chat: i64,
    settings: NotifySettings,
    visible: &[u64],
    now_utc: i64,
) -> SaveResult {
    let revision = store
        .file
        .chats
        .get(&chat)
        .map(|row| row.revision)
        .unwrap_or(0);
    store_settings(
        store,
        chat,
        settings,
        visible,
        now_utc,
        &jiff::tz::TimeZone::UTC,
        revision,
    )
}

/// `settings::prepare_settings` keeps visible `Only` ids in the submitted order, duplicates included.
///
/// Mutation: sort the ids, drop duplicates, or intersect `All` with the visible list. A viewer
/// then loses a core they named twice, or an "all cores" rule becomes empty when the grant is
/// empty and the save is refused. Oracle: `[9, 1, 9, 2]` against visible `[1, 9]` is `[9, 1, 9]`,
/// and `All` against an empty grant stays `All`.
#[test]
fn prepare_settings_keeps_visible_only_ids_and_leaves_all() {
    let mut only = NotifySettings::default();
    only.trades.cores = CoreScope::Only(vec![9, 1, 9, 2]);
    let prepared = prepare_settings(only, &[1, 9]).expect("visible ids stay");
    assert_eq!(prepared.trades.cores, CoreScope::Only(vec![9, 1, 9]));

    let mut all = NotifySettings::default();
    all.trades.on = true;
    let prepared = prepare_settings(all, &[]).expect("All is not intersected");
    assert_eq!(prepared.trades.cores, CoreScope::All);
    assert!(prepared.trades.on);

    let mut empty = NotifySettings::default();
    empty.trades.cores = CoreScope::Only(vec![]);
    assert_eq!(
        prepare_settings(empty, &[1]),
        Err(SaveFault::Cores),
        "an empty Only list is a core fault even when the chat can see a core"
    );

    let mut invalid = NotifySettings::default();
    invalid.down.after_minutes = 0;
    assert_eq!(prepare_settings(invalid, &[]), Err(SaveFault::Invalid));
}

/// A viewer `Only` list stores the cores that chat can see, duplicates included, and leaves `All`.
///
/// Mutation: store the forbidden id, or drop the second copy of the allowed id. The file then
/// names a core the chat cannot see, or a repeated id disappears. Oracle: `[99, 1, 1, 2]` against
/// visible `[1]` is `[1, 1]` on disk. `All` with an empty visible list is stored unchanged.
#[test]
fn store_settings_keeps_visible_cores_and_does_not_filter_all() {
    let root = NotifyTemp::new("visible");
    let path = root.path("notifications.json");
    let mut store = empty_store(path.clone());

    let mut only = NotifySettings::default();
    only.trades.on = true;
    only.trades.cores = CoreScope::Only(vec![99, 1, 1, 2]);
    assert_eq!(
        save_known(&mut store, 4, only, &[1], 1_700_000_000),
        SaveResult::Saved
    );
    let row = &store.file.chats[&4];
    assert_eq!(row.settings.trades.cores, CoreScope::Only(vec![1, 1]));
    assert!(row.settings.trades.on);
    assert_eq!(row.ledger.trades_enabled_utc, Some(1_700_000_000));
    assert!(row.ledger.seen.is_empty());
    assert_eq!(row.revision, 1);
    assert_eq!(NotifyFile::load(&path).expect("reload"), store.file);

    let mut all = NotifySettings::default();
    all.trades.on = true;
    assert_eq!(
        save_known(&mut store, 5, all, &[], 1_700_000_100),
        SaveResult::Saved
    );
    let row = &store.file.chats[&5];
    assert_eq!(row.settings.trades.cores, CoreScope::All);
    assert!(row.settings.trades.on);
    assert_eq!(row.ledger.trades_enabled_utc, Some(1_700_000_100));
    assert_eq!(NotifyFile::load(&path).expect("reload all"), store.file);
}

/// `Only` of cores the chat cannot see is refused, and the file is not opened for write.
///
/// Mutation: call `update` before the intersection check. The destination here is a directory, so
/// that call would return [`SaveResult::Failed`] and could rewrite nothing only by accident.
/// Oracle: [`SaveResult::Refused`] with [`SaveFault::Cores`] or [`SaveFault::Invalid`], the seed
/// bytes unchanged, and chat 8 still absent.
#[test]
fn store_settings_refuses_before_it_writes() {
    let root = NotifyTemp::new("refuse");
    let path = root.path("notifications.json");
    let mut store = empty_store(path.clone());
    store
        .update(|file| {
            file.chats.insert(
                7,
                ChatNotify {
                    revision: 1,
                    ..ChatNotify::default()
                },
            );
        })
        .expect("seed");
    let seeded = store.file.clone();
    let bytes = std::fs::read(&path).expect("seed bytes");
    let dir = root.path("not-a-file");
    std::fs::create_dir_all(&dir).expect("directory");
    store.path = dir;

    let mut forbidden = NotifySettings::default();
    forbidden.trades.cores = CoreScope::Only(vec![99]);
    assert_eq!(
        save_known(&mut store, 8, forbidden, &[1], 50),
        SaveResult::Refused(SaveFault::Cores)
    );
    let mut empty = NotifySettings::default();
    empty.trades.cores = CoreScope::Only(vec![]);
    assert_eq!(
        save_known(&mut store, 8, empty, &[1], 50),
        SaveResult::Refused(SaveFault::Cores)
    );
    let mut invalid = NotifySettings::default();
    invalid.down.after_minutes = 0;
    assert_eq!(
        save_known(&mut store, 8, invalid, &[1], 50),
        SaveResult::Refused(SaveFault::Invalid)
    );

    assert_eq!(store.file, seeded);
    assert!(!store.file.chats.contains_key(&8));
    assert_eq!(std::fs::read(&path).expect("bytes after refuse"), bytes);
}

/// Enabling trades records the timestamp and clears `seen`. Saving again while they stay on
/// keeps both. Disabling clears the timestamp and leaves `seen`.
///
/// Mutation: refresh the timestamp on every save, or clear `seen` when trades turn off. A restart
/// then treats an unchanged rule as newly enabled, or forgets closes it already announced.
/// Oracle: the seeded timestamp 10 and seen row `(1, 2, 30)` survive a re-save at 99; off clears
/// only the timestamp; on at 200 replaces the timestamp and empties `seen`.
#[test]
fn store_settings_trades_ledger_follows_the_on_edge() {
    let root = NotifyTemp::new("trades");
    let path = root.path("notifications.json");
    let mut store = empty_store(path.clone());
    let mut on = NotifySettings::default();
    on.trades.on = true;
    let mut seen = BTreeMap::new();
    seen.insert(1_u64, BTreeMap::from([(2_i64, 30_i64)]));
    store
        .update(|file| {
            file.chats.insert(
                5,
                ChatNotify {
                    settings: on,
                    ledger: NotifyLedger {
                        trades_enabled_utc: Some(10),
                        seen,
                        down_announced: BTreeSet::from([7]),
                        ..NotifyLedger::default()
                    },
                    revision: 2,
                    report_view: None,
                },
            );
        })
        .expect("seed");

    let mut still = NotifySettings::default();
    still.trades.on = true;
    assert_eq!(save_known(&mut store, 5, still, &[], 99), SaveResult::Saved);
    let row = &store.file.chats[&5];
    assert_eq!(row.ledger.trades_enabled_utc, Some(10));
    assert_eq!(
        row.ledger.seen.get(&1).and_then(|rows| rows.get(&2)),
        Some(&30)
    );
    assert!(row.ledger.down_announced.contains(&7));
    assert_eq!(row.revision, 3);

    let off = NotifySettings::default();
    assert_eq!(save_known(&mut store, 5, off, &[], 100), SaveResult::Saved);
    let row = &store.file.chats[&5];
    assert_eq!(row.ledger.trades_enabled_utc, None);
    assert_eq!(
        row.ledger.seen.get(&1).and_then(|rows| rows.get(&2)),
        Some(&30)
    );
    assert!(row.ledger.down_announced.contains(&7));
    assert!(!row.settings.trades.on);
    assert_eq!(row.revision, 4);

    let mut again = NotifySettings::default();
    again.trades.on = true;
    assert_eq!(
        save_known(&mut store, 5, again, &[], 200),
        SaveResult::Saved
    );
    let row = &store.file.chats[&5];
    assert_eq!(row.ledger.trades_enabled_utc, Some(200));
    assert!(row.ledger.seen.is_empty());
    assert!(row.ledger.down_announced.contains(&7));
    assert_eq!(row.revision, 5);
    assert_eq!(NotifyFile::load(&path).expect("reload"), store.file);
}

/// The deal chart rule starts at its own switch-on and forgets its ledger at its switch-off,
/// whatever the card rule does.
///
/// Mutation: leave `enabled_utc` unset, reuse the card rule's moment, or keep `seen` across a
/// switch-off. Charts then never come, come for trades closed before the switch, or a trade seen
/// before is skipped after the rule comes back.
#[test]
fn store_settings_chart_ledger_follows_its_own_on_edge() {
    let root = NotifyTemp::new("charts");
    let mut store = empty_store(root.path("notifications.json"));
    let mut on = NotifySettings::default();
    on.charts.on = true;
    assert_eq!(
        save_known(&mut store, 6, on.clone(), &[1], 100),
        SaveResult::Saved
    );
    let ledger = &store.file.chats[&6].ledger;
    assert_eq!(ledger.charts.enabled_utc, Some(100));
    assert_eq!(ledger.trades_enabled_utc, None, "the card rule stays off");
    store
        .file
        .chats
        .get_mut(&6)
        .unwrap()
        .ledger
        .charts
        .seen
        .insert(1, BTreeMap::from([(5, 90)]));
    assert_eq!(
        save_known(&mut store, 6, on.clone(), &[1], 200),
        SaveResult::Saved
    );
    assert_eq!(store.file.chats[&6].ledger.charts.enabled_utc, Some(100));
    let mut off = on.clone();
    off.charts.on = false;
    assert_eq!(save_known(&mut store, 6, off, &[1], 300), SaveResult::Saved);
    assert!(store.file.chats[&6].ledger.charts.is_empty());
    assert_eq!(save_known(&mut store, 6, on, &[1], 400), SaveResult::Saved);
    assert_eq!(store.file.chats[&6].ledger.charts.enabled_utc, Some(400));
}

/// `down_announced` is cleared only when down goes from on to off.
///
/// Mutation: clear the set on every save, or when down turns on. A core that is still down is
/// announced again, or a core marked down while the rule was off is forgotten when the rule
/// turns on. Oracle: the set `{4, 9}` survives a save that leaves down on, becomes empty when
/// down turns off, and a mark added while down is off survives the turn back on.
#[test]
fn store_settings_clears_down_announced_only_when_down_turns_off() {
    let root = NotifyTemp::new("down");
    let path = root.path("notifications.json");
    let mut store = empty_store(path);
    let mut down_on = NotifySettings::default();
    down_on.down.on = true;
    store
        .update(|file| {
            file.chats.insert(
                6,
                ChatNotify {
                    settings: down_on.clone(),
                    ledger: NotifyLedger {
                        down_announced: BTreeSet::from([4, 9]),
                        ..NotifyLedger::default()
                    },
                    revision: 3,
                    report_view: None,
                },
            );
        })
        .expect("seed");

    assert_eq!(
        save_known(&mut store, 6, down_on, &[], 1),
        SaveResult::Saved
    );
    assert_eq!(
        store.file.chats[&6].ledger.down_announced,
        BTreeSet::from([4, 9])
    );
    assert_eq!(store.file.chats[&6].revision, 4);

    let off = NotifySettings::default();
    assert_eq!(save_known(&mut store, 6, off, &[], 2), SaveResult::Saved);
    assert!(store.file.chats[&6].ledger.down_announced.is_empty());
    assert!(!store.file.chats[&6].settings.down.on);
    assert_eq!(store.file.chats[&6].revision, 5);

    store
        .file
        .chats
        .get_mut(&6)
        .expect("chat")
        .ledger
        .down_announced
        .insert(4);
    let mut back = NotifySettings::default();
    back.down.on = true;
    assert_eq!(save_known(&mut store, 6, back, &[], 3), SaveResult::Saved);
    assert_eq!(
        store.file.chats[&6].ledger.down_announced,
        BTreeSet::from([4])
    );
    assert!(store.file.chats[&6].settings.down.on);
}

/// A failed atomic save keeps the previous settings in memory and on disk.
///
/// Mutation: assign the edited file before `save` returns. A rename onto a directory then
/// publishes settings the disk does not hold. Oracle: the seeded trades-on document, loaded
/// back from the original path, equals memory, and chat 8 was not inserted.
#[test]
fn store_settings_failed_save_keeps_the_previous_document() {
    let root = NotifyTemp::new("fail");
    let path = root.path("notifications.json");
    let mut store = empty_store(path.clone());
    let mut seeded_settings = NotifySettings::default();
    seeded_settings.trades.on = true;
    assert_eq!(
        save_known(&mut store, 7, seeded_settings, &[], 15),
        SaveResult::Saved
    );
    let seeded = store.file.clone();
    let dir = root.path("not-a-file");
    std::fs::create_dir_all(&dir).expect("directory");
    store.path = dir;

    let mut next = NotifySettings::default();
    next.trades.on = false;
    next.down.on = true;
    let failed = save_known(&mut store, 7, next, &[], 90);
    assert!(
        matches!(failed, SaveResult::Failed(ref text) if !text.is_empty()),
        "renaming onto a directory must fail the save, got {failed:?}"
    );
    assert_eq!(store.file, seeded);
    assert_eq!(store.file.chats[&7].ledger.trades_enabled_utc, Some(15));
    assert!(store.file.chats[&7].settings.trades.on);
    assert_eq!(NotifyFile::load(&path).expect("seed file"), seeded);
    assert!(!seeded.chats.contains_key(&8));
}

/// A revision the page did not load is refused before validation and before the file is written.
/// The matching revision is stored and comes back as one greater.
///
/// Mutation: compare the revision after `prepare_settings`, or skip the compare. A stale invalid
/// draft then says "check the values" and keeps the old form, or the second window's rules
/// replace the first. Oracle: chat 9 stays revision 2 with trades off while the path is a
/// directory; a following save at revision 2 turns trades on and stores revision 3. An absent
/// chat accepts 0 and refuses any other revision.
#[test]
fn store_settings_refuses_a_stale_revision_and_stores_a_match() {
    let root = NotifyTemp::new("revision");
    let path = root.path("notifications.json");
    let mut store = empty_store(path.clone());
    let mut seeded_settings = NotifySettings::default();
    seeded_settings.trades.on = false;
    store
        .update(|file| {
            file.chats.insert(
                9,
                ChatNotify {
                    settings: seeded_settings,
                    revision: 2,
                    ..ChatNotify::default()
                },
            );
        })
        .expect("seed");
    let seeded = store.file.clone();
    let bytes = std::fs::read(&path).expect("seed bytes");
    let dir = root.path("not-a-file");
    std::fs::create_dir_all(&dir).expect("directory");
    store.path = dir;

    let mut stale_invalid = NotifySettings::default();
    stale_invalid.down.after_minutes = 0;
    stale_invalid.trades.on = true;
    assert_eq!(
        store_settings(
            &mut store,
            9,
            stale_invalid,
            &[1],
            50,
            &jiff::tz::TimeZone::UTC,
            1,
        ),
        SaveResult::Refused(SaveFault::Stale)
    );
    assert_eq!(
        store_settings(
            &mut store,
            11,
            NotifySettings::default(),
            &[],
            50,
            &jiff::tz::TimeZone::UTC,
            4,
        ),
        SaveResult::Refused(SaveFault::Stale)
    );
    assert_eq!(store.file, seeded);
    assert!(!store.file.chats.contains_key(&11));
    assert_eq!(std::fs::read(&path).expect("bytes after stale"), bytes);

    store.path = path;
    let mut matched = NotifySettings::default();
    matched.trades.on = true;
    assert_eq!(
        store_settings(&mut store, 9, matched, &[], 80, &jiff::tz::TimeZone::UTC, 2),
        SaveResult::Saved
    );
    assert!(store.file.chats[&9].settings.trades.on);
    assert_eq!(store.file.chats[&9].revision, 3);
    assert_eq!(store.file.chats[&9].ledger.trades_enabled_utc, Some(80));

    assert_eq!(
        store_settings(
            &mut store,
            10,
            NotifySettings::default(),
            &[],
            81,
            &jiff::tz::TimeZone::UTC,
            0,
        ),
        SaveResult::Saved
    );
    assert_eq!(store.file.chats[&10].revision, 1);
    assert!(!store.file.chats.contains_key(&11));
}

/// Refusal text is the locale sentence, not the key. The guards are not nested: the locale lock
/// is not reentrant.
///
/// Mutation: return the key, or the English sentence in every locale. The page then shows
/// `telegram.mini_settings_err_cores` or English to a Russian chat. Oracle: the strings in
/// `locales/<lang>/telegram.<lang>.yml`, including the stale-revision sentence.
#[test]
fn save_fault_text_follows_the_chat_locale() {
    {
        let _locale = crate::test_locale::force("en");
        assert_eq!(
            save_fault_text(SaveFault::Cores),
            "Pick at least one core you can see"
        );
        assert_eq!(save_fault_text(SaveFault::Invalid), "Check the values");
        assert_eq!(
            save_fault_text(SaveFault::Stale),
            "Settings changed elsewhere — showing the latest"
        );
        assert_eq!(
            rust_i18n::t!("telegram.mini_settings_err_save").to_string(),
            "Could not save"
        );
    }
    {
        let _locale = crate::test_locale::force("ru");
        assert_eq!(
            save_fault_text(SaveFault::Cores),
            "Выберите хотя бы одно доступное ядро"
        );
        assert_eq!(save_fault_text(SaveFault::Invalid), "Проверьте значения");
        assert_eq!(
            save_fault_text(SaveFault::Stale),
            "Настройки изменены в другом окне — показаны актуальные"
        );
        assert_eq!(
            rust_i18n::t!("telegram.mini_settings_err_save").to_string(),
            "Не удалось сохранить"
        );
    }
    {
        let _locale = crate::test_locale::force("es");
        assert_eq!(
            save_fault_text(SaveFault::Cores),
            "Elige al menos un núcleo que puedas ver"
        );
        assert_eq!(save_fault_text(SaveFault::Invalid), "Revisa los valores");
        assert_eq!(
            save_fault_text(SaveFault::Stale),
            "Los ajustes cambiaron en otro lugar — se muestran los más recientes"
        );
        assert_eq!(
            rust_i18n::t!("telegram.mini_settings_err_save").to_string(),
            "No se pudo guardar"
        );
    }
}

/// An order's PnL text names its unit: dollars only for a USD-stable quote, nothing when unknown.
///
/// Mutation: always append "$". A BTC-quoted order's 0.00012345 BTC then reads as "+0.00$".
#[test]
fn pnl_text_carries_the_quote_unit() {
    assert_eq!(pnl_text(1.234, "USDT").as_deref(), Some("+1.23$"));
    assert_eq!(pnl_text(-2.5, "").as_deref(), Some("-2.50"));
    assert_eq!(
        pnl_text(0.00012345, "BTC").as_deref(),
        Some("+0.00012345 BTC")
    );
}

/// The unit and the conversion share one quote: the catalog's, else the name's, else USDC.
///
/// Mutation: leave an empty catalog quote unknown. Every Hyperliquid perp (`BTC`, `xyz:BIRD`, no
/// quote in the catalog) then prints a bare number and drops out of the dollar sums.
#[test]
fn order_quote_is_the_catalog_then_the_name_then_usdc() {
    assert_eq!(order_quote("BTC", "ETHBTC"), "BTC");
    assert_eq!(order_quote("", "BTCUSDT"), "USDT");
    assert_eq!(order_quote("", "BTC"), "USDC");
    assert_eq!(order_quote("", "xyz:BIRD"), "USDC");
}

/// Dollars: a stablecoin as is, a coin through its rate, nothing without a quote or a rate.
///
/// Mutation: return the quote-currency value when the rate is missing. A BTC PnL then joins the
/// dollar sum as if one BTC were one dollar.
#[test]
fn pnl_usd_converts_through_the_same_quote() {
    assert_eq!(pnl_usd(2.0, "USDT", |_| None), Some(2.0));
    assert_eq!(
        pnl_usd(0.001, "BTC", |q| (q == "BTC").then_some(60_000.0)),
        Some(60.0)
    );
    assert_eq!(pnl_usd(0.001, "BTC", |_| None), None);
    assert_eq!(pnl_usd(1.0, "", |_| Some(1.0)), None);
    assert_eq!(pnl_usd(1.0, "BTC", |_| Some(f64::INFINITY)), None);
}

/// The tone follows the printed text: a loss that rounds to zero is neutral.
#[test]
fn pnl_sign_follows_the_rounded_text() {
    assert_eq!(pnl_sign(-0.001, "USDT"), 0);
    assert_eq!(pnl_sign(-0.01, "USDT"), -1);
    assert_eq!(pnl_sign(0.00000002, "BTC"), 1);
}

/// A row from the settings window is refused on a stale revision or an unpaired chat, and taken
/// on the stored one — checked without writing.
#[test]
fn settings_window_rows_are_checked_before_any_write() {
    use moon_core::station_api::ChatNotifyRow;
    let mut telegram = moon_core::config::TelegramConfig::default();
    telegram.pair_chat(7);
    let mut file = moon_core::telegram::notify::NotifyFile::default();
    file.chats.insert(
        7,
        moon_core::telegram::notify::ChatNotify {
            revision: 3,
            ..Default::default()
        },
    );
    let row = |revision| {
        std::collections::BTreeMap::from([(
            7,
            ChatNotifyRow {
                settings: Default::default(),
                revision,
            },
        )])
    };
    assert!(super::settings::check_rows(&file, &telegram, &row(3)).is_ok());
    assert!(super::settings::check_rows(&file, &telegram, &row(2)).is_err());
    let unpaired = std::collections::BTreeMap::from([(9, ChatNotifyRow::default())]);
    assert!(super::settings::check_rows(&file, &telegram, &unpaired).is_err());
}

/// An automatic report that turns on records its current slot as done, so the first report
/// comes at the next slot; a re-save while it stays on, and another report turning on, leave it.
#[test]
fn store_settings_marks_the_current_slot_when_an_auto_report_turns_on() {
    use moon_core::telegram::notify::AutoReport;
    let at = |hour, minute| {
        jiff::tz::Offset::UTC
            .to_timestamp(jiff::civil::date(2026, 10, 3).at(hour, minute, 0, 0))
            .expect("utc instant")
            .as_second()
    };
    let root = NotifyTemp::new("auto-slot");
    let mut store = empty_store(root.path("notifications.json"));
    let mut rule = NotifySettings::default();
    rule.reports.set(AutoReport::Hourly, true);
    assert_eq!(
        save_known(&mut store, 1, rule.clone(), &[], at(14, 37)),
        SaveResult::Saved
    );
    let slots = store.file.chats[&1].ledger.reports;
    assert_eq!(slots.hourly.slot_utc, Some(at(14, 0)));
    assert_eq!(slots.today.slot_utc, None);
    rule.reports.set(AutoReport::Month, true);
    assert_eq!(
        save_known(&mut store, 1, rule.clone(), &[], at(16, 5)),
        SaveResult::Saved
    );
    let slots = store.file.chats[&1].ledger.reports;
    assert_eq!(slots.hourly.slot_utc, Some(at(14, 0)), "hourly stayed on");
    assert_eq!(slots.month.slot_utc, Some(at(0, 0)));
    // Off forgets the last message: a later run must not delete a report of this one.
    store
        .file
        .chats
        .get_mut(&1)
        .unwrap()
        .ledger
        .reports
        .month
        .message = Some(77);
    rule.reports.set(AutoReport::Month, false);
    assert_eq!(
        save_known(&mut store, 1, rule.clone(), &[], at(17, 0)),
        SaveResult::Saved
    );
    assert_eq!(store.file.chats[&1].ledger.reports.month.message, None);
}

/// The Mini App's save keeps the chat's automatic reports: the page never sends them.
#[test]
fn a_mini_app_save_keeps_the_stored_auto_reports() {
    use moon_core::telegram::notify::{AutoReport, ChatNotify};
    let mut file = NotifyFile::default();
    let mut stored = ChatNotify::default();
    stored.settings.reports.set(AutoReport::Today, true);
    file.chats.insert(5, stored);
    let mut from_page = NotifySettings::default();
    from_page.down.on = true;
    keep_stored_bot_fields(&file, 5, &mut from_page);
    assert!(from_page.down.on);
    assert!(from_page.reports.on(AutoReport::Today));
    let mut fresh = NotifySettings::default();
    fresh.reports.set(AutoReport::Hourly, true);
    keep_stored_bot_fields(&file, 6, &mut fresh);
    assert!(!fresh.reports.any(), "a chat with no row has none");
}

/// The page sends the dollar thresholds only: its save must not wipe the chat's per-currency
/// rows, which only the terminal edits.
#[test]
fn a_mini_app_save_keeps_the_per_currency_thresholds() {
    use moon_core::telegram::notify::{ChatNotify, QuoteThresholds};
    let row = QuoteThresholds {
        quote: "RUB".to_string(),
        profit_at_least: Some(100.0),
        ..QuoteThresholds::default()
    };
    let mut file = NotifyFile::default();
    let mut stored = ChatNotify::default();
    stored.settings.trades.by_quote = vec![row.clone()];
    file.chats.insert(5, stored);
    let mut from_page = NotifySettings::default();
    from_page.trades.profit_at_least_usd = Some(3.0);
    keep_stored_bot_fields(&file, 5, &mut from_page);
    assert_eq!(from_page.trades.by_quote, vec![row]);
    assert_eq!(from_page.trades.profit_at_least_usd, Some(3.0));
}

/// Dropping the unpublished-day rule would show «no tape» (or an error) for every trade closed
/// today whose daily file the venue has not published and the recorder did not record.
#[test]
fn chart_fresh_trade_without_tape_waits_for_the_archive() {
    use moon_core::telegram::web::dto::{ChartStateDto as State, TradeTicksDto};
    const DAY: i64 = 86_400_000;
    const LAG: i64 = 36 * 3_600_000;
    let now = 20_000 * DAY + 13 * 3_600_000;
    let mut dto = TradeTicksDto {
        open_ms: now - 400_000,
        close_ms: now - 360_000,
        ..Default::default()
    };
    super::charts::settle_trade(&mut dto, State::NoTape, None, None, Some(LAG), now);
    assert_eq!(dto.state, State::ArchivePending);
    // The next UTC midnight plus the venue's own publication lag, never midnight alone.
    assert_eq!(dto.retry_at_ms, Some(20_001 * DAY + LAG));
    assert_eq!(dto.retry_in_ms, None);
    // A venue that publishes no daily archive for the market can never fill it: «no tape».
    super::charts::settle_trade(&mut dto, State::NoTape, None, None, None, now);
    assert_eq!(dto.state, State::NoTape);
    // A day whose file is already out and still empty is a real «no tape».
    dto.close_ms = now - 3 * DAY;
    super::charts::settle_trade(&mut dto, State::NoTape, None, None, Some(LAG), now);
    assert_eq!(dto.state, State::NoTape);
}

/// Without the patience bound a replay queued behind the recorder's catch-up kept answering
/// «loading» until the page gave up with «the server did not answer».
#[test]
fn chart_queued_replay_becomes_catching_up_with_a_slow_retry() {
    use moon_core::telegram::web::dto::{ChartStateDto as State, TradeTicksDto};
    use std::time::Duration;
    let mut dto = TradeTicksDto::default();
    super::charts::settle_trade(
        &mut dto,
        State::Loading,
        None,
        Some(Duration::from_secs(2)),
        None,
        0,
    );
    assert_eq!((dto.state, dto.retry_in_ms), (State::Loading, Some(1500)));
    super::charts::settle_trade(
        &mut dto,
        State::Loading,
        None,
        Some(super::charts::LOADING_PATIENCE),
        None,
        0,
    );
    assert_eq!(
        (dto.state, dto.retry_in_ms),
        (State::CatchingUp, Some(10_000))
    );
    // A core not connected yet (no replay job) also retries slowly instead of erroring.
    super::charts::settle_trade(&mut dto, State::CatchingUp, None, None, None, 0);
    assert_eq!(
        (dto.state, dto.retry_in_ms),
        (State::CatchingUp, Some(10_000))
    );
}

/// A real transport failure must stay an error, so the page offers its retry button.
#[test]
fn chart_transport_failure_stays_an_error() {
    use moon_core::market::trade_replay::{TradeReplayFailure, TradeReplayOutcome};
    use moon_core::telegram::web::dto::{ChartStateDto as State, TradeTicksDto};
    let outcome = TradeReplayOutcome::Failed(TradeReplayFailure::Transient {
        diagnostic: "UNIT_01".into(),
    });
    let (state, retry_at) = super::charts::replay_state(Some(&outcome));
    let mut dto = TradeTicksDto {
        close_ms: 1000,
        ..Default::default()
    };
    super::charts::settle_trade(&mut dto, state, retry_at, None, Some(0), 2000);
    assert_eq!((dto.state, dto.retry_in_ms), (State::Error, None));
}

/// A live sheet that opens on a market the recorder already watched must start from every span
/// it holds, or the chart stays empty for the first seconds; a later delta must stay on the newest
/// span, or a hole behind the cursor would be filled in after the fact.
#[test]
fn recorder_start_seeds_the_first_read_and_follows_the_newest_span() {
    let covered = [(1_000, 2_000), (5_000, 9_000)];
    assert_eq!(super::charts::recorder_start(None, &covered, 500), 500);
    assert_eq!(
        super::charts::recorder_start(Some(6_000), &covered, 500),
        5_000
    );
    assert_eq!(
        super::charts::recorder_start(Some(6_000), &covered, 7_000),
        7_000
    );
    assert_eq!(super::charts::recorder_start(Some(6_000), &[], 500), 500);
}

/// Two station trades of one core both carry displayed id 0; keyed on that alone, the second
/// reused the first one's replay and showed another trade's ticks.
#[test]
fn station_trades_without_display_id_get_their_own_replay_job() {
    let trade = |new_rec_id| crate::report::MiniTrade {
        new_rec_id,
        report_uid: None,
        sell_reason: None,
        core_uid: 7,
        rec_id: 0,
        coin: "XALPHA".into(),
        core_name: "CORE_A".into(),
        is_short: false,
        profit_usdt: None,
        pct: None,
        buy_utc: Some(100),
        close_utc: 150,
        buy_utc_ms: Some(100_000),
        close_utc_ms: 150_000,
        buy_price: 1.0,
        sell_price: 1.0,
        quantity: 1.0,
        bought_quantity: None,
        entry_volume_rate: None,
        strategy_id: None,
        channel_name: String::new(),
    };
    assert_ne!(
        super::charts::job_key(&trade(901)),
        super::charts::job_key(&trade(902))
    );
}
/// Replacing notification settings must retain the chat's separately chosen report mode.
#[test]
fn notification_saves_preserve_the_chat_report_view() {
    use moon_core::config::telegram_menu::ReportView;
    use moon_core::telegram::notify::{ChatNotify, NotifyFile};
    let mut file = NotifyFile::default();
    file.chats.insert(
        42,
        ChatNotify {
            report_view: Some(ReportView::Groups),
            ..Default::default()
        },
    );
    super::settings::commit_settings(
        &mut file,
        42,
        Default::default(),
        100,
        &jiff::tz::TimeZone::UTC,
    );
    assert_eq!(file.chats[&42].report_view, Some(ReportView::Groups));
}

/// A stop belongs to a position: an order still waiting for its fill shows no stop level, a filled
/// one does — the terminal's chart draws the stop from the fill on (`go(filled, stop_loss)`).
///
/// Mutation: drop the fill gate. A strategy's pending buy then shows a stop line beside an entry
/// nobody holds, which is what the phone showed on Gate CENT.
#[test]
fn a_pending_order_shows_no_stop_level() {
    use moon_core::telegram::web::dto::LevelKindDto;
    let mut pending = resting_order(100.0, 110.0);
    pending.filled = false;
    pending.stop_loss = Some(95.0);
    let kinds = |row: &moon_core::feed::OrderRow| {
        super::charts::live_levels(row)
            .into_iter()
            .map(|level| level.kind)
            .collect::<Vec<_>>()
    };
    assert!(!kinds(&pending).contains(&LevelKindDto::Stop));
    let mut filled = pending.clone();
    filled.filled = true;
    assert!(kinds(&filled).contains(&LevelKindDto::Stop));
}

/// The live order sheet draws an entry held by a pending buy condition with the terminal's pending
/// pen, so `live_levels` names it `Buy`, and `Entry` once it has filled, at the same price either way.
///
/// Mutation: send `Entry` for a pending row again. The sheet then draws the pending order's entry
/// as a solid, filled line, where the terminal dashes it.
#[test]
fn a_pending_entry_is_the_buy_level_until_it_fills() {
    use moon_core::telegram::web::dto::LevelKindDto;
    let entry = |row: &moon_core::feed::OrderRow| {
        super::charts::live_levels(row)
            .into_iter()
            .find(|level| matches!(level.kind, LevelKindDto::Buy | LevelKindDto::Entry))
            .map(|level| (level.kind, level.price))
    };
    let mut row = resting_order(100.0, 110.0);
    row.pending = true;
    row.filled = false;
    assert_eq!(entry(&row), Some((LevelKindDto::Buy, 100.0)));
    row.pending = false;
    row.filled = true;
    row.fill_pct = 100.0;
    assert_eq!(entry(&row), Some((LevelKindDto::Entry, 100.0)));
    // A filled entry is never drawn as pending, even while the flag still lags behind.
    row.pending = true;
    assert_eq!(entry(&row), Some((LevelKindDto::Entry, 100.0)));
}

/// A plain limit buy — no buy condition, nothing filled — is drawn by the terminal in the unfilled
/// entry colour with a solid pen (`order_geometry`: the colour follows `fill_pct <= 0`, the dash
/// follows `pending`), so it is neither the filled `Entry` nor the dashed `Buy`; it is
/// `BuyPlaced`, until any part of it fills. On a coin chart the owner may move it as the `buy`
/// line, as the terminal drags an unfilled entry through `move_order`.
///
/// Mutation: fold the unfilled plain entry back into `Entry`. The phone then draws a resting limit
/// order in the colour of a position already held. Or key it on `pending` alone: it comes out
/// dashed, as if it waited on a condition.
#[test]
fn a_plain_unfilled_limit_is_the_placed_buy_level_until_it_fills() {
    use moon_core::telegram::web::dto::LevelKindDto;
    let entry = |row: &moon_core::feed::OrderRow| {
        super::charts::live_levels(row)
            .into_iter()
            .find(|level| {
                matches!(
                    level.kind,
                    LevelKindDto::Buy | LevelKindDto::BuyPlaced | LevelKindDto::Entry
                )
            })
            .map(|level| (level.kind, level.price))
    };
    let mut row = resting_order(100.0, 110.0);
    row.pending = false;
    row.filled = false;
    row.fill_pct = 0.0;
    assert_eq!(entry(&row), Some((LevelKindDto::BuyPlaced, 100.0)));
    // A first partial fill holds part of the position: the entry is history from then on.
    row.filled = true;
    row.fill_pct = 30.0;
    assert_eq!(entry(&row), Some((LevelKindDto::Entry, 100.0)));
    // The owner's coin chart offers the placed entry for dragging, as a `buy` line.
    row.filled = false;
    row.fill_pct = 0.0;
    let source =
        moon_core::market::MarketDataSource::new(moon_core::market::MarketStore::shared(0.0));
    let mut dto = moon_core::telegram::web::dto::CoinTicksDto::default();
    let owner = super::charts::LineControl {
        manage: true,
        online: true,
    };
    let order = super::charts::CoinOrder::new(&row);
    super::charts::coin_overlays(&source, 1, "CORE_A", &order, 110.0, owner, &mut dto);
    assert_eq!(
        dto.levels
            .iter()
            .map(|level| (level.kind, level.pending, level.movable))
            .collect::<Vec<_>>(),
        vec![(LevelKindDto::BuyPlaced, false, true)]
    );
}

/// A liquidation print names the POSITION it closed: a sell liquidation order closes a long, a
/// buy one a short; its price and quantity are the print's own `f32` as shortest decimals.
#[test]
fn a_liquidation_names_the_position_it_closed() {
    use moon_core::feed::{Side, Tick};
    let print = |side| Tick {
        time_ms: 1_700_000_000_123.0,
        price: 0.002481,
        qty: 1234.5,
        side,
    };
    let long = super::charts::liquidation_dto(&print(Side::Sell));
    assert_eq!(
        (long.t_ms, long.price.as_str(), long.qty, long.side),
        (1_700_000_000_123, "0.002481", 1234.5, "long")
    );
    assert_eq!(
        super::charts::liquidation_dto(&print(Side::Buy)).side,
        "short"
    );
}

/// End to end over a running session and a synthetic core: the market a chart holds gets its
/// order book into the chart's read, best first and at most `BOOK_DEPTH` a side, and once the
/// hold is released the store lets the market go after its linger and the chart's read has no
/// book.
///
/// The hold here is the one the terminal host's lease turns into (`Backend::lease_mini_chart`:
/// the pair in both open-market lists of `SessionManager::set_open`); the station's recorder
/// path needs a real core's donor and is not driven here.
/// `cargo test -p moon-tg chart_book_live -- --ignored --nocapture`.
#[test]
#[ignore = "drives a synthetic core"]
fn chart_book_live_over_a_synthetic_core() {
    use std::time::{Duration, Instant};

    use crate::mini_app::tests::scale::ScaleHost;

    let server = moon_core::config::ServerConfig {
        id: 1,
        uid: 1,
        name: "Synthetic 1".into(),
        active: true,
        feed: Default::default(),
        key: moon_core::config::Secret::new(""),
        replacement_key: None,
        endpoint_override: String::new(),
        endpoint_to_station: false,
        group: "Synthetic".into(),
        market: "SYNTH0".into(),
        color: [0, 0, 0],
        synthetic: true,
        chart_bundle: String::new(),
        default_alert_strategy: 0,
        own_trade_config: false,
        strat_slots: None,
        manual_strategy: None,
        trade: None,
        transport: None,
        workspace_membership: Default::default(),
        total_mode: Default::default(),
    };
    let (wake, wakes) = moon_core::feed::feed_wake_pair();
    let mut host = ScaleHost::with_servers(vec![server], Some(wake));
    let market = "SYNTH0".to_string();
    let held = vec![(1, market.clone())];
    let source = host.session.market_source();
    assert!(
        super::charts::chart_book(&source, 1, &market).is_none(),
        "no book before the market is held"
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    let book = loop {
        host.session.set_open(&held, &held);
        host.session.drain();
        if let Some(book) = super::charts::chart_book(&source, 1, &market) {
            break book;
        }
        assert!(
            Instant::now() < deadline,
            "no book while the market is held"
        );
        let _ = wakes.recv();
        wakes.clear();
    };
    println!(
        "[live] held book: {} bids, {} asks, best bid {:?}, best ask {:?}, at_ms {}",
        book.bids.len(),
        book.asks.len(),
        book.bids.first(),
        book.asks.first(),
        book.at_ms
    );
    let depth = moon_core::telegram::web::dto::BOOK_DEPTH;
    assert!(book.bids.len() <= depth && book.asks.len() <= depth);
    assert!(!book.bids.is_empty() && !book.asks.is_empty());
    let price = |level: &(String, f64)| level.0.parse::<f64>().expect("a decimal price");
    assert!(
        price(&book.bids[0]) < price(&book.asks[0]),
        "best bid under best ask"
    );
    assert!(book.bids.windows(2).all(|w| price(&w[0]) > price(&w[1])));
    assert!(book.asks.windows(2).all(|w| price(&w[0]) < price(&w[1])));

    // Released: past the five-second linger the market leaves the store, and the read with it.
    let released = Instant::now();
    let deadline = released + Duration::from_secs(20);
    while super::charts::chart_book(&source, 1, &market).is_some() {
        assert!(Instant::now() < deadline, "the book outlived the hold");
        host.session.set_open(&[], &[]);
        host.session.drain();
        let _ = wakes.recv();
        wakes.clear();
    }
    println!(
        "[live] released: no book after {} ms",
        released.elapsed().as_millis()
    );
}

/// The exit follows the terminal's chart: its level is the exit order's own price (the Sell line,
/// `g(filled, sell_price)`) once the entry has filled, whatever trailing does — for the level, the
/// position card and the live take distance alike — and it is movable, as `/api/chart/move`
/// takes it. Trailing's target is a separate mark, drawn only while trailing is on, never movable.
///
/// Mutation: draw the exit from `take_profit` again, or gate it on trailing. A normal position
/// then shows no exit at all, or a line that is not the price a drag moves.
#[test]
fn the_exit_level_is_the_exit_orders_price() {
    use moon_core::telegram::web::dto::{LevelKindDto, OrderLineDto};
    let level = |row: &moon_core::feed::OrderRow, kind| {
        super::charts::live_levels(row)
            .into_iter()
            .find(|level| level.kind == kind)
            .map(|level| level.price)
    };
    let mut row = resting_order(100.0, 110.0);
    row.sell_price = 103.0;
    row.take_profit = Some(105.0);
    row.ts_on = true;
    row.filled = false;
    assert_eq!(
        level(&row, LevelKindDto::Take),
        None,
        "a pending entry has no exit"
    );
    assert_eq!(level(&row, LevelKindDto::TrailTake), None);
    row.filled = true;
    row.ts_on = false;
    assert_eq!(
        level(&row, LevelKindDto::Take),
        Some(103.0),
        "the exit order's price"
    );
    assert_eq!(
        level(&row, LevelKindDto::TrailTake),
        None,
        "trailing off: no target"
    );
    row.ts_on = true;
    assert_eq!(level(&row, LevelKindDto::Take), Some(103.0));
    assert_eq!(level(&row, LevelKindDto::TrailTake), Some(105.0));
    // The drawn exit is the one the move route takes.
    assert!(crate::control::line_open(
        row.filled,
        row.fill_pct,
        super::charts::drawn_stop(&row).is_some(),
        OrderLineDto::Take
    ));
}
