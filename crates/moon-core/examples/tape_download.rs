//! Drive the download of tapes without the terminal: it reads the network and writes the stores of
//! the given data root, which must be a disposable one.
//!
//! ```text
//! tape_download <root> estimate <exchange> <from> <to> <conditions> <market>...
//! tape_download <root> new      <exchange> <from> <to> <conditions> <market>...   make a job and run it
//! tape_download <root> go       [seconds]    take the last job up again, for so long
//! tape_download <root> show                  what the jobs, the collections and the store have
//! ```
//!
//! `exchange` is a key of the stores (`4:00000000` is Binance futures), dates are UTC days or
//! moments, `to` is not included, `conditions` is `all`, `down=1.5` or `turnover=50000`. No core is
//! connected, so nobody says what a contract is worth.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use moon_core::config::paths;
use moon_core::db::backtest_downloads::{self, Order, State};
use moon_core::db::backtest_sets;
use moon_core::market::cut::{Bounds, Conditions, Shot, Turnover};
use moon_core::market::tape_download::{Host, Stage, TapeDownload, estimate};
use moon_core::market::trade_replay::trade_cache;
use moon_core::market::{MarketDataSource, MarketStore};

fn moment(text: &str) -> Result<i64> {
    let whole = match text.contains('T') {
        true => format!("{text}Z"),
        false => format!("{text}T00:00:00Z"),
    };
    Ok(whole.parse::<jiff::Timestamp>()?.as_millisecond())
}

fn conditions(text: &str) -> Result<Conditions> {
    let mut of = Conditions::default();
    match text.split_once('=') {
        None if text == "all" => {}
        Some(("down", per_cent)) => {
            of.shot = Shot {
                down: Bounds::at_least(per_cent.parse()?),
                ..Shot::default()
            };
        }
        Some(("turnover", money)) => {
            of.turnover = Turnover {
                traded: Bounds::at_least(money.parse()?),
                ..Turnover::default()
            };
        }
        _ => bail!("conditions {text:?}"),
    }
    Ok(of)
}

fn order(args: &[String]) -> Result<(Order, Vec<String>)> {
    let [exchange, from, to, cut, markets @ ..] = args else {
        bail!("<exchange> <from> <to> <conditions> <market>...");
    };
    let order = Order {
        exchange: exchange.clone(),
        from_ms: moment(from)?,
        to_ms: moment(to)? - 1,
        conditions: conditions(cut)?,
    };
    Ok((order, markets.to_vec()))
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [root, command, rest @ ..] = &args[..] else {
        bail!("<root> estimate|new|go|show ...");
    };
    anyhow::ensure!(
        paths::set_data_dir_override(PathBuf::from(root)),
        "the data root was resolved before it was given"
    );
    let source = MarketDataSource::new(MarketStore::shared(0.0));
    source.init_kline_cache(paths::klines_db_path());
    let host = Host {
        source,
        speakers: Default::default(),
        lacking: moon_backtest::tuner::history::lacking_candles,
    };
    match &**command {
        "estimate" => {
            let (order, markets) = order(rest)?;
            let (began, asked) = (Instant::now(), AtomicUsize::new(0));
            let told = estimate(&host, &order, &markets, &AtomicBool::new(false), &asked);
            println!("{told:#?}\nin {:.1} s", began.elapsed().as_secs_f32());
        }
        "new" => {
            let (order, markets) = order(rest)?;
            backtest_downloads::create("bench", &order, &markets)?;
            watch(&TapeDownload::start(host), None);
        }
        "go" => {
            let job = backtest_downloads::jobs()?.pop().context("no job")?;
            backtest_downloads::set_state(job.id, State::Running)?;
            let work = TapeDownload::start(host);
            let time = rest.first().map(|text| text.parse()).transpose()?;
            if watch(&work, time.map(Duration::from_secs)) {
                let began = Instant::now();
                backtest_downloads::set_state(job.id, State::Paused)?;
                work.refresh();
                while work.snapshot().under_way().is_some() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                println!("paused in {} ms", began.elapsed().as_millis());
            }
        }
        "show" => show()?,
        other => bail!("{other:?}"),
    }
    Ok(())
}

/// Print how the job goes until it is over; whether the time was up before.
fn watch(work: &TapeDownload, at_most: Option<Duration>) -> bool {
    let (began, mut has_begun, mut said) = (Instant::now(), false, String::new());
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let snapshot = work.snapshot();
        if let Some(job) = snapshot.under_way() {
            has_begun = true;
            let now = format!("{:?} {:.1}% {:?}", job.stage, job.done * 100.0, job.flowing);
            if now != said {
                println!("{:6.1} {now}", began.elapsed().as_secs_f32());
                said = now;
            }
        } else if has_begun || began.elapsed() > Duration::from_secs(5) {
            let is_over = |stage: &Stage| *stage != Stage::Queued;
            if snapshot.jobs.iter().all(|job| is_over(&job.stage)) {
                for job in &snapshot.jobs {
                    println!("{} {:?} {:?}", job.id, job.stage, job.coins);
                }
                println!("over in {:.1} s", began.elapsed().as_secs_f32());
                return false;
            }
        }
        if at_most.is_some_and(|time| began.elapsed() >= time) {
            return true;
        }
    }
}

fn show() -> Result<()> {
    let store = trade_cache::handle().context("no store")?;
    for job in backtest_downloads::jobs()? {
        println!("job {} of set {}: {:?}", job.id, job.set, job.state);
        let kept = backtest_sets::stretches_of(job.set, (i64::MIN, i64::MAX))?;
        for of in &job.markets {
            let mut spans: Vec<(i64, i64)> = (kept.iter())
                .filter(|stretch| stretch.at.market == of.market)
                .map(|stretch| (stretch.from_ms, stretch.to_ms))
                .collect();
            spans.sort_unstable();
            let (mut prints, mut hash) = (0u64, DefaultHasher::new());
            spans.hash(&mut hash);
            for &(from, to) in &spans {
                let mut stored = store
                    .read_waiting(&job.order.exchange, &of.market, from, to)
                    .context("the store is silent")?;
                stored.sort_by_key(|span| span.from_ms);
                for tick in stored.iter().flat_map(|span| &span.ticks) {
                    let ms = tick.time_ms as i64;
                    if (from..=to).contains(&ms) {
                        prints += 1;
                        (ms, tick.price.to_bits(), tick.qty.to_bits()).hash(&mut hash);
                    }
                }
            }
            println!(
                "  {}: {} stretch(es), {} min, {prints} print(s), {:016x}, read {}, {:?}",
                of.market,
                spans.len(),
                spans.iter().map(|span| span.1 - span.0 + 1).sum::<i64>() / 60_000,
                hash.finish(),
                of.read,
                of.failed
            );
        }
    }
    let path = paths::trades_db_path();
    println!("the store: {} bytes", std::fs::metadata(path)?.len());
    Ok(())
}
