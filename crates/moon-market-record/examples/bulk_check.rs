//! Hold the bulk reader against the live exchanges. Reads the network, writes nothing.
//!
//! ```text
//! bulk_check plan    <code> <from> <to> <market>...            pieces, gaps and weight
//! bulk_check candles <code> <from> <to> <contract> <market>... trades against the exchange's 5m candles
//! bulk_check hours   ...                                      the same by the hour: Gate keeps no 5m candle past a month
//! bulk_check pages   <code> <from> <minutes> <market>...       trades against the exchange's own requests
//! bulk_check speed   <code> <from> <to> <streams> <market>...  a reading of several markets at once
//! ```
//!
//! `code` is the exchange as the stores number it (4 is Binance futures), dates are UTC days or
//! moments, `to` is not included. `contract` is the worth of one: `1` where quantities are coins,
//! `0.01` for so many coins, `10usd` for so many dollars.

use std::collections::BTreeMap;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use moon_market_record::candles::aggregate_trades;
use moon_market_record::fetch::bulk::{Bulk, Event, Plan, reach};
use moon_market_record::fetch::venue_caps::{TickValue, bybit_category, kline_route, trade_route};
use moon_market_record::fetch::{gate, rest};
use moon_market_record::store::tiles::TileSource;
use moon_market_record::units::to_coins;
use moon_market_record::venue::{Brand, MarketKind, Venue, venue};
use moon_tape_model::tape::{Side, Tick};

fn moment(text: &str) -> Result<i64> {
    let whole = match text.contains('T') {
        true => format!("{text}Z"),
        false => format!("{text}T00:00:00Z"),
    };
    Ok(whole.parse::<jiff::Timestamp>()?.as_millisecond())
}

fn clock(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms).map_or_else(|_| ms.to_string(), |at| at.to_string())
}

fn worth(text: &str) -> Result<TickValue> {
    Ok(match text.strip_suffix("usd") {
        Some(usd) => TickValue::InverseContracts {
            usd_per_contract: usd.parse()?,
        },
        None => match text.parse::<f64>()? {
            1.0 => TickValue::Base,
            coins => TickValue::LinearContracts {
                coins_per_contract: coins,
                step: 0.0,
            },
        },
    })
}

/// What a reading brought, and that it was told in order.
#[derive(Default)]
struct Read {
    trades: u64,
    parts: u64,
    largest: usize,
    gaps: Vec<String>,
}

fn read(
    bulk: &Bulk,
    plan: &Plan,
    received: &Arc<AtomicU64>,
    mut take: impl FnMut(&[Tick]),
) -> Result<Read> {
    let temp = std::env::temp_dir();
    let (mut told, mut last) = (Read::default(), i64::MIN);
    let stop = AtomicBool::new(false);
    bulk.read(plan, &temp, received, &stop, &mut |event| {
        match event {
            Event::Prints { ticks, through_ms } => {
                for tick in ticks {
                    let ms = tick.time_ms as i64;
                    assert!(ms >= last && ms <= through_ms, "out of order at {ms}");
                    last = ms;
                }
                last = through_ms + 1;
                told.trades += ticks.len() as u64;
                told.parts += 1;
                told.largest = told.largest.max(ticks.len());
                take(ticks);
            }
            Event::Gap(gap) => {
                last = gap.to_ms + 1;
                told.gaps.push(format!(
                    "{} .. {}: {:?}",
                    clock(gap.from_ms),
                    clock(gap.to_ms),
                    gap.cause
                ));
            }
        }
        ControlFlow::Continue(())
    })?;
    Ok(told)
}

fn plans(bulk: &Bulk, venue: Venue, from: i64, to: i64, markets: &[String]) -> Result<Vec<Plan>> {
    let now = moon_market_record::clock::now_unix_ms_i64();
    let stop = AtomicBool::new(false);
    let started = Instant::now();
    let plans = bulk.plan_many(venue, markets, from, to - 1, now, &stop);
    let plans = plans.into_iter().collect::<Result<Vec<_>, _>>()?;
    println!(
        "{} plan(s) in {:.1} s",
        plans.len(),
        started.elapsed().as_secs_f64()
    );
    Ok(plans)
}

fn candles(
    venue: Venue,
    minutes: u32,
    market: &str,
    from: i64,
    to: i64,
) -> Result<BTreeMap<i64, [f64; 3]>> {
    let route = kline_route(venue).context("no candles")?;
    let (agent, gate) = (rest::agent(), gate::shared());
    let mut out = BTreeMap::new();
    let bar_ms = i64::from(minutes) * 60_000;
    let step = route.max_rows() as i64 * bar_ms;
    let mut at = from;
    while at < to {
        let end = (at + step).min(to) - 1;
        gate.pace_weighted(route.host(), route.page_interval(), route.request_weight());
        let category = bybit_category(venue, market);
        let rows = rest::fetch_klines(
            &agent,
            route,
            minutes,
            market,
            category,
            at,
            end,
            route.max_rows(),
        )?;
        for row in rows {
            // Gate's futures candles come with their turnover alone.
            let sum = match (venue.brand, venue.kind) {
                (Brand::Gate, MarketKind::Futures) => row.quote_volume,
                _ => row.volume,
            };
            let bar = [row.high.into(), row.low.into(), sum.into()];
            // Bitget answers with the candle before as well.
            if row.t_open_ms as i64 >= from {
                out.insert(row.t_open_ms as i64, bar);
            }
        }
        at = end + 1;
    }
    Ok(out)
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [what, code, from, to, rest @ ..] = &args[..] else {
        bail!("see the head of the file");
    };
    let venue = venue(code.parse()?).context("no such exchange")?;
    let (bulk, received) = (Bulk::new(), Arc::new(AtomicU64::new(0)));
    let from = moment(from)?;
    match what.as_str() {
        "plan" => {
            let now = moon_market_record::clock::now_unix_ms_i64();
            println!("{:?}", reach(venue, rest.first().map(String::as_str), now));
            let mut sum = 0;
            for plan in plans(&bulk, venue, from, moment(to)?, rest)? {
                sum += plan.weight().bytes;
                println!("{}: {:?}", plan.market, plan.weight());
                if rest.len() > 3 {
                    plan.gaps().for_each(|gap| println!("  {gap:?}"));
                    continue;
                }
                for piece in &plan.pieces {
                    let (from, to) = (clock(piece.from_ms), clock(piece.to_ms));
                    println!("  {from} .. {to}  {:?}", piece.source);
                }
            }
            println!("{:.1} MB in all", sum as f64 / 1e6);
        }
        "candles" | "hours" => {
            let minutes = if what == "hours" { 60 } else { 5 };
            let bar_ms = i64::from(minutes) * 60_000;
            let (value, to) = (worth(&rest[0])?, moment(to)?);
            let opens_at_close = venue.brand == Brand::Bybit;
            let turnover = (venue.brand, venue.kind) == (Brand::Gate, MarketKind::Futures);
            for plan in plans(&bulk, venue, from, to, &rest[1..])? {
                let mut own = BTreeMap::<i64, [f64; 4]>::new();
                let mut bars = Vec::new();
                let told = read(&bulk, &plan, &received, |ticks| {
                    let mut ticks = ticks.to_vec();
                    to_coins(&mut ticks, TileSource::Venue, value);
                    aggregate_trades(&ticks, bar_ms, &mut bars);
                    for bar in &bars {
                        let of =
                            (own.entry(bar.t_open_ms as i64)).or_insert([0.0, f64::MAX, 0.0, 0.0]);
                        of[0] = of[0].max(bar.high.into());
                        of[1] = of[1].min(bar.low.into());
                        of[3] = bar.close.into();
                        of[2] += f64::from(match turnover {
                            true => bar.quote_volume,
                            false => bar.volume,
                        });
                    }
                })?;
                let theirs = candles(venue, minutes, &plan.market, from, to)?;
                let (mut off, mut worst, mut edges, mut traded) = (0, 0.0f64, 0, 0);
                let (mut sum, mut sum_own) = (0.0, 0.0);
                for (at, bar) in &theirs {
                    let none = [0.0, f64::MAX, 0.0, 0.0];
                    let mut mine = own.get(at).copied().unwrap_or(none);
                    // Bybit opens a candle at the close of the one before.
                    if let Some(before) = own.get(&(at - bar_ms)).filter(|_| opens_at_close) {
                        mine[0] = mine[0].max(before[3]);
                        mine[1] = mine[1].min(before[3]);
                    }
                    sum += bar[2];
                    sum_own += mine[2];
                    if bar[2] == 0.0 {
                        off += usize::from(mine[2] > 0.0);
                        continue;
                    }
                    traded += 1;
                    let by = (mine[2] / bar[2] - 1.0).abs();
                    worst = worst.max(by);
                    off += usize::from(by > 1e-3);
                    if by > 1e-3 && off <= 3 {
                        println!("  {} ours {} theirs {}", clock(*at), mine[2], bar[2]);
                    }
                    let near = |a: f64, b: f64| (a / b - 1.0).abs() < 1e-6;
                    edges += usize::from(!near(mine[0], bar[0]) || !near(mine[1], bar[1]));
                }
                println!(
                    "{}: {} trades in {} parts of up to {}; {} candles, {traded} with trades; volume ours {sum_own:.6e} theirs {sum:.6e} ({:+.5} %); candles off by over 0.1 %: {off}, the worst by {:.4} %; high or low differs in {edges}",
                    plan.market,
                    told.trades,
                    told.parts,
                    told.largest,
                    theirs.len(),
                    (sum_own / sum - 1.0) * 100.0,
                    worst * 100.0
                );
                told.gaps.iter().for_each(|gap| println!("  {gap}"));
            }
        }
        "pages" => {
            let to = from + to.parse::<i64>()? * 60_000;
            let route = trade_route(venue).context("no requests for trades")?;
            for plan in plans(&bulk, venue, from, to, rest)? {
                let mut ours = Vec::new();
                read(&bulk, &plan, &received, |ticks| {
                    ours.extend_from_slice(ticks)
                })?;
                let mut asked = plan.clone();
                asked.pieces.truncate(1);
                asked.pieces[0].to_ms = to - 1;
                asked.pieces[0].source = moon_market_record::fetch::bulk::Source::Pages(route);
                let mut theirs = Vec::new();
                let told = read(&bulk, &asked, &received, |ticks| {
                    theirs.extend_from_slice(ticks)
                })?;
                let key = |tick: &Tick| {
                    let side = tick.side == Side::Sell;
                    (
                        tick.time_ms as i64,
                        tick.price.to_bits(),
                        tick.qty.to_bits(),
                        side,
                    )
                };
                let (mut a, mut b): (Vec<_>, Vec<_>) = (
                    ours.iter().map(key).collect(),
                    theirs.iter().map(key).collect(),
                );
                let same_order = a == b;
                a.sort_unstable();
                b.sort_unstable();
                println!(
                    "{}: file {} trades, requests {}, the same trades: {}, in the same order: {same_order} {:?}",
                    plan.market,
                    a.len(),
                    b.len(),
                    a == b,
                    told.gaps
                );
            }
        }
        "speed" => {
            let streams: usize = rest[0].parse()?;
            let plans = plans(&bulk, venue, from, moment(to)?, &rest[1..])?;
            let (next, trades) = (AtomicU64::new(0), AtomicU64::new(0));
            let started = Instant::now();
            std::thread::scope(|scope| {
                for _ in 0..streams {
                    scope.spawn(|| {
                        while let Some(plan) =
                            plans.get(next.fetch_add(1, Ordering::Relaxed) as usize)
                        {
                            match read(&bulk, plan, &received, |_| {}) {
                                Ok(told) => {
                                    trades.fetch_add(told.trades, Ordering::Relaxed);
                                    told.gaps.iter().for_each(|gap| println!("  {gap}"));
                                }
                                Err(error) => println!("  {}: {error:#}", plan.market),
                            }
                        }
                    });
                }
            });
            let (bytes, time) = (received.load(Ordering::Relaxed), started.elapsed());
            println!(
                "{streams} stream(s): {:.0} MB of {:.0}, {} trades in {:.1} s, {:.1} MB/s",
                bytes as f64 / 1e6,
                plans.iter().map(|plan| plan.weight().bytes).sum::<u64>() as f64 / 1e6,
                trades.load(Ordering::Relaxed),
                time.as_secs_f64(),
                bytes as f64 / 1e6 / time.as_secs_f64()
            );
        }
        _ => bail!("see the head of the file"),
    }
    Ok(())
}
