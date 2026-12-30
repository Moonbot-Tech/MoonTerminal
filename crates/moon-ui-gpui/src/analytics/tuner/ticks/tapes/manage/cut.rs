//! "Pick out…": the conditions over a collection, what they would leave of it, and the new
//! collection made of that. Nothing is written before "Save as a set".
//!
//! Counting reads every print of the collection, minutes for one of gigabytes. It goes on whatever else
//! is pressed on the page, and ends with the panel or with "Stop".

use crate::problem_report::covers;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_backtest::tuner::History;
use moon_core::config::paths;
use moon_core::db::backtest_sets::{self as store, Made, SetHead};
use moon_core::market::cut::Conditions;
use moon_core::market::kline_cache::KlineCache;
use moon_ui::{MoonButton, MoonButtonVariant, MoonPalette, h_flex, v_flex};
use rust_i18n::t;

use super::super::super::axis::TicksAxis;
use super::super::conditions::{self, ConditionsForm};
use super::super::files::Gauge;
use super::super::sets::Chosen;
use super::sift::{self, Beside, Found, Refusal};
use super::{Rest, words};
use crate::analytics::AnalyticsView;
use crate::design::{self, moon};

/// How many coins a tooltip names.
const NAMES: usize = 12;

/// The panel.
pub(super) struct CutPanel {
    /// The collection it is over.
    pub(super) source: i64,
    form: Entity<ConditionsForm>,
    run: Run,
    /// What was found is being written.
    is_saving: bool,
}

/// What became of the last press of "Count".
enum Run {
    None,
    Counting(Arc<Gauge>),
    Found(Arc<Found>),
    Failed(String),
}

impl Drop for CutPanel {
    fn drop(&mut self) {
        if let Run::Counting(gauge) = &self.run {
            gauge.stop();
        }
    }
}

/// A market's candles before a moment, as a run over the tape is given them.
fn candles_before(
    klines: Option<&KlineCache>,
    at: &store::SetMarket,
    from_ms: i64,
) -> Vec<moon_core::market::ChartCandle> {
    let Some(klines) = klines else {
        return Vec::new();
    };
    let read = History::read(klines, &at.exchange, &at.market, None, (from_ms, from_ms));
    read.map(|history| history.coin).unwrap_or_default()
}

impl AnalyticsView {
    /// Open the panel over a collection. With conditions it counts by them at once: they are those of
    /// another set.
    pub(in crate::analytics::tuner::ticks::tapes) fn open_cut(
        &mut self,
        source: i64,
        by: Option<Conditions>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_manage(cx);
        let is_open = |panel: &CutPanel| panel.source == source;
        if by.is_none() && self.manage().cut.as_ref().is_some_and(is_open) {
            return;
        }
        let is_like = by.is_some();
        let laid = by.or(self.manage().last_by);
        let laid = laid.unwrap_or_else(ConditionsForm::usual);
        let form = cx.new(|cx| ConditionsForm::new(&laid, window, cx));
        cx.subscribe(&form, |_, _, _: &conditions::ConditionsChanged, cx| {
            cx.notify()
        })
        .detach();
        self.manage().cut = Some(CutPanel {
            source,
            form,
            run: Run::None,
            is_saving: false,
        });
        if self.ticks[TicksAxis::Backtest].tapes.sets.chosen != Chosen::Set(source) {
            self.choose_set(Chosen::Set(source), cx);
        }
        if is_like {
            self.count_cut(cx);
        }
        cx.notify();
    }

    fn close_cut(&mut self, cx: &mut Context<Self>) {
        self.manage().cut = None;
        cx.notify();
    }

    /// Count what the conditions would leave.
    fn count_cut(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = &self.ticks[TicksAxis::Backtest].tapes.manage.cut else {
            return;
        };
        let Ok(by) = panel.form.read(cx).read(cx) else {
            return;
        };
        let source = panel.source;
        if self.cut_warning(source, &by).is_some() {
            return;
        }
        let klines = self.backend.read(cx).session.market_source().kline_cache();
        let worths = self.worths(cx);
        let gauge = Arc::new(Gauge::default());
        gauge.follow(cx);
        let manage = self.manage();
        manage.last_by = Some(by);
        if let Some(panel) = &mut manage.cut {
            panel.run = Run::Counting(Arc::clone(&gauge));
        }
        cx.spawn(async move |this, cx| {
            let shared = Arc::clone(&gauge);
            let started = std::time::Instant::now();
            let found = cx.background_spawn(async move {
                let of = store::stretches_of(source, (i64::MIN, i64::MAX));
                let found = of.and_then(|of| {
                    let beside = Beside {
                        worth: &|at| worths.of(&at.exchange, &at.market).ok(),
                        before: &|at, from_ms| candles_before(klines.as_ref(), at, from_ms),
                    };
                    let path = paths::trades_db_path_no_create();
                    sift::sift(&path, &of, &by, beside, &|step| shared.step(step))
                });
                shared.end();
                found
            });
            let found = found.await;
            log::info!(
                "[x] tapes: a set was held against conditions in {} ms",
                started.elapsed().as_millis()
            );
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    let is_its = |panel: &&mut CutPanel| {
                        matches!(&panel.run, Run::Counting(of) if Arc::ptr_eq(of, &gauge))
                    };
                    let Some(panel) = this.manage().cut.as_mut().filter(is_its) else {
                        return;
                    };
                    panel.run = match found {
                        Ok(Some(found)) => Run::Found(Arc::new(found)),
                        Ok(None) => Run::None,
                        Err(cause) => {
                            log::warn!("[x] tapes: a set was not counted: {cause:#}");
                            Run::Failed(format!("{cause:#}"))
                        }
                    };
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }

    /// Save what was found as a collection, and ask about the rest of the one it was cut out of.
    fn save_cut(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = &self.ticks[TicksAxis::Backtest].tapes.manage.cut else {
            return;
        };
        let Run::Found(found) = &panel.run else {
            return;
        };
        if panel.is_saving {
            return;
        }
        let (found, source) = (Arc::clone(found), panel.source);
        if let Some(panel) = &mut self.manage().cut {
            panel.is_saving = true;
        }
        let name = conditions::name(&found.by);
        let made = Made {
            by: found.by,
            from: Some(source),
        };
        let head = SetHead {
            id: 0,
            name: name.clone(),
            rule: None,
        };
        let kept = Arc::clone(&found);
        self.write_sets(
            cx,
            move || store::add_cut(&name, &kept.kept, &made),
            move |this, (id, _), cx| {
                let sets = &mut this.ticks[TicksAxis::Backtest].tapes.sets;
                sets.heads.push(SetHead { id, ..head });
                sets.made.insert(id, made);
                let manage = this.manage();
                manage.cut = None;
                manage.rest = (!found.gone.is_empty()).then_some(Rest {
                    source,
                    cut: id,
                    found,
                });
                this.weigh_sets(cx);
                this.choose_set(Chosen::Set(id), cx);
            },
        );
    }

    /// The sets' file took no change: what was found can be saved again, and nothing is let go of.
    pub(in crate::analytics::tuner::ticks::tapes) fn sets_not_written(&mut self) {
        let manage = self.manage();
        manage.is_letting_go = false;
        if let Some(panel) = &mut manage.cut {
            panel.is_saving = false;
        }
    }

    /// Why the conditions typed cannot be answered off this collection: it was cut already, by closer
    /// ones. It is not counted by such at all: what came of it would be told to be cut by conditions it
    /// never met.
    fn cut_warning(&self, source: i64, by: &Conditions) -> Option<String> {
        let sets = &self.ticks[TicksAxis::Backtest].tapes.sets;
        let made = sets.made.get(&source)?;
        if conditions::is_within(by, &made.by) {
            return None;
        }
        let cut_by = conditions::name(&made.by);
        let from = made.from.map(|id| self.set_label(Chosen::Set(id)));
        Some(
            match from.filter(|name| !name.is_empty()) {
                Some(name) => t!("backtest_manage.cut.closer_from", by = cut_by, name = name),
                None => t!("backtest_manage.cut.closer", by = cut_by),
            }
            .to_string(),
        )
    }

    /// What a count found, in words; pale where the fields say something else by now.
    fn found_words(&self, found: &Found, p: MoonPalette, cx: &App) -> AnyElement {
        let text = match found.kept.is_empty() {
            true => t!("backtest_manage.cut.found_none", tapes = found.tapes),
            false => t!(
                "backtest_manage.cut.found",
                n = found.kept.len(),
                tapes = found.tapes,
                size = words::size(found.bytes),
                of = words::size(found.of_bytes)
            ),
        };
        let note = |id: &'static str, text: String, tip: String| {
            div()
                .id(id)
                .flex_none()
                .text_size(design::t_caption(cx))
                .text_color(moon(p.amber))
                .tooltip(crate::panels::common::text_tooltip(tip))
                .child(text)
        };
        let refused = (!found.refused.is_empty()).then(|| {
            let of = |why: Refusal| -> Vec<&str> {
                let of = found.refused.iter().filter(move |(_, of)| *of == why);
                of.map(|(at, _)| at.market.as_str()).collect()
            };
            let mut tip: Vec<String> = Vec::new();
            for (why, key) in [
                (Refusal::Unsized, "backtest_manage.cut.unsized"),
                (Refusal::Disordered, "backtest_manage.cut.disordered"),
            ] {
                let of: BTreeSet<&str> = of(why).into_iter().collect();
                if of.is_empty() {
                    continue;
                }
                let more = of.len().saturating_sub(NAMES);
                let mut names: Vec<String> =
                    of.iter().take(NAMES).map(ToString::to_string).collect();
                if more > 0 {
                    names.push(t!("backtest_manage.delete.more", n = more).to_string());
                }
                tip.push(t!(key, names = names.join(", ")).to_string());
            }
            let text = t!("backtest_manage.cut.refused", n = found.refused.len());
            note("an-tapes-cut-refused", text.to_string(), tip.join("\n"))
        });
        let blind = (found.blind > 0).then(|| {
            note(
                "an-tapes-cut-blind",
                t!("backtest_manage.cut.blind", n = found.blind).to_string(),
                t!("backtest_manage.cut.blind_tip").to_string(),
            )
        });
        let missing = (found.missing > 0).then(|| {
            note(
                "an-tapes-cut-missing",
                t!("backtest_manage.cut.missing", n = found.missing).to_string(),
                t!("backtest_manage.cut.missing_tip").to_string(),
            )
        });
        h_flex()
            .debug_selector(|| "an-tapes-cut-found".into())
            .min_w_0()
            .flex_wrap()
            .items_center()
            .gap_x(design::ui_px(cx, 10.0))
            .child(div().min_w_0().child(text.to_string()))
            .children(refused)
            .children(blind)
            .children(missing)
            .into_any_element()
    }

    /// The panel.
    pub(super) fn cut_panel(&self, p: MoonPalette, cx: &Context<Self>) -> Option<AnyElement> {
        let panel = self.ticks[TicksAxis::Backtest].tapes.manage.cut.as_ref()?;
        let typed = panel.form.read(cx).read(cx);
        let name = self.set_label(Chosen::Set(panel.source));
        let button = |id: &'static str, variant, label: String| {
            MoonButton::new(id)
                .variant(variant)
                .mono(false)
                .label(label)
        };
        let is_counting = matches!(panel.run, Run::Counting(_));
        let is_fresh = |found: &Found| typed.as_ref().is_ok_and(|typed| *typed == found.by);
        let found = match &panel.run {
            Run::Found(found) => Some(found),
            _ => None,
        };
        let can_save = !panel.is_saving
            && found.is_some_and(|found| is_fresh(found) && !found.kept.is_empty());
        let warning = typed.as_ref().ok();
        let warning = warning.and_then(|by| self.cut_warning(panel.source, by));
        let count = button(
            "an-tapes-cut-count",
            // The next step is the blue one.
            match can_save {
                true => MoonButtonVariant::Soft,
                false => MoonButtonVariant::Blue,
            },
            t!("backtest_manage.cut.count").to_string(),
        )
        .disabled(typed.is_err() || warning.is_some())
        .when_some(typed.as_ref().err(), |el, wrong| el.tooltip(wrong.words()))
        .on_click(cx.listener(|this, _, _, cx| this.count_cut(cx)))
        .render();
        let run = match &panel.run {
            Run::Counting(gauge) => {
                let (done, total) = gauge.progress();
                let percent = done * 100 / total.max(1);
                let stop = button(
                    "an-tapes-cut-stop",
                    MoonButtonVariant::Soft,
                    t!("analytics.ticks.sum.stop").to_string(),
                )
                .disabled(gauge.stop.load(Ordering::Relaxed))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(CutPanel {
                        run: Run::Counting(gauge),
                        ..
                    }) = &this.manage().cut
                    {
                        gauge.stop();
                    }
                    cx.notify();
                }))
                .render();
                vec![
                    stop.into_any_element(),
                    div()
                        .flex_none()
                        .text_color(moon(p.text_soft))
                        .child(t!("backtest_manage.cut.counting", n = percent).to_string())
                        .into_any_element(),
                ]
            }
            Run::Found(found) => vec![
                div()
                    .min_w_0()
                    .when(!is_fresh(found), |el| el.opacity(0.45))
                    .child(self.found_words(found, p, cx))
                    .into_any_element(),
            ],
            Run::Failed(error) => vec![
                div()
                    .min_w_0()
                    .text_color(moon(p.amber))
                    .child(covers::covered_whole(
                        t!("backtest_manage.cut.failed", error = error).to_string(),
                    ))
                    .into_any_element(),
            ],
            Run::None => Vec::new(),
        };
        let save = found.map(|_| {
            button(
                "an-tapes-cut-save",
                MoonButtonVariant::Blue,
                t!("backtest_manage.cut.save").to_string(),
            )
            .disabled(!can_save)
            .on_click(cx.listener(|this, _, _, cx| this.save_cut(cx)))
            .render()
        });
        // A mistake in the fields is told beside the button it holds back; while a count goes on it is
        // of the conditions it began with.
        let wrong = (typed.as_ref().err()).filter(|_| !is_counting);
        let wrong = wrong.map(|wrong| {
            div()
                .min_w_0()
                .text_color(moon(p.amber))
                .child(wrong.words())
        });
        Some(
            v_flex()
                .debug_selector(|| "an-tapes-cut-panel".into())
                .w_full()
                .flex_none()
                .gap(design::ui_px(cx, 7.0))
                .px(design::ui_px(cx, 12.0))
                .py(design::ui_px(cx, 8.0))
                .border_t_1()
                .border_color(moon(p.border))
                .font_family(design::ui_font())
                .text_size(design::t_body(cx))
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
                                .child(covers::covered_whole(
                                    t!("backtest_manage.cut.title", name = name).to_string(),
                                )),
                        )
                        .child(
                            button("an-tapes-cut-close", MoonButtonVariant::Ghost, "✕".into())
                                .tooltip(t!("backtest_manage.cut.close").to_string())
                                .on_click(cx.listener(|this, _, _, cx| this.close_cut(cx)))
                                .render(),
                        ),
                )
                .child(panel.form.clone())
                .children(warning.map(|text| {
                    div()
                        .debug_selector(|| "an-tapes-cut-warning".into())
                        .w_full()
                        .text_color(moon(p.amber))
                        .child(covers::covered_whole(text))
                }))
                .child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .items_center()
                        .gap(design::ui_px(cx, 8.0))
                        .children((!is_counting).then_some(count))
                        .children(run)
                        .children(wrong)
                        .children(save),
                )
                .into_any_element(),
        )
    }
}
