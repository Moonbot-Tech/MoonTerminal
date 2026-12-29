//! The Backtest page's sets for AI clients: what is saved, what is being downloaded into it, files
//! put in, and a collection cut by conditions.
//!
//! The sets are the terminal's, in `backtest_sets.sqlite`; the station has none and says so. What
//! changes is a list of stretches: prints and candles stay once in the common stores, and what cleans
//! those keeps whatever a saved collection or a trade still needs. Reading access is enough: nothing
//! here reaches a core, an order or a strategy.
//!
//! What takes long — an estimate, a file, a cut — is a search of its own ([`super::searches`]). A
//! download is the terminal's own job: it goes on without the client, and the page shows it.

mod cut;
mod edit;
mod fetch;
mod import;
mod schema;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::{Context, Result, ensure};
use moon_core::automation::candles::venue_of_key;
use moon_core::automation::ids;
use moon_core::config::{AppConfig, paths};
use moon_core::db::backtest_sets::{self as store, Made, SetHead, SetRule};
use moon_core::db::tuner::threshold_search::SearchHandle;
use moon_core::market::share;
use moon_core::market::tape_download::{self as download, JobView, Snapshot, TapeDownload};
use moon_core::market::tape_weights::{Cleaned, TAPE_WEIGHTS, Work};
use moon_core::market::trade_replay::trade_cache::TapeFile;
use moon_core::session::SessionManager;
use moon_core::station_api::mcp::Scope;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::OwnedSemaphorePermit;

use super::{Caller, OwnerReply, Shared, searches, tools::report_read};
use cut::CutAsk;
use edit::EditAsk;
use fetch::{DownloadAsk, DownloadOp};
use import::ImportAsk;
pub(super) use schema::{id_schema, schemas};

pub(super) const LIST: &str = "backtest_sets";
pub(super) const EDIT: &str = "backtest_set_edit";
pub(super) const CUT: &str = "backtest_set_cut";
pub(super) const IMPORT: &str = "backtest_set_import";
pub(super) const DOWNLOAD: &str = "backtest_download";

/// Rows of one page.
const MAX_ROWS: usize = 200;

/// Downloads that are over and are told of all the same, and failed markets named of each.
const OVER_SHOWN: usize = 10;
const FAILED_SHOWN: usize = 20;

/// What an AI client did to the sets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetsChange {
    /// The sets that hold or ask for something else now.
    pub sets: Vec<i64>,
    /// The sets that are deleted.
    pub gone: Vec<i64>,
    /// Tapes came into the store or went from it.
    pub tapes: bool,
    /// What no collection and no trade needs is to be deleted.
    pub clean: bool,
    /// A cleaning asked for by [`Self::clean`] is over; whether it deleted anything.
    pub cleaned: Option<bool>,
}

/// What a terminal lends for the work with its sets, and what it is told in return. Read from any
/// thread.
#[derive(Default)]
pub struct Shelf {
    /// The downloads of this terminal, with what they need of it.
    downloads: Mutex<Option<(TapeDownload, download::Host)>>,
    /// Whether [`Self::change`] holds anything: the terminal asks with every wake of its feeds.
    is_changed: AtomicBool,
    change: Mutex<SetsChange>,
    cleaning: Mutex<Cleaning>,
}

/// The cleanings AI clients asked for.
#[derive(Default)]
struct Cleaning {
    /// How many the terminal has taken up that are not over.
    under_way: usize,
    /// What the last one came to.
    last: Option<Result<Cleaned, String>>,
}

impl Shelf {
    /// Lend the downloads.
    pub fn lend(&self, work: &TapeDownload, host: &download::Host) {
        *lock(&self.downloads) = Some((work.clone(), host.clone()));
    }

    /// What was done to the sets since this was asked last.
    pub fn take_change(&self) -> Option<SetsChange> {
        if !self.is_changed.swap(false, Ordering::AcqRel) {
            return None;
        }
        let mut change = lock(&self.change);
        // Before the wish is gone from here: in between nobody would see a cleaning.
        lock(&self.cleaning).under_way += usize::from(change.clean);
        Some(std::mem::take(&mut *change))
    }

    /// The cleaning asked for by [`SetsChange::clean`] is over.
    pub fn cleaned(&self, cleaned: Result<Cleaned>) {
        let mut cleaning = lock(&self.cleaning);
        cleaning.under_way = cleaning.under_way.saturating_sub(1);
        cleaning.last = Some(cleaned.map_err(|why| format!("{why:#}")));
    }

    /// Whether tapes are being deleted, or are about to be.
    fn is_cleaning(&self) -> bool {
        lock(&self.change).clean
            || lock(&self.cleaning).under_way > 0
            || matches!(TAPE_WEIGHTS.snapshot().work, Work::Cleaning(_))
    }

    /// What the last cleaning an AI client asked for came to.
    fn last_cleaning(&self) -> Value {
        match &lock(&self.cleaning).last {
            None => Value::Null,
            Some(Ok(done)) => json!({"freed_bytes":done.freed,
                "file_bytes_before":done.file_bytes.0,"file_bytes_after":done.file_bytes.1}),
            Some(Err(why)) => json!({"not_finished":why}),
        }
    }

    fn downloads(&self) -> Result<(TapeDownload, download::Host)> {
        (lock(&self.downloads).clone())
            .context("MoonTerminal is still starting its downloads; retry shortly")
    }

    fn note(&self, new: SetsChange) {
        let mut change = lock(&self.change);
        change.sets.extend(new.sets);
        change.gone.extend(new.gone);
        change.tapes |= new.tapes;
        change.clean |= new.clean;
        drop(change);
        self.is_changed.store(true, Ordering::Release);
    }
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The host's sets.
pub(super) fn shelf(shared: &Shared) -> Result<Arc<Shelf>> {
    shared.host.sets.clone().context(
        "the Backtest page's sets are in the MoonTerminal application and not on this host; connect the AI client to MoonTerminal on the computer where it runs",
    )
}

/// The leave for one long piece of work on the sets.
fn leave(shared: &Shared) -> Result<OwnedSemaphorePermit> {
    shared.set_work.clone().try_acquire_owned().map_err(|_| {
        anyhow::anyhow!(
            "an estimate, an import or a cut is under way; stop it with search_stop if it is yours, or retry later"
        )
    })
}

/// Whether this module answers a tool.
pub(super) fn answers(name: &str) -> bool {
    [LIST, EDIT, CUT, IMPORT, DOWNLOAD].contains(&name)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListAsk {
    set: Option<i64>,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
}

/// Take what a call needs of the sessions, on the thread that owns them, and answer it off that
/// thread.
pub(super) fn request(
    session: &SessionManager,
    cfg: &AppConfig,
    shared: &Arc<Shared>,
    who: &Caller,
    name: &str,
    args: Value,
) -> Result<OwnerReply> {
    let shelf = shelf(shared)?;
    who.check(shared, Scope::Read, &[])?;
    let host = shared.clone();
    let begun = |tool, work: Box<Long>| {
        let value = searches::start(shared, who, tool, Vec::new(), leave(shared)?, work)?;
        let cores = Vec::new();
        Ok(OwnerReply::ScopedValue { cores, value })
    };
    match name {
        LIST => {
            let asked: ListAsk = serde_json::from_value(args)?;
            let jobs = shelf.downloads().map(|(work, _)| work.snapshot());
            Ok(quick(shared, who, move || match asked.set {
                Some(set) => stretches_of(set, &asked),
                None => listed(&shelf, jobs.ok().as_deref(), &asked),
            }))
        }
        EDIT => {
            let asked: EditAsk = serde_json::from_value(args)?;
            Ok(quick(shared, who, move || {
                ensure!(
                    !(asked.is_delete() && shelf.is_cleaning()),
                    "a cleaning is under way and would take the set's tapes with it; retry when cleaning_now in backtest_sets is false"
                );
                let (told, change) = edit::edit(asked)?;
                changed(&host, &shelf, change);
                Ok(told)
            }))
        }
        CUT => {
            let asked: CutAsk = serde_json::from_value(args)?;
            ensure!(
                !asked.conditions.keeps_all(),
                "conditions ask for nothing, so everything would be kept"
            );
            cut::in_order(&asked.conditions)?;
            let (work, lent) = lent(&shelf, cfg)?;
            if asked.drop_rest {
                cut::no_download(&work)?;
            }
            begun(
                CUT,
                Box::new(move |handle| cut::cut(&host, &shelf, (&work, &lent), &asked, handle)),
            )
        }
        IMPORT => {
            let asked: ImportAsk = serde_json::from_value(args)?;
            let files = (asked.files.iter())
                .map(|file| import::local_file(file))
                .collect::<Result<Vec<_>>>()?;
            let (_, lent) = lent(&shelf, cfg)?;
            begun(
                IMPORT,
                Box::new(move |handle| import::import(&host, &shelf, &lent, asked, &files, handle)),
            )
        }
        DOWNLOAD => {
            let asked: DownloadAsk = serde_json::from_value(args)?;
            if matches!(
                asked.op,
                DownloadOp::Pause | DownloadOp::Resume | DownloadOp::Stop
            ) {
                return Ok(quick(shared, who, move || {
                    let told = fetch::change_job(&asked)?;
                    changed(&host, &shelf, SetsChange::default());
                    Ok(told)
                }));
            }
            let core = ids::parse(asked.core.as_ref().context("supply core")?)?;
            who.check(shared, Scope::Read, &[core])?;
            let address = (session.market_source().replay_address(core))
                .map_err(|_| anyhow::anyhow!("core has no market data yet; retry shortly"))?;
            let (_, lent) = lent(&shelf, cfg)?;
            let (order, markets) = fetch::ordered(&asked, &address.exchange_key)?;
            if asked.op == DownloadOp::Estimate {
                return begun(
                    DOWNLOAD,
                    Box::new(move |handle| fetch::estimate(&lent, &order, &markets, handle)),
                );
            }
            Ok(quick(shared, who, move || {
                let told = fetch::start(&asked, &order, &markets)?;
                changed(&host, &shelf, SetsChange::default());
                Ok(told)
            }))
        }
        _ => unreachable!("the names are those of `answers`"),
    }
}

/// Work that is answered by a handle.
type Long = dyn FnOnce(&SearchHandle) -> Result<Value> + Send;

/// Work of a moment, among the reads of reports.
fn quick(
    shared: &Arc<Shared>,
    who: &Caller,
    work: impl FnOnce() -> Result<Value> + Send + 'static,
) -> OwnerReply {
    let (shared, who) = (shared.clone(), who.clone());
    OwnerReply::Report(Box::pin(async move {
        report_read(&shared, &who, &[], work).await
    }))
}

/// The downloads, with the cores as they are now.
fn lent(shelf: &Shelf, cfg: &AppConfig) -> Result<(TapeDownload, download::Host)> {
    let lent = shelf.downloads()?;
    lent.1.follow(&cfg.servers);
    Ok(lent)
}

/// Tell the terminal that its sets are others now.
fn changed(host: &Shared, shelf: &Shelf, change: SetsChange) {
    shelf.note(change);
    (host.host.wake)();
}

/// The collection by its id.
fn collection(set: i64) -> Result<SetHead> {
    let head = head_of(set)?;
    ensure!(
        head.rule.is_none(),
        "that set is a rule: a condition over the recorded tapes, with no stretches of its own"
    );
    Ok(head)
}

/// A saved set by its id.
pub(super) fn head_of(set: i64) -> Result<SetHead> {
    (store::heads()?.into_iter())
        .find(|head| head.id == set)
        .context("no such set; see backtest_sets")
}

/// A name nobody has yet: a client that asks again after an answer that was lost would else make a
/// second set.
fn new_name(name: Option<&String>) -> Result<String> {
    let name = name.map(|name| name.trim()).unwrap_or_default();
    ensure!(!name.is_empty(), "supply a name");
    ensure!(
        !store::heads()?.iter().any(|head| head.name == name),
        "a set of that name is there already; see backtest_sets"
    );
    Ok(name.to_owned())
}

/// An exchange by its key, as a person calls it.
fn exchange_name(key: &str) -> Option<String> {
    let venue = venue_of_key(key)?;
    Some(format!("{} {:?}", venue.brand.display(), venue.kind))
}

/// Every set, and every download.
fn listed(shelf: &Shelf, downloads: Option<&Snapshot>, asked: &ListAsk) -> Result<Value> {
    let held = store::held_in((i64::MIN, i64::MAX))?;
    let made = store::made()?;
    let heads = store::heads()?;
    let limit = asked.limit.unwrap_or(MAX_ROWS);
    let sets: Vec<Value> = (heads.iter().skip(asked.offset).take(limit))
        .map(|head| {
            let mut row = json!({"set":head.id,"name":head.name});
            match &head.rule {
                Some(rule) => {
                    row["kind"] = json!("rule");
                    row["rule"] = rule_of(rule);
                }
                None => {
                    let held = held.get(&head.id).copied().unwrap_or_default();
                    row["kind"] = json!("collection");
                    row["markets"] = json!(held.coins);
                    row["stretches"] = json!(held.stretches);
                    row["minutes"] = json!(held.held_ms / 60_000);
                    row["from_ms"] = json!((held.stretches > 0).then_some(held.reach.0));
                    row["to_ms"] = json!((held.stretches > 0).then_some(held.reach.1));
                    if let Some(Made { by, from }) = made.get(&head.id) {
                        row["cut_by"] = json!(by);
                        row["cut_out_of"] = json!(from);
                    }
                }
            }
            row
        })
        .collect();
    let (jobs, unread) = downloads.map_or((&[][..], None), |of| (&of.jobs[..], of.unread.as_ref()));
    // Every one that is not over, and the last of those that are, the latest first.
    let is_over =
        |job: &&Arc<JobView>| matches!(job.stage, download::Stage::Done | download::Stage::Stopped);
    let mut over = jobs.iter().filter(is_over).rev();
    let mut shown: Vec<_> = over.by_ref().take(OVER_SHOWN).collect();
    shown.reverse();
    shown.extend(jobs.iter().filter(|job| !is_over(job)));
    let file = paths::trades_db_path_no_create();
    let exchanges: BTreeMap<String, Option<String>> = (exchanges_of(&file)?.into_iter())
        .map(|key| (exchange_name(&key), key))
        .map(|(name, key)| (key, name))
        .collect();
    Ok(json!({
        "sets":sets,
        "sets_in_all":heads.len(),
        "next_offset":(asked.offset + sets.len() < heads.len()).then_some(asked.offset + sets.len()),
        "downloads":shown.iter().rev().map(|job| job_of(job)).collect::<Vec<_>>(),
        "older_downloads_over":over.count(),
        "downloads_unread":unread.map(|why| why.to_string()),
        "recorded_exchanges":exchanges,
        "tape_file_bytes":std::fs::metadata(&file).map(|file| file.len()).ok(),
        "cleaning_now":shelf.is_cleaning(),
        "last_cleaning_asked_for_here":shelf.last_cleaning(),
        "reading":"A rule is a condition over the recorded tapes and holds none itself. A collection is a list of stretches. Give a set's id as set to backtest_run or backtest_search to calculate over it, or here to page through a collection's stretches.",
    }))
}

/// A rule in a list: the markets it leaves out are counted, for they may be hundreds.
fn rule_of(rule: &SetRule) -> Value {
    let mut told = json!(rule);
    told["off"] = json!(rule.off.len());
    told
}

/// The exchanges of the tapes there are, by their keys.
fn exchanges_of(file: &Path) -> Result<Vec<String>> {
    if !file.try_exists()? {
        return Ok(Vec::new());
    }
    let held = TapeFile::open(file)?.coverage()?;
    let mut known: Vec<String> = held.into_keys().map(|(exchange, _)| exchange).collect();
    known.sort();
    known.dedup();
    Ok(known)
}

/// A download as it stands.
fn job_of(job: &JobView) -> Value {
    use download::{CoinState, Stage, Why};
    let (stage, why) = match &job.stage {
        Stage::Queued => ("queued", None),
        Stage::Planning => ("planning", None),
        Stage::Reading => ("reading", None),
        Stage::Offline(why) => ("offline", Some(why.clone())),
        Stage::Candles => ("candles", None),
        Stage::Paused(why) => (
            "paused",
            why.as_ref().map(|why| match why {
                Why::NoRoom { needs, room } => {
                    format!("needs {needs} bytes, there is room for {room}")
                }
                Why::Store(text) | Why::Sets(text) | Why::Temp(text) => text.clone(),
                Why::Broken => "the work broke down; the log says where".to_owned(),
            }),
        ),
        Stage::Stopped => ("stopped", None),
        Stage::Done => ("done", None),
    };
    let done = (job.coins.iter()).filter(|coin| coin.state == CoinState::Done);
    let failed: Vec<Value> = (job.coins.iter())
        .filter_map(|coin| match &coin.state {
            CoinState::Failed(reason) => {
                Some(json!({"market":&*coin.market,"why":format!("{reason:?}")}))
            }
            _ => None,
        })
        .collect();
    json!({
        "job":job.id,"set":job.set,"stage":stage,"why":why,
        "done_percent":(f64::from(job.done) * 1000.0).round() / 10.0,
        "exchange":job.order.exchange,"from_ms":job.order.from_ms,"to_ms":job.order.to_ms,
        "markets":job.coins.len(),"markets_done":done.count(),"failed":failed.iter().take(FAILED_SHOWN).collect::<Vec<_>>(),"failed_in_all":failed.len(),
        "bytes_a_second":job.flowing.map(|flow| flow.speed),
        "seconds_left":job.flowing.and_then(|flow| flow.left).map(|left| left.as_secs()),
    })
}

/// A page of a collection's stretches.
fn stretches_of(set: i64, asked: &ListAsk) -> Result<Value> {
    let head = head_of(set)?;
    if let Some(rule) = head.rule {
        return Ok(json!({"set":set,"name":head.name,"kind":"rule","rule":rule}));
    }
    let mut all = store::stretches_of(set, (i64::MIN, i64::MAX))?;
    all.sort();
    let limit = asked.limit.unwrap_or(MAX_ROWS);
    let rows: Vec<_> = (all.iter().skip(asked.offset).take(limit))
        .map(|of| json!([of.at.exchange, of.at.market, of.from_ms, of.to_ms]))
        .collect();
    let next = asked.offset + rows.len();
    Ok(
        json!({"set":set,"name":head.name,"columns":["exchange","market","from_ms","to_ms"],
        "rows":rows,"total":all.len(),"next_offset":(next < all.len()).then_some(next)}),
    )
}

/// Tell how far a piece of work is; whether to go on.
///
/// Args:
///     part: Which part of the work it is: each counts from nothing.
fn goes_on(handle: &SearchHandle, part: usize, step: share::Step) -> bool {
    handle.advance_stage(part, step.done, step.total);
    !handle.is_cancelled()
}

#[cfg(test)]
mod tests;
