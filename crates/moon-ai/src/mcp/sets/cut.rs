//! A collection cut by conditions, by the count the page makes.

use anyhow::{Result, ensure};
use moon_backtest::tuner::history::candles_before;
use moon_core::config::paths;
use moon_core::db::backtest_sets::{self as store, Made, SetMarket};
use moon_core::db::tuner::threshold_search::SearchHandle;
use moon_core::market::cut::{Bounds, Conditions};
use moon_core::market::tape_download::{self as download, TapeDownload};
use moon_core::market::tape_sift::{Beside, Found, sift};
use serde::Deserialize;
use serde_json::{Value, json};

use super::super::Shared;
use super::{MAX_ROWS, SetsChange, Shelf, collection, goes_on, new_name};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CutAsk {
    set: i64,
    pub(super) conditions: Conditions,
    /// The name of the collection to save what is kept as; without one it is only counted.
    pub(super) save_as: Option<String>,
    /// Take the rest out of the collection that was cut, and delete what nobody needs then.
    #[serde(default)]
    pub(super) drop_rest: bool,
}

/// Refuse to clean the tapes while they are being downloaded: neither would come to its end.
pub(super) fn no_download(work: &TapeDownload) -> Result<()> {
    ensure!(
        work.snapshot().under_way().is_none(),
        "a download is under way, and what nobody needs cannot be deleted meanwhile; pause it with backtest_download or omit drop_rest"
    );
    Ok(())
}

/// Refuse bounds nothing is between.
pub(super) fn in_order(of: &Conditions) -> Result<()> {
    let bounds = [of.shot.down, of.shot.up, of.range.moved, of.turnover.traded];
    let is_turned = |of: &Bounds| of.from.zip(of.to).is_some_and(|(from, to)| from > to);
    ensure!(
        !bounds.iter().any(is_turned),
        "a condition has from above to"
    );
    Ok(())
}

/// Hold a collection against conditions, save what is kept and take the rest out, as far as asked for.
pub(super) fn cut(
    shared: &Shared,
    shelf: &Shelf,
    (work, lent): (&TapeDownload, &download::Host),
    asked: &CutAsk,
    handle: &SearchHandle,
) -> Result<Value> {
    collection(asked.set)?;
    let name = (asked.save_as.as_ref())
        .map(|name| new_name(Some(name)))
        .transpose()?;
    let by = asked.conditions;
    if let Some(made) = store::made()?.get(&asked.set) {
        ensure!(
            by.is_within(&made.by),
            "that collection was cut already, and what these conditions ask for beyond its own is not in it any more: {}",
            serde_json::to_string(&made.by)?
        );
    }
    let of = store::stretches_of(asked.set, (i64::MIN, i64::MAX))?;
    let klines = (shared.host.candles)();
    let beside = Beside {
        worth: &|at: &SetMarket| lent.worth_of(&at.exchange, &at.market),
        before: &|at: &SetMarket, from_ms| {
            candles_before(klines.as_ref(), &at.exchange, &at.market, from_ms)
        },
    };
    let file = paths::trades_db_path_no_create();
    let found = sift(&file, &of, &by, beside, &|step| goes_on(handle, 0, step))?;
    let Some(found) = found else {
        return Ok(json!({"state":"stopped","note":"Nothing was saved."}));
    };
    let mut told = found_of(&found);
    if name.is_none() && !asked.drop_rest {
        return Ok(told);
    }
    ensure!(
        !found.kept.is_empty(),
        "nothing meets the conditions, so nothing was saved and nothing was taken out"
    );
    if let Some(name) = name {
        let from = Some(asked.set);
        let (id, _) = store::add_cut(&name, &found.kept, &Made { by, from })?;
        told["saved_as"] = json!({"set":id,"name":name});
    }
    let mut change = SetsChange::default();
    if asked.drop_rest {
        // Whatever was saved is told of, also where the rest has to stay.
        let dropped = no_download(work).and_then(|()| {
            let is_there = store::let_go(asked.set, &found.gone, &by)?;
            ensure!(is_there, "the collection was deleted meanwhile");
            Ok(())
        });
        told["rest"] = match dropped {
            Ok(()) => {
                (change.sets, change.clean) = (vec![asked.set], true);
                json!(
                    "The collection holds what is kept alone. MoonTerminal was told to delete the prints and candles that no collection and no trade needs: cleaning_now in backtest_sets says whether it is at it, last_cleaning_asked_for_here what it came to."
                )
            }
            Err(why) => json!(format!("Left in the collection: {why:#}")),
        };
    }
    shelf.note(change);
    (shared.host.wake)();
    Ok(told)
}

/// What a cut came to.
fn found_of(found: &Found) -> Value {
    let refused: Vec<_> = (found.refused.iter().take(MAX_ROWS))
        .map(
            |(at, why)| json!({"exchange":at.exchange,"market":at.market,"why":format!("{why:?}")}),
        )
        .collect();
    let kept_ms: i64 = found.kept.iter().map(|of| of.to_ms - of.from_ms).sum();
    json!({
        "state":"found",
        "kept_stretches":found.kept.len(),
        "kept_minutes":kept_ms / 60_000,
        "kept_bytes":found.bytes,
        "of_bytes":found.of_bytes,
        "tapes_judged":found.tapes,
        "not_judged":refused,
        "tapes_without_candles_before":found.blind,
        "stretches_no_longer_held":found.missing,
    })
}
