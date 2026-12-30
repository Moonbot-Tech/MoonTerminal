//! Files put in, by the rules of the page's "Insert from a file…".

use std::collections::BTreeMap;
use std::path::{Component, PathBuf, Prefix};

use anyhow::{Context, Result, bail, ensure};
use moon_core::config::paths;
use moon_core::db::backtest_sets::{self as store, SetHead, SetMarket, Stretch};
use moon_core::db::tuner::threshold_search::SearchHandle;
use moon_core::market::share::{self, Answer, Hints, Outcome, PutError, Said, Stores};
use moon_core::market::tape_download as download;
use moon_core::market::trade_replay::trade_cache;
use serde::Deserialize;
use serde_json::{Value, json};

use super::super::Shared;
use super::edit::known;
use super::{
    MAX_ROWS, SetsChange, Shelf, changed, collection, exchange_name, exchanges_of, goes_on,
    new_name,
};

/// A place on this computer. A share on another one is refused: only opening it would sign this user
/// in there.
pub(super) fn local_file(text: &str) -> Result<PathBuf> {
    let path = PathBuf::from(text);
    ensure!(
        path.is_absolute(),
        "{text}: give the whole path of the file"
    );
    let is_share = matches!(path.components().next(), Some(Component::Prefix(prefix))
        if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)));
    ensure!(
        !is_share,
        "{text}: files are read from this computer's own disks alone"
    );
    let kind = path.extension().and_then(|kind| kind.to_str());
    ensure!(
        kind.is_some_and(|kind| ["bin", "zip"]
            .iter()
            .any(|known| kind.eq_ignore_ascii_case(known))),
        "{text}: a .bin or a .zip of tapes is needed"
    );
    Ok(path)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ImportAsk {
    pub(super) files: Vec<String>,
    /// Where they go; without either they are only looked into.
    set: Option<i64>,
    name: Option<String>,
    /// For every item that does not say its own.
    exchange: Option<String>,
    clock_minutes: Option<i32>,
    /// For single items, before the two above.
    #[serde(default)]
    answers: Vec<ImportAnswer>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportAnswer {
    item: usize,
    exchange: Option<String>,
    clock_minutes: Option<i32>,
}

/// Look into files, and put them into a collection where one is told.
pub(super) fn import(
    shared: &Shared,
    shelf: &Shelf,
    lent: &download::Host,
    asked: ImportAsk,
    files: &[PathBuf],
    handle: &SearchHandle,
) -> Result<Value> {
    // Before anything is stored: tapes nobody names would go with the next cleaning.
    let into = match (asked.set, &asked.name) {
        (None, None) => None,
        (Some(set), None) => Some(Ok(collection(set)?)),
        (None, asked @ Some(_)) => {
            let fresh = new_name(asked.as_ref())?;
            Some(Err(fresh))
        }
        _ => bail!("supply either set or name"),
    };
    let stores = Stores {
        trades: trade_cache::handle().context("the tape store is not running")?,
        klines: (shared.host.candles)(),
        prices: Some(paths::market_prices_db_path_no_create()).filter(|path| path.exists()),
    };
    let mut exchanges = lent.exchanges();
    exchanges.extend(exchanges_of(&paths::trades_db_path_no_create())?);
    exchanges.sort();
    exchanges.dedup();
    let zone = |unix_ms| (moon_core::util::time::local_utc_offset_ms_at(unix_ms) / 60_000) as i32;
    let hints = Hints {
        exchanges: &exchanges,
        zone: &zone,
    };
    let stopped = || Ok(json!({"state":"stopped","note":"Nothing was put in."}));
    let Some(look) = share::look(files, &hints, &stores, &|step| goes_on(handle, 0, step)) else {
        return stopped();
    };
    let Some(into) = into else {
        let open = |item: &share::Item| {
            (item.found.as_ref())
                .is_ok_and(|of| of.exchange.known().is_none() || of.clock.known().is_none())
        };
        // Those that need an answer first: a page may not hold them all.
        let mut items: Vec<_> = look.items.iter().enumerate().collect();
        items.sort_by_key(|(_, item)| !open(item));
        let items: Vec<_> = (items.into_iter())
            .take(MAX_ROWS)
            .map(|(at, item)| item_of(at, item))
            .collect();
        let names: BTreeMap<_, _> = (exchanges.iter())
            .map(|key| (key, exchange_name(key)))
            .collect();
        return Ok(json!({
            "state":"looked_into",
            "items":items,
            "items_in_all":look.items.len(),
            "items_not_saying_exchange_or_clock":look.items.iter().filter(|item| open(item)).count(),
            "exchanges":names,
            "next":"Call again with the same files and set or name to put every readable item in. exchange and clock_minutes answer for the items that do not say their own, answers for single ones; a guess has to be confirmed by the user and given.",
        }));
    };
    for exchange in
        (asked.exchange.iter()).chain(asked.answers.iter().filter_map(|of| of.exchange.as_ref()))
    {
        known(exchange)?;
    }
    let is_there = |at: usize| look.items.get(at).is_some_and(|item| item.found.is_ok());
    if let Some(of) = asked.answers.iter().find(|of| !is_there(of.item)) {
        bail!("answers: there is no item {} that can be read", of.item);
    }
    let single: BTreeMap<usize, &ImportAnswer> =
        asked.answers.iter().map(|of| (of.item, of)).collect();
    let answers: Vec<Answer> = (look.items.iter().enumerate())
        .filter(|(_, item)| item.found.is_ok())
        .map(|(item, _)| {
            let own = single.get(&item);
            Answer {
                item,
                exchange: (own.and_then(|own| own.exchange.clone()))
                    .or_else(|| asked.exchange.clone()),
                clock: own
                    .and_then(|own| own.clock_minutes)
                    .or(asked.clock_minutes),
            }
        })
        .collect();
    ensure!(
        !answers.is_empty(),
        "none of the files is a tape that can be read"
    );
    let watch = |step| goes_on(handle, 1, step);
    let put = match share::put(&look, &answers, &hints, &stores, &watch) {
        Err(PutError::Stopped) => return stopped(),
        put => put.context("the files were not put in")?,
    };
    let of: Vec<Stretch> = (put.stretches().into_iter())
        .map(|of| Stretch {
            at: SetMarket {
                exchange: of.exchange,
                market: of.market,
            },
            from_ms: of.from_ms,
            to_ms: of.to_ms,
        })
        .collect();
    let set = if of.is_empty() {
        None
    } else {
        Some(collected(into, &of)?)
    };
    let totals = put.totals();
    let refused: Vec<_> = (put.placed.iter())
        .filter_map(|placed| match &placed.outcome {
            Outcome::Refused(why) => Some(json!({"item":placed.item,
                "file":look.items.get(placed.item).map(|item| &item.name),"why":format!("{why:?}")})),
            _ => None,
        })
        .take(MAX_ROWS)
        .collect();
    let unchecked = (put.placed.iter())
        .filter(|of| !of.checked && !of.stretches.is_empty())
        .count();
    let told = json!({
        "state":"put_in","set":set.as_ref().map(|of| of.id),"name":set.as_ref().map(|of| &of.name),
        "instead_of":set.as_ref().and_then(|of| of.instead_of.as_ref()),
        "stretches":of.len(),"stopped_early":put.stopped,"new":totals.new,
        "completed":totals.completed,"already_there":totals.already_there,
        "prints_added":totals.prints,"not_readable":look.items.len() - answers.len(),
        "refused":totals.refused,"refused_items":refused,
        "not_checked_against_own_prices":unchecked,
    });
    // The collection names the tapes from here on, and the store may be cleaned again.
    drop(put);
    let change = SetsChange {
        sets: set.map(|of| of.id).into_iter().collect(),
        tapes: true,
        ..SetsChange::default()
    };
    changed(shared, shelf, change);
    Ok(told)
}

/// The collection that holds what was put in.
struct Collected {
    id: i64,
    name: String,
    /// Why it is another one than was asked for.
    instead_of: Option<String>,
}

/// Name stored tapes by a collection. One that was deleted meanwhile, or cannot be written, is left as
/// it is and a new one is made beside it: nothing else keeps the tapes.
fn collected(into: Result<SetHead, String>, of: &[Stretch]) -> Result<Collected> {
    let (name, instead_of) = match into {
        Ok(head) => match store::add(head.id, of) {
            Ok(Some(_)) => {
                return Ok(Collected {
                    id: head.id,
                    name: head.name,
                    instead_of: None,
                });
            }
            Ok(None) => (head.name, Some("the collection was deleted".to_owned())),
            Err(why) => {
                let heads = store::heads().unwrap_or_default();
                let is_free = |name: &String| !heads.iter().any(|head| head.name == *name);
                let other = (2..)
                    .map(|number| format!("{} {number}", head.name))
                    .find(is_free);
                (other.unwrap_or(head.name), Some(format!("{why:#}")))
            }
        },
        Err(name) => (name, None),
    };
    let (id, _) = store::add_collection(&name, of)?;
    Ok(Collected {
        id,
        name,
        instead_of,
    })
}

/// What is known of a stretch in a file.
fn item_of(at: usize, item: &share::Item) -> Value {
    let found = match &item.found {
        Ok(found) => found,
        Err(why) => return json!({"item":at,"file":item.name,"error":why.to_string()}),
    };
    json!({
        "item":at,"file":item.name,"coin":found.coin,"market":found.market,
        "exchange":said(&found.exchange),"clock_minutes":said(&found.clock),
        "from_ms_by_its_clock":found.from_ms,"to_ms_by_its_clock":found.to_ms,
        "prints":found.prints,"candles":found.candles,"minutes_held_already":found.held_ms.map(|ms| ms / 60_000),
        "price_check":format!("{:?}", found.check),
    })
}

/// What a file says, or what is only guessed.
fn said<T: serde::Serialize>(said: &Said<T>) -> Value {
    match (said.known(), said.guess()) {
        (Some(known), _) => json!({"known":known}),
        (None, Some(guess)) => json!({"guess":guess}),
        (None, None) => Value::Null,
    }
}
