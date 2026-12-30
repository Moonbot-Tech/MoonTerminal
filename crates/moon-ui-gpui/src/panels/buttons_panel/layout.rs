//! Pack whole faces in row order. A single line reserves More before its suffix would wrap.

#[cfg(test)]
mod tests;

use crate::chrome::lite::{LiteControl, LiteView};

use gpui::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, Pixels, ScrollHandle,
    SharedString, Size, StatefulInteractiveElement, Styled, Window, div, px, rgb,
};
use moon_core::config::presets::sections::bars::{BarId, PlaceId};
use moon_ui::{
    MoonButton, MoonPalette, MoonScrollAxis, MoonScrollbarVisibility, h_flex,
    moon_scrollbar_overlay_with_palette, v_flex,
};
use rust_i18n::t;

use crate::{
    chrome::controls::{self, Drawn, ObserveBounds},
    design,
};

/// Measurements belong to the same frame and window as the painter that produced the faces.
pub(super) struct Row {
    name: String,
    controls: Vec<Drawn>,
    scroll: ScrollHandle,
    palette: MoonPalette,
    /// Register each visible member. A temporary reveal can also point to a folded suffix.
    marks: Option<(LiteView, Vec<Option<LiteControl>>)>,
    edit: Option<(LiteView, Vec<PlaceId>)>,
}

/// A fixed flex slot keeps a narrow neighbour from squeezing shaped text inside a control.
struct Slot {
    width: Pixels,
    body: AnyElement,
}

impl Slot {
    /// Ask for the widest form that fits on a fresh line. Rounding down can clip the last glyph.
    fn form(control: &Drawn, available: Pixels, scale: f32) -> Option<(usize, Pixels)> {
        std::iter::once(control.width)
            .chain(control.folded.iter().map(|(width, _)| *width))
            .map(|width| design::whole_device_px(width, scale))
            .enumerate()
            .find(|(_, width)| *width <= available)
    }

    /// With no second line, first reserve the smallest form of every visible member.
    /// Then restore as many captions as will fit, without disturbing that order.
    fn single_line(
        controls: &[Drawn],
        available: Pixels,
        gap: Pixels,
        scale: f32,
        more: Pixels,
    ) -> Vec<(usize, Pixels)> {
        let minimum = |face: &Drawn| design::whole_device_px(face.minimum_width(), scale);
        let mut used = px(0.);
        let mut count = 0;
        let mut spare = px(0.);
        for (i, control) in controls.iter().enumerate() {
            used += minimum(control);
            if used > available {
                break;
            }
            let reserve = if i + 1 < controls.len() {
                more + gap
            } else {
                px(0.)
            };
            if used + reserve <= available {
                count = i + 1;
                spare = available - used - reserve;
            }
            used += gap;
        }
        controls
            .iter()
            .take(count)
            .map_while(|control| {
                let room = spare + minimum(control);
                let form = Self::form(control, room, scale)?;
                spare = room - form.1;
                Some(form)
            })
            .collect()
    }

    /// A face change retires a popup. Wrapping the same face keeps its key and moves its anchor.
    fn control(
        name: &str,
        index: usize,
        control: Drawn,
        (form, width): (usize, Pixels),
    ) -> Option<Self> {
        let body = h_flex()
            .id(SharedString::from(format!("{}:{form}", control.anchor.key)))
            .w(width)
            .h_full()
            .flex_none()
            .items_center()
            .debug_selector(|| format!("button-panel-{name}-{index}"))
            .child(control.mount_form(form)?)
            .into_any_element();
        Some(Self { width, body })
    }
}

impl Row {
    /// Keep window-local scroll state across resize, tab switches and data refreshes.
    pub(super) fn new(
        name: &str,
        controls: Vec<Drawn>,
        scroll: ScrollHandle,
        palette: MoonPalette,
        marks: Option<(LiteView, Vec<Option<LiteControl>>)>,
    ) -> Self {
        Self {
            name: name.into(),
            controls,
            scroll,
            palette,
            marks,
            edit: None,
        }
    }

    /// Keep a parallel id only for each face the owner actually admitted to this frame.
    pub(super) fn editing(mut self, edit: Option<(LiteView, Vec<PlaceId>)>) -> Self {
        self.edit = edit;
        self
    }

    /// Lay out against the actual slot, including the first frame after a divider moves.
    pub(super) fn fit(self, size: Size<Pixels>, window: &mut Window, cx: &mut App) -> AnyElement {
        let Self {
            name,
            controls,
            scroll,
            palette,
            marks,
            edit,
        } = self;
        let wrap = |body: AnyElement| {
            if let Some((view, _)) = &edit
                && let Some(editor) = &view.editor
            {
                return editor.lane(BarId::Panel(name.clone()), editor.scrollable(&scroll, body));
            }
            body
        };
        if controls.is_empty() {
            if let Some((view, _)) = &edit
                && !view.row(&BarId::Panel(name.clone())).is_empty()
            {
                return wrap(div().size_full().into_any_element());
            }
            return wrap(
                h_flex()
                    .size_full()
                    .justify_center()
                    .items_center()
                    .text_size(design::t_body(cx))
                    .text_color(rgb(palette.text_muted))
                    .whitespace_nowrap()
                    .debug_selector(|| "button-panel-empty".into())
                    .child(t!("dock.buttons.empty").to_string())
                    .into_any_element(),
            );
        }
        let narrow = size.width < design::ui_px(cx, 180.);
        let gap = design::ui_px(cx, if narrow { 6. } else { design::CHROME_GAP });
        let inset = design::ui_px(
            cx,
            if narrow {
                design::MOON_SCROLLBAR_OVERLAY_W
            } else {
                10.
            },
        );
        let available = (size.width - inset * 2.).max(px(0.));
        let height = design::fit_h_px(cx, 30., 13., 8.5);
        let scale = window.scale_factor();
        let more = design::ui_px(cx, 30.).min(available);
        let forms = (size.height < height * 2. + gap)
            .then(|| Slot::single_line(&controls, available, gap, scale, more));
        let mut slots = Vec::with_capacity(controls.len());
        let mut tail = Vec::new();
        for (index, control) in controls.into_iter().enumerate() {
            let form = match &forms {
                Some(forms) => forms.get(index).copied(),
                None => Slot::form(&control, available, scale),
            };
            if tail.is_empty()
                && let Some(form) = form
            {
                if let Some(mut slot) = Slot::control(&name, index, control, form) {
                    if let Some((view, ids)) = &edit
                        && let Some(id) = ids.get(index)
                    {
                        slot.body = view.editor_button(id.as_str(), slot.body);
                    }
                    slots.push(slot);
                }
            } else {
                tail.push((index, control));
            }
        }
        let mut marks = marks;
        if !tail.is_empty() {
            if let Some((view, targets)) = &mut marks {
                let folded = targets[slots.len()..]
                    .iter()
                    .flatten()
                    .copied()
                    .find(|&c| view.held(c) || view.flashing(c));
                targets.truncate(slots.len());
                targets.push(folded);
            }
            slots.push(overflow(
                &name,
                tail,
                (height, gap, more),
                window,
                cx,
                edit.as_ref(),
            ));
        }
        let line = || h_flex().flex_none().items_center().h(height).gap(gap);
        let mut current = line();
        let mut width = px(0.);
        let mut lines = Vec::new();
        for (index, slot) in slots.into_iter().enumerate() {
            if width > px(0.) && width + gap + slot.width > available {
                lines.push(current);
                current = line();
                width = px(0.);
            }
            if width > px(0.) {
                width += gap;
            }
            width += slot.width;
            let body = if let Some((view, targets)) = &marks
                && let Some(Some(control)) = targets.get(index)
            {
                view.mark(*control, slot.body, cx)
            } else {
                slot.body
            };
            current = current.child(body);
        }
        lines.push(current);
        let content = (height + gap) * lines.len() as f32 - gap;
        let top = ((size.height - content) * 0.5).max(px(0.));
        let body = v_flex().flex_none().w(available).gap(gap).children(lines);
        let mut frame = div().relative().size_full().child(
            div()
                .id("button-panel-lines")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&scroll)
                .px(inset)
                .pt(top)
                .child(body),
        );
        if content > size.height {
            frame = frame.children(moon_scrollbar_overlay_with_palette(
                "button-panel-scroll",
                &scroll,
                MoonScrollAxis::Vertical,
                MoonScrollbarVisibility::Always,
                palette,
                window,
                cx,
            ));
        }
        wrap(frame.into_any_element())
    }
}

/// Keep the entire suffix in order, even when a smaller neighbour could fit past the first miss.
/// The popover has a separate element scope, so a folded trigger cannot retain its live popup.
fn overflow(
    name: &str,
    tail: Vec<(usize, Drawn)>,
    (height, gap, width): (Pixels, Pixels, Pixels),
    window: &mut Window,
    cx: &mut App,
    edit: Option<&(LiteView, Vec<PlaceId>)>,
) -> Slot {
    let scale = window.scale_factor();
    let trigger = div().debug_selector(|| "button-panel-more".into()).child(
        MoonButton::new("button-panel-more")
            .xsmall()
            .ghost()
            .width(width.as_f32())
            .label("…")
            .tooltip(t!("toolbar.more_launchers").to_string()),
    );
    if let Some((view, ids)) = edit
        && let Some(editor) = &view.editor
    {
        let ids = tail
            .iter()
            .filter_map(|(i, _)| ids.get(*i).cloned())
            .collect();
        return Slot {
            width,
            body: editor.more(view, name.to_owned(), ids, trigger, window, cx),
        };
    }
    let viewport = window.viewport_size();
    let mut keys = Vec::with_capacity(tail.len());
    let mut list = v_flex().gap(gap);
    let room = (viewport.width - design::ui_px(cx, 24.)).max(px(1.));
    for (index, mut control) in tail {
        keys.push(control.anchor.key.clone());
        let form = if let Some(form) = Slot::form(&control, room, scale) {
            form
        } else if let Some(draw) = control.narrow_menu.take() {
            let body = control.anchor.track(draw(room.as_f32()));
            list = list.child(
                h_flex()
                    .flex_none()
                    .min_h(height)
                    .w(room)
                    .debug_selector(|| format!("button-panel-{name}-{index}"))
                    .child(body),
            );
            continue;
        } else {
            (
                control.folded.len(),
                design::whole_device_px(control.minimum_width(), scale),
            )
        };
        if let Some(slot) = Slot::control(name, index, control, form) {
            list = list.child(h_flex().h(height).flex_none().child(slot.body));
        }
    }
    let body = list
        .id("button-panel-suffix")
        .max_h((viewport.height - design::ui_px(cx, 36.)).max(height))
        .overflow_y_scroll();
    Slot {
        width,
        body: controls::overflow("button-panel-overflow", trigger, body, None, keys),
    }
}
