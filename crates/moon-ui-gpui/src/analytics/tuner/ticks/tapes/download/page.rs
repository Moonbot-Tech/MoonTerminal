//! The downloads on the Backtest page: the button that opens their window, the line under the sets
//! that tells how far they are, and what the page does when one has brought something.
//!
//! The page is a large one, so it is not painted with every step of a download: the line is made when
//! the downloads tell of themselves, and only another line paints it.

use crate::problem_report::covers;
use std::collections::BTreeMap;
use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ai::mcp::SetsChange;
use moon_core::db::backtest_sets;
use moon_core::market::tape_download::{CoinState, Snapshot, Stage};
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonVariant, MoonPalette, MoonProgress, MoonTone, h_flex,
    v_flex,
};
use rust_i18n::t;

use super::super::super::axis::TicksAxis;
use super::super::sets::Chosen;
use super::Page;
use crate::analytics::AnalyticsView;
use crate::backend::tape_download::words::percent;
use crate::design::{self, moon};
use crate::panels::common::text_tooltip;

/// How often it is looked whether the list has been read.
const LOOK: Duration = Duration::from_millis(500);

/// The line under the sets.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Line {
    /// The collection that is filled.
    set: i64,
    percent: u32,
    kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Going,
    Offline,
    /// It stands until somebody sets it going.
    Paused,
}

/// How much the jobs of a collection have done: how many there are, how many of their coins have been
/// gone over, and how many of them stand. One that is paused in the middle of a coin has filed a part
/// of it.
type Filled = BTreeMap<i64, (usize, usize, usize)>;

/// The downloads as the page last saw them.
#[derive(Default)]
pub(in super::super) struct Followed {
    line: Option<Line>,
    /// `None` until they were looked at.
    filled: Option<Filled>,
    /// Whether the list is to be read again as soon as it is not being read.
    is_awaited: bool,
}

/// The job to tell of: the one under way, or the last that stands.
fn line(of: &Snapshot) -> Option<Line> {
    let told = |job: &moon_core::market::tape_download::JobView, kind| Line {
        set: job.set,
        percent: percent(job),
        kind,
    };
    if let Some(job) = of.under_way() {
        let kind = match job.stage {
            Stage::Offline(_) => Kind::Offline,
            _ => Kind::Going,
        };
        return Some(told(job, kind));
    }
    let mut jobs = of.jobs.iter().rev();
    let paused = jobs.find(|job| matches!(job.stage, Stage::Paused(_)))?;
    Some(told(paused, Kind::Paused))
}

fn filled(of: &Snapshot) -> Filled {
    let mut out = Filled::new();
    for job in &of.jobs {
        let is_over = |state: &CoinState| matches!(state, CoinState::Done | CoinState::Failed(_));
        let (jobs, coins, standing) = out.entry(job.set).or_default();
        *jobs += 1;
        *coins += job.coins.iter().filter(|coin| is_over(&coin.state)).count();
        // The candles come after the last coin.
        let stands = matches!(job.stage, Stage::Paused(_) | Stage::Stopped | Stage::Done);
        *standing += usize::from(stands && job.done > 0.0);
    }
    out
}

/// The collections that have got tapes in between. One that was not there is only new to the list of
/// sets, and one whose job is tried again has got nothing yet.
fn grown(before: &Filled, now: &Filled) -> Vec<i64> {
    let is_grown = |(set, now): &(&i64, &(usize, usize, usize))| {
        let before = before.get(set);
        before.is_some_and(|before| now.1 > before.1 || now.2 > before.2)
    };
    now.iter().filter(is_grown).map(|(set, _)| *set).collect()
}

impl AnalyticsView {
    fn followed(&mut self) -> &mut Followed {
        &mut self.ticks[TicksAxis::Backtest].tapes.manage.downloads
    }

    /// Follow the downloads for as long as the window is open.
    pub(in crate::analytics) fn follow_tape_downloads(&mut self, cx: &mut Context<Self>) {
        let downloads = self.backend.read(cx).tape_download.clone();
        cx.observe(&downloads, |this, _, cx| this.tape_downloads_moved(cx))
            .detach();
        cx.subscribe(&downloads, |this, _, change: &SetsChange, cx| {
            this.sets_changed_outside(change, cx);
        })
        .detach();
        self.tape_downloads_moved(cx);
    }

    /// The sets were changed from outside the page: by an AI client, or by a piece cut on a live chart.
    fn sets_changed_outside(&mut self, change: &SetsChange, cx: &mut Context<Self>) {
        for &set in &change.gone {
            self.drop_cut_of(set);
        }
        self.cleaning_outside(change.clean, change.cleaned);
        let sets = &self.ticks[TicksAxis::Backtest].tapes.sets;
        let chosen = sets.chosen;
        let is_chosen = |of: &[i64]| of.iter().any(|set| chosen == Chosen::Set(*set));
        if is_chosen(&change.gone) {
            self.choose_set(Chosen::All, cx);
        }
        if is_chosen(&change.sets) && self.ticks[TicksAxis::Backtest].tapes.collection().is_none() {
            self.read_rule_again(cx);
            if change.tapes {
                self.tapes_downloaded(&change.sets, cx);
            }
        } else if change.tapes || is_chosen(&change.sets) {
            self.tapes_downloaded(&change.sets, cx);
        } else {
            self.count_sets(cx);
        }
        self.weigh_sets(cx);
    }

    /// Put the chosen rule on the page as it is saved now.
    fn read_rule_again(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let heads = cx.background_spawn(async { backtest_sets::heads() }).await;
            let _ = this.update(cx, |this, cx| {
                let sets = &mut this.ticks[TicksAxis::Backtest].tapes.sets;
                let chosen = sets.chosen;
                if let Ok(heads) = heads {
                    sets.heads = heads;
                    this.choose_set(chosen, cx);
                }
                // An error is told by the count, which reads the same file.
                this.count_sets(cx);
            });
        })
        .detach();
    }

    /// The downloads told of themselves.
    fn tape_downloads_moved(&mut self, cx: &mut Context<Self>) {
        let snapshot = (self.backend.read(cx).tape_download.read(cx)).snapshot();
        let (line, filled) = (line(&snapshot), filled(&snapshot));
        let is_shown = self.axis_on_screen(TicksAxis::Backtest);
        let followed = self.followed();
        if followed.line != line {
            followed.line = line;
            if is_shown {
                cx.notify();
            }
        }
        let Some(before) = followed.filled.replace(filled.clone()) else {
            return;
        };
        let grown = grown(&before, &filled);
        if !grown.is_empty() {
            self.tapes_downloaded(&grown, cx);
        } else if !filled.keys().eq(before.keys()) {
            self.count_sets(cx);
        }
    }

    /// Collections have more in them than the page has read.
    ///
    /// The one on screen is read again as it fills, unless figures stand over it: they would go pale
    /// with every coin, so the page then says that it has something newer, as it does for the trades of
    /// the report and for the tapes the terminal files itself. Off screen it is read when it is next on
    /// it.
    fn tapes_downloaded(&mut self, sets: &[i64], cx: &mut Context<Self>) {
        let is_shown = self.axis_on_screen(TicksAxis::Backtest);
        let state = &mut self.ticks[TicksAxis::Backtest];
        let tapes = &mut state.tapes;
        // What is asked for next is read from the store again, whatever asks.
        tapes.read_under = None;
        if !is_shown {
            state.dirty = true;
            return;
        }
        let is_chosen = (sets.iter()).any(|set| tapes.sets.chosen == Chosen::Set(*set));
        let is_free = !tapes.is_counting() && tapes.counted.is_none();
        if is_chosen && is_free && state.search_available() {
            self.read_downloaded(cx);
        } else {
            state.report_behind = true;
            self.count_sets(cx);
        }
        self.weigh_sets(cx);
        cx.notify();
    }

    /// Read the list again, but not while it is being read: coins that are in the store already are
    /// over by the dozen, and each would begin the reading anew.
    fn read_downloaded(&mut self, cx: &mut Context<Self>) {
        if self.ticks[TicksAxis::Backtest].tapes.settled() {
            self.reload_tapes_list(true, cx);
            return;
        }
        if std::mem::replace(&mut self.followed().is_awaited, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            loop {
                executor.timer(LOOK).await;
                let is_over = this.update(cx, |this, cx| {
                    let is_over = this.ticks[TicksAxis::Backtest].tapes.settled();
                    if is_over {
                        this.followed().is_awaited = false;
                        // What came meanwhile has marked the list as read before it.
                        this.catch_up_with_downloads(cx);
                    }
                    is_over
                });
                if is_over.unwrap_or(true) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Read the list again if a download has brought tapes since: a set just chosen may be of them.
    pub(in super::super) fn catch_up_with_downloads(&mut self, cx: &mut Context<Self>) {
        let is_shown = self.axis_on_screen(TicksAxis::Backtest);
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        if is_shown && tapes.base.is_some() && !tapes.base_behind && tapes.read_under.is_none() {
            self.reload_tapes_list(true, cx);
        }
    }

    /// A set was deleted or brought back: its downloads stand, or are there again.
    pub(in super::super) fn tell_downloads(&self, cx: &mut Context<Self>) {
        let downloads = self.backend.read(cx).tape_download.clone();
        downloads.update(cx, |of, cx| of.refresh(cx));
    }

    /// "Download…" in the head of the sets, unfolded or in their column.
    pub(in super::super) fn download_button(&self, p: MoonPalette) -> Option<AnyElement> {
        let backend = self.backend.clone();
        let button = MoonButton::new("an-tapes-download")
            .variant(MoonButtonVariant::Soft)
            .mono(false)
            .leading_icon(MoonButtonIconSlot::new("icons/arrow-down.svg").color(p.text_soft))
            .when(self.is_managing(), |button| {
                button.label(t!("backtest_download.open").to_string())
            })
            .tooltip(t!("backtest_download.open_tip").to_string())
            .on_click(move |_, window, app| super::open(&backend, Page::Order, window, app))
            .render();
        Some(button.into_any_element())
    }

    /// The line under the sets that tells of the download under way, or of one that stands.
    pub(in super::super) fn download_line(
        &self,
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let line = tapes.manage.downloads.line.as_ref()?;
        let (key, ink, tone) = match line.kind {
            Kind::Going => (
                "backtest_download.line.going",
                p.text_soft,
                MoonTone::Positive,
            ),
            Kind::Offline => ("backtest_download.line.offline", p.amber, MoonTone::Warning),
            Kind::Paused => ("backtest_download.line.paused", p.amber, MoonTone::Muted),
        };
        let backend = self.backend.clone();
        Some(
            v_flex()
                .id("an-tapes-download-line")
                .debug_selector(|| "an-tapes-download-line".into())
                .w_full()
                .flex_none()
                .px(design::ui_px(cx, 10.0))
                .py(design::ui_px(cx, 5.0))
                .gap(design::ui_px(cx, 3.0))
                .border_t_1()
                .border_color(moon(p.border))
                .font_family(design::ui_font())
                .text_size(design::t_caption(cx))
                .cursor_pointer()
                .hover(|el| el.bg(moon(p.shell_high)))
                .tooltip(text_tooltip(t!("backtest_download.line.tip").to_string()))
                .on_click(move |_, window, app| super::open(&backend, Page::Jobs, window, app))
                .child(
                    h_flex()
                        .w_full()
                        .gap(design::ui_px(cx, 6.0))
                        .child(
                            div()
                                .flex_none()
                                .text_color(moon(ink))
                                .child(t!(key, percent = line.percent).to_string()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(moon(p.text_muted))
                                .child(covers::covered_whole(
                                    self.set_label(Chosen::Set(line.set)),
                                )),
                        ),
                )
                .child(
                    MoonProgress::new("an-tapes-download-share")
                        .value(line.percent as f32)
                        .tone(tone)
                        .render(),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests;
