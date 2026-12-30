//! The carried face stays under the pointer. The chosen gap or dock allocation stays visible.

use gpui::*;
use moon_core::config::presets::{
    edit::{
        EditOp, Refusal,
        bars::{BarOp, Source},
    },
    sections::bars::{self, BarId},
};
use moon_ui::{MoonPalette, h_flex};
use rust_i18n::t;

use super::{Drag, Screen};
use crate::{
    chrome::controls::{ControlHost, RowControls},
    design,
    shell::editor::{buttons::label, overlay, scene::at, strip},
};

impl Drag {
    /// A temporary host keeps its own element id and cannot displace a live popup anchor.
    fn face(&self, state: &Screen, p: MoonPalette, cx: &App) -> (f32, AnyElement) {
        let e = state.editor.read(cx);
        let own = self.key == bars::OWN_BUTTON;
        let row = if self.row == BarId::Chart && !own {
            &BarId::Trading
        } else {
            &self.row
        };
        let host = ControlHost {
            window: e.window,
            group: &e.group,
            row,
            host: row.as_str(),
            place: match &self.source {
                Source::Move(place) if own => place.as_str(),
                _ => "editor-flyer",
            },
            count: self.count.filter(|count| *count > 0),
            tab: None,
        };
        let controls = state
            .draft_rows(cx)
            .as_ref()
            .map(RowControls::for_rows)
            .unwrap_or_default();
        if let Some(face) = controls.draw(&self.key, host, &e.backend, None, p, cx) {
            let width = face.width.ceil();
            if let Some(body) = face.mount(false) {
                return (width, body);
            }
        }
        let text = label(&self.key);
        let width = design::ui_body_text_width(cx, &text, 500.).ceil();
        (width, div().truncate().child(text).into_any_element())
    }

    /// The pane and rows already have window coordinates. A new panel uses the normal
    /// scene-relative drop outline, including the tab insertion line and minimum-size error.
    pub(in crate::shell::editor) fn paint(
        &self,
        state: &Screen,
        p: MoonPalette,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let pos = self.motion.position;
        let viewport = window.viewport_size();
        let mut layer = div().absolute().inset_0();
        let mut notice = None;
        let mut obstacle = None;
        if let Some((surface, proposal)) = self.motion.target() {
            if let Err(why) = proposal.result.as_ref() {
                let tag = match why {
                    Refusal::Bars(bars::Refusal::HeaderOrTradingOnly) => "editor-button-rows-only",
                    Refusal::Bars(bars::Refusal::AlwaysVisible | bars::Refusal::Pinned) => {
                        "editor-button-required"
                    }
                    _ => "editor-button-rejected",
                };
                if *why != Refusal::Bars(bars::Refusal::SamePlace) {
                    let message = proposal.refusal.map_or_else(
                        || strip::refusal(*why),
                        crate::shell::editor::pane::windows::refusal,
                    );
                    notice = Some((tag, message, p.red));
                    let mut zone = overlay::refused(proposal);
                    if !matches!(proposal.op, EditOp::Bars(_)) {
                        zone.origin += state.bounds.origin;
                    }
                    layer = layer.child(
                        at(zone)
                            .debug_selector(|| "editor-button-refused".into())
                            .border_2()
                            .border_dashed()
                            .rounded(px(6.))
                            .border_color(rgb(p.red))
                            .bg(design::moon_alpha(p.red, 0.12)),
                    );
                }
            } else if matches!(proposal.op, EditOp::ButtonToBlock { .. }) {
                (layer, obstacle) =
                    overlay::target(state, (surface, proposal), "Button", p, viewport, cx);
            } else if matches!(proposal.op, EditOp::PlaceButton { .. }) {
                (layer, obstacle) =
                    overlay::target(state, (surface, proposal), "Buttons", p, viewport, cx);
            } else if matches!(proposal.op, EditOp::Bars(BarOp::Remove(_))) {
                notice = Some((
                    "editor-button-remove",
                    t!("editor.remove").to_string(),
                    p.accent,
                ));
                layer = layer.child(
                    at(proposal.fallback)
                        .border_2()
                        .rounded(px(6.))
                        .border_color(rgb(p.accent)),
                );
            } else if let Some(caret) = proposal.caret {
                obstacle = Some(caret);
                layer = layer.child(
                    at(caret)
                        .debug_selector(|| "editor-button-caret".into())
                        .rounded(px(2.))
                        .bg(rgb(p.accent)),
                );
            }
        }
        let (width, face) = self.face(state, p, cx);
        let w = (px(width) + design::ui_px(cx, 16.)).min(viewport.width);
        let h = design::action_control_h_px(cx) + design::ui_px(cx, 12.);
        let x = (pos.x - px(12.)).min(viewport.width - w).max(px(0.));
        let y = (pos.y - h * 0.5).min(viewport.height - h).max(px(0.));
        let preferred = Bounds::new(point(x, y), size(w, h));
        let rect = if obstacle.is_some_and(|mark| mark.intersects(&preferred)) {
            overlay::flyer_rect(pos, preferred.size, viewport, obstacle)
        } else {
            preferred
        };
        let (x, y, w, h) = (rect.left(), rect.top(), rect.size.width, rect.size.height);
        let flyer = h_flex()
            .id("editor-carried-member")
            .absolute()
            .left(x)
            .top(y)
            .w(w)
            .h(h)
            .debug_selector(|| "editor-button-flyer".into())
            .items_center()
            .justify_center()
            .shadow_lg()
            .rounded(px(6.))
            .overflow_hidden()
            .bg(rgb(p.panel))
            .text_size(design::t_body(cx))
            .text_color(rgb(p.text))
            .child(face)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .cursor(CursorStyle::ClosedHand)
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(p.accent)),
            );
        layer = layer.child(flyer);
        if let Some((tag, text, color)) = notice {
            let height = design::action_control_h_px(cx);
            let width = (px(design::ui_body_text_width(cx, &text, 600.).ceil())
                + design::ui_px(cx, 24.))
            .min(viewport.width);
            let top = if y > height + px(6.) {
                y - height - px(6.)
            } else {
                y + h + px(6.)
            };
            layer = layer.child(
                h_flex()
                    .absolute()
                    .top(top)
                    .left(x.min(viewport.width - width))
                    .w(width)
                    .h(height)
                    .debug_selector(|| tag.into())
                    .items_center()
                    .justify_center()
                    .text_size(design::t_body(cx))
                    .font_weight(FontWeight::SEMIBOLD)
                    .rounded(px(5.))
                    .bg(rgb(p.panel))
                    .text_color(rgb(color))
                    .shadow_md()
                    .child(div().truncate().child(text)),
            );
        }
        layer.into_any_element()
    }
}
