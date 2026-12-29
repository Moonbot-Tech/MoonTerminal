//! A finished run as the sample of the searches over trades.

use anyhow::{Context, Result, ensure};
use moon_backtest::reply::SNAPSHOT_FIELDS;
use moon_core::automation::ids;
use moon_core::automation::reports::{RunDeal, RunSample};
use moon_core::station_api::mcp::Scope;
use serde::Deserialize;
use serde_json::{Value, json};

use super::super::{Caller, Shared};
use super::run::{Run, Stage};

/// Which run, and whose deals of it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    run: String,
    #[serde(default)]
    variant: usize,
    strategy_id: Option<Value>,
}

/// The schema of the argument that names a run.
///
/// Args:
///     core: The schema of an identity.
pub(in crate::mcp) fn schema(core: &Value) -> Value {
    json!({"type":"object","properties":{
            "run":{"type":"string","pattern":"^[A-Za-z0-9_-]{16}$"},
            "variant":{"type":"integer","minimum":0,"maximum":9999},
            "strategy_id":core},
        "required":["run"],"additionalProperties":false})
}

/// The closed deals of one strategy in one variant of the caller's own run.
pub(in crate::mcp) fn sample(shared: &Shared, who: &Caller, asked: &Value) -> Result<RunSample> {
    let asked = Asked::deserialize(asked)?;
    let run = shared.backtests.find(who, &asked.run)?;
    who.check(shared, Scope::Read, &run.cores)?;
    let id = asked.strategy_id.as_ref().map(ids::parse).transpose()?;
    of(&run, asked.variant, id)
}

/// Take the sample off a run.
fn of(run: &Run, variant: usize, id: Option<u64>) -> Result<RunSample> {
    let variants = run.plan.names.len();
    ensure!(variant < variants, "variant must be below {variants}");
    let strategies = &run.plan.strategies;
    let strategy = match id {
        Some(id) => (strategies.iter())
            .position(|tested| tested.id == id)
            .context("that strategy is not in the run")?,
        None => {
            ensure!(
                strategies.len() == 1,
                "the run has {} strategies; name one by strategy_id",
                strategies.len()
            );
            0
        }
    };
    let found = run.found();
    ensure!(
        !matches!(found.stage, Stage::Preparing | Stage::Calculating),
        "the backtest is still being calculated; search in it when backtest_read says it is over"
    );
    let (mut deals, mut tapes) = (Vec::new(), 0);
    for (piece, cells) in run.plan.pieces.iter().zip(&found.tapes) {
        let Ok(of_tape) = &cells[variant] else {
            continue;
        };
        tapes += 1;
        for deal in of_tape {
            let exit = deal
                .exit
                .filter(|_| deal.closed && deal.strategy == strategy);
            let Some((close_ms, _)) = exit else {
                continue;
            };
            deals.push(RunDeal {
                coin: piece.tape.coin.to_string(),
                entry_ms: deal.entry_ms as i64,
                close_ms: close_ms as i64,
                profit: deal.net,
                entry: (deal.snapshot.as_ref()).map(|market| market.values.to_vec()),
                lead_ms: deal.entry_ms as i64 - piece.tape.from_ms,
            });
        }
    }
    ensure!(!deals.is_empty(), "that run closed no deal of the strategy");
    let tested = &strategies[strategy];
    Ok(RunSample {
        core: run.scope.core,
        strategy_id: tested.id,
        strategy_name: tested.name.clone(),
        currency: run.scope.currency.clone(),
        fields: &SNAPSHOT_FIELDS,
        deals,
        tapes,
        of_tapes: run.plan.pieces.len(),
    })
}
