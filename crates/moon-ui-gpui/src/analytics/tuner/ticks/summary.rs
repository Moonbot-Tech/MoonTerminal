//! View-free account of the displayed variant, its search verdict and changed fields.

use std::collections::HashMap;
use std::time::Duration;

use gpui::{App, Context, Window};
use moon_core::db::tuner::ticks::TICK_PARAMS;
use moon_core::db::tuner::ticks::batch_search::{Checks, Neighbour};
use moon_core::db::tuner::ticks::params::ParamGroup;
use moon_core::db::tuner::ticks::search::{MIN_HOLDOUT, MIN_SEARCH_DEALS, SearchResult};
use moon_ui::MoonPalette;
use rust_i18n::t;
use std::rc::Rc;

use super::super::shared::SaveDialog;
use super::axis::TicksAxis;
use super::estimate::{duration_text, remaining_time};
use super::sections::GridSection;
use super::state::{NowValue, SuggState, TicksState};
use super::tapes::library::EngineState;
use crate::analytics::AnalyticsView;
use crate::analytics::summary::fmt_signed_unit;

mod card;
pub(super) use card::{SummaryActs, parameters_header, pinned_verdict_el, summary_card_el};

/// Immutable inline consent, captured before the user presses the final write button.
pub(in crate::analytics::tuner) struct WriteConfirm {
    pub write: SaveDialog,
    pub name: String,
    pub core: String,
    pub n: usize,
    pub holdout_worse: bool,
    pub reason: Option<String>,
    pub warns: Vec<String>,
}

/// View-free text shown inside the single inline confirmation.
pub(super) struct ConfirmModel {
    pub title: String,
    pub reason: Option<String>,
    pub bold_reason: bool,
    pub warns: Vec<String>,
}

/// The decision supported by the current search, never by a superseded variant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    Idle,
    Running {
        done: usize,
        total: usize,
        /// What the run has done, in thousandths — the bar: the finished restarts and the work of
        /// the running ones ([`super::estimate::run_permille`]).
        permille: u16,
        left: Option<Duration>,
        points: usize,
        /// Stop was pressed and the run is winding down to its best so far: no time left to
        /// show, and no second Stop to press.
        stopping: bool,
    },
    Cannot(String),
    Apply,
    DontApply(Why),
    Unchecked(Unchecked),
    /// The search moved no field and the column holds no edit either: the "variant" is the
    /// strategies as they stand, so there is nothing to apply and nothing left unchecked.
    NoBetter,
    /// The axis has nothing to compute with ([`EngineState`]), so there is no search to speak of.
    NoEngine(EngineState),
}

/// What a slice of V1 lost to: the strategies' own replay under the same model, or — where the
/// model could not replay them — the fact (`SearchResult::train_reference`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Against {
    Base,
    Fact,
}

impl Against {
    /// The reference a slice was held against, from whether its base replay exists.
    fn of(base_known: bool) -> Self {
        if base_known { Self::Base } else { Self::Fact }
    }
}

/// A numerical reason why the found variant should not be applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Why {
    Train(Against),
    HoldoutWorse(Against),
    HoldoutOpen {
        k: usize,
    },
    /// Held edits excluded deals that close under the current strategy settings.
    HeldOpen {
        n: usize,
    },
    NoGain,
    /// The gain is one trade's doing: without the best one there is none, over all the trades or
    /// over the held-back ones.
    OneTrade,
    /// `n` of the values a grid step beside the found ones lose to the current settings on the
    /// held-back trades.
    Neighbours {
        n: usize,
    },
}

/// Why the displayed point has no sufficient independent check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Unchecked {
    Whole,
    Small(i64),
    HandEdited,
    /// A found value stands at the end of its range: what lies past it was never tried.
    RangeEnd,
    /// The model could not replay the strategies as they stand, so V1 has only the fact beside
    /// it: a comparison that carries the model's own error whole and cannot support advice.
    NoBase,
    /// So many of the tapes went under the search: its variants were run over different ones.
    Lost(usize),
    /// Other candles came to some of the tapes since the search began.
    OldCandles,
}

/// What the values beside the found ones come to on the held-back trades.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Around {
    /// Every one is no worse than the current settings, or the answer moved no number.
    Steady,
    /// None is worse, but a found value has a side that was never tried.
    RangeEnd,
    /// So many are worse, out of so many.
    Worse(usize, usize),
}

impl Around {
    /// Hold every neighbour against the strategies as they stand, on the trades the search never
    /// saw, or on those it did where it held none back.
    fn of(checks: &Checks, result: &SearchResult) -> Self {
        let base = result
            .holdout_reference()
            .unwrap_or_else(|| result.train_reference());
        // A neighbour that leaves a trade open has no whole result to be steady by.
        let holds = |step: &Neighbour| {
            let score = step.holdout.as_ref().unwrap_or(&step.train);
            score.open + score.unjudged == 0 && score.tally.profit >= base.profit
        };
        let steps = || {
            let sides = checks.neighbours.iter();
            sides.flat_map(|field| [&field.below, &field.above])
        };
        let worse = steps().flatten().filter(|step| !holds(step)).count();
        if worse > 0 {
            Self::Worse(worse, steps().flatten().count())
        } else if checks.neighbours.iter().any(|field| field.at_edge()) {
            Self::RangeEnd
        } else {
            Self::Steady
        }
    }
}

/// Whether the gain is more than one trade's doing, over all the trades and over the held-back
/// ones alone.
fn outlives_best_trade(checks: &Checks) -> bool {
    checks.whole().survives() && checks.holdout.is_none_or(|held_back| held_back.survives())
}

/// Hold an advice to apply to what the answer rests on. A search over many values finds a better
/// one on noise as well, and the held-back trades alone let half of those through; these two
/// checks stop most of the rest.
fn checked_verdict(
    verdict: Verdict,
    result: Option<&SearchResult>,
    checks: Option<&Checks>,
) -> Verdict {
    let (Verdict::Apply, Some(result), Some(checks)) = (&verdict, result, checks) else {
        return verdict;
    };
    if !outlives_best_trade(checks) {
        return Verdict::DontApply(Why::OneTrade);
    }
    match Around::of(checks, result) {
        Around::Steady => verdict,
        Around::RangeEnd => Verdict::Unchecked(Unchecked::RangeEnd),
        Around::Worse(n, _) => Verdict::DontApply(Why::Neighbours { n }),
    }
}

/// One of the two checks as the card shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CheckRow {
    pub label: String,
    pub value: String,
    pub tip: String,
    /// `None` where there is nothing to pass: the range ended.
    pub passed: Option<bool>,
}

/// The two checks of an answer, in the card's words.
fn check_rows(checks: &Checks, result: &SearchResult) -> Vec<CheckRow> {
    let held_back = checks.holdout.map_or(f64::NAN, |gain| gain.without_best());
    let around = Around::of(checks, result);
    let mut rows = vec![CheckRow {
        label: t!("analytics.backtest.check.best").to_string(),
        value: t!(
            "analytics.backtest.check.best_val",
            all = fmt_signed_unit(checks.whole().without_best()),
            held = fmt_signed_unit(held_back)
        )
        .to_string(),
        tip: t!("analytics.backtest.check.best_tip").to_string(),
        passed: Some(outlives_best_trade(checks)),
    }];
    // An answer of switches and lists alone has no values beside it.
    if !checks.neighbours.is_empty() {
        rows.push(CheckRow {
            label: t!("analytics.backtest.check.beside").to_string(),
            value: match around {
                Around::Steady => t!("analytics.backtest.check.beside_ok").to_string(),
                Around::RangeEnd => t!("analytics.backtest.check.beside_end").to_string(),
                Around::Worse(n, of) => {
                    t!("analytics.backtest.check.beside_worse", n = n, m = of).to_string()
                }
            },
            tip: t!("analytics.backtest.check.beside_tip").to_string(),
            passed: match around {
                Around::Steady => Some(true),
                Around::RangeEnd => None,
                Around::Worse(..) => Some(false),
            },
        });
    }
    rows
}

/// Apply requires strict gains over the strategies' own replay, a closed sufficient holdout, and
/// no sample loss from held edits.
///
/// V1 is held against the strategies as they stand replayed by the same model
/// (`SearchResult::base_train`), not against the fact: on a scope the model over-estimates, the
/// fact would credit that error to every V1, an answer that moved nothing included. Where the
/// model has no such replay the fact stands in, and can only refuse.
pub(super) fn verdict_of(
    running: Option<(usize, usize, u16, Option<Duration>, usize, bool)>,
    too_few: Option<usize>,
    refusal: Option<&str>,
    result: Option<&SearchResult>,
    has_changes: bool,
) -> Verdict {
    if let Some((done, total, permille, left, points, stopping)) = running {
        return Verdict::Running {
            done,
            total,
            permille,
            left,
            points,
            stopping,
        };
    }
    if let Some(n) = too_few.filter(|_| result.is_none()) {
        return Verdict::Cannot(
            t!("analytics.ticks.sum.too_few", n = n, min = MIN_SEARCH_DEALS).to_string(),
        );
    }
    let Some(r) = result else {
        return match refusal {
            Some(reason) => Verdict::Cannot(reason.to_string()),
            None if has_changes => Verdict::Unchecked(Unchecked::HandEdited),
            None => Verdict::Idle,
        };
    };
    if r.stats.left_open_by_held > 0 {
        return Verdict::DontApply(Why::HeldOpen {
            n: r.stats.left_open_by_held,
        });
    }
    // An answer that moved nothing is no variant. With edits of the user's still in the column
    // it is one — theirs — and is judged like any other.
    if r.values.is_empty() && !has_changes {
        return Verdict::NoBetter;
    }
    let train_ref = r.train_reference();
    if r.train.profit < train_ref.profit {
        return Verdict::DontApply(Why::Train(Against::of(r.base_train.is_some())));
    }
    let held_back = r.holdout.as_ref().zip(r.holdout_reference());
    // A holdout large enough to speak refuses first, whatever it is held against.
    if let Some((hold, hold_ref)) = held_back.filter(|(hold, _)| hold.n >= MIN_HOLDOUT) {
        if hold.profit < hold_ref.profit {
            return Verdict::DontApply(Why::HoldoutWorse(Against::of(r.base_holdout.is_some())));
        }
        if r.holdout_open > 0 {
            return Verdict::DontApply(Why::HoldoutOpen { k: r.holdout_open });
        }
    }
    if !r.base_known() {
        return Verdict::Unchecked(Unchecked::NoBase);
    }
    let Some((hold, hold_ref)) = held_back else {
        return Verdict::Unchecked(Unchecked::Whole);
    };
    if hold.n < MIN_HOLDOUT {
        return Verdict::Unchecked(Unchecked::Small(hold.n));
    }
    if r.holdout_loses || r.train.profit <= train_ref.profit || hold.profit <= hold_ref.profit {
        return Verdict::DontApply(Why::NoGain);
    }
    Verdict::Apply
}

/// What is said of a search the store took tapes from.
pub(super) fn lost_text(n: usize) -> String {
    t!("analytics.backtest.sugg_lost", n = n).to_string()
}

/// The verdict and sentence a write's consent carries.
///
/// Outside a read they are the card's own. During a same-scope reload the card stands in its
/// last verdict, which can predate the variant now in the column — a search runs on through a
/// report reload and lands in it, and a hand edit replaces it — while Save stays available
/// (issue #1332). So the consent judges the variant's own search answer instead
/// ([`TicksState::current_result`]); the scope's sample count is left out, since until the
/// tape answers it would read as a refusal of the sample, while the variant's own count, scored
/// over the rows it ran on, still refuses an Apply that closes too few deals.
///
/// Args:
///     state: The axis state the consent is prepared from.
///     model: The card's model, built from the same state.
///
/// Returns:
///     The verdict and its sentence, as the consent states them.
pub(super) fn consent_verdict(state: &TicksState, model: &SummaryModel) -> (Verdict, String) {
    if !model.loading || matches!(model.verdict, Verdict::NoEngine(_)) {
        return (model.verdict.clone(), model.sentence.clone());
    }
    let verdict = state_verdict(state, None, None);
    let sentence = sentence(
        state.axis,
        &verdict,
        0,
        0,
        state.population().readiness.fetchable,
    );
    (verdict, sentence)
}

/// The advice on the state's own variant and search answer, every hold on it applied.
fn state_verdict(
    state: &TicksState,
    running: Option<(usize, usize, u16, Option<Duration>, usize, bool)>,
    too_few: Option<usize>,
) -> Verdict {
    let result = state.current_result();
    // Too few tapes are said in the backtest's words, as a refusal of its own.
    let (few_trades, few_tapes) = match state.axis {
        TicksAxis::Model => (too_few, None),
        TicksAxis::Backtest => {
            let key = state.axis.words("analytics.ticks.sum.too_few");
            let help = state.axis.words("analytics.ticks.sum.cannot_help");
            let text = |n| format!("{} {}", t!(key, n = n, min = MIN_SEARCH_DEALS), t!(help));
            (None, too_few.map(text))
        }
    };
    let advice = verdict_of(
        running,
        few_trades,
        few_tapes.as_deref().or(state.sugg_refusal.as_deref()),
        result,
        state.has_changes(),
    );
    if running.is_none() && result.is_some() && state.last_lost > 0 {
        return Verdict::Unchecked(Unchecked::Lost(state.last_lost));
    }
    if running.is_none() && state.is_result_outdated() {
        return Verdict::Unchecked(Unchecked::OldCandles);
    }
    sample_verdict(
        checked_verdict(advice, result, state.current_checks()),
        state.variant_too_few(),
    )
}

/// Refuse automatic advice when the scored variant closes too few deals.
pub(super) fn sample_verdict(verdict: Verdict, too_few: Option<usize>) -> Verdict {
    if verdict == Verdict::Apply
        && let Some(n) = too_few
    {
        Verdict::Cannot(
            t!("analytics.ticks.var_too_few", n = n, min = MIN_SEARCH_DEALS).to_string(),
        )
    } else {
        verdict
    }
}

/// Translate the tag independently of the explanatory sentence.
pub(super) fn tag(verdict: &Verdict) -> String {
    t!(match verdict {
        Verdict::Idle => "analytics.ticks.sum.tag_idle",
        Verdict::Running { .. } => "analytics.ticks.sum.tag_running",
        Verdict::Cannot(_) => "analytics.ticks.sum.tag_cannot",
        Verdict::Apply => "analytics.ticks.sum.tag_apply",
        Verdict::DontApply(_) => "analytics.ticks.sum.tag_dont",
        Verdict::Unchecked(_) => "analytics.ticks.sum.tag_unchecked",
        Verdict::NoBetter => "analytics.ticks.sum.tag_no_better",
        Verdict::NoEngine(EngineState::Failed(_)) => "analytics.backtest.tag_failed",
        Verdict::NoEngine(EngineState::Downloading(_)) => "analytics.backtest.tag_downloading",
        Verdict::NoEngine(EngineState::Opening) => "analytics.backtest.tag_opening",
        Verdict::NoEngine(_) => "analytics.backtest.tag_off",
    })
    .to_string()
}

/// Include moving entry-point work without adding an empty counter to a plain search.
pub(super) fn progress_text(done: usize, total: usize, points: usize) -> String {
    let text = t!("analytics.ticks.sum.progress", done = done, total = total).to_string();
    if points > 0 {
        format!(
            "{text} · {}",
            t!("analytics.ticks.sum.progress_points", n = points)
        )
    } else {
        text
    }
}

/// Explain the verdict using the launched sample and the tape that can still be fetched.
pub(super) fn sentence(
    axis: TicksAxis,
    verdict: &Verdict,
    train_n: usize,
    hold_n: usize,
    fetchable: usize,
) -> String {
    match verdict {
        Verdict::Idle => t!(axis.words("analytics.ticks.sum.idle")).to_string(),
        Verdict::Running { .. } if hold_n == 0 => {
            t!(axis.words("analytics.ticks.sum.running_whole"), n = train_n).to_string()
        }
        Verdict::Running { .. } => {
            let key = axis.words("analytics.ticks.sum.running");
            t!(key, n = train_n, hold = hold_n).to_string()
        }
        // The tapes' own refusals say each what to do about it.
        Verdict::Cannot(reason) if axis == TicksAxis::Backtest => reason.clone(),
        Verdict::Cannot(reason) => format!(
            "{reason} {}",
            t!(axis.words("analytics.ticks.sum.cannot_help"), n = fetchable)
        ),
        Verdict::Apply => t!(axis.words("analytics.ticks.sum.apply")).to_string(),
        Verdict::NoBetter => t!("analytics.ticks.sum.no_better").to_string(),
        Verdict::DontApply(Why::Train(Against::Base)) => {
            t!(axis.words("analytics.ticks.sum.dont_train")).to_string()
        }
        Verdict::DontApply(Why::Train(Against::Fact)) => {
            t!(axis.words("analytics.ticks.sum.dont_train_fact")).to_string()
        }
        Verdict::DontApply(Why::HoldoutWorse(Against::Base)) => {
            t!(axis.words("analytics.ticks.sum.dont_holdout")).to_string()
        }
        Verdict::DontApply(Why::HoldoutWorse(Against::Fact)) => {
            t!(axis.words("analytics.ticks.sum.dont_holdout_fact")).to_string()
        }
        Verdict::DontApply(Why::HoldoutOpen { k }) => {
            t!("analytics.ticks.sum.dont_open", n = k).to_string()
        }
        Verdict::DontApply(Why::HeldOpen { n }) => {
            t!("analytics.ticks.sum.dont_held_open", n = n).to_string()
        }
        Verdict::DontApply(Why::NoGain) => t!("analytics.ticks.sum.no_gain").to_string(),
        Verdict::DontApply(Why::OneTrade) => t!("analytics.backtest.dont_one_trade").to_string(),
        Verdict::DontApply(Why::Neighbours { n }) => {
            t!("analytics.backtest.dont_beside", n = n).to_string()
        }
        Verdict::Unchecked(Unchecked::Whole) => {
            t!(axis.words("analytics.ticks.sum.whole")).to_string()
        }
        Verdict::Unchecked(Unchecked::Small(n)) => {
            let key = axis.words("analytics.ticks.sum.small");
            t!(key, n = n, min = MIN_HOLDOUT).to_string()
        }
        Verdict::Unchecked(Unchecked::HandEdited) => {
            t!(axis.words("analytics.ticks.sum.hand")).to_string()
        }
        Verdict::Unchecked(Unchecked::Lost(n)) => lost_text(*n),
        Verdict::Unchecked(Unchecked::OldCandles) => t!("backtest_fives.sugg_old").to_string(),
        Verdict::Unchecked(Unchecked::RangeEnd) => t!("analytics.backtest.range_end").to_string(),
        Verdict::Unchecked(Unchecked::NoBase) => {
            t!(axis.words("analytics.ticks.sum.no_base")).to_string()
        }
        Verdict::NoEngine(state) => state.sentence().unwrap_or_default(),
    }
}

/// The card's verdict for a strategy no search has run on yet, from its readiness alone —
/// what the card says the moment that strategy's table has loaded, through the card's own
/// [`verdict_of`] and [`sentence`].
///
/// Args:
///     ready: The strategy's sample, covered and fetchable rows.
///
/// Returns:
///     The card's full "cannot tune" sentence while it would say so; `None` when the card
///     would offer the search (its idle state).
pub(in crate::analytics::tuner) fn readiness_refusal(
    ready: &super::readiness::Readiness,
) -> Option<String> {
    let axis = TicksAxis::Model;
    let verdict = verdict_of(None, ready.too_few(), None, None, false);
    matches!(verdict, Verdict::Cannot(_)).then(|| sentence(axis, &verdict, 0, 0, ready.fetchable))
}

/// One comparable search slice, with open profit kept outside its scored profit.
pub(super) struct ProfitRow {
    pub label: String,
    pub sub: String,
    pub n: i64,
    pub fact: f64,
    /// The strategies as they stand under the same model on this slice — what V1 is held
    /// against; `None` where the model could not replay them, and the fact stands in.
    pub base: Option<f64>,
    pub variant: f64,
    pub open_line: Option<String>,
}

impl ProfitRow {
    /// What V1's figure on this slice is judged against: the base, or the fact without one.
    pub(super) fn reference(&self) -> f64 {
        self.base.unwrap_or(self.fact)
    }
}

/// One field whose displayed V1 value differs from the loaded strategy values.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct ChangeRow {
    pub key: String,
    pub section: String,
    pub old: String,
    pub new: String,
}

/// Whether the verdict stands above the fields: on "Backtest" from a search's answer until V1 is
/// emptied as a whole or the scope changes. Never by what V1 holds: a line that came or went with
/// a typed value would move the field under the caret (issue #1342).
pub(super) fn is_verdict_pinned(state: &TicksState) -> bool {
    state.axis == TicksAxis::Backtest && state.tapes.searched
}

/// Owned content for the summary card and for a layout probe without an Analytics entity.
pub(super) struct SummaryModel {
    pub axis: TicksAxis,
    pub title: String,
    pub scope_label: String,
    /// The selected strategy's tape is still being read: the title row says so, and the
    /// verdict below is the last one this scope showed rather than a judgement of its sample.
    pub loading: bool,
    pub verdict: Verdict,
    /// The verdict is a line above the fields ([`pinned_verdict_el`]) and the card is what is under
    /// it.
    pub pinned: bool,
    pub tag: String,
    pub sentence: String,
    pub train: Option<ProfitRow>,
    pub holdout: Option<ProfitRow>,
    /// What the answer rests on, where the axis' search checks it.
    pub checks: Vec<CheckRow>,
    /// Full Fact tally on the identical holdout, kept for the shared muted baseline line.
    pub fact_holdout: Option<moon_core::db::metrics::Tally>,
    pub changed_header: String,
    pub changes: Vec<ChangeRow>,
    pub warnings: Vec<String>,
    /// Why the last search never landed (`TicksState::stopped_by`). Shown with or without a
    /// variant in the column: a cut run leaves it empty, which is exactly when it must be said.
    pub stopped: Option<String>,
    pub details: Vec<(String, String)>,
    pub details_open: bool,
    pub write_enabled: bool,
    pub copy_visible: bool,
    pub can_reset: bool,
    pub confirm: Option<ConfirmModel>,
    pub write_error: Option<String>,
    /// "Recount on request only" holds the card behind the report or the tape store: the card
    /// says so beside its Refresh (`TicksState::behind`).
    pub behind: bool,
}

/// Whether the whole card stands above the fields: a running search's progress and Stop, and the
/// state of a missing engine with the button that mends it. Both are bounded, and are why every
/// control above is off.
fn stays_in_reach(verdict: &Verdict) -> bool {
    matches!(verdict, Verdict::Running { .. } | Verdict::NoEngine(_))
}

/// Render tape-end profit separately so it never appears to be part of the closed tally.
fn open_line(n: usize, profit: f64) -> Option<String> {
    (n > 0).then(|| {
        t!(
            "analytics.ticks.sum.open_line",
            n = n,
            profit = fmt_signed_unit(profit)
        )
        .to_string()
    })
}

/// Remove no-op edits and show an explicit absence for unset or blank strategy values.
/// Section labels come from descriptors or the loaded schema grid.
pub(super) fn change_rows(
    changes: &[(String, String)],
    now: &HashMap<String, NowValue>,
    grid: &[GridSection],
    human_labels: bool,
) -> Vec<ChangeRow> {
    changes
        .iter()
        .filter_map(|(key, value)| {
            let old = match now.get(key) {
                Some(NowValue::Same(old)) if old == value => return None,
                Some(NowValue::Same(old)) if old.trim().is_empty() => String::from("—"),
                Some(NowValue::Same(old)) => old.clone(),
                Some(NowValue::Differs) => t!("analytics.ticks.sum.varies").to_string(),
                None => String::from("—"),
            };
            let section = TICK_PARAMS
                .iter()
                .find(|p| p.key == key)
                .map(|p| p.section)
                .or_else(|| {
                    grid.iter()
                        .find(|s| s.rows.iter().any(|r| &r.key == key))
                        .map(|s| s.section)
                });
            Some(ChangeRow {
                key: key.clone(),
                section: section
                    .map(|s| {
                        crate::strategies::sections::section_display_title(
                            s.schema_title(),
                            human_labels,
                        )
                    })
                    .unwrap_or_default(),
                old,
                new: value.clone(),
            })
        })
        .collect()
}

impl SummaryModel {
    /// Build advice from the displayed point, deferring sample refusal until its tape answers.
    pub(super) fn from_state(state: &TicksState, scope_label: String, human_labels: bool) -> Self {
        let permille = state.sugg.run_permille().unwrap_or(0);
        let running = match &state.sugg {
            SuggState::Idle => None,
            SuggState::Running {
                handle,
                total,
                started,
                estimate,
                stopping,
                ..
            } => Some((
                handle.completed(),
                *total,
                permille,
                (!*stopping)
                    .then(|| remaining_time(permille, started.elapsed(), *estimate))
                    .flatten(),
                handle.points(),
                *stopping,
            )),
        };
        let result = state.current_result();
        // Until the tape answers the sample is not known, and a refusal of it would be false;
        // the scope's last verdict stands meanwhile, so the card keeps its shape on every read.
        // Its sentence stands with it: rebuilt from the unread rows' counts it would contradict
        // the verdict it explains.
        // A reload before its tape stage counts too: the previous rows it holds meanwhile are
        // retired, every one "missing", and a verdict taken then reads "0 fit deals". A first
        // load holds no rows, so it refuses nothing.
        let loading = running.is_none()
            && (state.tape_reading
                || matches!(
                    state.data,
                    crate::load_state::LoadState::Loading { stale: Some(_) }
                ));
        let engine = state.axis.engine();
        let (verdict, shown_sentence) = if engine != EngineState::Ready {
            (Verdict::NoEngine(engine), None)
        } else if loading {
            state
                .shown_verdict
                .borrow()
                .as_ref()
                .filter(|(scope, _, _)| *scope == scope_label)
                .map_or((Verdict::Idle, None), |(_, verdict, sentence)| {
                    (verdict.clone(), Some(sentence.clone()))
                })
        } else {
            (state_verdict(state, running, state.search_too_few()), None)
        };
        let data = state.data.data();
        let (fit, hold) = match state.sugg {
            SuggState::Running { sample, .. } => sample,
            SuggState::Idle => (0, 0),
        };
        let shown_sentence = shown_sentence.unwrap_or_else(|| {
            sentence(
                state.axis,
                &verdict,
                fit,
                hold,
                state.population().readiness.fetchable,
            )
        });
        // A running search is never stood in for: it ends before the next read, and its
        // progress and Stop would outlive it. Nor is a missing engine: it is read on every draw.
        if !loading && !matches!(verdict, Verdict::Running { .. } | Verdict::NoEngine(_)) {
            *state.shown_verdict.borrow_mut() =
                Some((scope_label.clone(), verdict.clone(), shown_sentence.clone()));
        }
        let train = result.map(|r| ProfitRow {
            label: t!("analytics.ticks.sum.train").to_string(),
            sub: if r.purged > 0 {
                t!(
                    state.axis.words("analytics.ticks.sum.train_sub_purged"),
                    n = r.fact_train.n,
                    p = r.purged
                )
                .to_string()
            } else {
                t!("analytics.ticks.sum.train_sub", n = r.fact_train.n).to_string()
            },
            n: r.fact_train.n,
            fact: r.fact_train.profit,
            base: r.base_train.as_ref().map(|base| base.profit),
            variant: r.train.profit,
            open_line: None,
        });
        let holdout = result.and_then(|r| {
            let (hold, fact) = (r.holdout.as_ref()?, r.fact_holdout.as_ref()?);
            Some(ProfitRow {
                label: t!("analytics.ticks.sum.hold").to_string(),
                sub: t!(state.axis.words("analytics.ticks.sum.hold_sub"), n = fact.n).to_string(),
                n: fact.n,
                fact: fact.profit,
                base: r.base_holdout.as_ref().map(|base| base.profit),
                variant: hold.profit,
                open_line: open_line(r.holdout_open, r.holdout_open_profit),
            })
        });
        let changes = data
            .map(|d| change_rows(&state.variant_changes(), &d.now, &d.grid, human_labels))
            .unwrap_or_default();
        let mut warnings: Vec<String> = state.sugg_note.iter().cloned().collect();
        warnings.extend(open_line(state.var_open, state.var_open_profit));
        if let Some(n) = state.variant_too_few() {
            warnings
                .push(t!("analytics.ticks.var_too_few", n = n, min = MIN_SEARCH_DEALS).to_string());
        }
        if state.var_untraded > 0 {
            warnings.push(t!("analytics.ticks.var_untraded", n = state.var_untraded).to_string());
        }
        if let Some(r) = result
            && r.stats.left_open > 0
        {
            warnings
                .push(t!("analytics.ticks.search_base_open", n = r.stats.left_open).to_string());
        }
        // The deals whose strategy as it stands comes nearer the price than the trade did are
        // out of the search's sample (`SearchStats::nearer_corridor`): said, never silent.
        if let Some(r) = result
            && r.stats.nearer_corridor > 0
        {
            warnings.push(
                t!(
                    "analytics.ticks.search_corridor_out",
                    n = r.stats.nearer_corridor
                )
                .to_string(),
            );
        }
        if state.axis == TicksAxis::Backtest && result.is_some_and(|r| r.holdout_loses) {
            let key = state.axis.words("analytics.ticks.warn_holdout_loses");
            warnings.insert(0, t!(key).to_string());
        }
        let mut details = Vec::new();
        if let Some(r) = result {
            let stats = &r.stats;
            for (key, value) in [
                ("analytics.ticks.sum.d_starts", stats.restarts),
                ("analytics.ticks.sum.d_distinct", stats.distinct),
                ("analytics.ticks.sum.d_best", stats.best_restart),
                ("analytics.ticks.sum.d_refused", stats.refused),
                ("analytics.ticks.sum.d_evals", stats.evaluations),
                ("analytics.ticks.sum.d_entry_points", stats.entry_points),
                ("analytics.ticks.sum.d_left_open", stats.left_open),
                ("analytics.ticks.sum.d_corridor_out", stats.nearer_corridor),
            ] {
                details.push((t!(key).to_string(), value.to_string()));
            }
            let passes = if stats.converged {
                t!("analytics.ticks.stats_converged", n = stats.passes)
            } else {
                t!("analytics.ticks.stats_cut", n = stats.passes)
            };
            details.push((
                t!("analytics.ticks.sum.d_passes").to_string(),
                passes.to_string(),
            ));
            if let Some(elapsed) = state.last_search_elapsed {
                details.push((
                    t!("analytics.ticks.sum.d_time").to_string(),
                    duration_text(elapsed),
                ));
            }
        }
        let bold_reason = matches!(verdict, Verdict::DontApply(_));
        Self {
            axis: state.axis,
            title: t!("analytics.ticks.sum.title").to_string(),
            scope_label,
            loading,
            pinned: is_verdict_pinned(state) && !stays_in_reach(&verdict),
            tag: tag(&verdict),
            sentence: shown_sentence,
            verdict,
            train,
            holdout,
            checks: result
                .zip(state.current_checks())
                .map(|(result, checks)| check_rows(checks, result))
                .unwrap_or_default(),
            // Nobody traded a tape in life: there is no fact beside the backtest's answer.
            fact_holdout: (result.filter(|_| state.axis == TicksAxis::Model))
                .and_then(|r| r.fact_holdout.clone()),
            changed_header: t!("analytics.ticks.sum.changed", n = changes.len()).to_string(),
            changes,
            warnings,
            stopped: state
                .stopped_by
                .filter(|_| matches!(state.sugg, SuggState::Idle))
                .and_then(|stop| stop.note_key())
                .map(|key| t!(state.axis.words(key)).to_string()),
            details,
            details_open: state.details_open,
            write_enabled: false,
            copy_visible: false,
            can_reset: state.has_changes(),
            confirm: state.write_confirm.as_ref().map(|confirm| {
                let title = if confirm.write.targets.len() > 1 {
                    t!(
                        "analytics.ticks.sum.confirm_bulk",
                        n = confirm.n,
                        targets = confirm.write.targets.len()
                    )
                    .to_string()
                } else {
                    t!(
                        "analytics.ticks.sum.confirm",
                        n = confirm.n,
                        name = confirm.name.clone(),
                        core = confirm.core.clone()
                    )
                    .to_string()
                };
                ConfirmModel {
                    title,
                    bold_reason,
                    reason: if confirm.holdout_worse {
                        Some(t!(state.axis.words("analytics.ticks.sum.confirm_worse")).to_string())
                    } else {
                        confirm.reason.clone()
                    },
                    warns: confirm.warns.clone(),
                }
            }),
            write_error: None,
            behind: state.axis == TicksAxis::Model && state.holds_on_request() && state.behind(),
        }
    }
}

impl AnalyticsView {
    /// Add existing model and target warnings to the view-free summary without write-time checks.
    pub(super) fn ticks_summary_model(&self, axis: TicksAxis, cx: &App) -> SummaryModel {
        let human = crate::strategies::settings::human_labels(&self.backend.read(cx).layout);
        let mut model = SummaryModel::from_state(&self.ticks[axis], self.scope_label(), human);
        model.write_enabled = self.visible_target_count(self.action_core_ids()) > 0
            && self.ticks[axis].has_changes()
            && self.axis_write_ready(axis.kind(), cx);
        model.copy_visible = !self.is_multi();
        model.write_error = self.write_error.clone();
        if let Some(data) = self.ticks[axis].data.data() {
            for group in [ParamGroup::Entry, ParamGroup::Exit] {
                model.warnings.extend(
                    super::grid::group_note(
                        &self.ticks[axis],
                        group,
                        data,
                        self.ticks[axis].sample(),
                        MoonPalette::active(cx),
                    )
                    .map(|(note, _)| note),
                );
            }
        }
        model
            .warnings
            .push(t!(axis.words("analytics.ticks.assumptions")).to_string());
        if axis == TicksAxis::Model {
            let warns = self.ticks_unmodelled_warns(&self.selected_targets(), cx);
            model.warnings.extend(warns);
        }
        model
    }

    /// Bind the view-free card to updates without reading this entity inside its own update.
    ///
    /// Returns:
    ///     The toolbar, what of the summary is pinned above the fields, and what scrolls under them.
    pub(super) fn ticks_parameters_parts(
        &self,
        axis: TicksAxis,
        host_w: gpui::Pixels,
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> (
        gpui::AnyElement,
        Option<gpui::AnyElement>,
        Option<gpui::AnyElement>,
    ) {
        let model = self.ticks_summary_model(axis, cx);
        let status = match &model.verdict {
            Verdict::Running {
                done,
                total,
                points,
                ..
            } => format!(
                "{} {}",
                model.sentence,
                progress_text(*done, *total, *points)
            ),
            _ => model.sentence.clone(),
        };
        super::variants::probe_painted(&status);
        let view = cx.entity();
        let act = |f: fn(&mut AnalyticsView, TicksAxis, &mut Context<AnalyticsView>)| {
            let view = view.clone();
            Rc::new(move |_: &mut Window, app: &mut App| {
                view.update(app, |this, cx| f(this, axis, cx))
            }) as Rc<dyn Fn(&mut Window, &mut App)>
        };
        let copy = view.clone();
        let acts = SummaryActs {
            write: act(|this, axis, cx| this.ticks_begin_write(axis, cx)),
            confirm: act(|this, axis, cx| this.ticks_confirm_write(axis, cx)),
            cancel: act(|this, axis, cx| {
                this.ticks[axis].write_confirm = None;
                cx.notify();
            }),
            copy: Rc::new(move |window, app| {
                copy.update(app, |this, cx| {
                    this.ticks_open_copy_dialog(axis, window, cx)
                })
            }),
            reset: act(|this, axis, cx| this.ticks_clear_variant(axis, cx)),
            stop: act(|this, axis, cx| this.ticks_stop_suggest(axis, cx)),
            refresh: act(|this, _, cx| this.ticks_catch_up(cx)),
            engine: act(|this, _, cx| this.install_backtest(cx)),
            details: act(|this, axis, cx| {
                this.ticks[axis].details_open = !this.ticks[axis].details_open;
                cx.notify();
            }),
        };
        let arrow = super::grid::ranges_fit(host_w - crate::design::ui_px(cx, 2.0), cx);
        let header = parameters_header(&model, &acts, cx);
        let card = summary_card_el(&model, &acts, arrow, p, cx);
        if stays_in_reach(&model.verdict) {
            return (header, Some(card), None);
        }
        (header, pinned_verdict_el(&model, p, cx), Some(card))
    }

    /// Prepare inline consent and warning checks once, without opening another dialog.
    pub(super) fn ticks_begin_write(&mut self, axis: TicksAxis, cx: &mut Context<Self>) {
        if !self.axis_write_ready(axis.kind(), cx) {
            return;
        }
        let targets = self.selected_targets();
        let changes = self.ticks[axis].variant_changes();
        let Some(target) = targets.first() else {
            return;
        };
        if changes.is_empty() {
            return;
        }
        let name = crate::analytics::summary::strat_display(&target.name);
        let core = self
            .core_names
            .resolve(target.core, &target.core.to_string())
            .to_string();
        let model = self.ticks_summary_model(axis, cx);
        let (verdict, sentence) = consent_verdict(&self.ticks[axis], &model);
        let holdout_worse = matches!(verdict, Verdict::DontApply(Why::HoldoutWorse(_)));
        let reason = (!matches!(verdict, Verdict::Apply)).then_some(sentence);
        let mut warns = self.ticks_write_warns(axis, &targets, &changes, cx);
        if targets.len() > 1 {
            warns.push(self.preview_targets(&targets));
        }
        warns.extend(self.last_v1_pick());
        let n = changes.len();
        let write = SaveDialog {
            targets,
            changes,
            formula: self.ticks[axis].formula_identity.clone(),
            ..Default::default()
        };
        if let Err(error) = self.checked_targets(&write, cx) {
            self.set_write_error(error, cx);
            return;
        }
        self.ticks[axis].write_confirm = Some(WriteConfirm {
            write,
            name,
            core,
            n,
            holdout_worse,
            reason,
            warns,
        });
        cx.notify();
    }

    /// Consume the one consent, dropping it without a write when authority or V1 changed.
    pub(super) fn ticks_confirm_write(&mut self, axis: TicksAxis, cx: &mut Context<Self>) {
        let Some(confirm) = self.ticks[axis].write_confirm.take() else {
            return;
        };
        self.commit_inline_write(axis, confirm.write, cx);
    }
}

#[cfg(test)]
mod tests;
