//! Changing the saved sets: made, added to, renamed, deleted and brought back.

use anyhow::{Context, Result, bail, ensure};
use moon_core::automation::candles::venue_of_key;
use moon_core::db::backtest_sets::{self as store, SetMarket, SetRule, Stretch};
use moon_core::market::trade_replay::trade_cache::cleanings;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{SetsChange, head_of, new_name};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum EditOp {
    Create,
    Add,
    ChangeRule,
    Rename,
    Delete,
    Restore,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EditAsk {
    op: EditOp,
    set: Option<i64>,
    name: Option<String>,
    stretches: Option<Vec<StretchAsk>>,
    rule: Option<SetRule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StretchAsk {
    exchange: String,
    market: String,
    from_ms: i64,
    to_ms: i64,
}

impl StretchAsk {
    fn stretch(self) -> Result<Stretch> {
        ensure!(self.from_ms < self.to_ms, "from_ms must be before to_ms");
        // A collection keeps from cleaning whatever is filed inside it later.
        ensure!(
            self.to_ms <= moon_core::util::now_unix_ms_i64(),
            "to_ms is in the future: give Unix milliseconds"
        );
        known(&self.exchange)?;
        Ok(Stretch {
            at: SetMarket {
                exchange: self.exchange,
                market: self.market,
            },
            from_ms: self.from_ms,
            to_ms: self.to_ms,
        })
    }
}

/// The stretches given, checked.
fn given(of: Option<Vec<StretchAsk>>) -> Result<Vec<Stretch>> {
    let of = of.context("supply stretches")?;
    of.into_iter().map(StretchAsk::stretch).collect()
}

/// A rule whose exchanges are known.
fn sound(rule: SetRule) -> Result<SetRule> {
    let named = (rule.exchanges.iter()).chain(rule.off.iter().map(|at| &at.exchange));
    for exchange in named {
        known(exchange)?;
    }
    Ok(rule)
}

/// Refuse an exchange spelled as no store spells it: nothing would ever be found under it.
pub(super) fn known(exchange: &str) -> Result<()> {
    ensure!(
        venue_of_key(exchange).is_some(),
        "{exchange}: no exchange; see recorded_exchanges in backtest_sets"
    );
    Ok(())
}

impl EditAsk {
    pub(super) fn is_delete(&self) -> bool {
        self.op == EditOp::Delete
    }
}

/// Change the saved sets.
pub(super) fn edit(asked: EditAsk) -> Result<(Value, SetsChange)> {
    let set = asked.set.context("supply set");
    let mut change = SetsChange::default();
    let told = match asked.op {
        EditOp::Create => {
            let name = new_name(asked.name.as_ref())?;
            let id = match (asked.rule, asked.stretches) {
                (Some(rule), None) => store::add_rule(&name, &sound(rule)?)?,
                (None, of @ Some(_)) => store::add_collection(&name, &given(of)?)?.0,
                _ => bail!("supply either rule or stretches"),
            };
            json!({"state":"created","set":id,"name":name})
        }
        EditOp::Add => {
            let set = set?;
            let added = store::add(set, &given(asked.stretches)?)?;
            let added = added.context("no such collection; see backtest_sets")?;
            change.sets.push(set);
            json!({"state":"added","set":set,"new_markets":added.coins,
                "new_stretches":added.stretches})
        }
        EditOp::ChangeRule => {
            let head = head_of(set?)?;
            ensure!(
                head.rule.is_some(),
                "that set is a collection and has no rule"
            );
            store::change_rule(head.id, &sound(asked.rule.context("supply rule")?)?)?;
            change.sets.push(head.id);
            json!({"state":"changed","set":head.id})
        }
        EditOp::Rename => {
            let head = head_of(set?)?;
            let name = new_name(asked.name.as_ref())?;
            store::rename(head.id, &name)?;
            json!({"state":"renamed","set":head.id,"name":name})
        }
        EditOp::Delete => {
            let head = head_of(set?)?;
            store::set_deleted(head.id, true)?;
            change.gone.push(head.id);
            json!({"state":"deleted","set":head.id,"name":head.name,
                "note":"Its prints and candles stay for now, but it no longer protects them from a cleaning, and a download into it is paused. op=restore brings it back until MoonTerminal is restarted."})
        }
        EditOp::Restore => {
            let set = set?;
            store::set_deleted(set, false)?;
            let note = (cleanings() > 0).then_some(
                "The tapes were cleaned since MoonTerminal was started. What the set alone held may be deleted: a run over it tells what is missing.",
            );
            json!({"state":"restored","set":set,"name":head_of(set)?.name,"note":note})
        }
    };
    Ok((told, change))
}
