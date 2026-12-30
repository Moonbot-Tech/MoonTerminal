//! What a backtest is of: the strategies, their variants and the tapes, checked before anything is
//! calculated.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;

use anyhow::{Result, bail, ensure};
use moon_backtest::request::Variant;
use moon_backtest::tuner::{runs_from_tape, strategy};
use moon_core::automation::backtest::{self, Scope};
use moon_core::automation::ids;
use moon_core::db::tuner::ticks::tapes::Tape;
use moon_core::market::trade_replay::Coverage;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{needed, ordered, view};

/// Strategies of one run.
pub(super) const MAX_STRATEGIES: usize = 20;

/// Variants of one run, beside the strategies as they are saved.
pub(super) const MAX_VARIANTS: usize = 20;

/// Tapes of one run.
const MAX_TAPES: usize = 1000;

/// The name of the variant that changes nothing.
const SAVED: &str = "as saved";

/// The arguments of `backtest_tapes`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Listing {
    #[serde(rename = "core")]
    _core: Value,
    market: Option<String>,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
}

/// The arguments of `backtest_run`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ask {
    #[serde(rename = "core")]
    _core: Value,
    strategies: Vec<Value>,
    select: Option<Vec<Stretch>>,
    /// A saved set of the Backtest page, by its id.
    pub(super) set: Option<i64>,
    pub(super) same_tapes_as: Option<String>,
    #[serde(default)]
    variants: Vec<Changed>,
    pub(super) balance: Option<f64>,
    pub(super) calculate_on: Option<Value>,
}

impl Ask {
    /// One strategy as it is saved, over the tapes chosen as a run's are.
    pub(super) fn alone(
        strategy: u64,
        select: Option<Vec<Stretch>>,
        same_tapes_as: Option<String>,
    ) -> Self {
        Self {
            _core: Value::Null,
            strategies: vec![json!(strategy.to_string())],
            select,
            // Laid by the caller: the plan is made with its tapes.
            set: None,
            same_tapes_as,
            variants: Vec::new(),
            balance: None,
            calculate_on: None,
        }
    }
}

/// Every tape of a market, or of all of them, inside two moments, both included.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Stretch {
    pub(super) market: Option<String>,
    pub(super) from_ms: i64,
    pub(super) to_ms: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Changed {
    name: String,
    changes: Vec<Change>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    strategy_id: Value,
    fields: BTreeMap<String, Value>,
}

/// One tape, or the part of it that is traded.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Piece {
    pub(super) tape: Tape,
    /// Both ends included, Unix ms.
    pub(super) trade: (i64, i64),
}

/// A strategy of the run, by its place in the library's numbering.
#[derive(Clone, Debug)]
pub(super) struct Tested {
    pub(super) id: u64,
    pub(super) name: String,
    pub(super) kind: String,
    /// Every field it holds, as it is saved.
    pub(super) own: Arc<HashMap<String, String>>,
}

/// A run that can be calculated.
#[derive(Debug)]
pub(super) struct Plan {
    pub(super) strategies: Vec<Tested>,
    /// The names of the variants, the saved settings first, beside what the library is told of each.
    pub(super) names: Vec<String>,
    pub(super) variants: Vec<Variant>,
    pub(super) pieces: Vec<Piece>,
    pub(super) balance: Option<f64>,
    /// What of the set named is not in the run.
    pub(super) set_note: Option<String>,
}

/// A saved set on the tapes there are.
pub(super) struct Laid {
    pub(super) pieces: Vec<Piece>,
    pub(super) note: Option<String>,
}

/// Answer `backtest_tapes`.
pub(super) fn list(file: &Path, scope: &Scope, asked: &Listing) -> Result<Value> {
    let (from, to) = (
        asked.from_ms.unwrap_or(0),
        asked.to_ms.unwrap_or(i64::MAX - 1),
    );
    ordered(from, to)?;
    let mut tapes = backtest::tapes(file, scope, (from, to + 1))?;
    tapes.retain(|tape| (asked.market.as_deref()).is_none_or(|market| market == &*tape.market));
    let limit = asked.limit.unwrap_or(view::MAX_ROWS);
    let page = tapes.iter().skip(asked.offset).take(limit);
    let rows: Vec<_> = page
        .map(|tape| json!([tape.market, tape.from_ms, tape.to_ms]))
        .collect();
    let next = asked.offset + rows.len();
    let total_ms: i64 = tapes.iter().map(Tape::len_ms).sum();
    Ok(json!({
        "core":scope.core.to_string(),
        "columns":["market","from_ms","to_ms"],
        "rows":rows,
        "total":tapes.len(),
        "total_minutes":total_ms / 60_000,
        "next_offset":(next < tapes.len()).then_some(next),
    }))
}

/// Make the plan of a run.
///
/// Args:
///     before: The plan of the run whose tapes are asked for again.
///     laid: The set that is asked for.
pub(super) fn make(
    file: &Path,
    scope: &Scope,
    asked: &Ask,
    before: Option<&Plan>,
    laid: Option<Laid>,
) -> Result<Plan> {
    let asked_ids = (asked.strategies.iter())
        .map(ids::parse)
        .collect::<Result<Vec<_>>>()?;
    let saved = backtest::strategies(scope.core, &asked_ids)?;
    if let Some((head, _)) = saved.iter().find(|(head, _)| !runs_from_tape(&head.kind)) {
        bail!(
            "strategy \"{}\" is of kind {}, which acts on what no tape holds",
            head.name,
            head.kind
        );
    }
    let mut names = vec![SAVED.to_owned()];
    let mut variants = vec![HashMap::new()];
    for variant in &asked.variants {
        ensure!(
            !names.contains(&variant.name),
            "two variants are called \"{}\"",
            variant.name
        );
        names.push(variant.name.clone());
        variants.push(changes_of(variant, &asked_ids)?);
    }
    let unchanged = Vec::new();
    let variants = (variants.iter())
        .map(|changed: &HashMap<u64, Vec<(String, String)>>| {
            let each = asked_ids
                .iter()
                .zip(&saved)
                .map(|(id, (_, own))| (own, changed.get(id).unwrap_or(&unchanged).as_slice()));
            Ok(strategy::together(each)?)
        })
        .collect::<Result<Vec<_>>>()?;
    for stretch in asked.select.iter().flatten() {
        ordered(stretch.from_ms, stretch.to_ms)?;
    }
    let mut set_note = None;
    let pieces = match (&asked.select, before, laid) {
        (select, None, Some(laid)) => {
            set_note = laid.note;
            match select {
                Some(select) => narrowed(laid.pieces, select),
                None => laid.pieces,
            }
        }
        (Some(select), None, None) => {
            let from = select.iter().map(|stretch| stretch.from_ms).min();
            let to = select.iter().map(|stretch| stretch.to_ms).max();
            let period = (needed(from, "a stretch")?, needed(to, "a stretch")? + 1);
            pieces_of(backtest::tapes(file, scope, period)?, select)
        }
        (None, Some(before), None) => before.pieces.clone(),
        _ => bail!("supply select, set or both, or same_tapes_as alone"),
    };
    ensure!(
        !pieces.is_empty(),
        "nothing is recorded there in the core's currency; see backtest_tapes"
    );
    ensure!(
        pieces.len() <= MAX_TAPES,
        "{} tapes are selected, at most {MAX_TAPES} fit one run; narrow the period or the markets by select",
        pieces.len()
    );
    let strategies = (asked_ids.into_iter().zip(saved))
        .map(|(id, (head, own))| Tested {
            id,
            name: head.name,
            kind: head.kind,
            own: Arc::new(own),
        })
        .collect();
    Ok(Plan {
        strategies,
        names,
        variants,
        pieces,
        balance: asked.balance,
        set_note,
    })
}

/// A variant's fields by strategy, in strategy spelling.
fn changes_of(variant: &Changed, asked: &[u64]) -> Result<HashMap<u64, Vec<(String, String)>>> {
    let mut out = HashMap::new();
    for change in &variant.changes {
        let id = ids::parse(&change.strategy_id)?;
        ensure!(
            asked.contains(&id),
            "variant \"{}\" changes strategy {id}, which is not in the run",
            variant.name
        );
        let fields = (change.fields.iter())
            .map(|(name, value)| (name.clone(), spelt(value)))
            .collect();
        ensure!(
            out.insert(id, fields).is_none(),
            "variant \"{}\" names strategy {id} twice",
            variant.name
        );
    }
    Ok(out)
}

/// A value as a strategy's text holds it.
fn spelt(value: &Value) -> String {
    match value {
        Value::Bool(true) => "YES".into(),
        Value::Bool(false) => "NO".into(),
        Value::String(text) => text.clone(),
        value => value.to_string(),
    }
}

/// The parts of the tapes the stretches take, earliest first.
pub(super) fn pieces_of(tapes: Vec<Tape>, select: &[Stretch]) -> Vec<Piece> {
    let whole = |tape: Tape| Piece {
        trade: (tape.from_ms, tape.to_ms),
        tape,
    };
    narrowed(tapes.into_iter().map(whole).collect(), select)
}

/// The parts of the pieces the stretches take, earliest first. Stretches that overlap on a piece take
/// one part of it together: apart, their shared minutes would be counted twice.
fn narrowed(pieces: Vec<Piece>, select: &[Stretch]) -> Vec<Piece> {
    let mut out = Vec::new();
    for Piece { tape, trade: held } in pieces {
        let wanted = (select.iter())
            .filter(|stretch| {
                (stretch.market.as_deref()).is_none_or(|market| market == &*tape.market)
            })
            .map(|stretch| {
                let from = held.0.max(stretch.from_ms);
                (from, held.1.min(stretch.to_ms))
            })
            .filter(|(from, to)| from < to);
        for &trade in Coverage::from_spans(wanted).spans() {
            let tape = tape.clone();
            out.push(Piece { tape, trade });
        }
    }
    out.sort_by(|a, b| (a.trade, &a.tape.market).cmp(&(b.trade, &b.tape.market)));
    out
}

#[cfg(test)]
mod tests;
