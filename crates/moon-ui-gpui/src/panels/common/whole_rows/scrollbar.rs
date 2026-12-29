//! Keep the row scrollbar on the visible edge when columns extend past it.

use gpui::*;
use moon_ui::{
    MOON_SCROLLBAR_TRACK, MoonPalette, MoonScrollAxis, MoonScrollbarVisibility,
    MoonVirtualListScrollHandle, moon_scrollbar_overlay_with_palette,
};

/// Prepaint after the list so its current bounds already exclude the header, horizontal
/// track and any unused space below a copy. No second layout frame or fade timer is needed.
pub(super) fn vertical(
    scroll: MoonVirtualListScrollHandle,
    palette: MoonPalette,
) -> impl IntoElement {
    canvas(
        move |slot, window, cx| {
            let handle = scroll.0.borrow().base_handle.clone();
            let rows = handle.bounds();
            if handle.max_offset().y <= px(0.) || rows.size.height <= px(0.) {
                return None;
            }
            // Drag listeners match the id across the window, including other copies.
            let bar = moon_scrollbar_overlay_with_palette(
                format!("table-vbar:{}", window.current_view()),
                &handle,
                MoonScrollAxis::Vertical,
                MoonScrollbarVisibility::Always,
                palette,
                window,
                cx,
            )?;
            let width = crate::design::ui_px(cx, MOON_SCROLLBAR_TRACK);
            // Suppress the list's hover bar when the two tracks coincide, but let wheel
            // events reach the list even when the pointer rests directly on the thumb.
            let mut layer = div()
                .debug_selector(|| "table-vertical-bar".into())
                .size_full()
                .overflow_hidden()
                .block_mouse_except_scroll()
                .child(bar)
                .into_any_element();
            layer.prepaint_as_root(
                point(slot.right() - width, rows.top()),
                size(width.into(), rows.size.height.into()),
                window,
                cx,
            );
            Some(layer)
        },
        |_, layer, window, cx| {
            if let Some(mut layer) = layer {
                layer.paint(window, cx);
            }
        },
    )
    .absolute()
    .inset_0()
}
