//! The compact slider the figure style rows are built from: a track and its current value.
//!
//! The panel is rebuilt from the backend on every render and keeps no widget of its own, while a
//! [`MoonSlider`] needs a state entity that outlives a frame. [`FigSlider`] holds that entity in
//! window-keyed state — the same arrangement as `controls::color_picker::ColorPicker` — so a host
//! only describes the row: which value to show, and what to do when the user moves the thumb.

use std::rc::Rc;

use gpui::*;
use moon_ui::{MoonPalette, MoonSlider, MoonSliderEvent, MoonSliderState, h_flex};

use crate::design;

/// The span and grid of one slider, in the unit its value is shown in.
#[derive(Clone, Copy)]
pub(super) struct Scale {
    pub(super) min: f32,
    pub(super) max: f32,
    pub(super) step: f32,
}

type Change = Rc<dyn Fn(f32, &mut App)>;

/// The slider's state entity and the subscription that carries its moves to the host.
///
/// Dropping it, which happens when the row stops being rendered, releases both.
struct Binding {
    slider: Entity<MoonSliderState>,
    on_change: Change,
    _subscription: Subscription,
}

impl Binding {
    /// Builds the slider seeded at `value`. Seeding emits nothing, so opening a panel is not an
    /// edit: a stored value that the grid cannot represent stays stored until the thumb moves.
    fn new(scale: Scale, value: f32, on_change: Change, cx: &mut Context<Self>) -> Self {
        let slider = cx.new(|_| {
            MoonSliderState::new()
                .max(scale.max)
                .min(scale.min)
                .step(scale.step)
                .default_value(value)
        });
        let subscription = cx.subscribe(&slider, |this, _, event: &MoonSliderEvent, cx| {
            if let MoonSliderEvent::Change(value) = event {
                (this.on_change)(value.end(), cx);
            }
        });
        Self {
            slider,
            on_change,
            _subscription: subscription,
        }
    }
}

/// A slider row: the track, then `caption` in a fixed box at its right.
///
/// `value` is what the host currently stores, in the slider's unit. The thumb follows it whenever
/// it differs from where the thumb already is, which covers a change from outside and a write the
/// host refused, and is a no-op while the thumb is the one moving the value.
#[derive(IntoElement)]
pub(super) struct FigSlider {
    id: SharedString,
    scale: Scale,
    value: f32,
    caption: String,
    on_change: Change,
}

impl FigSlider {
    /// Describes a row. `id` must be unique per figure or tool, so each target keeps its own state
    /// and a different target is seeded afresh.
    pub(super) fn new(
        id: impl Into<SharedString>,
        scale: Scale,
        value: f32,
        caption: String,
        on_change: impl Fn(f32, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            scale,
            value,
            caption,
            on_change: Rc::new(on_change),
        }
    }
}

impl RenderOnce for FigSlider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let binding = window.use_keyed_state(self.id.clone(), cx, |_, cx| {
            Binding::new(self.scale, self.value, self.on_change.clone(), cx)
        });
        let slider = binding.update(cx, |binding, cx| {
            binding.on_change = self.on_change.clone();
            let shown = binding.slider.read(cx).value().end();
            // A tolerance, not equality: the slider hands back `0.30000001` for the `0.3` the host
            // then stores, and that must not look like an outside change.
            if (shown - self.value).abs() > 1e-3 {
                binding
                    .slider
                    .update(cx, |slider, cx| slider.set_value(self.value, window, cx));
            }
            binding.slider.clone()
        });
        h_flex()
            .items_center()
            .gap(design::ui_px(cx, 8.0))
            .child(
                div().flex_1().min_w_0().child(
                    MoonSlider::new(&slider)
                        .id(self.id)
                        .height(design::ui_value(cx, 18.0)),
                ),
            )
            .child(
                div()
                    .w(design::font_w_px(cx, 40.0))
                    .flex_none()
                    .text_right()
                    .font_family(design::mono())
                    .text_color(rgb(p.text))
                    .child(self.caption),
            )
    }
}
