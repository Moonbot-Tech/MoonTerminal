//! Past trades downloaded into a collection: what it would take, and the terminal's own jobs.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use moon_core::automation::candles::venue_of_key;
use moon_core::db::backtest_downloads::{self as jobs, Order, State};
use moon_core::db::tuner::threshold_search::SearchHandle;
use moon_core::market::cut::Conditions;
use moon_core::market::share;
use moon_core::market::tape_download::{self as download, NoEstimate, NoReach};
use serde::Deserialize;
use serde_json::{Value, json};

use super::schema::MAX_MARKETS;
use super::{MAX_ROWS, goes_on, new_name};

/// How often an estimate looks whether it is still wanted.
const LOOK: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum DownloadOp {
    Estimate,
    Start,
    Pause,
    Resume,
    Stop,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DownloadAsk {
    pub(super) op: DownloadOp,
    job: Option<i64>,
    pub(super) core: Option<Value>,
    markets: Option<Vec<String>>,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
    #[serde(default)]
    conditions: Conditions,
    set: Option<i64>,
    name: Option<String>,
}

/// The order of a download, by what the exchange still gives.
pub(super) fn ordered(asked: &DownloadAsk, exchange: &str) -> Result<(Order, Vec<String>)> {
    let markets = asked.markets.clone().unwrap_or_default();
    ensure!(
        !markets.is_empty() && markets.len() <= MAX_MARKETS,
        "give 1..{MAX_MARKETS} native market names; see market_catalogue"
    );
    let (from, to) = asked
        .from_ms
        .zip(asked.to_ms)
        .context("supply from_ms and to_ms")?;
    ensure!(from < to, "from_ms must be before to_ms");
    super::cut::in_order(&asked.conditions)?;
    let venue = venue_of_key(exchange).context("the core's exchange is not known to this build")?;
    let now = moon_core::util::now_unix_ms_i64();
    let refused = |market: &str, why: NoReach| match why {
        NoReach::NoSource => anyhow::anyhow!("that exchange gives no past trades"),
        NoReach::Unchecked => anyhow::anyhow!("{market}: its past trades cannot be read yet"),
    };
    let reach = download::reach(venue, None, now).map_err(|why| refused("", why))?;
    for market in &markets {
        download::reach(venue, Some(market), now).map_err(|why| refused(market, why))?;
    }
    let (from_ms, to_ms) = (from.max(reach.from_ms), to.min(reach.to_ms - 1));
    ensure!(
        from_ms < to_ms,
        "the exchange gives trades from {} to {}",
        reach.from_ms,
        reach.to_ms
    );
    let order = Order {
        exchange: exchange.to_owned(),
        from_ms,
        to_ms,
        conditions: asked.conditions,
    };
    Ok((order, markets))
}

/// Says that something is over when it is let go of.
struct Over<'a>(&'a AtomicBool);

impl Drop for Over<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// What a download would take.
pub(super) fn estimate(
    lent: &download::Host,
    order: &Order,
    markets: &[String],
    handle: &SearchHandle,
) -> Result<Value> {
    let (cancel, asked, is_over) = (
        AtomicBool::new(false),
        AtomicUsize::new(0),
        AtomicBool::new(false),
    );
    let answer = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !is_over.load(Ordering::Acquire) {
                let (done, total) = (asked.load(Ordering::Relaxed), markets.len());
                if !goes_on(handle, 0, share::Step { done, total }) {
                    cancel.store(true, Ordering::Relaxed);
                }
                std::thread::sleep(LOOK);
            }
        });
        // Also where it panics: the scope waits for the one that looks.
        let _over = Over(&is_over);
        download::estimate(lent, order, markets, &cancel, &asked)
    });
    let found = match answer {
        Ok(found) => found,
        Err(NoEstimate::Cancelled) => return Ok(json!({"state":"stopped"})),
        Err(NoEstimate::NoExchange) => bail!("the core's exchange is not known to this build"),
        Err(NoEstimate::Offline(why)) => bail!("no request goes through: {why}"),
        Err(NoEstimate::Store) => bail!("the tape store does not answer"),
    };
    let missing: Vec<_> = (found.missing.iter().take(MAX_ROWS))
        .map(|(market, why)| json!({"market":market,"why":format!("{why:?}")}))
        .collect();
    Ok(json!({
        "state":"found",
        "from_ms":order.from_ms,"to_ms":order.to_ms,
        "download_bytes":found.download,"download_is_exact":found.is_exact,
        "slow_hours_by_small_requests":found.pages_ms / 3_600_000,
        "store_grows_by_up_to_bytes":found.stored,"room_bytes":found.room,
        "fits":found.stored <= found.room,
        "markets_already_held":found.held,"markets_not_to_be_had":missing,
    }))
}

/// Whether an order is one given before. The end the exchange still answers for moves with the clock,
/// and an order that reaches up to it is cut there.
fn is_repeated(before: &Order, now: &Order) -> bool {
    let is_near = |a: i64, b: i64| (a - b).abs() < 10 * 60_000;
    before.exchange == now.exchange
        && before.conditions == now.conditions
        && is_near(before.from_ms, now.from_ms)
        && is_near(before.to_ms, now.to_ms)
}

/// Set a download going.
pub(super) fn start(asked: &DownloadAsk, order: &Order, markets: &[String]) -> Result<Value> {
    let (set, job) = match (asked.set, &asked.name) {
        (Some(set), None) => {
            // Asked again after an answer that was lost, it is under way.
            let is_it = |job: &&jobs::Job| {
                let mut of = job.markets.iter().map(|of| &of.market);
                (job.set, job.state) == (set, State::Running)
                    && is_repeated(&job.order, order)
                    && job.markets.len() == markets.len()
                    && of.all(|market| markets.contains(market))
            };
            if let Some(job) = jobs::jobs()?.iter().find(is_it) {
                return Ok(json!({"state":"under_way","job":job.id,"set":set}));
            }
            let job = jobs::add(set, order, markets)?;
            (set, job.context("no such collection; see backtest_sets")?)
        }
        (None, Some(_)) => jobs::create(&new_name(asked.name.as_ref())?, order, markets)?,
        _ => bail!("supply either set to fill a collection, or name for a new one"),
    };
    Ok(
        json!({"state":"started","job":job,"set":set,"from_ms":order.from_ms,"to_ms":order.to_ms,
        "markets":markets.len(),
        "note":"MoonTerminal downloads it by itself, one job at a time; see downloads in backtest_sets. It pauses rather than push older tapes out of the store."}),
    )
}

pub(super) fn change_job(asked: &DownloadAsk) -> Result<Value> {
    let job = asked.job.context("supply job")?;
    let (state, told) = match asked.op {
        DownloadOp::Pause => (State::Paused, "paused"),
        DownloadOp::Resume => (State::Running, "resumed"),
        _ => (State::Stopped, "stopped"),
    };
    ensure!(
        jobs::set_state(job, state)?,
        "no such download; see backtest_sets"
    );
    Ok(json!({"state":told,"job":job,"note":"What is downloaded stays."}))
}
