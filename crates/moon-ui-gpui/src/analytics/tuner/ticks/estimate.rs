//! Search-button timing and long-run confirmation, calibrated by actual restart throughput.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{MoonButton, MoonButtonVariant, MoonPalette, MoonWindowExt as _, h_flex};
use rust_i18n::t;

use super::super::super::AnalyticsView;
use super::axis::TicksAxis;
use super::tapes;
use super::variants::{passes_of, restarts_of};
use crate::design;
use crate::design::moon;
use moon_core::db::tuner::ticks::ModelSettings;
use moon_core::db::tuner::ticks::params::ParamGroup;
use moon_core::db::tuner::ticks::search::{SearchParams, SearchSize, full_replays, search_size};

/// A search estimated to run longer than this asks before it starts.
pub(super) const LONG_SEARCH: Duration = Duration::from_secs(10 * 60);

/// Inputs that normalize a measured restart to another sample and search scope.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::analytics::tuner) struct CostKey {
    /// Training deals multiplied by estimated replay work per restart, or the engine's own
    /// seconds a restart where it can say them.
    work: f64,
    /// Conservative startup seconds per restart, before any observation exists.
    fallback: f64,
    /// Whose replays they are: a restart of one axis says nothing about the other's.
    pub axis: TicksAxis,
    /// The model's settings every replay runs under.
    pub model: ModelSettings,
    /// Restarts run side by side ([`side_by_side`]).
    pub parallel: usize,
}

/// Last running or finished search of each axis in this process, a slot per [`TicksAxis`],
/// retained across panel and sample reloads.
static LAST_THROUGHPUT: Mutex<[Option<(CostKey, Duration)>; 2]> = Mutex::new([None; 2]);

impl CostKey {
    /// Normalize scope work without relying on a guessed cost of a baseline replay.
    ///
    /// Args:
    ///     first: What the axis' engine says the whole first run takes, where it can
    ///         (`tapes::search::first_run`): the work is then counted by it, since a run costs
    ///         differently by the strategy's kind. The model's counted default stands in otherwise.
    fn new(
        axis: TicksAxis,
        n: usize,
        train_pct: usize,
        starts: usize,
        size: &SearchSize,
        model: ModelSettings,
        first: Option<Duration>,
    ) -> Self {
        let starts = starts.max(1) as f64;
        let (work, fallback) = match first {
            Some(whole) => (whole.as_secs_f64() / starts, whole.as_secs_f64() / starts),
            None => (
                n as f64 * train_pct as f64 / 100.0
                    * full_replays(size.points, size.points - size.fresh)
                    / starts,
                // The reported 293-deal, 500-start run took 13 minutes under CPU contention.
                // Round up to 15 minutes and scale nested searches by their entry work as well.
                900.0 / 500.0 * n as f64 / 293.0
                    * (size.entry_fields + size.exit_fields).max(27) as f64
                    / 27.0
                    * (size.entry_points / starts).max(1.0),
            ),
        };
        Self {
            work,
            fallback,
            axis,
            model,
            parallel: side_by_side(axis, starts as usize),
        }
    }

    /// Estimate a new run from measured seconds per restart, adjusting sample and scope work.
    fn estimate(self, starts: usize, observed: Option<(Self, Duration)>) -> Duration {
        let seconds = observed
            .filter(|(key, _)| key.model == self.model && key.work > 0.0)
            .map_or(self.fallback, |(key, per_start)| {
                per_start.as_secs_f64() * self.work / key.work * key.parallel as f64
                    / self.parallel as f64
            });
        Duration::from_secs_f64((seconds * starts as f64).clamp(0.0, u32::MAX as f64))
    }
}

/// Pool throughput: wall time per restart across the pool, including its first partial wave.
pub(super) fn observed_start_cost(
    done: usize,
    elapsed: Duration,
    parallel: usize,
) -> Option<Duration> {
    (done > 0 && !elapsed.is_zero()).then(|| elapsed.div_f64(done.max(parallel.max(1)) as f64))
}

/// Publish pool throughput after a full wave or completion; `CostKey::estimate` rescales pools.
pub(super) fn take_search_cost(key: Option<CostKey>, done: usize, total: usize, elapsed: Duration) {
    if let Some(key) = key
        && publishes(done, total, key.parallel)
        && let Some(cost) = observed_start_cost(done, elapsed, key.parallel)
    {
        LAST_THROUGHPUT.lock().unwrap_or_else(|e| e.into_inner())[key.axis as usize] =
            Some((key, cost));
    }
}

/// Whether `done` restarts of `total` measure the pool: a full wave, or the whole run.
fn publishes(done: usize, total: usize, parallel: usize) -> bool {
    done >= parallel.max(1) || done == total
}

/// Share of one restart a running restart may show before it finishes: its length is a guess
/// until it ends, and a bar that reached the restart's end early would then stand still there.
const RUNNING_RESTART_CAP: f64 = 0.95;

/// What a run has done, in thousandths of the whole: the restarts that finished, plus the points
/// the running ones scored as a share of what one restart costs.
///
/// An Entry/Exit restart replays the sample per point and runs for minutes, all of them side by
/// side, so the finished restarts alone stand at zero for most of a run (2026-12-06: an Entry
/// search at 0 of 100 after a minute and 5 276 points). A restart's cost is what the finished
/// ones cost on average, or the size's count (`planned`) before any has finished; each running
/// one shows at most [`RUNNING_RESTART_CAP`] of a restart.
///
/// Args:
///     done: Restarts finished.
///     total: Restarts launched.
///     parallel: Restarts run side by side.
///     scored: Points every restart scored, the running ones included.
///     finished_scored: Points the finished restarts scored.
///     planned: Points one restart is counted at before any finishes; zero when unknown, and
///         then the running restarts show nothing until one ends.
pub(super) fn run_permille(
    done: usize,
    total: usize,
    parallel: usize,
    scored: usize,
    finished_scored: usize,
    planned: f64,
) -> u16 {
    if total == 0 {
        return 0;
    }
    let done = done.min(total);
    let running = (total - done).min(parallel.max(1)) as f64;
    let per_restart = if done > 0 && finished_scored > 0 {
        finished_scored as f64 / done as f64
    } else {
        planned
    };
    let partial = if per_restart.is_finite() && per_restart > 0.0 {
        (scored.saturating_sub(finished_scored) as f64 / per_restart)
            .min(running * RUNNING_RESTART_CAP)
    } else {
        0.0
    };
    ((done as f64 + partial) / total as f64 * 1000.0)
        .floor()
        .clamp(0.0, 1000.0) as u16
}

/// Time left at the pace the run has gone so far: what it did (`permille`) in `elapsed`. Before
/// it has done anything measurable, the button's estimate less the time gone; `None` once that
/// is spent too, or the run is done.
pub(super) fn remaining_time(
    permille: u16,
    elapsed: Duration,
    estimate: Option<Duration>,
) -> Option<Duration> {
    if permille >= 1000 {
        return None;
    }
    if permille == 0 {
        return estimate
            .and_then(|d| d.checked_sub(elapsed))
            .filter(|d| !d.is_zero());
    }
    let done = f64::from(permille) / 1000.0;
    Some(elapsed.mul_f64((1.0 - done) / done))
}

/// How many of a search's restarts run side by side: the search pool's threads bound them,
/// not every CPU of the machine; one where the axis runs them in turn.
pub(super) fn side_by_side(axis: TicksAxis, restarts: usize) -> usize {
    if axis == TicksAxis::Backtest {
        return 1;
    }
    side_by_side_on(
        restarts,
        moon_core::db::tuner::threshold_search::search_threads(),
    )
}

/// [`side_by_side`] on a pool of `threads` threads.
fn side_by_side_on(restarts: usize, threads: usize) -> usize {
    restarts.clamp(1, threads.max(1))
}

/// What one search varies: whether each group is searched, and the fields it holds.
pub(super) struct Scope {
    pub vary_entry: bool,
    pub vary_exit: bool,
    pub locked: HashSet<String>,
}

impl AnalyticsView {
    /// The scope of a search of `only`, or of every ticked field: every ticked field of the
    /// searchable groups, or the one field with every other held. `Err` carries the
    /// locale key of why it cannot start — `None` for a field the grid does not know.
    pub(super) fn ticks_search_scope(
        &self,
        axis: TicksAxis,
        only: Option<&'static str>,
    ) -> Result<Scope, Option<&'static str>> {
        let (vary_entry, vary_exit, locked) = match only {
            None => (
                self.ticks_group_searchable(axis, ParamGroup::Entry),
                self.ticks_group_searchable(axis, ParamGroup::Exit),
                self.ticks[axis].locked.clone(),
            ),
            Some(key) => {
                let field = self.ticks[axis]
                    .params()
                    .into_iter()
                    .find(|f| f.key == key)
                    .ok_or(None)?;
                if !axis.reads(key) {
                    return Err(Some("analytics.ticks.sugg_not_read"));
                }
                if !self.ticks_group_searchable(axis, field.group) {
                    // Two causes, two answers: a kind whose entry is taken from the fact, or a
                    // group the model reproduced no trade of.
                    let no_entry_model = field.group == ParamGroup::Entry
                        && self.ticks[axis]
                            .data
                            .data()
                            .is_some_and(|d| !d.entry_modelled());
                    return Err(Some(if no_entry_model {
                        "analytics.ticks.sugg_no_entry_model"
                    } else {
                        "analytics.ticks.sugg_unanswered"
                    }));
                }
                let locked = self.ticks[axis]
                    .params()
                    .into_iter()
                    .map(|f| f.key)
                    .filter(|k| *k != key)
                    .map(str::to_string)
                    .collect();
                (
                    field.group == ParamGroup::Entry,
                    field.group == ParamGroup::Exit,
                    locked,
                )
            }
        };
        if !(vary_entry || vary_exit) {
            return Err(Some("analytics.ticks.sugg_nothing"));
        }
        Ok(Scope {
            vary_entry,
            vary_exit,
            locked,
        })
    }

    /// The size of the search `only` names over the grids as they stand, or `None` when it
    /// cannot start or the scope holds more than one kind.
    pub(super) fn ticks_search_size(
        &self,
        axis: TicksAxis,
        only: Option<&'static str>,
    ) -> Option<SearchSize> {
        let scope = self.ticks_search_scope(axis, only).ok()?;
        let kind = self.ticks[axis].data.data()?.single_kind()?.to_string();
        let (grids, _) = self.ticks_search_grids(axis);
        let (held, defaults) = (HashMap::new(), HashMap::new());
        let train_deals = self.ticks_run_rows(axis, only) * self.ticks[axis].train_pct / 100;
        let params = SearchParams {
            held: &held,
            defaults: &defaults,
            kind: &kind,
            vary_entry: scope.vary_entry,
            vary_exit: scope.vary_exit,
            locked: &scope.locked,
            grids: &grids,
            restarts: restarts_of(&self.ticks[axis].iters),
            min_n: None,
            seed: None,
            train_frac: 1.0,
            max_passes: passes_of(&self.ticks[axis].passes),
            model: axis.settings(),
            keep_corridor: self.ticks[axis].keep_corridor,
            risk: self.ticks[axis].risk_limits(),
            screen_entry: self.ticks[axis].screen_entry,
        };
        match axis {
            TicksAxis::Model => Some(search_size(&params)),
            TicksAxis::Backtest => {
                tapes::search::size(&self.ticks[axis].params(), &params, train_deals)
            }
        }
    }

    /// Capture the launched workload so later UI edits cannot re-label its throughput.
    ///
    /// Args:
    ///     n: The deals the run replays — the launch's own sample, or [`Self::ticks_run_rows`]
    ///         before one.
    pub(super) fn ticks_cost_key(
        &self,
        axis: TicksAxis,
        size: &SearchSize,
        starts: usize,
        n: usize,
    ) -> Option<CostKey> {
        let kind = self.ticks[axis].data.data()?.single_kind()?;
        (n > 0).then(|| {
            let train = n * self.ticks[axis].train_pct / 100;
            CostKey::new(
                axis,
                n,
                self.ticks[axis].train_pct,
                starts,
                size,
                axis.settings(),
                // The model's estimate has a counted default of its own.
                match axis {
                    TicksAxis::Model => None,
                    TicksAxis::Backtest => tapes::search::first_run(kind, train, size.points),
                },
            )
        })
    }

    /// Price a run of `only` (every ticked field for `None`) from the last process observation,
    /// or a conservative first-run default.
    pub(super) fn ticks_search_time(
        &self,
        axis: TicksAxis,
        size: &SearchSize,
        only: Option<&'static str>,
    ) -> Option<Duration> {
        let starts = restarts_of(&self.ticks[axis].iters);
        let key = self.ticks_cost_key(axis, size, starts, self.ticks_run_rows(axis, only))?;
        let observed = LAST_THROUGHPUT.lock().unwrap_or_else(|e| e.into_inner())[axis as usize];
        Some(key.estimate(starts, observed))
    }

    /// Format the shared throughput prediction for the button using the existing rounding.
    pub(super) fn ticks_estimate_time_text(&self, axis: TicksAxis) -> Option<String> {
        self.ticks_search_time(axis, &self.ticks_search_size(axis, None)?, None)
            .map(duration_text)
    }

    /// Keep the point-count breakdown on hover instead of a separate clipped estimate row.
    pub(super) fn ticks_estimate_tip(&self, axis: TicksAxis) -> Option<String> {
        let size = self.ticks_search_size(axis, None)?;
        let time = self.ticks_search_time(axis, &size, None).map_or_else(
            || t!("analytics.ticks.est_time_pending").to_string(),
            duration_text,
        );
        let text = if size.nested() {
            t!(
                "analytics.ticks.est_nested",
                points = count_text(size.points),
                entry = count_text(size.entry_points),
                time = time
            )
        } else {
            t!(
                "analytics.ticks.est_line",
                points = count_text(size.points),
                time = time
            )
        };
        Some(format!("{text}\n\n{}", t!("analytics.ticks.est_tip")))
    }

    /// Ask before a search estimated past [`LONG_SEARCH`] — or a nested one without a sample —
    /// how long it will take; answers whether it asked, the search then waits
    /// for Run.
    pub(super) fn ticks_confirm_long_search(
        &mut self,
        axis: TicksAxis,
        only: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(size) = self.ticks_search_size(axis, only) else {
            return false;
        };
        let time = self.ticks_search_time(axis, &size, only);
        let body = match time {
            Some(time) if time > LONG_SEARCH => t!(
                "analytics.ticks.long_body",
                time = duration_text(time),
                points = count_text(size.points)
            ),
            None if size.nested() => t!(
                "analytics.ticks.long_body_unknown",
                points = count_text(size.points)
            ),
            _ => return false,
        }
        .to_string();
        let view = cx.entity();
        window.open_unique_moon_dialog("an-ticks-long-dialog", cx, move |dialog, _window, cx| {
            let p = MoonPalette::active(cx);
            let body = body.clone();
            let go = view.clone();
            // Facet skin: the fill and the border are not overridden, so MoonUI's popup surface
            // shows, and the rule under the title fades toward the dialog's edges.
            let facet = design::is_facet(cx);
            dialog
                .w(design::font_w_px(cx, 420.0))
                .close_button(false)
                .overlay(true)
                .overlay_closable(true)
                .when(!facet, |dialog| {
                    dialog.bg(moon(p.shell_high)).border_color(moon(p.border))
                })
                .rounded(design::r_container(cx))
                .text_color(moon(p.text))
                .header(
                    div()
                        .w_full()
                        .py_2()
                        .border_b_1()
                        .border_color(moon(p.border))
                        .when(facet, |header| {
                            design::facet_bottom_rule(
                                header,
                                design::facet_ink(p, design::FACET_PANEL_RULE),
                            )
                        })
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t!("analytics.ticks.long_title").to_string()),
                )
                .content(move |content, _window, cx| {
                    content.child(
                        div()
                            .w_full()
                            .font_family(design::ui_font())
                            .text_size(design::t_body(cx))
                            .child(body.clone()),
                    )
                })
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap(design::ui_px(cx, 8.0))
                        .font_family(design::ui_font())
                        .child(
                            MoonButton::new("an-ticks-long-cancel")
                                .variant(MoonButtonVariant::Ghost)
                                .label(t!("dialogs.cancel").to_string())
                                .on_click(|_, window, cx| window.close_dialog(cx))
                                .render(),
                        )
                        .child(
                            MoonButton::new("an-ticks-long-go")
                                .variant(MoonButtonVariant::Blue)
                                .label(t!("analytics.ticks.long_go").to_string())
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    go.update(cx, |this, cx| {
                                        this.ticks_search_confirmed(axis, only, window, cx)
                                    });
                                })
                                .render(),
                        ),
                )
        });
        true
    }
}

/// Include the predicted duration once when a searchable sample exists.
pub(super) fn pick_all_label(time: Option<&str>) -> String {
    match time {
        Some(time) => t!("analytics.ticks.pick.all_est", time = time).to_string(),
        None => t!("analytics.ticks.pick.all").to_string(),
    }
}

/// A count with its thousands apart: `4 456 380`.
fn count_text(value: f64) -> String {
    let digits = format!("{:.0}", value.max(0.0));
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    out
}

/// A duration as a person reads it on the search button, the running card and the estimate tip.
///
/// Under a minute the figure is whole seconds, and a fraction of a second still reads as one
/// second. From one minute up to (not including) ten, leftover seconds stay (`1 min 20 s`); an
/// exact minute drops the zero seconds instead of printing `0 s`. Ten minutes up to an hour
/// still rounds up to whole minutes. An hour and beyond is hours plus the leftover minutes,
/// truncated.
///
/// An exact minute stays on the minutes-only phrase. A caller that joins this figure with a
/// separate seconds figure depends on the zero seconds staying off the string.
///
/// Args:
///     duration: Span to print. The sub-second part is dropped, except the one-second floor
///         under a minute.
///
/// Returns:
///     Localized text for the active locale.
pub(in crate::analytics::tuner) fn duration_text(duration: Duration) -> String {
    let secs = duration.as_secs();
    if secs < 60 {
        t!("analytics.ticks.dur_s", s = secs.max(1)).to_string()
    } else if secs < 10 * 60 {
        let minutes = secs / 60;
        let leftover = secs % 60;
        if leftover == 0 {
            t!("analytics.ticks.dur_m", m = minutes).to_string()
        } else {
            t!("analytics.ticks.dur_ms", m = minutes, s = leftover).to_string()
        }
    } else if secs < 3600 {
        t!("analytics.ticks.dur_m", m = secs.div_ceil(60)).to_string()
    } else {
        t!(
            "analytics.ticks.dur_hm",
            h = secs / 3600,
            m = (secs % 3600) / 60
        )
        .to_string()
    }
}

#[cfg(test)]
mod tests;
