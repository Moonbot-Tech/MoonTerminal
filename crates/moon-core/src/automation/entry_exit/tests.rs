use moon_tape_model::ticks::fixtures;

use super::*;
use crate::feed::types::Side;
use crate::market::trade_replay::TileSource;
use crate::market::trade_replay::trade_cache::TradeCache;

const EXCHANGE: &str = "4:00000000";
const MARKET: &str = "ACEUSDT";

/// The buy of the trade: far enough from zero for a tape before it, and long ago, so nobody keeps
/// more of its tape than the file.
const BUY_MS: i64 = 1_700_000_000_000;

/// A MoonShot bought at 99 and sold ten seconds later at its take of 100.
fn trade() -> Deal {
    Deal {
        buy_ms: BUY_MS,
        close_ms: BUY_MS + 10_000,
        ..fixtures::deal()
    }
}

/// The trade with its entry order placed long before the fill. On a tape that starts after that the
/// entry is taken from the report, and the model answers for the exit alone.
fn waited() -> Deal {
    Deal {
        buy_set_ms: Some(BUY_MS - 200_000),
        ..trade()
    }
}

/// A tape file that holds the trade's market between two moments counted from the buy.
fn recorded(from_ms: i64, to_ms: i64) -> (tempfile::TempDir, TapeFile) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tape.sqlite");
    let cache = TradeCache::open_with_ceiling(path.clone(), || None).unwrap();
    let prints = (from_ms..=to_ms)
        .step_by(500)
        .map(|at| Tick {
            time_ms: (BUY_MS + at) as f64,
            price: match at {
                0 => 99.0,
                10_000.. => 100.0,
                _ => 99.5,
            },
            qty: 2.0,
            side: if at == 0 { Side::Sell } else { Side::Buy },
        })
        .collect();
    let span = (BUY_MS + from_ms, BUY_MS + to_ms);
    cache.insert(EXCHANGE, MARKET, span.0, span.1, prints, TileSource::Venue);
    // The answer comes after everything queued before it.
    let read = cache.read_waiting(EXCHANGE, MARKET, span.0, span.1);
    assert!(read.is_some());
    let file = TapeFile::open(&path).unwrap();
    (dir, file)
}

/// What becomes of the trade on a tape, in a search of the entry or of the exit alone.
fn judged(
    trade: Deal,
    tape: Option<&TapeFile>,
    market: Option<&str>,
    moves_entry: bool,
    refused: &[DealKey],
) -> Result<PreparedDeal, String> {
    let scope = Scope::unconnected(7, EXCHANGE, None);
    let values = HashMap::from([
        ("SellPrice".to_owned(), "1.0101".to_owned()),
        ("MShotPrice".to_owned(), "1".to_owned()),
        ("MShotPriceMin".to_owned(), "0.5".to_owned()),
        ("MShotSellAtLastPrice".to_owned(), "NO".to_owned()),
        ("UseStopLoss".to_owned(), "NO".to_owned()),
    ]);
    let defaults = HashMap::new();
    let rules = Rules {
        model: ModelSettings::default(),
        min_tail_s: 60,
        refused: Arc::new(refused.iter().copied().collect()),
        max_prints: 1_000,
    };
    let wanted = Wanted {
        strategy: 42,
        period: (0, i64::MAX),
        percent: false,
        include_emulator: false,
        fields: &[],
        own: Arc::new(values.clone()),
        defaults: &defaults,
    };
    let judging = Judging {
        scope: &scope,
        klines: None,
        rules: &rules,
        wanted: &wanted,
        tapes: tape,
        clocks: Clocks::default(),
        now_ms: BUY_MS + 3_600_000,
        entry_owed: moves_entry,
        keeps_fact_stop: true,
    };
    let (lines, mut repeated) = (replay::ArchivedLines::default(), Repeated::default());
    let judged = judging.judge(trade, market, &values, lines, &mut repeated);
    judged.unwrap().map_err(|why| format!("{why:?}"))
}

/// An order that waited is recorded from its fill back by the margin: its exit can be searched, its
/// entry cannot, and the trade is counted as one without a tape there.
#[test]
fn a_tape_without_the_orders_life_serves_an_exit_search_alone() {
    let window = model_window(&waited(), margin_ms(), long_position_ms()).unwrap();
    assert_eq!(window.open_ms, BUY_MS - 200_000);
    let (_dir, tape) = recorded(-60_000, 120_000);
    let judged = |moves_entry| judged(waited(), Some(&tape), Some(MARKET), moves_entry, &[]);
    assert_eq!(judged(false).err(), None);
    assert_eq!(judged(true).err().as_deref(), Some("Tape"));
}

#[test]
fn a_trade_that_cannot_be_judged_is_counted_by_why() {
    let why =
        |tape: Option<&TapeFile>, market| judged(waited(), tape, market, false, &[]).err().unwrap();
    assert_eq!(why(None, Some(MARKET)), "Tape");
    let (_dir, whole) = recorded(-60_000, 120_000);
    assert_eq!(why(Some(&whole), None), "Market");
    assert_eq!(why(Some(&whole), Some("XYZUSDT")), "Tape");
    // The close is held, the minute past it is not, and an hour later it can still be had.
    let (_dir, short) = recorded(-60_000, 45_000);
    assert_eq!(why(Some(&short), Some(MARKET)), "ShortTail");
    // Unless the station has already said that there is no more of it.
    let refused = [waited().key()];
    let taken = judged(waited(), Some(&short), Some(MARKET), false, &refused);
    assert_eq!(taken.err(), None);
}
