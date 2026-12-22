//! The news of one coin, as a chart and the Screener show them: which items they are, the colours
//! their tags are marked with, and the card an item is read on.
//!
//! WHICH items is `moon_core::feed::news_marks`, shared with the panel's own tag filter; here they get
//! the user's palette. COLOUR: every DISTINCT colour among an item's VISIBLE tags is a colour of its
//! mark — a wedge of the gem on a chart, a dot on the card. A tag unticked in the News panel gives none.

use gpui::*;
use moon_chart::news_marks::NewsMark;
use moon_core::config::Language;
use moon_core::feed::{NewsItem, news_marks};
use moon_core::util::now_unix_ms_i64;
use moon_ui::{MoonPalette, h_flex, v_flex};
use rust_i18n::t;

use super::{news_badge, tag_color, tag_palette_sig};
use crate::{Backend, design};

/// Longest body the card renders. News bodies are service-controlled and unbounded; beyond this the
/// card is a wall of text nobody reads and GPUI shapes glyphs that the slot then clips away.
const CARD_BODY_CHARS: usize = 320;

/// Moves when any coin's news, the tag filter or a tag's colour does. While it stands, [`coin_news`]
/// answers the same, so nothing has to be collected to know that nothing changed.
pub(crate) fn coin_news_sig(b: &Backend, p: MoonPalette) -> u64 {
    news_marks::signature(b.session.store(), &b.news_tag_settings)
        // Tag colours are resolved into the marks, so a theme switch rebuilds them.
        .wrapping_add(tag_palette_sig(p))
}

/// The news of `market`'s coin with their marks, oldest first.
pub(crate) fn coin_news(b: &Backend, market: &str, p: MoonPalette) -> Vec<(NewsItem, NewsMark)> {
    let settings = &b.news_tag_settings;
    news_marks::collect(b.session.store(), market, settings, now_unix_ms_i64())
        .into_iter()
        .map(|(item, time_ms)| {
            let colors = item.tags.iter().filter_map(|tag| {
                (!settings.is_hidden(&tag.to_lowercase()))
                    .then(|| tag_color(tag, settings, p))
                    .flatten()
            });
            let mark = NewsMark::new(time_ms, colors);
            (item, mark)
        })
        .collect()
}

/// Clamp a body to [`CARD_BODY_CHARS`] on a CHARACTER boundary (news is UTF-8 from a live service).
/// Borrows when it fits, which is the usual case.
fn clamp_body(text: &str) -> std::borrow::Cow<'_, str> {
    match text.char_indices().nth(CARD_BODY_CHARS) {
        Some((cut, _)) => std::borrow::Cow::Owned(format!("{}…", &text[..cut])),
        None => std::borrow::Cow::Borrowed(text),
    }
}

/// How much later than publication the mark sits, in ms, or `None` when there is nothing to say.
///
/// The mark is drawn at delivery — when the news became actionable — while the item keeps its
/// publication stamp. The difference is the delivery delay, the same figure the copied text puts in
/// brackets. Saturating: these stamps are service-controlled.
fn delivery_lag_ms(item: &NewsItem, mark_time_ms: i64) -> Option<i64> {
    let published = (item.time_ms > 0).then_some(item.time_ms)?;
    let lag = mark_time_ms.saturating_sub(published);
    (lag > 0).then_some(lag)
}

/// One news item inside the card: the clock, its tag-colour dots and source, then the body.
pub(crate) fn news_row(
    item: &NewsItem,
    mark: &NewsMark,
    now_ms: i64,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    // The chart's own axis formatter, so the card and the axis under it cannot disagree about where
    // the gem sits — and it adds the date when the mark is not from today.
    let clock = crate::chartdx::axes::format_clock_dated(mark.time_ms as f64, true, now_ms as f64);
    let mut head = h_flex()
        .w_full()
        .items_center()
        .gap(design::ui_px(cx, 5.0))
        .child(
            div()
                .flex_none()
                .text_size(design::t_caption(cx))
                .text_color(rgb(p.text_muted))
                .font_family(design::mono())
                .child(clock),
        );
    // The gem sits at DELIVERY; this says how much later than publication that was, so the gap
    // between the move and the mark has a number on it. Absent when the item carries no
    // publication stamp of its own, or when the two coincide.
    if let Some(lag) = delivery_lag_ms(item, mark.time_ms) {
        head = head.child(
            div()
                .flex_none()
                .text_size(design::t_caption(cx))
                .text_color(rgb(p.amber))
                .font_family(design::mono())
                .child(format!("+{lag} {}", t!("news.lat.unit"))),
        );
    }
    // The same colours the gem is cut into, so the card explains what a coloured mark meant.
    for &color in mark.colors() {
        head = head.child(design::status_dot(color, cx));
    }
    if !item.source.is_empty() {
        head = head.child(news_badge(item.source.to_uppercase(), p.text_muted));
    }
    let lang = Language::from_code(&rust_i18n::locale()).unwrap_or(Language::En);
    v_flex()
        .w_full()
        .gap(design::ui_px(cx, 3.0))
        .child(head)
        .child(
            div()
                .w_full()
                .text_size(design::t_body(cx))
                .text_color(rgb(p.text))
                .child(clamp_body(item.body(lang)).into_owned()),
        )
        .into_any_element()
}
