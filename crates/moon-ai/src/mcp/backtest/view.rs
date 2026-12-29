//! What a client reads of a backtest.

use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use moon_backtest::reply::{EntrySnapshot, Reason, SNAPSHOT_FIELDS};
use moon_core::db::metrics::Tally;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use super::plan::Piece;
use super::run::{Cell, Deal, Engine, Picture, Run, Stage};

/// Rows of one page.
pub(super) const MAX_ROWS: usize = 200;

/// Rows of a page of deals with the market at their entries: 24 more figures each, and a client
/// refuses an answer that is too long.
const MAX_SNAPSHOT_ROWS: usize = 100;

/// Notes and reasons told of one run, the commonest first.
const MAX_NOTES: usize = 40;

/// How soon a run under way is worth reading again.
const POLL_AFTER_MS: u32 = 2_000;

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum View {
    #[default]
    Summary,
    Tapes,
    Deals,
    Events,
}

/// The arguments of `backtest_read`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ask {
    #[serde(rename = "run")]
    _run: String,
    #[serde(default)]
    view: View,
    #[serde(default)]
    variant: usize,
    tape: Option<usize>,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
    /// Whether `view=deals` tells the market at each entry.
    #[serde(default)]
    entry_snapshot: bool,
}

impl Ask {
    /// Whether the answer has to be calculated.
    pub(super) fn is_events(&self) -> bool {
        matches!(self.view, View::Events)
    }
}

/// The answer to a run just started.
pub(super) fn started(run: &Run) -> Value {
    let plan = &run.plan;
    let traded: i64 = (plan.pieces.iter())
        .map(|piece| piece.trade.1 - piece.trade.0 + 1)
        .sum();
    json!({
        "run":run.id,
        "state":"preparing",
        "calculated_on":calculated_on(run),
        "strategies":plan.strategies.iter().map(|tested| json!({
            "strategy_id":tested.id.to_string(),"name":tested.name,"kind":tested.kind,
        })).collect::<Vec<_>>(),
        "variants":plan.names,
        "tapes":plan.pieces.len(),
        "traded_minutes":traded / 60_000,
        "set_note":plan.set_note,
        "poll_after_ms":POLL_AFTER_MS,
        "next_poll":{"tool":super::READ,"arguments":{"run":run.id}},
    })
}

fn calculated_on(run: &Run) -> String {
    match &run.engine {
        Engine::Here(library) => format!("this computer, MoonBacktest {}", library.build()),
        Engine::Core(core, _) => format!("core {core}"),
    }
}

/// Answer `backtest_read`. Blocks while events are calculated.
pub(super) fn read(run: &Run, asked: &Ask, calculator: &Arc<Semaphore>) -> Result<Value> {
    let variants = run.plan.names.len();
    ensure!(
        asked.variant < variants,
        "variant must be below {variants}; 0 is the strategies as saved"
    );
    match asked.view {
        View::Summary => Ok(summary(run)),
        View::Tapes => Ok(tapes(run, asked)),
        View::Deals => Ok(deals(run, asked)),
        View::Events => {
            let tape = asked.tape.context("supply tape, an index of view=tapes")?;
            let cell = run
                .found()
                .tapes
                .get(tape)
                .map(|of| of[asked.variant].clone());
            let cell = cell.context("that tape is not calculated")?;
            let kept = cell.map_err(|why| anyhow::anyhow!("that tape has no answer: {why}"))?;
            let picture = run.picture((tape, asked.variant), calculator)?;
            Ok(events(run, asked, tape, &kept, &picture))
        }
    }
}

/// The deals of a variant over the tapes done, with the place of their tape.
fn all_deals(tapes: &[Vec<Cell>], variant: usize) -> impl Iterator<Item = (usize, &Deal)> {
    (tapes.iter().enumerate())
        .filter_map(move |(at, of)| Some((at, of[variant].as_ref().ok()?)))
        .flat_map(|(at, deals)| deals.iter().map(move |deal| (at, deal)))
}

/// The figures of some deals: the closed in the order they closed, as drawdown is counted, and the
/// open apart.
fn figures<'a>(deals: impl Iterator<Item = &'a Deal>) -> Value {
    let (mut closed, open): (Vec<_>, Vec<_>) = deals.partition(|deal| deal.closed);
    closed.sort_by(|a, b| {
        let at = |deal: &Deal| deal.exit.map_or(deal.entry_ms, |(at, _)| at);
        at(a).total_cmp(&at(b))
    });
    let mut tally = Tally::default();
    closed.iter().for_each(|deal| tally.push(deal.net));
    let percent: f64 = closed.iter().map(|deal| deal.percent).sum();
    let fees: f64 = closed.iter().map(|deal| deal.fees).sum();
    let open_net: f64 = open.iter().map(|deal| deal.net).sum();
    json!({
        "closed":tally.n,
        "wins":tally.wins,
        "net":rounded(tally.profit),
        "won":rounded(tally.wsum),
        "lost":rounded(tally.lsum),
        "percent_sum":rounded(percent),
        "best":closed.iter().map(|deal| deal.net).reduce(f64::max).map(rounded),
        "max_drawdown":rounded(tally.max_dd),
        "fees":rounded(fees),
        "open_at_tape_end":open.len(),
        "open_net":rounded(open_net),
    })
}

fn summary(run: &Run) -> Value {
    let found = run.found();
    let (state, why) = match &found.stage {
        Stage::Preparing => ("preparing", None),
        Stage::Calculating => ("calculating", None),
        Stage::Finished => ("finished", None),
        Stage::Stopped => ("stopped", None),
        Stage::Failed(why) => ("failed", Some(why)),
    };
    let variants: Vec<_> = (run.plan.names.iter().enumerate())
        .map(|(variant, name)| {
            let of = || all_deals(&found.tapes, variant).map(|(_, deal)| deal);
            let mut row = figures(of());
            row["variant"] = json!(variant);
            row["name"] = json!(name);
            let answered = found.tapes.iter().filter(|of| of[variant].is_ok()).count();
            row["tapes_answered"] = json!(answered);
            if run.plan.strategies.len() > 1 {
                let each = run.plan.strategies.iter().enumerate().map(|(at, tested)| {
                    let mut row = figures(of().filter(|deal| deal.strategy == at));
                    row["strategy_id"] = json!(tested.id.to_string());
                    row
                });
                row["by_strategy"] = each.collect();
            }
            row
        })
        .collect();
    let mut failures: BTreeMap<String, usize> = BTreeMap::new();
    for why in found
        .tapes
        .iter()
        .flatten()
        .filter_map(|cell| cell.as_ref().err())
    {
        *failures.entry(why.clone()).or_default() += 1;
    }
    let mut answer = json!({
        "run":run.id,
        "state":state,
        "calculated_on":calculated_on(run),
        "tapes_done":found.tapes.len(),
        "tapes":run.plan.pieces.len(),
        "currency":run.scope.currency,
        "variants":variants,
        "notes":commonest(&found.notes, "tapes"),
        "failures":commonest(&failures, "tapes_times_variants"),
        "reading":"net is after fees, in currency. percent_sum adds each deal's result as per cent of what the core books as spent on it, as the reports do. Every tape starts its own account, so max_drawdown is of the closed deals put in order of closing. open_net is of positions the tape ended before, at its last price; they are not in net.",
    });
    if let Some(why) = why {
        answer["error"] = json!(why);
    }
    if matches!(found.stage, Stage::Preparing | Stage::Calculating) {
        answer["poll_after_ms"] = json!(POLL_AFTER_MS);
    }
    answer
}

/// Texts by how often they were said, the commonest first.
fn commonest(said: &BTreeMap<String, usize>, of: &str) -> Value {
    let mut said: Vec<_> = said.iter().collect();
    said.sort_by_key(|(_, times)| std::cmp::Reverse(**times));
    let row = |(text, times): (&String, &usize)| json!({"text":text,of:times});
    said.into_iter().take(MAX_NOTES).map(row).collect()
}

/// One page of rows with where the next one starts.
fn page(asked: &Ask, columns: &[&str], rows: impl Iterator<Item = Value>) -> Value {
    let rows: Vec<_> = rows.collect();
    let total = rows.len();
    let most = if asked.entry_snapshot && matches!(asked.view, View::Deals) {
        MAX_SNAPSHOT_ROWS
    } else {
        MAX_ROWS
    };
    let limit = asked.limit.unwrap_or(most).min(most);
    let rows: Vec<_> = rows.into_iter().skip(asked.offset).take(limit).collect();
    let next = asked.offset + rows.len();
    json!({"columns":columns,"rows":rows,"total":total,"next_offset":(next < total).then_some(next)})
}

/// Each tape done: what every variant made of it, closed deals and their net, or why nothing.
fn tapes(run: &Run, asked: &Ask) -> Value {
    let found = run.found();
    let rows = (run.plan.pieces.iter().zip(&found.tapes).enumerate()).map(|(at, (piece, of))| {
        let Piece { tape, trade } = piece;
        let each: Vec<_> = (of.iter())
            .map(|cell| match cell {
                Ok(deals) => {
                    let closed = || deals.iter().filter(|deal| deal.closed);
                    let net: f64 = closed().map(|deal| deal.net).sum();
                    json!([closed().count(), rounded(net)])
                }
                Err(why) => json!(why),
            })
            .collect();
        json!([at, tape.market, trade.0, trade.1, each])
    });
    let columns = ["tape", "market", "from_ms", "to_ms", "variants[closed,net]"];
    page(asked, &columns, rows)
}

/// The market at an entry as the cells after a deal's own, in the order of [`SNAPSHOT_FIELDS`] with
/// the delay of the take last.
fn snapshot_cells(snapshot: Option<&EntrySnapshot>) -> Vec<Value> {
    let Some(snapshot) = snapshot else {
        return vec![Value::Null; SNAPSHOT_FIELDS.len() + 1];
    };
    // By its shortest spelling: widened, a figure of four bytes shows digits it does not have.
    let short = |value: &f32| {
        json!(
            value
                .to_string()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
        )
    };
    (snapshot.values.iter().map(short))
        .chain([json!(snapshot.lag_tp_ms)])
        .collect()
}

fn deals(run: &Run, asked: &Ask) -> Value {
    let found = run.found();
    let rows = all_deals(&found.tapes, asked.variant)
        .filter(|(at, _)| asked.tape.is_none_or(|tape| tape == *at))
        .map(|(at, deal)| {
            let strategy = run.plan.strategies.get(deal.strategy);
            let mut row = json!([
                at,
                run.plan.pieces[at].tape.market,
                strategy.map(|tested| tested.id.to_string()),
                if deal.short { "short" } else { "long" },
                if deal.closed { "closed" } else { "open" },
                deal.entry_ms,
                deal.entry_price,
                deal.exit.map(|(at, _)| at),
                deal.exit.map(|(_, price)| price),
                deal.reason.map(|reason| snake(&format!("{reason:?}"))),
                deal.qty,
                rounded(deal.net),
                rounded(deal.percent),
                rounded(deal.fees)
            ]);
            if let (true, Value::Array(row)) = (asked.entry_snapshot, &mut row) {
                row.extend(snapshot_cells(deal.snapshot.as_ref()));
            }
            row
        });
    let mut columns = vec![
        "tape",
        "market",
        "strategy_id",
        "side",
        "status",
        "entry_ms",
        "entry_price",
        "exit_ms",
        "exit_price",
        "exit_moved_by",
        "qty",
        "net",
        "percent",
        "fees",
    ];
    if asked.entry_snapshot {
        columns.extend(SNAPSHOT_FIELDS);
        columns.push("lag_tp_ms");
    }
    let mut answer = page(asked, &columns, rows);
    answer["variant"] = json!(run.plan.names[asked.variant]);
    answer
}

/// The events of one tape and variant.
fn events(run: &Run, asked: &Ask, tape: usize, kept: &[Deal], picture: &Picture) -> Value {
    let report = &picture.report;
    let rows = report.events.iter().map(|event| {
        let reason = match report.reason(event) {
            Reason::Key(why) => format!("{why:?}"),
            Reason::Skip(why) => format!("{why:?}"),
            Reason::Entry(why) => format!("{why:?}"),
            Reason::Exit(why) => format!("{why:?}"),
            Reason::Join(why) => format!("{why:?}"),
            Reason::Penalty(why) => format!("{why:?}"),
            Reason::Unnamed(_) => String::new(),
        };
        let number = |id: u64| (id != 0).then_some(id);
        let kind = event.kind.map(|kind| snake(&format!("{kind:?}")));
        let side = event.side.map(|side| snake(&format!("{side:?}")));
        json!([
            event.at.ms(),
            event.id,
            number(event.cause),
            kind,
            (!reason.is_empty()).then(|| snake(&reason)),
            number(event.order_id),
            number(event.deal_id),
            side,
            event.price,
            event.qty,
            event.remaining
        ])
    });
    let columns = [
        "time_ms",
        "event",
        "cause",
        "kind",
        "reason",
        "order",
        "deal",
        "side",
        "price",
        "qty",
        "remaining",
    ];
    let mut answer = page(asked, &columns, rows);
    let again = picture.deals.len();
    answer["tape"] = json!(tape);
    answer["variant"] = json!(run.plan.names[asked.variant]);
    if !same_deals(kept, &picture.deals) {
        // The stores went on filling: candles that came since change what a strategy sees.
        answer["differs_from_run"] = json!(format!(
            "the inputs changed since the run: it had {} deals here, this has {again}",
            kept.len()
        ));
    }
    answer
}

/// Whether a calculation repeats the entries and exits of the one before it.
fn same_deals(kept: &[Deal], again: &[Deal]) -> bool {
    let place = |deal: &Deal| (deal.entry_ms, deal.entry_price, deal.exit);
    kept.len() == again.len() && kept.iter().zip(again).all(|(a, b)| place(a) == place(b))
}

/// A name as the answers spell it: `StopLoss` is `stop_loss`.
fn snake(name: &str) -> String {
    let mut out = String::new();
    for letter in name.chars() {
        if letter.is_uppercase() && !out.is_empty() {
            out.push('_');
        }
        out.extend(letter.to_lowercase());
    }
    out
}

/// Money and per cent without the digits a sum of floats makes up.
fn rounded(value: f64) -> f64 {
    // The sum of nothing is minus zero.
    (value * 1e6).round() / 1e6 + 0.0
}

#[cfg(test)]
mod tests;
