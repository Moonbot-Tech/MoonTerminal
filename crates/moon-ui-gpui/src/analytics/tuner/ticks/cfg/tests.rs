//! The settings popovers' rows in every language, at the display scales users run.
//!
//! Explicit imports, never `use super::*`: the parent re-exports `gpui::*`, whose own `test`
//! shadows the built-in attribute.

use gpui::{Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, Window, div};
use moon_core::config::Language;
use moon_ui::{MoonPalette, v_flex};
use rust_i18n::t;

use super::{FIELD_W, MODEL_FIELDS, POPUP_W, SEED_W, popup_row};
use crate::design;
use crate::test_scale::{DISPLAY_SCALES, bounds_of, draw_at};

/// The search settings' captions, by locale key; the model's come from [`MODEL_FIELDS`].
const SEARCH_CAPTIONS: [&str; 11] = [
    "analytics.tuner.min_trades",
    "analytics.ticks.cfg_passes",
    "analytics.ticks.cfg_gate",
    "analytics.ticks.cfg_steps",
    "analytics.ticks.cfg_dd_worse",
    "analytics.ticks.cfg_wr_worse",
    "analytics.ticks.cfg_method",
    "analytics.tuner.train_share",
    "analytics.tuner.seed",
    "analytics.tuner.seed_last",
    "analytics.ticks.tail_min",
];

/// Every caption either popover draws, in the current language.
fn captions() -> Vec<String> {
    SEARCH_CAPTIONS
        .into_iter()
        .chain(MODEL_FIELDS.iter().map(|field| field.label))
        .map(|key| t!(key).to_string())
        .collect()
}

/// The popover's column with one production row per caption and a stand-in for each input box.
struct Rows;

impl Render for Rows {
    /// Stack the rows as `popup_frame` does, over one line of reference text.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        v_flex()
            .debug_selector(|| "popup".into())
            .w(design::font_w_px(cx, POPUP_W))
            .gap(design::ui_px(cx, 6.0))
            .text_size(design::t_caption(cx))
            .font_family(design::ui_font())
            .child(div().debug_selector(|| "one-line".into()).child("X"))
            .children(captions().into_iter().enumerate().map(|(i, caption)| {
                let seed = caption == t!("analytics.tuner.seed");
                let width = if seed { SEED_W } else { FIELD_W };
                let field = div()
                    .debug_selector(move || format!("field-{i}"))
                    .w(design::font_w_px(cx, width))
                    .h(design::ui_px(cx, 24.0))
                    .flex_none();
                popup_row(caption, None, field.into_any_element(), p, cx)
            }))
    }
}

/// A caption cut with an ellipsis loses the value's unit, which many of them end in. Every caption
/// is as tall as all of its text needs, breaks only between words and stays beside its field.
#[gpui::test]
fn popup_captions_are_whole_in_every_language(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    for language in Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        for scale in DISPLAY_SCALES {
            let mut visual = draw_at(cx, (600.0, 2400.0), scale, Rows);
            let popup = bounds_of(&mut visual, "popup".into());
            let line = f32::from(bounds_of(&mut visual, "one-line".into()).size.height);
            let mut above = popup.origin.y;
            for (i, caption) in captions().into_iter().enumerate() {
                let at = format!("{} x{scale} {caption}", language.code());
                let label = bounds_of(&mut visual, format!("tun-cfg-lbl-{caption}"));
                let field = bounds_of(&mut visual, format!("field-{i}"));
                let room = f32::from(label.size.width);
                let (natural, word) = visual.update(|_, cx| {
                    let width = |text: &str| design::ui_caption_text_width(cx, text, 400.0);
                    let word = design::unbreakable_units(&caption).map(width);
                    (width(&caption), word.fold(0.0_f32, f32::max))
                });
                assert!(
                    word + 1.0 <= room,
                    "a word is broken: {word} > {room} ({at})"
                );
                let lines = (natural / room).ceil();
                assert!(
                    f32::from(label.size.height) + 0.5 * lines >= lines * line,
                    "the caption is cut: {label:?} for {lines} lines ({at})"
                );
                assert!(
                    label.right() <= field.origin.x,
                    "drawn over its field ({at})"
                );
                assert!(
                    field.right() <= popup.right(),
                    "the field left the popup ({at})"
                );
                assert!(label.origin.y >= above, "drawn over the row above ({at})");
                above = label.bottom().max(field.bottom());
            }
            visual.update(|window, _| window.remove_window());
        }
    }
}
