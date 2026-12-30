//! The page with its sets unfolded: a table of them with what each weighs and what deleting it would
//! free ([`table`]), the cleaning of what nobody needs, and "Pick out…", which cuts a collection by
//! conditions ([`cut`], [`tape_sift`]). Like the view with the large chart ([`super::big`]) it is another
//! arrangement of the page: the strategies, the parameters and the comparison give way, the tree of
//! tapes and the chart with the strip and the cutting stay the same views.
//!
//! The weights are `moon_core::market::tape_weights`'s, counted in the background and shown from the
//! last count; opening the view asks for a count of what moved. Nothing leaves the disk but by
//! [`AnalyticsView::clean_tapes`], which a person has said yes to with the figures in front of him.

mod cut;
#[cfg(test)]
mod leak_fixture;
mod lines;
mod table;
mod words;

pub(super) use words::delete as delete_words;

use crate::problem_report::covers;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::*;
use moon_core::db::backtest_sets::{self as store, Made};
use moon_core::market::cut::Conditions;
use moon_core::market::tape_sift;
use moon_core::market::tape_weights::{Snapshot, TAPE_WEIGHTS, Work, is_rewriting};
use moon_core::market::trade_replay::trade_cache::cleanings;
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonVariant, MoonFacetKind, MoonPalette, h_flex, v_flex,
};
use rust_i18n::t;

use super::super::super::{StratMode, layout};
use super::super::axis::TicksAxis;
use super::sets::Chosen;
use crate::analytics::AnalyticsView;
use crate::design::{self, moon};
use crate::settings::tape_weights;
use gpui::prelude::FluentBuilder;

/// How often the weights are looked at while the view is open.
const LOOK: Duration = Duration::from_millis(500);

/// How long after a count another one is begun for the tapes that came meanwhile: a fleet files one
/// with every trade.
const AGAIN: Duration = Duration::from_secs(30);

/// The width of the tapes beside the chart, font-scaled px, and the most of the page they take.
const TAPES_W: f32 = 480.0;
const TAPES_SHARE: f32 = 0.42;

/// The view and what is under way in it.
#[derive(Default)]
pub(in crate::analytics::tuner) struct ManageState {
    on: bool,
    /// The table's own state, made by its first paint.
    table: Option<table::SetsTable>,
    cut: Option<cut::CutPanel>,
    /// The conditions counted by last: what the panel begins with.
    last_by: Option<Conditions>,
    rest: Option<Rest>,
    /// Whether a cleaning of this page is under way, and whether the sets' file is being told of the
    /// rest one is about to take.
    is_cleaning: bool,
    is_letting_go: bool,
    /// How many cleanings AI clients asked for are not over.
    cleanings_outside: usize,
    /// Whether the weights are being looked at.
    is_watched: bool,
    /// As they were last looked at: whether a download files tapes, and whether the store is being
    /// rewritten. No paint asks the downloads, it would be painted anew with every step of them.
    is_downloading: bool,
    was_rewriting: bool,
    /// The downloads into the sets ([`super::download`]).
    pub(super) downloads: super::download::Followed,
}

/// What is left of a collection another was cut out of: whether it is needed is asked once it is known
/// what letting go of it frees.
struct Rest {
    source: i64,
    cut: i64,
    found: Arc<tape_sift::Found>,
}

impl AnalyticsView {
    fn manage(&mut self) -> &mut ManageState {
        &mut self.ticks[TicksAxis::Backtest].tapes.manage
    }

    /// Whether the page on screen is the one with the sets unfolded.
    pub(in crate::analytics::tuner) fn is_managing(&self) -> bool {
        self.strat_mode == StratMode::Backtest && self.ticks[TicksAxis::Backtest].tapes.manage.on
    }

    pub(super) fn is_cleaning(&self) -> bool {
        let manage = &self.ticks[TicksAxis::Backtest].tapes.manage;
        manage.is_cleaning
            || manage.is_letting_go
            || manage.cleanings_outside > 0
            || matches!(TAPE_WEIGHTS.snapshot().work, Work::Cleaning(_))
    }

    /// An AI client asked for a cleaning, or one is over and has deleted something or nothing.
    pub(super) fn cleaning_outside(&mut self, is_asked: bool, cleaned: Option<bool>) {
        let manage = self.manage();
        manage.cleanings_outside += usize::from(is_asked);
        if let Some(has_deleted) = cleaned {
            // The page may be younger than the wish.
            manage.cleanings_outside = manage.cleanings_outside.saturating_sub(1);
            if has_deleted {
                self.ticks[TicksAxis::Backtest].tapes.sets.deleted = None;
            }
        }
    }

    /// Whether a cleaning has to wait for a download: each portion one files holds the cleaning off,
    /// and would end one that is under way before it is through.
    pub(super) fn awaits_download(&self) -> bool {
        (self.ticks[TicksAxis::Backtest].tapes.manage).is_downloading
    }

    /// [`Self::awaits_download`] as of now. Not for a paint.
    fn look_at_downloads(&mut self, cx: &mut Context<Self>) -> bool {
        let snapshot = (self.backend.read(cx).tape_download.read(cx)).snapshot();
        let is_downloading = snapshot.under_way().is_some();
        if std::mem::replace(&mut self.manage().is_downloading, is_downloading) != is_downloading {
            cx.notify();
        }
        is_downloading
    }

    /// Say why nothing is cleaned while a download is under way; whether one is.
    fn waits_for_download(&mut self, cx: &mut Context<Self>) -> bool {
        let waits = self.look_at_downloads(cx);
        if waits {
            let said = t!("backtest_manage.clean_downloading").to_string();
            self.ticks[TicksAxis::Backtest].tapes.sets.said = Some((said, true));
            cx.notify();
        }
        waits
    }

    /// Repaint when the store begins to be rewritten, or is through with it: until then it answers
    /// nobody, and the page says so.
    pub(super) fn look_at_rewrite(&mut self, cx: &mut Context<Self>) {
        let now = is_rewriting();
        let was = std::mem::replace(&mut self.manage().was_rewriting, now);
        if was != now && self.axis_on_screen(TicksAxis::Backtest) {
            cx.notify();
        }
    }

    /// Unfold the sets.
    pub(super) fn open_manage(&mut self, cx: &mut Context<Self>) {
        if self.manage().on {
            return;
        }
        self.manage().on = true;
        self.look_at_downloads(cx);
        self.hold_chart(cx);
        tape_weights::recount(self.backend.read(cx), cx);
        self.watch_weights(cx);
        // The table tells more of the sets than the column does.
        self.count_sets(cx);
        cx.notify();
    }

    pub(super) fn close_manage(&mut self, cx: &mut Context<Self>) {
        self.manage().on = false;
        self.hold_chart(cx);
        cx.notify();
    }

    /// The tapes a collection holds changed: whoever shows the weights has old ones. Until they were
    /// asked for once there is nothing to bring up to date.
    pub(super) fn weigh_sets(&mut self, cx: &mut Context<Self>) {
        if self.manage().on || TAPE_WEIGHTS.snapshot().figures.is_some() {
            tape_weights::recount(self.backend.read(cx), cx);
            self.watch_weights(cx);
        }
    }

    /// Repaint with the weights as they move, and have them counted again as tapes come in. An idle
    /// view is not repainted; without the view this ends once nothing is under way.
    pub(super) fn watch_weights(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.manage().is_watched, true) {
            return;
        }
        let mut seen = TAPE_WEIGHTS.revision();
        let mut counted_at = Instant::now();
        cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            loop {
                executor.timer(LOOK).await;
                let look = |this: &mut Self, cx: &mut Context<Self>| {
                    let goes_on = this.look_at_weights(&mut seen, &mut counted_at, cx);
                    this.manage().is_watched = goes_on;
                    goes_on
                };
                if !cx.update(|cx| this.update(cx, look).unwrap_or(false)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// One look; whether another is needed.
    fn look_at_weights(
        &mut self,
        seen: &mut u64,
        counted_at: &mut Instant,
        cx: &mut Context<Self>,
    ) -> bool {
        self.look_at_rewrite(cx);
        self.look_at_downloads(cx);
        let revision = TAPE_WEIGHTS.revision();
        let Snapshot {
            figures,
            work,
            failed,
        } = TAPE_WEIGHTS.snapshot();
        let is_shown = self.axis_on_screen(TicksAxis::Backtest);
        // A count and a cleaning tell how far they are without a new revision.
        if is_shown && (revision != *seen || !matches!(work, Work::None)) {
            cx.notify();
        }
        *seen = revision;
        if !matches!(work, Work::None) {
            *counted_at = Instant::now();
        }
        let is_on = self.manage().on;
        if is_on && is_shown && counted_at.elapsed() >= AGAIN && TAPE_WEIGHTS.is_behind() {
            *counted_at = Instant::now();
            tape_weights::recount(self.backend.read(cx), cx);
        }
        let is_first = figures.is_none() && failed.is_none();
        is_on || self.manage().is_cleaning || !matches!(work, Work::None) || is_first
    }

    /// Ask before what nobody needs is deleted.
    fn ask_clean(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(figures) = TAPE_WEIGHTS.snapshot().figures else {
            return;
        };
        let undo = self.ticks[TicksAxis::Backtest].tapes.sets.deleted.as_ref();
        let body = words::clean(&figures, undo.map(|(head, _)| head.name.as_str()));
        let title = t!(
            "backtest_manage.clean.title",
            size = words::size(figures.nobodys)
        );
        let view = cx.entity();
        super::sets_panel::ask(
            title.to_string(),
            Rc::new(move || body.clone()),
            false,
            (
                t!("backtest_manage.clean.yes").to_string(),
                Rc::new(move |_, app| view.update(app, |this, cx| this.clean_tapes(cx))),
            ),
            (
                t!("analytics.backtest.sets.keep").to_string(),
                Rc::new(|_, _| {}),
            ),
            window,
            cx,
        );
    }

    /// Delete what nobody needs and give its space back.
    fn clean_tapes(&mut self, cx: &mut Context<Self>) {
        // Another window's cleaning takes the same tapes.
        if self.is_cleaning() || self.waits_for_download(cx) {
            return;
        }
        self.manage().is_cleaning = true;
        let sets = &mut self.ticks[TicksAxis::Backtest].tapes.sets;
        // What the deleted set held goes with it: there is nothing to bring back any more, unless
        // nothing goes.
        let (undo, before) = (sets.deleted.take(), cleanings());
        sets.said = None;
        let cleaned = tape_weights::clean(self.backend.read(cx), false, cx);
        self.watch_weights(cx);
        cx.spawn(async move |this, cx| {
            let cleaned = cleaned.await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.manage().is_cleaning = false;
                    let sets = &mut this.ticks[TicksAxis::Backtest].tapes.sets;
                    sets.said = Some(match cleaned {
                        Ok(done) => words::cleaned(&done),
                        Err(cause) => {
                            if cleanings() == before && sets.deleted.is_none() {
                                sets.deleted = undo;
                            }
                            let error = format!("{cause:#}");
                            let text = t!("backtest_manage.clean_failed", error = error);
                            (text.to_string(), true)
                        }
                    });
                    // The list may show tapes that are there no more.
                    this.reload_tapes_list(true, cx);
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }

    /// A set was deleted: a cut of it, and a question it is a side of, are of nothing any more.
    pub(super) fn drop_cut_of(&mut self, id: i64) {
        let manage = self.manage();
        manage.cut.take_if(|panel| panel.source == id);
        (manage.rest).take_if(|rest| [rest.source, rest.cut].contains(&id));
    }

    /// Let go of the rest of the collection another was cut out of, and of its tapes.
    fn clean_rest(&mut self, cx: &mut Context<Self>) {
        // Before anything is let go of: it would be, and its tapes would stay.
        if self.waits_for_download(cx) {
            return;
        }
        let Some(Rest { source, found, .. }) = self.manage().rest.take() else {
            return;
        };
        let by = found.by;
        self.manage().is_letting_go = true;
        // The write forgets it, and the cleaning after it may yet come to nothing.
        let undo = self.ticks[TicksAxis::Backtest].tapes.sets.deleted.clone();
        self.write_sets(
            cx,
            move || {
                let is_there = store::let_go(source, &found.gone, &found.by)?;
                anyhow::ensure!(is_there, "no collection {source} to cut");
                Ok(())
            },
            move |this, (), cx| {
                let sets = &mut this.ticks[TicksAxis::Backtest].tapes.sets;
                let made = sets.made.entry(source).or_insert(Made { by, from: None });
                made.by = by;
                sets.deleted = undo;
                if sets.chosen == Chosen::Set(source) {
                    this.lay_set(cx);
                }
                this.manage().is_letting_go = false;
                this.clean_tapes(cx);
            },
        );
    }

    /// The question about the rest, which stands until it is answered.
    fn rest_line(&self, now: &Snapshot, p: MoonPalette, cx: &Context<Self>) -> Option<AnyElement> {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let rest = tapes.manage.rest.as_ref()?;
        let head = tapes
            .sets
            .heads
            .iter()
            .find(|head| head.id == rest.source)?;
        let button = |id: &'static str, variant, label: String| {
            MoonButton::new(id)
                .variant(variant)
                .mono(false)
                .label(label)
        };
        // Known once the new collection is weighed beside the others: what the source holds alone then
        // is what goes with the rest of it.
        let figures = now.figures.as_ref().filter(|figures| {
            matches!(now.work, Work::None) && figures.collections.contains_key(&rest.cut)
        });
        let freed = figures.and_then(|figures| {
            let weight = figures.collections.get(&rest.source)?;
            Some((weight.freed, figures.nobodys))
        });
        let name = &head.name;
        let text = match freed {
            None => match &now.failed {
                Some(error) => t!("backtest_manage.failed", error = error),
                None => t!("backtest_manage.rest.counting", name = name),
            },
            Some((0, _)) => t!("backtest_manage.rest.needed", name = name),
            Some((freed, _)) => {
                let size = words::size(freed);
                // Of the coins that were not judged all stays, and their weight is in the figure.
                match rest.found.refused.is_empty() {
                    true => t!("backtest_manage.rest.ask", name = name, size = size),
                    false => t!("backtest_manage.rest.ask_up_to", name = name, size = size),
                }
            }
        };
        // The cleaning takes what is nobody's with it.
        let beside = freed.filter(|(freed, nobodys)| *freed > 0 && *nobodys > 0);
        let beside = beside.map(|(_, nobodys)| {
            let text = t!("backtest_manage.rest.nobodys", size = words::size(nobodys));
            div()
                .flex_none()
                .text_color(moon(p.text_muted))
                .child(text.to_string())
        });
        // It is a cleaning like any other, and takes the way back from a deleted set with it.
        let undo = (tapes.sets.deleted.as_ref()).filter(|_| freed.is_some_and(|of| of.0 > 0));
        let undo = undo.map(|(head, _)| {
            let text = t!("backtest_manage.clean.undo", name = head.name);
            div()
                .min_w_0()
                .text_color(moon(p.amber))
                .child(covers::covered_whole(text.to_string()))
        });
        let clean = freed.filter(|(freed, _)| *freed > 0).map(|_| {
            button(
                "an-tapes-rest-clean",
                MoonButtonVariant::Soft,
                t!("backtest_manage.clean.yes").to_string(),
            )
            .tooltip(match self.awaits_download() {
                true => t!("backtest_manage.clean_downloading").to_string(),
                false => t!("backtest_manage.rest.clean_tip").to_string(),
            })
            .disabled(self.is_cleaning() || self.awaits_download())
            .on_click(cx.listener(|this, _, _, cx| this.clean_rest(cx)))
            .render()
        });
        let keep = button(
            "an-tapes-rest-keep",
            MoonButtonVariant::Blue,
            t!("analytics.backtest.sets.keep").to_string(),
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.manage().rest = None;
            cx.notify();
        }))
        .render();
        Some(
            h_flex()
                .debug_selector(|| "an-tapes-rest".into())
                .w_full()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(design::ui_px(cx, 8.0))
                .px(design::ui_px(cx, 12.0))
                .py(design::ui_px(cx, 6.0))
                .border_t_1()
                .border_color(moon(p.border))
                .font_family(design::ui_font())
                .text_size(design::t_body(cx))
                .child(covers::covered_whole(
                    div().min_w_0().child(text.to_string()),
                ))
                .children(beside)
                .children(undo)
                .children(clean)
                .child(keep)
                .into_any_element(),
        )
    }

    /// The card of the sets: its head, the disk, the table, and what is under way or asked under it.
    fn manage_card(
        &mut self,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now = TAPE_WEIGHTS.snapshot();
        let search = self.sets_search(window, cx);
        let grid = self.sets_grid(&now, p, window, cx);
        let collection = self.ticks[TicksAxis::Backtest].tapes.collection();
        let pick_out = MoonButton::new("an-tapes-manage-cut")
            .variant(MoonButtonVariant::Soft)
            .mono(false)
            .label(t!("backtest_manage.cut").to_string())
            .tooltip(match collection {
                Some(_) => t!("backtest_manage.cut_tip").to_string(),
                None => t!("backtest_manage.cut_none_tip").to_string(),
            })
            .disabled(collection.is_none())
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(id) = collection {
                    this.open_cut(id, None, window, cx);
                }
            }))
            .render();
        let close = MoonButton::new("an-tapes-manage-close")
            .variant(MoonButtonVariant::Soft)
            .mono(false)
            .leading_icon(MoonButtonIconSlot::new("icons/minimize.svg").color(p.text_soft))
            .label(t!("backtest_manage.close").to_string())
            .tooltip(t!("backtest_manage.close_tip").to_string())
            .on_click(cx.listener(|this, _, _, cx| this.close_manage(cx)))
            .render();
        v_flex()
            .debug_selector(|| "an-tapes-manage".into())
            .w_full()
            .flex_none()
            .rounded(design::r_container(cx))
            .bg(moon(p.panel))
            .border_1()
            .border_color(moon(p.border))
            .when(design::is_facet(cx), |el| {
                design::facet_surface(el, MoonFacetKind::Card, cx)
            })
            .overflow_hidden()
            .child(
                h_flex()
                    .w_full()
                    .flex_none()
                    .flex_wrap()
                    .min_h(design::fit_h_px(cx, 34.0, 14.0, 8.0))
                    .px(design::ui_px(cx, 12.0))
                    .py(design::ui_px(cx, 4.0))
                    .items_center()
                    .gap(design::ui_px(cx, 8.0))
                    .font_family(design::ui_font())
                    .child(
                        div()
                            .flex_none()
                            .text_size(design::t_title(cx))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t!("analytics.backtest.sets.title").to_string()),
                    )
                    .child(search)
                    .child(div().flex_1())
                    .child(pick_out)
                    .children(self.download_button(p))
                    .child(self.insert_button(p, cx))
                    .child(self.save_menu(cx))
                    .child(close),
            )
            .child(self.disk_line(&now, p, cx))
            .child(grid)
            .children(self.download_line(p, cx))
            .children(self.rest_line(&now, p, cx))
            .children(self.sets_said(p, cx))
            .children(self.cut_panel(p, cx))
            .into_any_element()
    }

    /// The width the tapes are laid at beside the chart.
    pub(super) fn manage_tapes_width(&self, cx: &App) -> Pixels {
        let host = self.tuner_host_width;
        let whole = layout::inner_width(host, cx);
        let is_alone = !self.ticks[TicksAxis::Backtest].trade.open;
        if layout::is_narrow(host, cx) || is_alone {
            return whole;
        }
        design::font_w_px(cx, TAPES_W).min(whole * TAPES_SHARE)
    }

    /// The page.
    pub(in crate::analytics::tuner) fn manage_page(
        &mut self,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sets = self.manage_card(p, window, cx);
        let tapes = self.tapes_card(p, window, cx);
        let is_open = self.ticks[TicksAxis::Backtest].trade.open;
        let page = layout::SetsPage {
            sets,
            tapes,
            tapes_w: self.manage_tapes_width(cx),
            rail: self.ticks_trade_rail(TicksAxis::Backtest, p, cx),
            chart: is_open.then(|| self.tapes_pane(p, cx)),
        };
        let narrow = layout::is_narrow(self.tuner_host_width, cx);
        layout::sets_page(page, narrow, window, cx)
    }
}
