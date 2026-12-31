//! Observe the actual target and editor access passed to a placed control's painter.

thread_local! {
    /// The detached and docked fixtures run on their own rendering threads.
    pub(crate) static PAINTER: std::cell::Cell<Option<(gpui::WindowId, bool)>> = const {
        std::cell::Cell::new(None)
    };
}

/// Exercise the real panel overflow trigger without depending on the dock's minimum height.
pub(crate) fn folded_row(window: &mut gpui::Window, cx: &mut gpui::App) -> gpui::AnyElement {
    use crate::chrome::controls::{Drawn, PopupAnchor};
    use gpui::{IntoElement, ParentElement, Styled, div, px, size};

    let slot = size(px(96.), px(40.));
    let wide = Drawn {
        width: 240.,
        body: div().into_any_element(),
        folded: Vec::new(),
        narrow_menu: None,
        anchor: PopupAnchor::new("folded-command".into()),
    };
    let panel = super::layout::Row::new(
        "Buttons",
        vec![wide],
        gpui::ScrollHandle::new(),
        moon_ui::MoonPalette::active(cx),
        None,
    );
    div()
        .flex_none()
        .w(slot.width)
        .h(slot.height)
        .child(panel.fit(slot, window, cx))
        .into_any_element()
}
