//! The scale on a terminal's own stores: `MOON_FILES_ROOT` is a copied `data` folder, written to.

use super::*;
use crate::kline::cache::KlineCache;
use crate::store::trade::TradeCache;

#[test]
#[ignore = "needs MOON_FILES_ROOT"]
fn gaps_of_real_tapes() {
    let root = std::path::PathBuf::from(std::env::var_os("MOON_FILES_ROOT").unwrap());
    let stores = Stores {
        trades: TradeCache::open(root.join("trades.sqlite")).unwrap(),
        klines: KlineCache::open(root.join("klines.sqlite")),
        prices: None,
    };
    let empty = tempfile::tempdir().unwrap();
    let candles = Stores {
        trades: TradeCache::open(empty.path().join("trades.sqlite")).unwrap(),
        ..stores.clone()
    };
    let held = stores.trades.coverage().unwrap().unwrap();
    let mut by_exchange: HashMap<&str, Vec<(&str, (i64, i64))>> = HashMap::new();
    for ((exchange, market), covered) in &held {
        for &span in covered.spans() {
            // The last two weeks: the candles are there.
            if span.1 - span.0 > 6 * MINUTE && span.0 > 1_796_900_000_000 {
                by_exchange
                    .entry(exchange)
                    .or_default()
                    .push((market, span));
            }
        }
    }
    for (exchange, mut spans) in by_exchange {
        spans.sort();
        let step = (spans.len() / 60).max(1);
        let (mut agree, mut unknown, mut differ, mut told) = (0, 0, Vec::new(), 0);
        let (mut right, mut wrong) = (Vec::new(), Vec::new());
        let started = std::time::Instant::now();
        let mut count = 0;
        for &(market, span) in spans.iter().step_by(step) {
            count += 1;
            let mut ticks = Vec::new();
            for span in stores
                .trades
                .read_waiting(exchange, market, span.0, span.1)
                .unwrap()
            {
                ticks.extend(span.ticks);
            }
            let file = Prices::of(&ticks, &Coverage::one(span));
            // The candles alone: the tape itself would agree with itself.
            let known = Known::read(&candles, exchange, market, span, 0).unwrap();
            let said = known.hold(&file, 0);
            match judge(&file, &known, 0) {
                Check::Agrees => agree += 1,
                Check::NotChecked => unknown += 1,
                Check::Differs(better) => differ.push((market, span.0, ticks.len(), said, better)),
            }
            right.extend(said.gap);
            let others = (-28..=28).filter(|&step| step != 0);
            let nearest = others.filter_map(|step| known.hold(&file, step * 30).gap);
            wrong.extend(
                nearest
                    .min_by(f64::total_cmp)
                    .filter(|_| said.gap.is_some()),
            );
            let hour_off = judge(&file, &known, 60);
            told += usize::from(hour_off == Check::Differs(Some(Better::Clock(0))));
            if hour_off == Check::Agrees {
                println!(
                    "  an hour off passes: {} {}",
                    market.escape_debug(),
                    ticks.len()
                );
            }
        }
        right.sort_by(f64::total_cmp);
        wrong.sort_by(f64::total_cmp);
        let at = |gaps: &[f64], share: usize| gaps.get(gaps.len() * share / 100).copied();
        println!(
            "{exchange}: {count} tapes, {agree} agree, {unknown} not checked, {} differ, an hour off told {told}; gap right 50/90/99 {:?} {:?} {:?}, nearest wrong 1/10/50 {:?} {:?} {:?}; {:?} each",
            differ.len(),
            at(&right, 50),
            at(&right, 90),
            at(&right, 99),
            at(&wrong, 1),
            at(&wrong, 10),
            at(&wrong, 50),
            started.elapsed() / count,
        );
        for (market, from, prints, said, better) in differ {
            println!(
                "  {} {from} {prints} prints {said:?} -> {better:?}",
                market.escape_debug()
            );
        }
    }
}
