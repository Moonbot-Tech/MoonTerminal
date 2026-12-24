use std::time::{Duration, Instant};

use super::*;
use crate::market::trade_replay::trade_cache::TradeCache;
use moon_market_record::store::tiles::TileSource;
use moon_tape_model::coverage::Coverage;

fn key(exchange: &str, market: &str) -> (String, String) {
    (exchange.into(), market.into())
}

/// The prints on disk and the collections count together; no file is no prints, and one that is
/// not a store of prints is an error and not "none".
///
/// Breakage: a first start that never prunes, or a damaged file read as an empty one, which would
/// give up the candles of every tape in it.
#[test]
fn the_stretches_are_the_prints_and_the_collections() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trades.sqlite");
    let saved = || KeepMap::from([(key("4:00000000", "SAVED"), Coverage::one((5, 9)))]);
    assert_eq!(tape_stretches(&path, saved()).unwrap(), saved());
    assert!(!path.exists(), "a look creates nothing");

    let cache = TradeCache::open_with_ceiling(path.clone(), || None).unwrap();
    cache.insert("4:00000000", "HELD", 10, 20, Vec::new(), TileSource::Venue);
    cache.insert("4:00000000", "SAVED", 8, 12, Vec::new(), TileSource::Venue);
    cache.sync(Duration::from_secs(10)).unwrap();
    let both = KeepMap::from([
        (key("4:00000000", "HELD"), Coverage::one((10, 20))),
        (key("4:00000000", "SAVED"), Coverage::one((5, 12))),
    ]);
    assert_eq!(tape_stretches(&path, saved()).unwrap(), both);

    let broken = dir.path().join("broken.sqlite");
    std::fs::write(
        &broken,
        b"not a database, and long enough to be looked at as one",
    )
    .unwrap();
    assert!(tape_stretches(&broken, saved()).is_err());
}

/// BTC's market by the spelling of every venue in a real cache, and the coins that only hold its
/// name.
#[test]
fn btc_is_told_by_the_name_of_its_market() {
    for market in [
        "BTCUSDT",
        "BTCUSDC",
        "BTC",
        "BTC-USDT-SWAP",
        "BTC_USDT",
        "BTCPERP",
        "BTCUSD_PERP",
        "@142",
    ] {
        assert!(is_btc(market), "{market}");
    }
    for market in ["WBTCUSDT", "ETHBTC", "PUMPBTCUSDT", "@14", "@1421"] {
        assert!(!is_btc(market), "{market}");
    }
}

/// Rows and bytes of the kinds a run reads, by kind.
fn stock(path: &Path) -> Vec<(u32, i64, i64)> {
    let conn = rusqlite::Connection::open(path).unwrap();
    let mut rows = conn
        .prepare(
            "SELECT kind, COUNT(*), SUM(LENGTH(rows)) FROM chunks_v2
             WHERE kind IN (1, 5, 1000005) GROUP BY kind",
        )
        .unwrap();
    rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// What the prune costs and keeps on a real root, some days from now, and that a run over a stored
/// tape is told of the same market before it and after.
///
/// `MOON_KEEP_DATA_DIR` is a COPY of a data root (the caches are rewritten), `MOON_KEEP_DAYS` how
/// far ahead the clock stands (15), `MOON_KEEP_SAMPLE` how many tapes are compared (1500).
#[test]
#[ignore = "needs a copied data root in MOON_KEEP_DATA_DIR; it rewrites the copy"]
fn real_data_tapes_keep_their_candles() {
    use crate::config::paths;
    use crate::market::kline_cache::KlineCache;
    use moon_backtest::tuner::History;
    use moon_market_record::clock;

    let number = |name: &str, or: i64| {
        std::env::var(name).map_or(or, |value| value.parse().expect("a number"))
    };
    let root = std::env::var_os("MOON_KEEP_DATA_DIR").expect("MOON_KEEP_DATA_DIR");
    assert!(paths::set_data_dir_override(root.into()));
    let path = paths::klines_db_path();
    let old_rule = path.with_extension("old-rule.sqlite");
    let days = number("MOON_KEEP_DAYS", 15) as u64;
    let later = clock::now() + Duration::from_secs(days * 86_400);

    let started = Instant::now();
    let tapes = (TAPES_HELD.stretches)().expect("the stretches");
    eprintln!("stretches read in {:?}", started.elapsed());
    let mut tapes: Vec<_> = tapes
        .iter()
        .flat_map(|(key, held)| held.spans().iter().map(move |&span| (key, span)))
        .collect();
    tapes.sort();
    let step = (tapes.len() / number("MOON_KEEP_SAMPLE", 1_500) as usize).max(1);
    eprintln!("{} tapes, every {step}th compared", tapes.len());

    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    // The markets a core would name, not everything `is_btc` keeps for them.
    let btc: std::collections::HashMap<String, String> = conn
        .prepare(
            "SELECT DISTINCT exchange, market FROM chunks_v2 WHERE market IN ('BTCUSDT', 'BTCUSDC',
             'BTC_USDT', 'BTC-USDT-SWAP', 'BTCUSD_PERP', 'BTC', '@142')",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .flatten()
        .collect();
    eprintln!("BTC: {btc:?}");
    drop(conn);
    std::fs::copy(&path, &old_rule).unwrap();

    let read = |cache: &KlineCache| -> Vec<History> {
        (tapes.iter().step_by(step))
            .map(|((exchange, market), span)| {
                let btc = btc.get(exchange).map(String::as_str);
                History::read(cache, exchange, market, btc, *span).expect("the cache answers")
            })
            .collect()
    };
    let close = |cache: KlineCache| cache.close_fixture(Duration::from_secs(60)).unwrap();
    // The first read waits for the prune, so it times one.
    let pruned = |cache: &KlineCache, name: &str| {
        let started = Instant::now();
        cache.read_range("-", "-", 5, 0, 0);
        eprintln!("{name}: {:?}", started.elapsed());
    };
    let cache = KlineCache::open_beside(path.clone(), TAPES_HELD).unwrap();
    pruned(&cache, "today, new rule");
    let before = read(&cache);
    close(cache);
    eprintln!("today: {:?}", stock(&path));

    let _later = clock::freeze_clock(Some(later));
    let cache = KlineCache::open(old_rule.clone()).unwrap();
    pruned(&cache, "later, old rule");
    let lost = read(&cache);
    close(cache);
    eprintln!("later, old rule: {:?}", stock(&old_rule));
    let cache = KlineCache::open_beside(path.clone(), TAPES_HELD).unwrap();
    pruned(&cache, "later, new rule");
    let after = read(&cache);
    close(cache);
    eprintln!("later, new rule: {:?}", stock(&path));
    let cache = KlineCache::open_beside(path.clone(), TAPES_HELD).unwrap();
    pruned(&cache, "later, new rule, nothing left to drop");
    close(cache);

    let told = |all: &[History]| all.iter().filter(|h| !h.coin.is_empty()).count();
    eprintln!(
        "{} compared; with candles before {}, after by the old rule {}, by the new {}",
        before.len(),
        told(&before),
        told(&lost),
        told(&after)
    );
    assert!(before == after, "a tape lost candles");
}
