//! "Count": the strategies as they stand and V1 over the checked tapes.
//!
//! Nothing is run until the button is pressed or a search the user started leaves its answer in V1,
//! and only what has no answer for the settings on screen is run ([`super::state::Cell`]). The tapes
//! go in pieces, so the rows and the figures fill as it runs and a stop keeps what is done.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use gpui::Context;
use moon_backtest::library::Library;
use moon_backtest::tuner::tapes::TapeKey;
use moon_backtest::tuner::{Missing, Remark, TapeBacktest, TapeTask};
use moon_core::db::tuner::ticks::batch_search::Changes;
use moon_core::db::tuner::ticks::tapes::lost_since;
use moon_core::db::{ReadCancellation, current_read_cancellation};
use moon_core::market::trade_replay::trade_cache::cleanings;

use super::super::axis::TicksAxis;
use super::super::state::{SuggState, TicksState};
use super::ground::{Ground, Placed};
use super::sets::Chosen;
use super::state::{Answer, Cell, Column, Counted, Pair, Seen, TrustState, column_of};
use crate::analytics::AnalyticsView;
use crate::analytics::bg::ReadLane;
use crate::analytics::tuner::StratMode;
use crate::load_state::LoadState;

/// How many tapes go to the library at once: enough to keep every thread busy, few enough for the
/// rows to fill steadily.
const PIECE: usize = 96;

/// How often a count under way is looked at.
const LOOK: Duration = Duration::from_millis(250);

/// What a count under way tells the page.
#[derive(Default)]
struct Share {
    stop: AtomicBool,
    /// The runs answered, those that had an answer among them, and all of them.
    done: AtomicUsize,
    of: AtomicUsize,
    fresh: Mutex<Fresh>,
}

/// What it found since the page last looked.
#[derive(Default)]
struct Fresh {
    answers: Vec<(TapeKey, usize, usize, Cell)>,
    figures: Option<Figures>,
}

/// The figures over the runs that are done.
struct Figures {
    seen: Seen,
    now: Column,
    v1: Option<Column>,
    remarks: Vec<Remark>,
}

/// A count under way.
pub(in crate::analytics::tuner) struct Count {
    share: Arc<Share>,
    started: Instant,
    expected: Option<Duration>,
    /// [`Counted::settings`], [`Counted::asked`] and [`Counted::period`] of what it runs.
    settings: u64,
    asked: u64,
    period: (i64, i64),
    /// The stretches it is over, and how many columns it has.
    played: Vec<TapeKey>,
    sides: usize,
    /// The settings of each strategy ([`super::state::TapesState::sigs`]).
    sigs: Vec<[u64; 2]>,
}

impl Count {
    /// How far it is: runs answered of all.
    pub(super) fn progress(&self) -> (usize, usize) {
        let of = |count: &AtomicUsize| count.load(Ordering::Relaxed);
        (of(&self.share.done), of(&self.share.of))
    }

    /// Whether the figures are its own.
    pub(super) fn is_of(&self, counted: &Counted) -> bool {
        (self.settings, self.asked) == (counted.settings, counted.asked)
    }

    pub(super) fn is_stopping(&self) -> bool {
        self.share.stop.load(Ordering::Relaxed)
    }

    /// The time left, by the pace so far, or by the estimate before there is one.
    pub(super) fn left(&self) -> Option<Duration> {
        let (done, of) = self.progress();
        let took = self.started.elapsed();
        if done == 0 || of == 0 {
            return self.expected.map(|whole| whole.saturating_sub(took));
        }
        Some(took.mul_f64(of.saturating_sub(done) as f64 / done as f64))
    }
}

/// A library that is never run, for the questions that only count.
pub(super) fn unasked(
    library: Library,
) -> TapeBacktest<impl Fn(&TapeTask) -> Result<moon_backtest::tuner::TapeRun, Missing> + Sync> {
    TapeBacktest::new(library, |_: &TapeTask| Err(Missing::WholeTape))
}

/// The library's own estimate, on its reference machine, of so many runs of each kind.
///
/// Args:
///     runs: The kind of the strategy, how many tapes, and for how many variants each.
fn reference<'a>(
    library: Library,
    runs: impl Iterator<Item = (&'a str, usize, usize)>,
) -> Duration {
    let backtest = unasked(library);
    runs.map(|(kind, tapes, variants)| {
        backtest.estimate(std::iter::repeat_n(kind, tapes), variants)
    })
    .sum()
}

/// What is to be counted.
struct Job {
    ground: Ground,
    /// The tapes and the strategies that play on them.
    at: Vec<(usize, usize)>,
    changes: Changes,
    /// The answers there are already.
    held: HashMap<(usize, usize), Pair>,
    share: Arc<Share>,
    /// The cleanings of the store the list was read after; `None` where a list left behind is not
    /// looked for.
    read_after: Option<u64>,
}

/// What a count came to beside what it shared.
struct Finished {
    /// What it ran on, with the cores' ways to the exchange looked up, and over what.
    ground: Ground,
    at: Vec<(usize, usize)>,
    /// This machine against the reference one, when anything was run.
    pace: Option<f64>,
    /// Whether the store has let some of the tapes go since the list was read, before the count or
    /// under it.
    outdated: bool,
}

impl Job {
    /// Run it, to the end or to a stop.
    fn run(self) -> Finished {
        let token = current_read_cancellation();
        let share = Arc::clone(&self.share);
        let cancelled = || {
            share.stop.load(Ordering::Relaxed)
                || token.as_ref().is_some_and(ReadCancellation::is_cancelled)
        };
        let listed = Arc::clone(&self.ground.listed);
        // A cleaning of the store, the one at start above all, may come after the list was read,
        // and in the middle of a count as well.
        let read_after = self.read_after;
        let at: Vec<usize> = self.at.iter().map(|&(tape, _)| tape).collect();
        let outdated = || {
            let tapes = || {
                at.iter()
                    .map(|&at| &listed.list.tapes[at])
                    .collect::<Vec<_>>()
            };
            read_after.is_some_and(|after| after != cleanings() && lost_since(&tapes(), after) > 0)
        };
        if outdated() {
            return Finished {
                ground: self.ground,
                at: self.at,
                pace: None,
                outdated: true,
            };
        }
        let ground = self.ground.with_round_trips();
        let (library, plays) = (ground.library, Arc::clone(&ground.plays));
        let placed = ground.tasks(self.at.iter().copied());
        let sides = 1 + usize::from(!self.changes.is_empty());
        let variants: [Changes; 2] = [Vec::new(), self.changes];
        let sig = |play: usize, side: usize| plays[play].sig_of(&variants[side]);
        let mut answers: Vec<[Option<Answer>; 2]> = (placed.iter())
            .map(|at| {
                let held = self.held.get(&(at.tape, at.play));
                [0, 1].map(|side| {
                    let cell = held?[side].as_ref()?;
                    let same = cell.sig == sig(at.play, side) && cell.terms == at.task.terms;
                    (side < sides && same && cell.stands()).then(|| Arc::clone(&cell.answer))
                })
            })
            .collect();
        let lacks = |answers: &[Option<Answer>; 2]| -> Vec<usize> {
            (0..sides).filter(|&side| answers[side].is_none()).collect()
        };
        let mut groups: HashMap<Vec<usize>, Vec<usize>> = HashMap::new();
        for (at, answers) in answers.iter().enumerate() {
            groups.entry(lacks(answers)).or_default().push(at);
        }
        let mut done = groups.remove(&Vec::new()).map_or(0, |known| known.len());
        share.of.store(placed.len(), Ordering::Relaxed);
        share.done.store(done, Ordering::Relaxed);
        let backtest = ground.clone().backtest();
        let (started, mut expected) = (Instant::now(), Duration::ZERO);
        let mut told = started;
        // The tapes that lack both columns first: they are what the press was for.
        let mut groups: Vec<_> = groups.into_iter().collect();
        groups.sort_by_key(|(lacking, _)| std::cmp::Reverse(lacking.len()));
        'run: for (lacking, members) in &groups {
            let wanted: Vec<Changes> = lacking.iter().map(|&side| variants[side].clone()).collect();
            // The latest first, as the list has them.
            for piece in members.rchunks(PIECE) {
                let tasks: Vec<TapeTask> =
                    piece.iter().map(|&at| placed[at].task.clone()).collect();
                let Some(columns) = backtest.columns(&tasks, &wanted, &cancelled) else {
                    break 'run;
                };
                let kinds = tasks
                    .iter()
                    .map(|task| (&*task.strategy.kind, 1, wanted.len()));
                expected += reference(library, kinds);
                let mut fresh = Vec::new();
                for (&side, column) in lacking.iter().zip(columns) {
                    for (&at, answer) in piece.iter().zip(column.answers) {
                        let Placed { task, play, tape } = &placed[at];
                        let answer = Arc::new(answer);
                        answers[at][side] = Some(Arc::clone(&answer));
                        let (sig, terms) = (sig(*play, side), task.terms);
                        let cell = Cell { sig, terms, answer };
                        fresh.push((listed.keys[*tape].clone(), *play, side, cell));
                    }
                }
                done += piece.len();
                let figures = (told.elapsed() >= LOOK).then(|| figures(&placed, &answers, sides));
                if figures.is_some() {
                    told = Instant::now();
                }
                let mut shared = share.fresh.lock().unwrap_or_else(PoisonError::into_inner);
                shared.answers.extend(fresh);
                shared.figures = figures.or(shared.figures.take());
                drop(shared);
                share.done.store(done, Ordering::Relaxed);
            }
        }
        let took = started.elapsed();
        let last = figures(&placed, &answers, sides);
        share
            .fresh
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .figures = Some(last);
        Finished {
            ground,
            at: self.at,
            outdated: !cancelled() && outdated(),
            pace: (!expected.is_zero()).then(|| took.as_secs_f64() / expected.as_secs_f64()),
        }
    }
}

/// Whether a run is answered in every column.
fn is_whole(answers: &[Option<Answer>; 2], sides: usize) -> bool {
    answers[..sides].iter().all(Option::is_some)
}

/// What became of the tapes under the strategies as they stand: a tape is told once however many
/// of them play on it. One that could not be run in either column is told so.
fn seen(placed: &[Placed], answers: &[[Option<Answer>; 2]], sides: usize) -> Seen {
    let mut tapes: HashMap<usize, Vec<&[Option<Answer>; 2]>> = HashMap::new();
    for (at, answers) in placed.iter().zip(answers) {
        tapes.entry(at.tape).or_default().push(answers);
    }
    let mut seen = Seen {
        of: tapes.len(),
        ..Seen::default()
    };
    for runs in tapes.into_values() {
        if !runs.iter().all(|answers| is_whole(answers, sides)) {
            continue;
        }
        let now: Vec<_> = runs.iter().filter_map(|run| run[0].as_deref()).collect();
        let ran: Vec<_> = now.iter().filter_map(|run| run.as_ref().ok()).collect();
        seen.done += 1;
        let refused = |answers: &&&[Option<Answer>; 2]| {
            let runs = answers.iter().take(sides).flatten();
            runs.into_iter().any(|run| run.is_err())
        };
        seen.refused += usize::from(runs.iter().any(|answers| refused(&answers)));
        seen.entered += usize::from(ran.iter().any(|run| !run.trades.is_empty()));
        seen.unlisted += usize::from(!ran.is_empty() && ran.iter().all(|run| run.unlisted));
    }
    seen
}

/// The figures over the runs answered in every column: both columns are of the same tapes.
fn figures(placed: &[Placed], answers: &[[Option<Answer>; 2]], sides: usize) -> Figures {
    let done: Vec<usize> = (0..placed.len())
        .filter(|&at| is_whole(&answers[at], sides))
        .collect();
    let tasks: Vec<TapeTask> = done.iter().map(|&at| placed[at].task.clone()).collect();
    let column = |side: usize| {
        let of_side: Vec<Answer> = done
            .iter()
            .filter_map(|&at| answers[at][side].clone())
            .collect();
        (column_of(&tasks, &of_side), of_side)
    };
    let (now, of_now) = column(0);
    // What is to be known of every tape alike is told once.
    let mut told: HashMap<&Remark, usize> = HashMap::new();
    let ran = || {
        of_now
            .iter()
            .filter_map(|answer| answer.as_ref().as_ref().ok())
    };
    for remark in ran().flat_map(|answer| &answer.remarks) {
        *told.entry(remark).or_default() += 1;
    }
    let ran = ran().filter(|answer| !answer.unlisted).count();
    let remarks = (told.into_iter()).filter(|&(_, tapes)| ran > 1 && tapes == ran);
    Figures {
        seen: seen(placed, answers, sides),
        remarks: remarks.map(|(remark, _)| remark.clone()).collect(),
        v1: (sides == 2).then(|| column(1).0),
        now,
    }
}

impl AnalyticsView {
    /// How long a press of "Count" will take; `None` without a library or with nothing to run.
    pub(super) fn count_time(&self) -> Option<Duration> {
        let state = &self.ticks[TicksAxis::Backtest];
        let library = super::library::loaded()?;
        let lacking = state.tapes.lacking(&state.variant_changes());
        let kinds = lacking.iter().zip(state.tapes.plays.iter());
        let runs = kinds.flat_map(|(&[one, both], play)| {
            let kind = &*play.tested.kind;
            [(kind, one, 1), (kind, both, 2)]
        });
        let runs = runs.filter(|&(_, tapes, _)| tapes > 0);
        let whole = reference(library, runs);
        (!whole.is_zero()).then(|| whole.mul_f64(state.tapes.pace.unwrap_or(1.0)))
    }

    /// Whether the button can be pressed: there is something to run and nothing running.
    pub(super) fn can_count(&self) -> bool {
        let state = &self.ticks[TicksAxis::Backtest];
        TicksAxis::Backtest.ready()
            && state.sample_ready()
            && state.tapes.count.is_none()
            && matches!(state.sugg, SuggState::Idle)
            && state.tapes.shown().runs > 0
    }

    /// The button: run what has no answer for the settings on screen.
    ///
    /// A list the store has let tapes go of is read again first, and the count follows by itself
    /// ([`Self::start_owed_count`]).
    pub(super) fn start_count(&mut self, cx: &mut Context<Self>) {
        self.run_count(true, cx);
    }

    /// Start the count that waited for the list or the strategies to be read again, once they are as
    /// read as they will be. A set chosen or a V1 typed since is not the one it was owed for.
    pub(super) fn start_owed_count(&mut self, cx: &mut Context<Self>) {
        if self.ticks[TicksAxis::Backtest].take_owed_count() {
            self.run_count(false, cx);
        }
    }

    /// Count what a search has just put into V1: its figures are part of the answer. A list that is
    /// being read is waited for, and so is a strategy written under the search: counted before it
    /// is read, the figures would be of values it no longer holds.
    pub(in crate::analytics::tuner::ticks) fn count_found(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.ticks[TicksAxis::Backtest];
        state.tapes.count_owed = Some(state.owed_count());
        if !state.dirty && state.take_owed_count() {
            self.run_count(true, cx);
        }
    }

    /// Args:
    ///     look: Whether to read the list again if it is behind the store. Not for the count that
    ///         follows such a reading: a store that goes on losing tapes would hold it for good.
    fn run_count(&mut self, look: bool, cx: &mut Context<Self>) {
        self.ticks[TicksAxis::Backtest].tapes.count_owed = None;
        if !self.can_count() {
            return;
        }
        let Some(ground) = self.tapes_ground(cx) else {
            return;
        };
        let expected = self.count_time();
        let state = &mut self.ticks[TicksAxis::Backtest];
        let changes = state.variant_changes();
        let tapes = &mut state.tapes;
        let shown = tapes.shown();
        let at = tapes.played_at(&shown);
        let held = (at.iter())
            .filter_map(|&(tape, play)| {
                let pairs = tapes.pairs(&ground.listed.keys[tape])?;
                Some(((tape, play), pairs.get(play)?.clone()))
            })
            .collect();
        let read_after = look.then_some(tapes.read_after);
        let share = Arc::new(Share::default());
        share.of.store(at.len(), Ordering::Relaxed);
        tapes.count_seq = tapes.count_seq.wrapping_add(1);
        let seq = tapes.count_seq;
        // The two share a lane: a check under way ends here, and follows this count anew.
        if tapes.trust == TrustState::Running {
            tapes.trust = TrustState::None;
        }
        tapes.count = Some(Count {
            share: Arc::clone(&share),
            started: Instant::now(),
            expected,
            settings: tapes.settings(&changes),
            asked: shown.sig,
            period: ground.listed.period,
            played: (shown.played.iter())
                .map(|&at| ground.listed.keys[at].clone())
                .collect(),
            sides: 1 + usize::from(!changes.is_empty()),
            sigs: tapes.sigs(&changes),
        });
        let job = Job {
            ground,
            at,
            changes,
            held,
            share,
            read_after,
        };
        self.follow_count(seq, cx);
        let finished = move |this: &mut Self, finished: Finished, cx: &mut Context<Self>| {
            let tapes = &mut this.ticks[TicksAxis::Backtest].tapes;
            if tapes.count_seq != seq {
                return;
            }
            tapes.take_fresh();
            let count = tapes.count.take();
            let stopped = count.as_ref().is_some_and(Count::is_stopping);
            if finished.outdated {
                // Figures short of the tapes let go are not worth a glance; the answers stay.
                tapes.counted = None;
                if !stopped {
                    let state = &mut this.ticks[TicksAxis::Backtest];
                    state.tapes.count_owed = Some(state.owed_count());
                }
                this.reload_tapes_list(true, cx);
                return;
            }
            if let Some(count) = count {
                tapes.hide_idle(&count.played, &count.sigs, count.sides);
            }
            tapes.round_trips.clone_from(&finished.ground.round_trips);
            tapes.pace = finished.pace.or(tapes.pace);
            this.draw_tape_trades(cx);
            if stopped {
                this.compare_was(cx);
            } else {
                this.start_trust(finished.ground, &finished.at, cx);
            }
            // So are candles that came to its tapes.
            this.read_fives(cx);
            // A strategy written while this ran is read now.
            if this.ticks[TicksAxis::Backtest].dirty {
                this.request_axis_if_stale(StratMode::Backtest, cx);
            }
            cx.notify();
        };
        self.spawn_latest_db(
            &[ReadLane::TapesRun],
            false,
            cx,
            move || job.run(),
            finished,
        );
        cx.notify();
    }

    /// Fold what the count finds into the page while it runs.
    fn follow_count(&self, seq: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            let mut seen = 0;
            loop {
                executor.timer(LOOK).await;
                let going = cx.update(|cx| {
                    this.update(cx, |this, cx| {
                        let tapes = &mut this.ticks[TicksAxis::Backtest].tapes;
                        let Some(count) = tapes.count.as_ref().filter(|_| tapes.count_seq == seq)
                        else {
                            return false;
                        };
                        let done = count.progress().0;
                        if done != seen {
                            seen = done;
                            tapes.take_fresh();
                            if this.axis_on_screen(TicksAxis::Backtest) {
                                cx.notify();
                            }
                        }
                        true
                    })
                    .unwrap_or(false)
                });
                if !going {
                    return;
                }
            }
        })
        .detach();
    }

    /// "Stop": the runs under way end, and what is done stays.
    pub(super) fn stop_tapes_count(&mut self, cx: &mut Context<Self>) {
        self.ticks[TicksAxis::Backtest].tapes.stop_count();
        cx.notify();
    }
}

impl TicksState {
    /// What a count that waits is of: the set and V1 on screen.
    pub(super) fn owed_count(&self) -> (Chosen, Changes) {
        (self.tapes.sets.chosen, self.variant_changes())
    }

    /// Whether the count that waits starts now. One of a set or a V1 left since is forgotten.
    fn take_owed_count(&mut self) -> bool {
        let now = self.owed_count();
        let reading = matches!(self.data, LoadState::Loading { .. });
        let tapes = &mut self.tapes;
        // Under the filter by candles a tape whose candles are being looked at is not listed yet.
        let looking = tapes.filter().whole && tapes.fives_reading;
        if tapes.count_owed.is_none() || reading || !tapes.settled() || looking {
            return false;
        }
        tapes.count_owed.take() == Some(now)
    }

    /// The list is read again, for tapes of it are gone: figures that were of the whole of it are
    /// owed over what is left. A count that was stopped stays stopped, and one that is owed already
    /// is not forgotten.
    pub(super) fn owe_recount(&mut self) {
        let finished = (self.tapes.counted.as_ref())
            .is_some_and(|counted| counted.seen.done == counted.seen.of)
            && self.tapes.is_counted(&self.variant_changes());
        if self.tapes.count_owed.is_none() && finished {
            self.tapes.count_owed = Some(self.owed_count());
        }
    }
}

impl super::state::TapesState {
    /// Ask a count under way to stop.
    pub(super) fn stop_count(&mut self) {
        if let Some(count) = &self.count {
            count.share.stop.store(true, Ordering::Relaxed);
        }
    }

    /// Take what the count under way has found since the last look.
    fn take_fresh(&mut self) {
        let Some(count) = &self.count else {
            return;
        };
        let (settings, asked, period) = (count.settings, count.asked, count.period);
        let mut shared = count
            .share
            .fresh
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let fresh = std::mem::take(&mut *shared);
        drop(shared);
        for (key, play, side, cell) in fresh.answers {
            self.answer(key, play, side, cell);
        }
        if let Some(figures) = fresh.figures {
            self.counted = Some(Counted {
                settings,
                asked,
                period,
                seen: figures.seen,
                now: figures.now,
                v1: figures.v1,
                remarks: figures.remarks,
            });
        }
        // A list sorted by a figure follows it.
        self.touch();
    }
}

#[cfg(test)]
mod tests;
