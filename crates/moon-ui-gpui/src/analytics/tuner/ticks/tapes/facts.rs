//! What is to be known of the figures over the tapes: how much of them there is in the card's head,
//! and behind the «?» beside it every fact on a line of its own. The «?» is lit while one of them
//! takes something away from the figures.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_backtest::tuner::{Note, Remark};
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonPalette, MoonPopover, MoonPopoverPlacement, MoonSize,
    h_flex, v_flex,
};
use rust_i18n::t;

use super::super::axis::TicksAxis;
use super::inks::dot;
use super::state::TrustState;
use super::trust::Moved;
use super::words;
use crate::analytics::AnalyticsView;
use crate::design::{self, moon};

/// The width of the popover, font-scaled px, and the most it takes of the window's height.
const FACTS_W: f32 = 320.0;
const FACTS_SHARE: f32 = 0.6;

/// How many fields that differ are named.
const NAMED_FIELDS: usize = 10;

/// The longest value that is shown: of two long lists the beginnings are the same.
const VALUE_CHARS: usize = 16;

/// One fact.
struct Fact {
    text: String,
    /// Whether it takes something away from the figures.
    warns: bool,
    /// What it lists: a name and what is said of it.
    list: Vec<(String, String)>,
}

impl Fact {
    fn plain(text: String) -> Self {
        Self {
            text,
            warns: false,
            list: Vec::new(),
        }
    }

    fn warning(text: String) -> Self {
        Self {
            warns: true,
            ..Self::plain(text)
        }
    }
}

/// Words of the head as a line of their own.
fn sentence(words: &str) -> String {
    let mut chars = words.chars();
    let first = chars.next().map(|first| first.to_uppercase().to_string());
    first.unwrap_or_default() + chars.as_str()
}

/// A field that differs, as it was and as it is.
fn moved_text(field: &Moved) -> String {
    let is_long = |value: &str| value.chars().count() > VALUE_CHARS;
    if is_long(&field.was) || is_long(&field.now) {
        return t!("backtest_facts.changed").to_string();
    }
    let shown = |value: &str| if value.is_empty() { "—" } else { value }.to_string();
    format!("{} → {}", shown(&field.was), shown(&field.now))
}

impl AnalyticsView {
    /// How much there is of the figures, for the head of the card; `None` before a count.
    pub(super) fn facts_line(&self) -> Option<String> {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let seen = tapes.counted.as_ref()?.seen;
        let mut said = Vec::new();
        // Of a count under way a part of the tapes is no surprise.
        if seen.done < seen.of && !tapes.is_counting() {
            let stopped = t!("analytics.backtest.kpi.stopped", n = seen.done, m = seen.of);
            said.push(stopped.to_string());
        }
        let entered = t!(
            "analytics.backtest.kpi.entered",
            n = seen.entered,
            m = seen.done
        );
        said.push(entered.to_string());
        if let TrustState::Known(_, trust) = tapes.trust
            && trust.judged > 0
        {
            let repeated = t!(
                "backtest_facts.repeated",
                n = trust.entries,
                m = trust.judged
            );
            said.push(repeated.to_string());
        }
        Some(said.join(" · "))
    }

    /// Everything there is to know of the figures, the line of the head first: there it may be cut
    /// short.
    fn facts(&self, cx: &Context<Self>) -> Vec<Fact> {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let mut out = Vec::new();
        let counted = tapes.counted.as_ref();
        if let Some(seen) = counted.map(|counted| counted.seen) {
            if seen.done < seen.of && !tapes.is_counting() {
                let text = t!("analytics.backtest.kpi.stopped", n = seen.done, m = seen.of);
                out.push(Fact::warning(sentence(&text)));
            }
            let text = t!(
                "analytics.backtest.kpi.entered",
                n = seen.entered,
                m = seen.done
            );
            out.push(Fact::plain(sentence(&text)));
        }
        if let Some(unlisted) = counted.map(|counted| counted.seen.unlisted)
            && unlisted > 0
        {
            let text = t!("analytics.backtest.kpi.unlisted", n = unlisted);
            out.push(Fact::plain(text.to_string()));
        }
        match tapes.trust {
            TrustState::None => {}
            TrustState::Running => out.push(Fact::plain(
                t!("analytics.backtest.trust.running").to_string(),
            )),
            TrustState::Known(_, trust) => {
                let text = if trust.judged == 0 {
                    t!("analytics.backtest.trust.none")
                } else {
                    t!(
                        "analytics.backtest.trust.line",
                        n = trust.judged,
                        entries = trust.entries,
                        exits = trust.exits
                    )
                };
                out.push(Fact::plain(text.to_string()));
                if trust.refused > 0 {
                    let text = t!("analytics.backtest.trust.refused", n = trust.refused);
                    out.push(Fact::plain(text.to_string()));
                }
                out.extend(self.other_settings(cx));
            }
        }
        // Under way it is not said yet: tapes let go in the middle are counted over by themselves.
        out.extend(
            counted
                .filter(|_| !tapes.is_counting())
                .and_then(|counted| {
                    let v1 = counted.v1.as_ref().and_then(|column| column.why.as_ref());
                    let why = words::refusal(counted.now.why.as_ref().or(v1)?);
                    let n = counted.seen.refused;
                    let text = t!("analytics.backtest.kpi.why_refused", n = n, why = why);
                    Some(Fact::warning(text.to_string()))
                }),
        );
        out.extend(self.fives_note().map(Fact::warning));
        // What every tape's run went without.
        let remarks = counted.map_or(&[][..], |counted| &counted.remarks);
        // Of a new coin there is no more to be had.
        let by_listing = self.is_short_by_listing();
        let is_plain =
            |of: &&Remark| by_listing && matches!(of, Remark::Run(Note::ShortHistory { .. }));
        let (plain, lacking): (Vec<_>, Vec<_>) = remarks.iter().partition(is_plain);
        out.extend(words::remarks(lacking).into_iter().map(Fact::warning));
        out.extend(words::remarks(plain).into_iter().map(Fact::plain));
        let standing = t!("analytics.backtest.kpi.not_income");
        out.push(Fact::plain(standing.to_string()));
        if tapes.plays.len() > 1 {
            let several = t!("analytics.backtest.kpi.several");
            out.push(Fact::plain(several.to_string()));
        }
        out
    }

    /// That the real trades were made with other settings than the figures are of.
    fn other_settings(&self, cx: &Context<Self>) -> Option<Fact> {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let moved = &tapes.was.moved;
        let several = tapes.plays.len() > 1;
        let mut list: Vec<(String, String)> = Vec::new();
        for (of, fields) in moved {
            let whose = several.then(|| self.strategy_name(of.0, of.1, cx));
            for field in fields.iter().take(NAMED_FIELDS - list.len()) {
                let name = match &whose {
                    Some(whose) => format!("{whose} · {}", field.key),
                    None => field.key.clone(),
                };
                list.push((name, moved_text(field)));
            }
        }
        let all: usize = moved.iter().map(|(_, fields)| fields.len()).sum();
        if all > list.len() {
            let more = t!("backtest_facts.more", n = all - list.len());
            list.push((more.to_string(), String::new()));
        }
        (all > 0).then(|| Fact {
            list,
            ..Fact::warning(t!("backtest_facts.other").to_string())
        })
    }

    /// The «?» with what is behind it.
    pub(super) fn facts_button(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let is_open = self.ticks[TicksAxis::Backtest].tapes.facts_open;
        let facts = self.facts(cx);
        let warning = facts.iter().find(|fact| fact.warns);
        let tip = match warning {
            Some(fact) => fact.text.trim_end_matches([':', '：']).to_string(),
            None => t!("backtest_facts.about").to_string(),
        };
        let page = cx.entity();
        let button = MoonButton::new("an-tapes-facts")
            .label("?")
            .size(MoonSize::Xs)
            .variant(if warning.is_some() {
                MoonButtonVariant::Amber
            } else {
                MoonButtonVariant::Ghost
            })
            .tooltip(tip)
            .render();
        let popover = MoonPopover::new("an-tapes-facts-popover")
            .placement(MoonPopoverPlacement::BottomEnd)
            .content_width_font(FACTS_W)
            .close_on_content_click(false)
            .open(is_open)
            .on_open_change(move |open, _, app| {
                page.update(app, |this, cx| {
                    this.ticks[TicksAxis::Backtest].tapes.facts_open = open;
                    cx.notify();
                });
            })
            .trigger(button);
        // The popover takes its content whether it is open or not.
        if is_open {
            popover.content(FactsBody { facts, p }).into_any_element()
        } else {
            popover.into_any_element()
        }
    }
}

/// The facts as the popover shows them.
#[derive(IntoElement)]
struct FactsBody {
    facts: Vec<Fact>,
    p: MoonPalette,
}

impl RenderOnce for FactsBody {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = self.p;
        let row = |fact: Fact| {
            let ink = if fact.warns { p.amber } else { p.text_muted };
            let list = fact.list.into_iter().map(|(name, said)| {
                h_flex()
                    .w_full()
                    .justify_between()
                    .gap(design::ui_px(cx, 8.0))
                    .font_family(design::mono())
                    .text_color(moon(p.text_soft))
                    .child(div().min_w_0().truncate().child(name))
                    .child(div().flex_none().child(said))
            });
            h_flex()
                .w_full()
                .items_start()
                .gap(design::ui_px(cx, 6.0))
                .child(div().pt(design::ui_px(cx, 4.0)).child(dot(ink, cx)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(design::ui_px(cx, 2.0))
                        .when(fact.warns, |el| el.text_color(moon(p.text)))
                        .child(fact.text)
                        .children(list),
                )
        };
        let body = v_flex()
            .id("an-tapes-facts-body")
            .w_full()
            .max_h(window.viewport_size().height * FACTS_SHARE)
            .overflow_y_scroll()
            .gap(design::ui_px(cx, 6.0))
            // The head it hangs on keeps to one line.
            .whitespace_normal()
            .font_family(design::ui_font())
            .text_size(design::t_caption(cx))
            .text_color(moon(p.text_soft));
        (self.facts.into_iter()).fold(body, |body, fact| body.child(row(fact)))
    }
}
