//! Shared library captions use actual glyph widths and keep unbroken user names intact.

use crate::design;
use gpui::*;
use moon_ui::v_flex;

/// Fit the longest complete prefix using shaped text. Prefer spaces when there is one,
/// but never drop a character in a long symbol or a custom name.
pub(crate) fn lines(mut text: &str, width: f32, cx: &App) -> Vec<SharedString> {
    let fits = |s: &str| design::ui_caption_text_width(cx, s, 500.).ceil() <= width;
    let mut result = Vec::new();
    while !text.is_empty() {
        if fits(text) {
            result.push(text.to_owned().into());
            break;
        }
        let ends = text
            .char_indices()
            .map(|(i, c)| i + c.len_utf8())
            .collect::<Vec<_>>();
        let count = ends.partition_point(|&end| text.get(..end).is_some_and(fits));
        let Some(&end) = ends.get(count.saturating_sub(1)) else {
            break;
        };
        let Some(head) = text.get(..end) else { break };
        let cut = head
            .rmatch_indices(char::is_whitespace)
            .map(|(i, space)| i + space.len())
            .find(|&at| at > end / 2)
            .unwrap_or(end);
        let Some((line, rest)) = text.split_at_checked(cut) else {
            break;
        };
        result.push(line.to_owned().into());
        text = rest;
    }
    result
}

/// Width and zoom are independent. Changing either may change the line breaks.
#[derive(PartialEq)]
struct Key {
    text: String,
    width: f32,
    font: SharedString,
    size: Pixels,
    zoom: f32,
    scale: f32,
}

/// A rendered card owns its line breaks only for as long as that card stays in the picker.
#[derive(IntoElement)]
pub(crate) struct Caption {
    pub id: SharedString,
    pub text: String,
    pub width: f32,
    pub ink: u32,
}

impl RenderOnce for Caption {
    /// Pointer movement is a repaint, not a reason to measure the whole library again.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let font = design::ui_font();
        let size = design::t_caption(cx);
        let key = Key {
            text: self.text,
            width: self.width,
            font: font.clone(),
            size,
            zoom: window.content_zoom(),
            scale: window.scale_factor(),
        };
        let cached =
            window.use_keyed_state(self.id.clone(), cx, |_, _| None::<(Key, Vec<SharedString>)>);
        if cached.read(cx).as_ref().is_none_or(|(old, _)| old != &key) {
            let rows = lines(&key.text, key.width.max(1.), cx);
            cached.update(cx, |item, _| *item = Some((key, rows)));
        }
        let rows = cached.read(cx).iter().flat_map(|(_, rows)| rows);
        v_flex()
            .w_full()
            .flex_none()
            .items_center()
            .font_family(font)
            .text_color(rgb(self.ink))
            .text_size(size)
            .line_height(size + px(3.))
            .font_weight(FontWeight::MEDIUM)
            .children(rows.enumerate().map(|(i, line)| {
                let id = self.id.clone();
                div()
                    .whitespace_nowrap()
                    .flex_none()
                    .debug_selector(move || format!("{id}-{i}"))
                    .child(line.clone())
            }))
    }
}
