//! What the card of an auto line says, wherever the line is drawn: the chart ([`super::menu`]) and a
//! cell of the Screener's Levels tab (`crate::screener::level`). Each places it by its own pointer.

use gpui::*;
use moon_chart::auto_figures::LineTag;
use moon_chart::auto_figures::events::EventSet;
use moon_core::config::auto_figures::TfId;
use moon_ui::{MoonPalette, MoonSurface, MoonSurfaceVariant, h_flex, v_flex};
use rust_i18n::t;

use crate::chartdx::auto_figures_sync::RowTitle;
use crate::chartdx::auto_figures_sync::caption::{
    age_text, events_text, has_anchor, line_title, tf_key,
};
use crate::design;

/// Card width in logical pixels, before the UI-scale slider: four short rows of name and value.
pub(crate) const CARD_W: f32 = 220.0;
/// Gap between the cursor and the card's nearest edge, on both axes.
pub(crate) const CARD_GAP: f32 = 12.0;
/// Gap kept between the card and the edge it is pushed against.
pub(crate) const CARD_EDGE_INSET: f32 = 6.0;

/// The line a card is about.
pub(crate) struct CardLine<'a> {
    pub(crate) title: &'a RowTitle,
    /// What the line is, where its detector draws several kinds.
    pub(crate) tag: Option<LineTag>,
    pub(crate) tf: TfId,
    pub(crate) touches: usize,
    /// What its age counts from, Unix ms: where the line is drawn from — a squeeze's level, not its
    /// sloped half.
    pub(crate) born_ms: f64,
    pub(crate) events: EventSet,
}

/// The card of `line` at `now_ms`: the line's name (its row's, and what the line is when its detector
/// says), then its timeframe, touch count, age and current event.
///
/// A row with nothing true to say is left out, as the caption leaves it out: no touch count for a line
/// nothing touched (a profile line, a round price), no age for one with no moment of birth (a round
/// price).
pub(crate) fn line_card(line: &CardLine<'_>, now_ms: f64, p: MoonPalette, cx: &App) -> AnyElement {
    let row = |name: std::borrow::Cow<'_, str>, value: String| {
        h_flex()
            .w_full()
            .justify_between()
            .gap(design::ui_px(cx, 8.0))
            .child(
                div()
                    .text_size(design::t_caption(cx))
                    .text_color(rgb(p.text_muted))
                    .child(name.to_string()),
            )
            .child(
                div()
                    .text_size(design::t_caption(cx))
                    .text_color(rgb(p.text))
                    .font_family(design::mono())
                    .child(value),
            )
    };
    let event = events_text(line.events);
    let event = if event.is_empty() {
        t!("auto_figures_chart.card.no_event").to_string()
    } else {
        event
    };
    let touches = (line.touches > 0).then(|| {
        row(
            t!("auto_figures_chart.card.touches"),
            line.touches.to_string(),
        )
    });
    let age = has_anchor(line.born_ms).then(|| {
        row(
            t!("auto_figures_chart.card.age"),
            age_text(now_ms - line.born_ms),
        )
    });
    let card = MoonSurface::new()
        .variant(MoonSurfaceVariant::Card)
        // Opaque over a busy chart: the Card variant's faint tint is unreadable against candles.
        .bg_color(p.card)
        .bg_alpha(1.0)
        .border_color(p.border_card)
        .child(
            v_flex()
                .w_full()
                .gap(design::ui_px(cx, 3.0))
                .p(design::ui_px(cx, 8.0))
                .child(
                    div()
                        .text_size(design::t_body(cx))
                        .text_color(rgb(p.text))
                        .child(line_title(line.title, line.tag)),
                )
                .child(row(
                    t!("auto_figures_chart.card.tf"),
                    t!(tf_key(line.tf)).to_string(),
                ))
                .children(touches)
                .children(age)
                .child(row(t!("auto_figures_chart.card.event"), event)),
        )
        .into_any_element();
    // The title can wrap or overhang the card, so refuse the layer while a private title is up.
    if matches!(line.title, RowTitle::Named(_)) {
        crate::problem_report::covers::guarded_layer(card)
    } else {
        card
    }
}
