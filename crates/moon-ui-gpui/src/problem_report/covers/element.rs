//! Paint observers delegate to the original element, including its layout and identity.

use gpui::{
    AnyElement, App, AppContext, Bounds, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, ParentElement, Pixels, Styled, Window, div,
};

use super::{Alias, Kind, map};

/// Record an alias without keeping the original label.
pub fn covered_name(alias: Alias, child: impl IntoElement) -> AnyElement {
    if alias == Alias::Group {
        // The group title is a flex container spanning the window's draggable region.
        covered(Kind::Name(alias), child)
    } else {
        inline(Kind::Name(alias), child, 6.0)
    }
}

/// A standalone amount needs its own slot. A measured run would reveal the number of digits.
pub fn covered_sum(child: impl IntoElement) -> AnyElement {
    inline(Kind::Sum, child, 5.5)
}

/// Keep variable scope captions in a stable slot beside the card title.
pub(crate) fn inline_caption(child: impl IntoElement) -> AnyElement {
    inline(Kind::Whole, child, 6.0)
}

/// Reserve a constant advance before flex layout, then clip to any smaller space the parent
/// grants. Expanding a rectangle after paint would hide neighbouring public values.
fn inline(kind: Kind, child: impl IntoElement, width: f32) -> AnyElement {
    if !map::active() {
        return child.into_any_element();
    }
    covered(
        kind,
        div()
            .w(gpui::rems(width))
            .max_w_full()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .child(child),
    )
}

/// The caller already owns a fixed column or a plot. Keep its original flex and positioning.
pub(crate) fn covered_cell(child: impl IntoElement) -> AnyElement {
    covered(Kind::Sum, child)
}

/// Hide an opaque surface such as the log, an address or free text.
pub fn covered_whole(child: impl IntoElement) -> AnyElement {
    covered(Kind::Whole, child)
}

/// Only directory names and the terminal's own unknown-venue placeholder are public.
/// Test the actual caption inputs: the exchange id alone cannot recover wire text.
pub(crate) fn private_venue(venue: &moon_core::venue::CoreVenue) -> bool {
    !venue.dex.is_empty() || (venue.resolved().is_none() && venue.is_nameable())
}

/// Keep directory captions and numeric builds readable while guarding their wire variants.
pub(crate) fn covered_if(private: bool, child: impl IntoElement) -> AnyElement {
    if private {
        covered_whole(child)
    } else {
        child.into_any_element()
    }
}

/// Observe the same state that supplies the field. Empty placeholders remain useful in a picture.
pub(crate) fn covered_input(
    state: &gpui::Entity<moon_ui::MoonInputState>,
    input: impl IntoElement,
) -> AnyElement {
    let child = input.into_any_element();
    if !map::active() {
        return child;
    }
    Covered {
        child,
        role: Role::Input(state.clone()),
    }
    .into_any_element()
}

/// A draft name can be private even above a shipped preset. Resolve the saved
/// identity only when it is actually on screen during a capture.
pub(crate) fn preset(
    backend: &gpui::Entity<crate::Backend>,
    group: &str,
    draft_private: Option<bool>,
    picker: AnyElement,
    cx: &App,
) -> AnyElement {
    if map::active()
        && draft_private.unwrap_or_else(|| {
            let b = backend.read(cx);
            let id = b.presets.active(group, b.workspace_mode(group).into());
            b.presets.users.iter().any(|p| p.id == id)
        })
    {
        return covered_name(Alias::Preset, picker);
    }
    picker
}

/// Preserve the native text cell and its overflow tooltip outside a capture.
pub(crate) fn private_cell(
    kind: Kind,
    text: impl Into<gpui::SharedString>,
) -> moon_ui::MoonDataCell {
    let text = text.into();
    if !map::active() {
        return moon_ui::MoonDataCell::text(text);
    }
    moon_ui::MoonDataCell::element(covered(
        kind,
        div().w_full().min_w_0().truncate().child(text),
    ))
}

/// Observe the layer itself, which can paint after the trigger and outside its clip.
pub(crate) fn guarded_layer(child: impl IntoElement) -> AnyElement {
    Covered {
        child: child.into_any_element(),
        role: Role::Layer,
    }
    .into_any_element()
}

/// Split only the captured line so both public neighbours keep their own space.
pub(crate) fn covered_span(kind: Kind, text: String, range: std::ops::Range<usize>) -> AnyElement {
    if !map::active() || range.is_empty() {
        return text.into_any_element();
    }
    if matches!(kind, Kind::Name(_)) {
        let name = &text[range.clone()];
        if text.find(name) != text.rfind(name) {
            return covered_whole(text);
        }
    }
    moon_ui::h_flex()
        .min_w_0()
        .whitespace_nowrap()
        .children(
            (range.start > 0).then(|| div().flex_none().child(text[..range.start].to_owned())),
        )
        .child(inline(kind, text[range.clone()].to_owned(), 5.5))
        .children(
            (range.end < text.len()).then(|| div().flex_none().child(text[range.end..].to_owned())),
        )
        .into_any_element()
}

/// Keep public scope counts and the overview label visible.
pub(crate) fn pinned_core(
    label: crate::workspace::EffectiveScopeLabel,
    chip: AnyElement,
) -> AnyElement {
    if let crate::workspace::EffectiveScopeLabel::Core(id) = label {
        covered_name(Alias::Core(id), chip)
    } else {
        chip
    }
}

/// Unarmed builds retain the original element. Arming forces cached views to rebuild.
pub(crate) fn covered(kind: Kind, child: impl IntoElement) -> AnyElement {
    let child = child.into_any_element();
    if map::active() {
        Covered {
            child,
            role: Role::Private(kind),
        }
        .into_any_element()
    } else {
        child
    }
}

/// The stamp shares the same transparent forwarding as private content.
enum Role {
    Private(Kind),
    Input(gpui::Entity<moon_ui::MoonInputState>),
    Layer,
    Stamp(u32),
}

/// Request the empty tooltip after ordinary widgets, without disturbing their hover state.
pub(super) fn stamp(number: u32, scale: f32) -> AnyElement {
    gpui::deferred(Covered {
        child: crate::problem_report::frame::stamp(number, scale).into_any_element(),
        role: Role::Stamp(number),
    })
    .with_priority(usize::MAX)
    .into_any_element()
}

/// Reuse the child's layout id so flex and clipping still act directly on it.
struct Covered {
    child: AnyElement,
    role: Role,
}

impl IntoElement for Covered {
    type Element = Self;

    /// Keep the observer in the same element arena as the child.
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Covered {
    type RequestLayoutState = ();
    type PrepaintState = ();

    /// Preserve the child's existing id path.
    fn id(&self) -> Option<ElementId> {
        None
    }

    /// The original child already owns its inspector metadata.
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    /// Forward layout without introducing a style or container.
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    /// GPUI tests visibility from the last request backwards and paints only one tooltip.
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Role::Stamp(number) = self.role {
            map::begin(window, number);
            window.set_tooltip(gpui::AnyTooltip {
                view: cx.new(|_| gpui::EmptyView).into(),
                mouse_position: window.mouse_position(),
                check_visible_and_update: std::rc::Rc::new(|_, _, _| true),
            });
        }
        self.child.prepaint(window, cx);
    }

    /// Use the paint-time mask so scrolled-off cells do not cover neighbouring panels.
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
        match self.role {
            Role::Private(kind) => map::record(window, bounds, kind),
            Role::Input(ref state) => {
                if state.read(cx).text().len() != 0 {
                    map::record(window, bounds, Kind::Whole);
                }
            }
            Role::Layer => map::refuse(
                window.window_handle().window_id(),
                super::Refusal::UnwrappedLayer,
            ),
            Role::Stamp(number) => {
                map::painted(window, number, cx);
                super::layers::check_popovers(window, cx);
            }
        }
    }
}
