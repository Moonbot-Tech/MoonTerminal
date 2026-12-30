//! The terminal's side of the tape downloads (`moon_core::market::tape_download`): they go on
//! whichever window is open, and whoever shows them observes this entity.
//!
//! The work has a thread of its own. Here its snapshot is looked at four times a second while there
//! is something to look at, and the observers are told only when it moved; a terminal without
//! downloads ticks nothing past its first seconds. The status bar is no observer: a view that reads an
//! entity while it draws is drawn with every notify of it, so the bar reads [`OnBar`], which is none.
//! Every group window draws itself once a second for its clock, and takes the text with it.

pub(crate) mod words;

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use gpui::{App, Context, EventEmitter, Task, WeakEntity, Window};
use moon_ai::mcp::SetsChange;
use moon_core::automation::candles::venue_of_key;
use moon_core::db::backtest_downloads::{self, Order, State};
use moon_core::market::tape_download::{
    self as download, CoinState, Estimate, Host, NoEstimate, NoReach, Reach, Snapshot, Stage,
    TapeDownload,
};
use moon_core::market::tape_weights::TAPE_WEIGHTS;
use moon_core::market::trade_replay::trade_cache::cleanings;
use moon_core::util::now_unix_ms_i64;

use crate::Backend;

use words::Bar;

/// How often the snapshot is looked at while there is something under way.
const TICK: Duration = Duration::from_millis(250);

/// How many looks after the last thing moved before nobody looks any more.
const LAST_LOOKS: u32 = 8;

/// How many looks between two at the cores: one may come while a job runs, and tell what a contract
/// is worth.
const LOOKS_TO_CORES: u32 = 20;

/// Opens the place where the downloads are shown and set going.
pub(crate) type Opener = Rc<dyn Fn(&mut Window, &mut App)>;

/// What the status bar draws from.
#[derive(Default)]
pub(crate) struct OnBar {
    work: OnceCell<TapeDownload>,
    opener: RefCell<Option<Opener>>,
}

impl OnBar {
    /// The entry of the bar, if there is anything to show, and what a click on it does.
    pub(crate) fn entry(&self) -> Option<(Bar, Option<Opener>)> {
        let bar = words::bar(&self.work.get()?.snapshot())?;
        Some((bar, self.opener.borrow().clone()))
    }
}

/// The downloads as the terminal has them. Observers are told when the snapshot moved.
pub(crate) struct TapeDownloads {
    backend: WeakEntity<Backend>,
    /// Started a moment after the terminal is up.
    work: Option<(TapeDownload, Host)>,
    on_bar: Rc<OnBar>,
    revision: u64,
    /// Coins gone over so far, by job: with every one the collections weigh more.
    gone_over: Option<usize>,
    /// Whether the looks go on, and how many of them have seen nothing.
    ticking: bool,
    still: u32,
}

/// The saved sets were changed by an AI client or by a cut on a chart, or tapes came or went by it.
impl EventEmitter<SetsChange> for TapeDownloads {}

/// What an order would take, being found out. Let go of, it is given up.
pub(crate) struct Estimating {
    pub(crate) answer: Task<Result<Estimate, NoEstimate>>,
    /// Coins asked about so far.
    asked: Arc<AtomicUsize>,
    cancel: Arc<AtomicBool>,
}

impl Estimating {
    pub(crate) fn asked(&self) -> usize {
        self.asked.load(Ordering::Relaxed)
    }
}

impl Drop for Estimating {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// How far back the trades of an exchange can be had, by its key.
///
/// Args:
///     market: One market of it, or `None` to ask about the exchange.
pub(crate) fn reach(exchange: &str, market: Option<&str>) -> Result<Reach, NoReach> {
    let venue = venue_of_key(exchange).ok_or(NoReach::NoSource)?;
    download::reach(venue, market, now_unix_ms_i64())
}

impl TapeDownloads {
    pub(crate) fn new(
        backend: WeakEntity<Backend>,
        on_bar: Rc<OnBar>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut downloads = Self {
            backend,
            work: None,
            on_bar,
            revision: 0,
            gone_over: None,
            ticking: false,
            still: 0,
        };
        // Once at the start: what an earlier run has left is shown as paused.
        downloads.watch(cx);
        downloads
    }

    /// What there is to show.
    pub(crate) fn snapshot(&self) -> Arc<Snapshot> {
        let work = self.work.as_ref();
        work.map_or_else(Arc::default, |(work, _)| work.snapshot())
    }

    /// What a click on the status bar's entry opens. Until this is set the entry is no button.
    pub(crate) fn set_opener(&mut self, opener: Opener) {
        *self.on_bar.opener.borrow_mut() = Some(opener);
    }

    /// Make a collection and set a download going that fills it; with others running it waits its
    /// turn. The answer is the collection's id and the job's. Let go of before it has answered, the
    /// order may not be given: keep it or detach it.
    pub(crate) fn create(
        &mut self,
        name: String,
        order: Order,
        markets: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<(i64, i64)>> {
        self.order(cx, move || {
            backtest_downloads::create(&name, &order, &markets)
        })
    }

    /// [`Self::create`] into a collection there is; `None` when it is there no more.
    pub(crate) fn add_to(
        &mut self,
        set: i64,
        order: Order,
        markets: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<Option<i64>>> {
        self.order(cx, move || backtest_downloads::add(set, &order, &markets))
    }

    /// Pause a job, stop it, or set it going: [`State::Running`] takes a paused one up again, and
    /// tries what failed in one that is done. What is downloaded stays in every case. `false` when
    /// there is no such job any more.
    pub(crate) fn set_state(
        &mut self,
        job: i64,
        state: State,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<bool>> {
        self.order(cx, move || backtest_downloads::set_state(job, state))
    }

    /// The jobs' file was changed by somebody else: a collection was deleted or brought back.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some((work, _)) = &self.work {
            work.refresh();
        }
        self.watch(cx);
    }

    /// An AI client changed the sets or the jobs, or a piece of a chart was put into a set: whoever
    /// shows them is told, and what was set going is looked at.
    pub(crate) fn changed_outside(&mut self, change: SetsChange, cx: &mut Context<Self>) {
        self.awaits_news();
        self.refresh(cx);
        cx.emit(change);
    }

    /// Find out what an order would take, before it is given.
    pub(crate) fn estimate(
        &mut self,
        order: Order,
        markets: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Estimating {
        let (asked, cancel) = (
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicBool::new(false)),
        );
        let (of_task, stop) = (Arc::clone(&asked), Arc::clone(&cancel));
        let answer = cx.spawn(async move |this, cx| {
            let host = this.update(cx, |this, cx| this.host(cx)).ok().flatten();
            let Some(host) = host else {
                return Err(NoEstimate::Cancelled);
            };
            let work = async move { download::estimate(&host, &order, &markets, &stop, &of_task) };
            cx.background_executor().spawn(work).await
        });
        Estimating {
            answer,
            asked,
            cancel,
        }
    }

    /// Change the jobs' file off the UI thread, and have the work go by it.
    fn order<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
    ) -> Task<anyhow::Result<T>> {
        self.awaits_news();
        cx.spawn(async move |this, cx| {
            // The cores first: the job may ask at once what a contract is worth.
            this.update(cx, |this, cx| this.host(cx)).ok().flatten();
            let done = cx
                .background_executor()
                .spawn(async move { change() })
                .await;
            let _ = this.update(cx, |this, cx| this.refresh(cx));
            done
        })
    }

    /// What comes from now on is news.
    fn awaits_news(&mut self) {
        let now = self.snapshot();
        self.gone_over.get_or_insert_with(|| gone_over(&now));
    }

    /// What the work needs of the terminal, with the cores as they are now; it is started by the
    /// first who asks. `None` when the terminal is on its way out.
    fn host(&mut self, cx: &mut Context<Self>) -> Option<Host> {
        let backend = self.backend.upgrade()?;
        let backend = backend.read(cx);
        let source = backend.session.market_source();
        let (_, host) = self.work.get_or_insert_with(|| {
            let host = Host {
                source,
                speakers: Default::default(),
                lacking: moon_backtest::tuner::history::lacking_candles,
            };
            let work = TapeDownload::start(host.clone());
            let _ = self.on_bar.work.set(work.clone());
            backend.lend_downloads(&work, &host);
            (work, host)
        });
        host.follow(&backend.config.servers);
        Some(host.clone())
    }

    /// Look at the work until nothing is under way.
    fn watch(&mut self, cx: &mut Context<Self>) {
        self.still = 0;
        if std::mem::replace(&mut self.ticking, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let mut looks = 0;
            loop {
                let goes_on = this.update(cx, |this, cx| {
                    if looks % LOOKS_TO_CORES == 0 {
                        this.host(cx);
                    }
                    this.look(cx)
                });
                if !goes_on.unwrap_or(false) {
                    return;
                }
                looks += 1;
                executor.timer(TICK).await;
            }
        })
        .detach();
    }

    /// Tell the observers what moved; whether to look again.
    fn look(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((work, _)) = &self.work else {
            self.ticking = false;
            return false;
        };
        let (revision, snapshot) = (work.revision(), work.snapshot());
        if revision != self.revision {
            (self.revision, self.still) = (revision, 0);
            let gone_over = gone_over(&snapshot);
            // What an earlier run has left was weighed with everything else.
            let before = self.gone_over.replace(gone_over);
            // Nobody who has not asked for the weights yet has old ones.
            if before.is_some_and(|before| before != gone_over)
                && TAPE_WEIGHTS.snapshot().figures.is_some()
                && let Some(backend) = self.backend.upgrade()
            {
                crate::settings::tape_weights::recount(backend.read(cx), cx);
            }
            cx.notify();
        }
        self.still += 1;
        let is_at_work =
            |stage: &Stage| !matches!(stage, Stage::Paused(_) | Stage::Stopped | Stage::Done);
        self.ticking =
            self.still < LAST_LOOKS || snapshot.jobs.iter().any(|job| is_at_work(&job.stage));
        self.ticking
    }
}

/// How many coins of all the jobs have been gone over.
fn gone_over(snapshot: &Snapshot) -> usize {
    let coins = snapshot.jobs.iter().flat_map(|job| &job.coins);
    let is_over = |state: &CoinState| matches!(state, CoinState::Done | CoinState::Failed(_));
    coins.filter(|coin| is_over(&coin.state)).count()
}

/// Take what an AI client did to the saved sets to whoever shows them, and clean the tapes where it
/// was told to.
pub(crate) fn follow_ai(backend: &Backend, change: SetsChange, cx: &mut Context<Backend>) {
    let downloads = backend.tape_download.clone();
    if change.clean {
        let cleaned = crate::settings::tape_weights::clean(backend, true, cx);
        let (downloads, before) = (downloads.clone(), cleanings());
        cx.spawn(async move |backend, cx| {
            let cleaned = cleaned.await;
            let _ = backend.update(cx, |backend, _| backend.tell_cleaned(cleaned));
            // Whatever it came to, the lists may show tapes that are there no more.
            let gone = SetsChange {
                tapes: true,
                cleaned: Some(cleanings() != before),
                ..SetsChange::default()
            };
            cx.update(|cx| downloads.update(cx, |of, cx| of.changed_outside(gone, cx)));
        })
        .detach();
    }
    downloads.update(cx, |of, cx| of.changed_outside(change, cx));
}
