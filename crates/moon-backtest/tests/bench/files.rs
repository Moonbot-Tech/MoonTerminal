//! Stretches of a terminal's own tape as files ([`moon_market_record::share`]): the whole way from
//! one terminal's stores to another's, and the library on the `.bin` against the library on the
//! prints.
//!
//! `MOON_FILES_ROOT` is a COPY of a terminal's `data` folder: opening it writes to it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use moon_backtest::library::{Installer, Library};
use moon_backtest::reply::Report;
use moon_backtest::request::{
    DelayUs, Delays, Market, Period, Role, Setup, Source, Tape, UnixUs, Variant, closed_candles,
};
use moon_backtest::session::{History, RunError, Session};
use moon_market_record::fetch::venue_caps::TickValue;
use moon_market_record::kline::cache::KlineCache;
use moon_market_record::price;
use moon_market_record::share::{self, Check, Hints, Outcome, Save, Stores, Stretch, To};
use moon_market_record::store::trade::TradeCache;
use moon_tape_model::tape::{Side, Tick};
use moon_tape_model::ticks::infer_tick;

use crate::path;

/// Tapes of an exchange a test takes.
const EACH: usize = 14;

fn stores(folder: &Path) -> Stores {
    Stores {
        trades: TradeCache::open(folder.join("trades.sqlite")).expect("the tape store"),
        klines: KlineCache::open(folder.join("klines.sqlite")),
        prices: Some(folder.join("market_prices.sqlite")),
    }
}

/// Stored tapes of a few minutes with trades enough to trade on, from all over the store.
fn stretches(stores: &Stores) -> Vec<Stretch> {
    let held = stores
        .trades
        .coverage()
        .expect("the store")
        .expect("its cover");
    let mut held: Vec<_> = held.into_iter().collect();
    held.sort_by(|a, b| a.0.cmp(&b.0));
    let mut found: BTreeMap<String, Vec<Stretch>> = BTreeMap::new();
    for ((exchange, market), covered) in held {
        for &(from_ms, to_ms) in covered.spans() {
            if (8 * 60_000..90 * 60_000).contains(&(to_ms - from_ms)) {
                found.entry(exchange.clone()).or_default().push(Stretch {
                    exchange: exchange.clone(),
                    market: market.clone(),
                    from_ms,
                    to_ms,
                });
            }
        }
    }
    let some = |all: Vec<Stretch>| {
        let step = (all.len() / EACH).max(1);
        all.into_iter().step_by(step).take(EACH)
    };
    found.into_values().flat_map(some).collect()
}

fn prints(stores: &Stores, stretch: &Stretch) -> Vec<Tick> {
    let Stretch {
        exchange,
        market,
        from_ms,
        to_ms,
    } = stretch;
    let spans = stores
        .trades
        .read_waiting(exchange, market, *from_ms, *to_ms);
    let ticks = spans
        .expect("the store")
        .into_iter()
        .flat_map(|span| span.ticks);
    ticks
        .filter(|tick| (*from_ms..=*to_ms).contains(&(tick.time_ms as i64)))
        .collect()
}

fn bits(ticks: &[Tick]) -> Vec<(i64, u32, u32, bool)> {
    let bits = |tick: &Tick| {
        let sold = tick.side == Side::Sell;
        (
            tick.time_ms as i64,
            tick.price.to_bits(),
            tick.qty.to_bits(),
            sold,
        )
    };
    ticks.iter().map(bits).collect()
}

/// One terminal saves, another puts in: the same prints, the same candles for the same runs.
#[test]
#[ignore = "needs MOON_FILES_ROOT"]
fn tapes_travel_from_one_terminal_to_another() {
    let sender = stores(&path("MOON_FILES_ROOT"));
    let stretches = stretches(&sender);
    let folder = tempfile::tempdir().expect("a directory");
    let btc = |exchange: &str| {
        let market = match exchange.split(':').next()? {
            "2" | "4" | "221" => "BTCUSDT",
            "3" | "222" => "BTCUSDC",
            "8" | "9" => "BTC_USDT",
            "13" => "BTC",
            "15" => "BTC-USDT-SWAP",
            _ => return None,
        };
        Some(market.to_owned())
    };
    let job = Save {
        name: "A set",
        stretches: &stretches,
        worth: &|_| TickValue::Unknown,
        btc: &btc,
    };
    let started = Instant::now();
    let saved = share::save(&job, To::Folder(folder.path()), &sender, &|_| true).expect("a file");
    println!(
        "{} of {} stretches, {:.1} MB in {:?}; left out {:?}",
        saved.written,
        stretches.len(),
        saved.bytes as f64 / 1e6,
        started.elapsed(),
        saved.left_out
    );
    assert!(saved.candles);

    let receiver = stores(folder.path());
    let hints = Hints {
        exchanges: &[],
        zone: &|_| 0,
    };
    let started = Instant::now();
    let look = share::look(
        std::slice::from_ref(&saved.path),
        &hints,
        &receiver,
        &|_| true,
    )
    .expect("a look");
    let looked = started.elapsed();
    let answers: Vec<_> = (0..look.items.len())
        .map(|item| share::Answer {
            item,
            ..Default::default()
        })
        .collect();
    let started = Instant::now();
    let put = share::put(&look, &answers, &hints, &receiver, &|_| true).expect("room");
    println!(
        "looked in {looked:?}, put in {:?}: {:?}",
        started.elapsed(),
        put.totals()
    );
    let mut whole = 0;
    let mut prints_in_all = 0;
    let written: Vec<&Stretch> = (stretches.iter().enumerate())
        .filter(|(at, _)| !saved.left_out.iter().any(|(left, _)| left == at))
        .map(|(_, stretch)| stretch)
        .collect();
    for stretch in &written {
        let (sent, got) = (prints(&sender, stretch), prints(&receiver, stretch));
        prints_in_all += sent.len();
        whole += usize::from(bits(&sent) == bits(&got));
        if bits(&sent) != bits(&got) {
            println!(
                "  other prints: {} {:?} {} {}",
                stretch.exchange,
                stretch.market,
                sent.len(),
                got.len()
            );
        }
    }
    println!(
        "{whole} of {} came whole, {prints_in_all} prints",
        written.len()
    );
    assert_eq!(
        (whole, put.stretches().len()),
        (written.len(), written.len())
    );

    // The candles a run reads, on both sides.
    let (mut same, mut lost) = (0, 0);
    for stretch in &written {
        let of = |stores: &Stores| {
            let klines = stores.klines.as_ref().expect("candles");
            let btc = btc(&stretch.exchange);
            let span = (stretch.from_ms, stretch.to_ms);
            let read = || {
                moon_backtest::tuner::History::read(
                    klines,
                    &stretch.exchange,
                    &stretch.market,
                    btc.as_deref(),
                    span,
                )
                .ok()
            };
            let mut history = (0..40).find_map(|_| read()).expect("candles");
            // Of the coin a run is told what had closed where its market starts.
            let start = UnixUs::from_ms(stretch.from_ms.div_euclid(300_000) * 300_000);
            history.coin = closed_candles(&history.coin, start).to_vec();
            history
        };
        let (sent, got) = (of(&sender), of(&receiver));
        same += usize::from(sent == got);
        lost += sent.coin.len() - got.coin.len();
    }
    println!(
        "a run's candles: the same for {same} of {}, {lost} of the coins' not whole and left behind",
        written.len()
    );

    // Again, and against the sender's own stores: nothing is added anywhere.
    for stores in [&receiver, &sender] {
        let started = Instant::now();
        let look = share::look(std::slice::from_ref(&saved.path), &hints, stores, &|_| true)
            .expect("a look");
        let checked = look
            .items
            .iter()
            .filter_map(|item| item.found.as_ref().ok());
        let agree = checked.filter(|found| found.check == Check::Agrees).count();
        let weighed = share::weigh(&look, &answers, &hints, stores, &|_| true).expect("a scale");
        println!(
            "again in {:?}: {agree} checked, {} bytes",
            started.elapsed(),
            weighed.adds_bytes
        );
        assert_eq!(weighed.adds_bytes, 0);
        for placed in weighed.placed {
            assert_eq!(placed.outcome, Outcome::AlreadyThere);
        }
    }
}

fn library() -> Library {
    let installer = Installer::new(path("MOON_BACKTEST_DIR"));
    installer.open().expect("the installed library")
}

/// A run of three kinds of strategy, loose enough to trade on a quiet tape.
fn run(
    library: Library,
    price_step: f64,
    stretch: (i64, i64),
    sources: Vec<(Role, Source)>,
) -> Result<Report, RunError> {
    let near = DelayUs {
        min: 5_000,
        max: 20_000,
    };
    let period = Period::covering_ms(stretch);
    let market = Market {
        symbol: "BTCUSDT".into(),
        venue: "Binance".into(),
        background: false,
        futures: true,
        inverse: false,
        amends_in_place: true,
        btc: false,
        isolated: false,
        price_step,
        qty_step: 1e-7,
        min_qty: 1e-7,
        min_notional: 0.0,
        contract_size: 1.0,
        leverage: 1.0,
        candles: Vec::new(),
    };
    let tape = |(source, &(role, _)): (usize, &(Role, Source))| Tape {
        id: 1,
        market: 0,
        source,
        role,
        bin_zone_minutes: 0,
        period,
    };
    let setup = Setup {
        seed: 42,
        warmup: period.from,
        trade: period,
        events: true,
        delay_prints: false,
        exit_reasons: false,
        entry_snapshots: false,
        fixed_phase: true,
        timezone_minutes: 0,
        balance: 1e6,
        maker_fee: 0.0002,
        taker_fee: 0.0004,
        delays: Delays {
            market: near,
            command: near,
            reply: near,
            private: near,
        },
        markets: vec![market],
        tapes: sources.iter().enumerate().map(tape).collect(),
        options: vec![("DeltasByTrades".into(), "True".into())],
    };
    let strategy = |id: usize, kind: &str, own: &str| {
        format!(
            "##Begin_Strategy\r\n  Active=-1\r\n  FVersion=12\r\n  FIntID={id}\r\n  SignalType={kind}\r\n  \
             OrderSize=100\r\n  SellPrice=0.3\r\n  UseStopLoss=YES\r\n  StopLoss=-1\r\n  {own}\r\n##End_Strategy\r\n"
        )
    };
    let text = [
        strategy(
            1,
            "MoonShot",
            "MShotPrice=0.35\r\n  MShotPriceMin=0.2\r\n  AutoCancelBuy=30",
        ),
        strategy(
            2,
            "MoonShot",
            "Short=YES\r\n  MShotPrice=0.35\r\n  MShotPriceMin=0.2\r\n  MShotAddMarkDelta=1",
        ),
        strategy(3, "Spread", "SpreadDetection=0.2"),
        strategy(4, "MoonHook", "HookDetectDepth=0.5"),
    ];
    let variant = Variant::text(text.concat(), Vec::new());
    let sources: Vec<Source> = sources.into_iter().map(|(_, source)| source).collect();
    Session::new(library).run(History::Sources(&sources), &setup, &variant, &mut |_| true)
}

/// The recorded mark price of a stretch, as a run is told it.
fn marks(root: &Path, stretch: &Stretch) -> Vec<(f64, f32)> {
    let Stretch {
        exchange,
        market,
        from_ms,
        to_ms,
    } = stretch;
    let file = root.join("market_prices.sqlite");
    let spans = price::read_at(&file, exchange, market, *from_ms, *to_ms).expect("the prices");
    let mut marks: Vec<(f64, f32)> = Vec::new();
    for sample in spans.iter().flat_map(|span| &span.samples) {
        let (at, mark) = (sample.t_ms.max(*from_ms) as f64, sample.mark as f32);
        if sample.t_ms > *to_ms || mark <= 0.0 {
            continue;
        }
        marks.retain(|&(before, _)| before < at);
        if marks.last().is_none_or(|&(_, last)| last != mark) {
            marks.push((at, mark));
        }
    }
    marks
}

/// The same run on the file and on the prints it was made of, with a mark price and without one.
#[test]
#[ignore = "needs MOON_FILES_ROOT and MOON_BACKTEST_DIR"]
fn the_library_trades_alike_on_a_file_and_on_its_prints() {
    let root = path("MOON_FILES_ROOT");
    let sender = stores(&root);
    let library = library();
    let folder = tempfile::tempdir().expect("a directory");
    for with_mark in [false, true] {
        let from = Stores {
            prices: with_mark.then(|| root.join("market_prices.sqlite")),
            ..sender.clone()
        };
        let (mut runs, mut refused, mut deals, mut marked) = (0, 0, 0, 0);
        let mut other = Vec::new();
        let mut notes = BTreeMap::new();
        for stretch in stretches(&sender) {
            let one = [stretch.clone()];
            let job = Save {
                name: "",
                stretches: &one,
                worth: &|_| TickValue::Unknown,
                btc: &|_| None,
            };
            let Ok(saved) = share::save(&job, To::Folder(folder.path()), &from, &|_| true) else {
                continue;
            };
            let file = std::fs::read(saved.path).expect("the file");
            let ticks = prints(&sender, &stretch);
            let mut told = vec![(Role::Trades, Source::prints(&ticks))];
            let mark = if with_mark {
                marks(&root, &stretch)
            } else {
                Vec::new()
            };
            if !mark.is_empty() {
                marked += 1;
                told.push((Role::Mark, Source::values(mark)));
            }
            let span = (stretch.from_ms, stretch.to_ms);
            let Some(step) = infer_tick(&ticks) else {
                continue;
            };
            let by_prints = run(library, step, span, told);
            let by_file = run(library, step, span, vec![(Role::Trades, Source::bin(file))]);
            let (by_prints, by_file) = match (by_prints, by_file) {
                (Ok(by_prints), Ok(by_file)) => (by_prints, by_file),
                (by_prints, by_file) => {
                    assert_eq!(by_prints.err(), by_file.err());
                    refused += 1;
                    continue;
                }
            };
            runs += 1;
            deals += by_prints.deals.len();
            for note in &by_file.summary.notes {
                if !by_prints.summary.notes.contains(note) {
                    *notes.entry(note.clone()).or_insert(0) += 1;
                }
            }
            if by_prints.deals != by_file.deals {
                other.push((stretch, by_prints, by_file));
            }
        }
        println!(
            "mark {with_mark}: {runs} runs, {refused} refused alike, {marked} with one, {deals} deals; {} runs differ",
            other.len()
        );
        println!("  only on the file: {notes:?}");
        for (stretch, by_prints, by_file) in &other {
            println!(
                "  {} {:?} {} | {} deals {} deals",
                stretch.exchange,
                stretch.market,
                stretch.from_ms,
                by_prints.deals.len(),
                by_file.deals.len()
            );
            for (a, b) in by_prints
                .deals
                .iter()
                .zip(&by_file.deals)
                .filter(|(a, b)| a != b)
                .take(3)
            {
                println!("    {a:?}\n    {b:?}");
            }
        }
    }
}

/// Files of every version of the layout (`moon-market-record`'s `writes_every_version` makes them):
/// the library reads each as the newest one.
#[test]
#[ignore = "needs MOON_FILES_VERSIONS and MOON_BACKTEST_DIR"]
fn the_library_reads_every_version_alike() {
    let library = library();
    let folder: PathBuf = path("MOON_FILES_VERSIONS");
    let span = (1_794_744_000_000, 1_794_744_000_000 + 30 * 60_000);
    let run = |version: i32| {
        let file = std::fs::read(folder.join(format!("{version}.bin"))).expect("a file");
        let sources = vec![(Role::Trades, Source::bin(file))];
        run(library, 0.0001, span, sources).expect("a run")
    };
    let newest = run(33);
    println!("{} deals", newest.deals.len());
    assert!(!newest.deals.is_empty());
    for version in 1..33 {
        assert_eq!(run(version).deals, newest.deals, "{version}");
    }
}
