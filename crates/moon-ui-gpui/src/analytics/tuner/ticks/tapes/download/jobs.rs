//! The downloads there are: the one under way, those that wait for it, those that stand, and what the
//! last ones came to.

use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use jiff::tz::TimeZone;
use moon_core::db::backtest_downloads::{Order, State};
use moon_core::market::tape_download::{CoinState, JobView, Snapshot, Stage};
use moon_ui::{
    MoonButton, MoonButtonSize, MoonButtonVariant, MoonFacetKind, MoonPalette, MoonProgress,
    MoonTone, h_flex, v_flex,
};
use rust_i18n::t;

use super::super::conditions;
use super::{DownloadWindow, Page, period, words};
use crate::backend::tape_download::words::{exchange_name, flowing_text, halt_text, percent};
use crate::design::{self, moon};
use crate::panels::common::text_tooltip;

/// How many of those that are over are shown: they are kept for as long as their sets.
const OVER: usize = 10;

/// How many coins of those being read are named.
const NAMED: usize = 4;

/// The downloads that are not over: under way, in the line, or standing until somebody sets them
/// going.
pub(super) fn waiting(of: &Snapshot) -> usize {
    of.jobs.iter().filter(|job| place(&job.stage) < 3).count()
}

/// Where a job stands on the page: under way, in the line, paused, over.
fn place(stage: &Stage) -> u8 {
    match stage {
        Stage::Planning | Stage::Reading | Stage::Offline(_) | Stage::Candles => 0,
        Stage::Queued => 1,
        Stage::Paused(_) => 2,
        Stage::Stopped | Stage::Done => 3,
    }
}

/// The jobs as they are shown: the line in its order, and of the rest the newest first.
fn in_order(of: &Snapshot) -> Vec<&Arc<JobView>> {
    let mut jobs: Vec<(usize, &Arc<JobView>)> = of.jobs.iter().enumerate().collect();
    jobs.sort_by_key(|(at, job)| {
        let place = place(&job.stage);
        let at = *at as i64;
        (place, if place < 2 { at } else { -at })
    });
    jobs.into_iter().map(|(_, job)| job).collect()
}

/// Which days an order is of.
fn days_text(order: &Order) -> String {
    let day = |ms: i64| {
        let at = jiff::Timestamp::from_millisecond(ms).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
        at.to_zoned(TimeZone::UTC).date()
    };
    period::text((day(order.from_ms), day(order.to_ms)))
}

/// What a job is at, and whether it is trouble.
fn stage_text(job: &JobView) -> (String, bool) {
    let failed = job
        .coins
        .iter()
        .filter(|coin| matches!(coin.state, CoinState::Failed(_)));
    let failed = failed.count();
    let plain = |text: std::borrow::Cow<'_, str>| (text.to_string(), false);
    match &job.stage {
        Stage::Queued => plain(t!("backtest_download.stage.queued")),
        Stage::Planning => plain(t!("tape_download.planning")),
        Stage::Reading => {
            let reading = |coin: &&_| matches!(state(coin), CoinState::Reading(_));
            let now = job.coins.iter().filter(reading).take(NAMED);
            let now: Vec<&str> = now.map(|coin| &*coin.market).collect();
            match now.is_empty() {
                true => plain(t!("backtest_download.stage.reading")),
                false => plain(t!("tape_download.now", coins = now.join(", "))),
            }
        }
        Stage::Offline(why) => (t!("tape_download.offline_tip", why = why).to_string(), true),
        Stage::Candles => plain(t!("tape_download.candles")),
        Stage::Paused(None) => plain(t!("backtest_download.stage.paused")),
        Stage::Paused(Some(why)) => (halt_text(why), true),
        Stage::Stopped => plain(t!("backtest_download.stage.stopped")),
        // One that lacks a day of the period is among the failed as well.
        Stage::Done if failed > 0 => (
            t!("backtest_download.stage.done_but", n = failed).to_string(),
            true,
        ),
        Stage::Done => plain(t!("backtest_download.stage.done")),
    }
}

fn state(coin: &moon_core::market::tape_download::Coin) -> &CoinState {
    &coin.state
}

impl DownloadWindow {
    /// Pause a job, stop it or set it going. The task outlives the window: what was pressed is done.
    fn turn(&mut self, job: i64, to: State, cx: &mut Context<Self>) {
        self.said = None;
        let turned = (self.downloads).update(cx, |of, cx| of.set_state(job, to, cx));
        cx.spawn(async move |this, cx| {
            // A job that is there no more is off the page by itself.
            let Err(error) = turned.await else {
                return;
            };
            log::warn!("[x] tapes: the download {job} did not become {to:?}: {error:#}");
            let _ = this.update(cx, |this, cx| {
                let error = format!("{error:#}");
                this.said = Some(t!("backtest_download.not_turned", error = error).to_string());
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The page of the downloads.
    pub(super) fn jobs_page(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let jobs = in_order(&self.snapshot);
        let is_over = |job: &&&Arc<JobView>| place(&job.stage) == 3;
        let over = jobs.iter().filter(is_over).count();
        let shown = jobs.len() - over.saturating_sub(OVER);
        let note = |text: String| {
            div()
                .w_full()
                .text_size(design::t_caption(cx))
                .text_color(moon(p.text_muted))
                .child(text)
        };
        let unread = self.snapshot.unread.as_ref().map(|why| {
            let text = t!("backtest_download.unread", error = why).to_string();
            words::line(text, None, true, p)
        });
        let said = self.said.as_ref();
        let said = said.map(|said| words::line(said.clone(), None, true, p));
        let none = (jobs.is_empty() && self.snapshot.unread.is_none()).then(|| {
            v_flex()
                .w_full()
                .items_start()
                .gap(design::ui_px(cx, 8.0))
                .child(note(t!("backtest_download.none").to_string()))
                .child(
                    MoonButton::new("tape-download-first")
                        .label(t!("backtest_download.tab.order").to_string())
                        .size(MoonButtonSize::density(cx))
                        .variant(MoonButtonVariant::Soft)
                        .mono(false)
                        .on_click(cx.listener(|this, _, _, cx| this.show(Page::Order, cx)))
                        .render(),
                )
        });
        v_flex()
            .id("tape-download-jobs")
            .debug_selector(|| "tape-download-jobs".into())
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(design::ui_px(cx, 12.0))
            .gap(design::ui_px(cx, 10.0))
            .children(said)
            .children(unread)
            .children(none)
            .children(jobs.iter().take(shown).map(|job| self.job_card(job, p, cx)))
            .children(
                (jobs.len() > shown).then(|| {
                    note(t!("backtest_download.older", n = jobs.len() - shown).to_string())
                }),
            )
            .into_any_element()
    }

    /// One download.
    fn job_card(&self, job: &JobView, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let id = job.id;
        let button = |what: &'static str, key: &'static str, to: State, is_first: bool| {
            MoonButton::new(SharedString::from(format!("tape-download-{what}-{id}")))
                .label(t!(key).to_string())
                .size(MoonButtonSize::density(cx))
                .variant(match is_first {
                    true => MoonButtonVariant::Blue,
                    false => MoonButtonVariant::Soft,
                })
                .mono(false)
                .on_click(cx.listener(move |this, _, _, cx| this.turn(id, to, cx)))
        };
        let stop = || button("stop", "backtest_download.stop", State::Stopped, false);
        let buttons = match &job.stage {
            Stage::Paused(_) => vec![
                button("go", "backtest_download.resume", State::Running, true),
                stop(),
            ],
            Stage::Stopped => vec![button(
                "go",
                "backtest_download.resume",
                State::Running,
                false,
            )],
            Stage::Done if job.failed().next().is_some() => vec![
                button("again", "backtest_download.again", State::Running, false)
                    .tooltip(t!("backtest_download.again_tip").to_string()),
            ],
            Stage::Done => Vec::new(),
            _ => vec![
                button("pause", "backtest_download.pause", State::Paused, false),
                stop(),
            ],
        };
        let order = &job.order;
        let by = conditions::name(&order.conditions);
        let coins = match job.coins.as_slice() {
            [one] => one.market.to_string(),
            many => t!("backtest_download.coins.count", n = many.len()).to_string(),
        };
        let of = [exchange_name(&order.exchange), coins, days_text(order), by];
        let of: Vec<String> = of.into_iter().filter(|part| !part.is_empty()).collect();
        let (stage, warns) = stage_text(job);
        let is_over = |coin: &&_| matches!(state(coin), CoinState::Done | CoinState::Failed(_));
        let done = job.coins.iter().filter(is_over).count();
        let mut facts: Vec<String> = Vec::new();
        if job.stage != Stage::Done && job.coins.len() > 1 {
            facts.push(t!("tape_download.coins", done = done, all = job.coins.len()).to_string());
        }
        facts.extend(job.flowing.iter().flat_map(flowing_text));
        // What is over needs no measure of how far it is.
        let share = (job.stage != Stage::Done).then(|| percent(job));
        let name = self.collections.names.get(&job.set).cloned();
        let keeps_all = order.conditions.keeps_all();
        v_flex()
            .debug_selector(move || format!("tape-download-job-{id}"))
            .w_full()
            .flex_none()
            .p(design::ui_px(cx, 10.0))
            .gap(design::ui_px(cx, 5.0))
            .rounded(design::r_container(cx))
            .bg(moon(p.panel))
            .border_1()
            .border_color(moon(p.border))
            .when(design::is_facet(cx), |el| {
                design::facet_surface(el, MoonFacetKind::Card, cx)
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(design::ui_px(cx, 8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name.unwrap_or_else(|| "…".to_string())),
                    )
                    .children(share.map(|share| {
                        div()
                            .flex_none()
                            .font_family(design::mono())
                            .child(format!("{share}%"))
                    })),
            )
            .child(
                div()
                    .id(SharedString::from(format!("tape-download-of-{id}")))
                    .w_full()
                    .text_size(design::t_caption(cx))
                    .text_color(moon(p.text_muted))
                    .when(!keeps_all, |el| {
                        el.tooltip(text_tooltip(
                            conditions::lines(&order.conditions).join("\n"),
                        ))
                    })
                    .child(of.join(" · ")),
            )
            .children(share.map(|share| {
                MoonProgress::new(SharedString::from(format!("tape-download-share-{id}")))
                    // The bar moves to a new value for a few frames, so not to every one there is.
                    .value(share as f32)
                    .tone(match job.stage {
                        Stage::Paused(_) | Stage::Stopped | Stage::Queued => MoonTone::Muted,
                        Stage::Offline(_) => MoonTone::Warning,
                        _ => MoonTone::Positive,
                    })
                    .render()
            }))
            .child(words::line(stage, None, warns, p))
            .children((!facts.is_empty()).then(|| {
                div()
                    .w_full()
                    .text_size(design::t_caption(cx))
                    .text_color(moon(p.text_soft))
                    .child(facts.join(" · "))
            }))
            .children(
                (words::failures(&job.coins).into_iter())
                    .map(|of| words::line(of.text, of.tip, of.warns, p)),
            )
            .children((!buttons.is_empty()).then(|| {
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap(design::ui_px(cx, 6.0))
                    .pt(design::ui_px(cx, 3.0))
                    .children(buttons.into_iter().map(|button| button.render()))
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
