//! The card of the list: the sets beside it or in its bar, the filters, the headings and the footer.
//! The rows are [`super::rows`]'s.

use crate::problem_report::covers;
use std::collections::BTreeSet;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::config::badges::BadgesConfig;
use moon_core::db::tuner::ticks::tapes::Badge;
use moon_core::feed::{ExchangeId, strat_kind_name};
use moon_core::market::tape_weights::is_rewriting;
use moon_ui::{
    MoonBadge, MoonBadgeVariant, MoonButton, MoonButtonSize, MoonButtonVariant, MoonCheckbox,
    MoonDropdown, MoonInput, MoonInputEvent, MoonInputState, MoonMenuItem, MoonPalette, h_flex,
    v_flex,
};
use rust_i18n::t;

use super::super::axis::TicksAxis;
use super::super::columns::{DEAL_ROW_GAP, DEAL_ROW_PAD_X, DealCol};
use super::super::deal_cell;
use super::inks::Side;
use super::rows::{CARET_W, cols};
use super::tree::{SORT_NOW, SORT_V1};
use crate::analytics::AnalyticsView;
use crate::analytics::tuner::{StratMode, sort_arrow_of};
use crate::design::{self, moon};

/// The input box of the coin filter, by its id among the axis' boxes.
pub(super) const COIN_INPUT: &str = "tapes-coin";

/// A moment as the list tells it, in the zone the terminal shows.
pub(super) fn moment(ms: i64) -> String {
    let zone = crate::chartdx::axes::display_zone();
    jiff::Timestamp::from_millisecond(ms)
        .map(|at| at.to_zoned(zone).strftime("%d.%m %H:%M").to_string())
        .unwrap_or_default()
}

/// A moment to the second.
pub(super) fn moment_second(ms: i64) -> String {
    let zone = crate::chartdx::axes::display_zone();
    jiff::Timestamp::from_millisecond(ms)
        .map(|at| at.to_zoned(zone).strftime("%d.%m %H:%M:%S").to_string())
        .unwrap_or_default()
}

/// A moment with its year: a set may be of another one.
pub(super) fn span_long(ms: i64) -> String {
    let zone = crate::chartdx::axes::display_zone();
    jiff::Timestamp::from_millisecond(ms)
        .map(|at| at.to_zoned(zone).strftime("%d.%m.%y").to_string())
        .unwrap_or_default()
}

/// A clock time to the second.
pub(super) fn clock(ms: i64) -> String {
    let zone = crate::chartdx::axes::display_zone();
    jiff::Timestamp::from_millisecond(ms)
        .map(|at| at.to_zoned(zone).strftime("%H:%M:%S").to_string())
        .unwrap_or_default()
}

/// How long a stretch is, as a clock shows it.
pub(super) fn length_text(ms: i64) -> String {
    let secs = ms.max(0) / 1000;
    let (hours, minutes, secs) = (secs / 3600, secs / 60 % 60, secs % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes}:{secs:02}")
    }
}

/// An exchange as the terminal names it, off the key the tape store files it under.
pub(super) fn exchange_label(key: &str) -> String {
    exchange_id(key).map_or_else(|| key.to_string(), crate::controls::venue_id_label)
}

/// An unparsed tape key would be shown verbatim instead of a directory caption.
pub(super) fn private_exchange(key: &str) -> bool {
    covers::active() && exchange_id(key).is_none()
}

/// Use the very same acceptance rule for the displayed caption and its cover.
fn exchange_id(key: &str) -> Option<ExchangeId> {
    let (code, dex) = key.split_once(':')?;
    Some(ExchangeId {
        code: code.parse().ok()?,
        dex: u32::from_str_radix(dex, 16).ok()?,
    })
}

/// What a badge says: the kind's code, and how many trades when there are several.
pub(super) fn badge_text(badges: &BadgesConfig, kind: u8, is_short: bool, trades: usize) -> String {
    let code = badges.code(kind, is_short);
    if trades > 1 {
        format!("{trades}×{code}")
    } else {
        code.to_string()
    }
}

/// The same in full words, for a tooltip. The sides are named where the kind has a badge for each.
pub(super) fn badge_kind(badge: &Badge, beside: &[Badge]) -> String {
    let mut text = strat_kind_name(badge.kind).to_string();
    if badge.trades > 1 {
        text = format!("{}×{text}", badge.trades);
    }
    let of_kind = beside.iter().filter(|other| other.kind == badge.kind);
    if of_kind.count() > 1 {
        let side = crate::panels::common::side_word(badge.is_short);
        text = format!("{text} {side}");
    }
    text
}

/// The kinds a filter is set to, in the room of one: the first and how many more.
fn kinds_text(kinds: &BTreeSet<u8>) -> Option<String> {
    let name = strat_kind_name(*kinds.first()?);
    Some(match kinds.len() {
        1 => name.to_string(),
        n => format!("{name} +{}", n - 1),
    })
}

/// How wide [`badge_el`] comes out with this text: the Xs tier of `MoonBadge`, its text at the UI's
/// zoom between two paddings.
pub(super) fn badge_width(text: &str, cx: &App) -> f32 {
    let text = design::ui_text_width_zoomed(cx, text, 11.0, 500.0, true);
    (text + design::ui_value(cx, 2.0 * 4.0) + 2.0).ceil()
}

/// The badge of a strategy kind, with how many of its trades it stands for; pale for a kind that is
/// not the selected strategies'.
pub(super) fn badge_el(
    badges: &BadgesConfig,
    kind: u8,
    is_short: bool,
    trades: usize,
    bright: bool,
    cx: &App,
) -> AnyElement {
    let is_light = MoonPalette::active(cx).is_light();
    let color = design::rgb_to_u32(badges.color(kind, is_light));
    let mut badge = MoonBadge::new(badge_text(badges, kind, is_short, trades))
        .size(moon_ui::MoonSize::Xs.into())
        .variant(MoonBadgeVariant::Soft)
        .bg_color(color)
        .text_color(color)
        .mono(true);
    if let Some(outline) = badges.outline_color(kind, is_short, is_light) {
        badge = badge
            .border_color(design::rgb_to_u32(outline))
            .border_alpha(0.9);
    }
    div()
        .flex_none()
        .when(!bright, |el| el.opacity(0.45))
        .child(covers::covered_if(
            covers::active()
                && badges.code(kind, is_short) != BadgesConfig::default().code(kind, is_short),
            badge,
        ))
        .into_any_element()
}

impl AnalyticsView {
    /// The card under the strategy list.
    pub(in crate::analytics::tuner) fn tapes_card(
        &mut self,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.watch_engine(cx);
        let mode = StratMode::Backtest;
        if self.bottom_collapsed(mode) {
            let title = t!("analytics.backtest.title").to_string();
            return self.folded_bottom(mode, title, p, cx);
        }
        let focus = self.tapes_focus(cx);
        let column = self.sets_in_column(cx);
        let sets = column.then(|| self.sets_column(p, window, cx));
        // Unfolded they stand over the list, with what is told of them.
        let is_managing = self.is_managing();
        let toolbar = self.tapes_toolbar(!column && !is_managing, p, window, cx);
        let taken = if column { self.sets_width(cx) } else { px(0.0) };
        let width = self.tapes_width(cx) - taken;
        let body = self.tapes_rows(width, p, cx);
        let header = self.tapes_header(width, p, cx);
        let said = match column || is_managing {
            true => None,
            false => self.sets_said(p, cx),
        };
        let list = v_flex()
            .id("an-tapes-card")
            .debug_selector(|| "an-tapes-card".to_string())
            .track_focus(&focus)
            .on_key_down(
                cx.listener(|this, ev: &KeyDownEvent, window, cx| this.tapes_key(ev, window, cx)),
            )
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .rounded(design::ui_px(cx, 8.0))
            .bg(moon(p.panel))
            .border_1()
            .border_color(moon(p.border))
            .when(design::is_facet(cx), |el| {
                design::facet_surface(el, moon_ui::MoonFacetKind::Card, cx)
            })
            .overflow_hidden()
            .child(toolbar)
            .child(header)
            .child(div().w_full().flex_1().min_h_0().child(body))
            .children(said)
            .children(self.files_line(p, cx))
            .child(self.tapes_footer(p, cx));
        h_flex()
            .w_full()
            .flex_1()
            // The list is what is worked with; the chart under it shows one row of it.
            .map(|mut el| {
                el.style().flex_grow = Some(1.5);
                el
            })
            .min_h_0()
            .items_start()
            .gap(design::ui_px(cx, 8.0))
            .children(sets)
            .child(list)
            .into_any_element()
    }

    /// The title with the filters.
    ///
    /// Args:
    ///     sets: Whether the sets stand here, having no place of their own.
    fn tapes_toolbar(
        &mut self,
        sets: bool,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let coin = self.tapes_coin_input(window, cx);
        let sets = sets.then(|| self.sets_menu(window, cx));
        let state = &self.ticks[TicksAxis::Backtest];
        let reading = !state.tapes.settled();
        // The store answers nobody while it is rewritten, and a list takes as long.
        let rewriting = reading && is_rewriting();
        let said = reading.then(|| match rewriting {
            true => t!("backtest_manage.rewriting").to_string(),
            false => t!("analytics.backtest.reading").to_string(),
        });
        // A list that could not be read, or got no trades, is read again by the same button.
        let failed = matches!(state.tapes.listed, crate::load_state::LoadState::Failed(_))
            || state.tapes.unmarked.is_some();
        let behind = (state.report_behind || failed) && !reading;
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
                    .child(t!("analytics.backtest.title").to_string()),
            )
            .children(sets)
            .child(self.tapes_kind_menu(cx))
            .child(self.tapes_exchange_menu(cx))
            .child(
                div()
                    .flex_none()
                    .w(design::font_w_px(cx, 96.0))
                    .child(covers::covered_input(
                        &coin,
                        MoonInput::new("an-tapes-coin")
                            .state(&coin)
                            .placeholder(t!("analytics.col.coin").to_string())
                            .size(design::INPUT_SIZE),
                    )),
            )
            .child(self.save_file_button(p, cx))
            .children(self.fives_button(p, cx))
            .child(div().flex_1())
            .children(said.map(|text| {
                div()
                    .map(|el| match rewriting {
                        true => el.min_w_0(),
                        false => el.flex_none(),
                    })
                    .text_size(design::t_caption(cx))
                    .text_color(moon(p.text_muted))
                    .child(text)
            }))
            .children(behind.then(|| {
                MoonButton::new("an-tapes-refresh")
                    .variant(MoonButtonVariant::Soft)
                    .mono(false)
                    .label(t!("analytics.ticks.sum.refresh").to_string())
                    .tooltip(t!("analytics.backtest.refresh_tip").to_string())
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_tapes(cx)))
                    .render()
            }))
            .children((!self.is_managing()).then(|| self.bottom_caret(StratMode::Backtest, p, cx)))
            .into_any_element()
    }

    /// The box of the coin filter.
    fn tapes_coin_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<MoonInputState> {
        let axis = TicksAxis::Backtest;
        if let Some(state) = self.ticks[axis].inputs.get(COIN_INPUT) {
            return state.clone();
        }
        // A set names its own coins: the box begins with what the filter holds.
        let held = self.ticks[axis].tapes.filter().coin.clone();
        let state = cx.new(|cx| MoonInputState::new(window, cx).default_value(held));
        cx.subscribe(&state, move |this, state, ev: &MoonInputEvent, cx| {
            if matches!(ev, MoonInputEvent::Change) {
                let typed = state.read(cx).value().to_string();
                let tapes = &mut this.ticks[axis].tapes;
                if tapes.filter().coin != typed {
                    tapes.set_filter(|filter| filter.coin = typed);
                    cx.notify();
                }
            }
        })
        .detach();
        self.ticks[axis]
            .inputs
            .insert(COIN_INPUT.to_string(), state.clone());
        state
    }

    /// Which kinds of strategy fired on the tape.
    fn tapes_kind_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let current = &tapes.filter().kinds;
        let any = t!("analytics.backtest.kind_any").to_string();
        let label = kinds_text(current).unwrap_or_else(|| any.clone());
        let view = cx.entity();
        let item = |key: String, text: String, kind: Option<u8>| {
            let view = view.clone();
            MoonMenuItem::with_key(key, text)
                .checked(kind.map_or(current.is_empty(), |kind| current.contains(&kind)))
                .on_click(move |_, _, app| {
                    view.update(app, |this, cx| {
                        let tapes = &mut this.ticks[TicksAxis::Backtest].tapes;
                        tapes.set_filter(|filter| match kind {
                            None => filter.kinds.clear(),
                            Some(kind) if !filter.kinds.remove(&kind) => {
                                filter.kinds.insert(kind);
                            }
                            Some(_) => {}
                        });
                        cx.notify();
                    });
                })
        };
        let mut menu = MoonDropdown::new("an-tapes-kind")
            .label(label)
            .trigger_caret(true)
            .trigger_variant(MoonButtonVariant::Soft)
            .trigger_size(MoonButtonSize::density(cx))
            .fit_menu_width(150.0, 560.0)
            .close_on_select(false)
            .item(item("kind-any".into(), any, None));
        for &(kind, tapes) in &tapes.shown().kinds {
            let text = format!("{} · {tapes}", strat_kind_name(kind));
            menu = menu.item(item(format!("kind-{kind}"), text, Some(kind)));
        }
        menu
    }

    /// On whose tapes the strategies are run.
    fn tapes_exchange_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let (own, shown) = (tapes.own(), tapes.shown());
        let on = |exchange: &str| tapes.exchange_shown(exchange, &own);
        let picked: Vec<&str> = (shown.exchanges.iter())
            .map(|(exchange, _)| &**exchange)
            .filter(|exchange| on(exchange))
            .collect();
        let mut private = false;
        let mut named = |of: &[&str]| match of {
            [one] => {
                private = private_exchange(one);
                exchange_label(one)
            }
            many => t!("analytics.backtest.exchange_many", n = many.len()).to_string(),
        };
        let label = match picked.as_slice() {
            // A period without a tape has no exchange to pick.
            [] if shown.exchanges.is_empty() => t!("analytics.backtest.col.exchange").to_string(),
            [] => {
                // Those that are meant have no tape.
                let meant = tapes.picked(&own).unwrap_or(&own);
                match meant.iter().map(|of| &**of).collect::<Vec<_>>().as_slice() {
                    [] => t!("analytics.backtest.exchange_none").to_string(),
                    meant => named(meant),
                }
            }
            picked => named(picked),
        };
        let view = cx.entity();
        let mut menu = MoonDropdown::new("an-tapes-exchange")
            .label(label)
            .trigger_caret(true)
            .trigger_variant(MoonButtonVariant::Soft)
            .trigger_size(MoonButtonSize::density(cx))
            .fit_menu_width(180.0, 560.0)
            .close_on_select(false);
        for (exchange, tapes) in &shown.exchanges {
            let (view, key) = (view.clone(), exchange.clone());
            let text = format!("{} · {tapes}", exchange_label(exchange));
            menu = menu.item(
                MoonMenuItem::with_key(format!("ex-{exchange}"), text)
                    .checked(on(exchange))
                    .on_click(move |_, _, app| {
                        view.update(app, |this, cx| {
                            this.ticks[TicksAxis::Backtest].tapes.toggle_exchange(&key);
                            this.persist_axis_settings(TicksAxis::Backtest, cx);
                            cx.notify();
                        });
                    }),
            );
        }
        covers::covered_if(private, menu)
    }

    /// The headings, with the box that checks every coin the filters leave.
    fn tapes_header(&self, width: Pixels, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let scale = design::font_scale(cx);
        let shown = tapes.shown();
        let held = tapes.data().map_or(0, |listed| {
            shown
                .order
                .iter()
                .filter(|&&at| !listed.is_gone(at))
                .count()
        });
        let all = held > 0 && shown.played.len() == held;
        let sort = tapes.tree.sort().clone();
        let heading = |col: &'static DealCol| {
            let arrow = sort_arrow_of(&sort, col.key);
            let tip = format!("analytics.backtest.col_tip.{}", col.key);
            deal_cell(col, scale)
                .id(SharedString::from(format!("an-tapes-hdr-{}", col.key)))
                .cursor_pointer()
                .text_color(moon(if arrow.is_empty() {
                    p.text_soft
                } else {
                    p.amber
                }))
                .tooltip(crate::panels::common::text_tooltip(
                    t!(tip.as_str()).to_string(),
                ))
                .map(|el| {
                    let text = format!("{}{arrow}", t!(col.label));
                    let side = match col.key {
                        SORT_NOW => Some(Side::Now),
                        SORT_V1 => Some(Side::V1),
                        _ => None,
                    };
                    match side {
                        None => el.child(text),
                        Some(side) => el.child(
                            h_flex()
                                .w_full()
                                .justify_end()
                                .items_center()
                                .gap(design::ui_px(cx, 4.0))
                                .child(side.mark(p, cx))
                                .child(text),
                        ),
                    }
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.ticks[TicksAxis::Backtest].tapes.sort_by(col.key);
                    cx.notify();
                }))
        };
        h_flex()
            .w_full()
            .flex_none()
            .h(design::fit_h_px(cx, 22.0, 12.0, 5.0))
            .px(design::ui_px(cx, DEAL_ROW_PAD_X))
            .gap(design::ui_px(cx, DEAL_ROW_GAP))
            .items_center()
            .text_size(design::t_caption(cx))
            .font_family(design::ui_font())
            .when(!design::is_facet(cx), |el| el.bg(moon(p.table_head)))
            .child(div().flex_none().w(design::font_w_px(cx, CARET_W)))
            .child(
                MoonCheckbox::new("an-tapes-all")
                    .checked(all)
                    .indeterminate(!all && !shown.played.is_empty())
                    .disabled(shown.order.is_empty())
                    .on_change({
                        let view = cx.entity();
                        move |on: &bool, _, app| {
                            let on = *on;
                            view.update(app, |this, cx| {
                                let tapes = &mut this.ticks[TicksAxis::Backtest].tapes;
                                let shown = tapes.shown();
                                if let Some(listed) = tapes.data().cloned() {
                                    let coins: Vec<_> = (shown.order.iter())
                                        .map(|&at| super::tree::coin_of(&listed.keys[at]))
                                        .collect();
                                    tapes.check_coins(coins.iter(), on);
                                }
                                cx.notify();
                            });
                        }
                    }),
            )
            .children(cols(width, self.tapes_tell(), cx).map(heading))
            .into_any_element()
    }

    /// How much is played, what keeps the rows from being whole, and what is hidden of them.
    fn tapes_footer(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let shown = tapes.shown();
        let away = tapes
            .plays
            .iter()
            .filter(|play| play.exchange.is_none())
            .count();
        let mut notes = Vec::new();
        if away > 0 {
            notes.push(t!("analytics.backtest.core_away", n = away).to_string());
        }
        if tapes.unmarked.is_some() {
            notes.push(t!("analytics.backtest.unmarked").to_string());
        }
        h_flex()
            .w_full()
            .flex_none()
            .flex_wrap()
            .px(design::ui_px(cx, DEAL_ROW_PAD_X))
            .py(design::ui_px(cx, 5.0))
            .gap(design::ui_px(cx, 10.0))
            .items_center()
            .border_t_1()
            .border_color(moon(p.border))
            .when(design::is_facet(cx), |el| {
                design::facet_top_rule(el, design::facet_ink(p, design::FACET_PANEL_RULE))
            })
            .when(!design::is_facet(cx), |el| el.bg(moon(p.table_head)))
            .font_family(design::ui_font())
            .text_size(design::t_caption(cx))
            .text_color(moon(p.text_muted))
            .child(
                t!(
                    "analytics.backtest.played",
                    n = shown.coins_played,
                    m = shown.coins,
                    tapes = shown.played.len()
                )
                .to_string(),
            )
            .children(
                notes
                    .into_iter()
                    .map(|note| div().min_w_0().text_color(moon(p.amber)).child(note)),
            )
            .child(div().flex_1())
            .children((shown.coins_idle > 0).then(|| {
                let shows = tapes.tree.shows_idle();
                let key = if shows {
                    "analytics.backtest.idle_shown"
                } else {
                    "analytics.backtest.idle_hidden"
                };
                let act = if shows {
                    t!("analytics.backtest.idle_hide")
                } else {
                    t!("analytics.backtest.idle_show")
                };
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap(design::ui_px(cx, 6.0))
                    .child(t!(key, n = shown.coins_idle).to_string())
                    .child(
                        MoonButton::new("an-tapes-idle")
                            .variant(MoonButtonVariant::Soft)
                            .mono(false)
                            .label(act.to_string())
                            .tooltip(t!("analytics.backtest.idle_tip").to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let tapes = &mut this.ticks[TicksAxis::Backtest].tapes;
                                tapes.set_idle_shown(!shows);
                                cx.notify();
                            }))
                            .render(),
                    )
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
