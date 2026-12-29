//! A detached panel must cover its own title, independently of its dock body.

use super::*;
use crate::window::detached::DetachedWindow;

/// The News body is public, so only the group name should change.
pub(super) fn panel(
    backend: gpui::Entity<crate::Backend>,
    suffix: char,
    window: &mut Window,
    cx: &mut App,
) -> gpui::AnyView {
    let group = format!("GROUP_{suffix}");
    let name = "News";
    let content = registry::find(name)
        .unwrap()
        .build_detached(&backend, &group, window, cx);
    backend.update(cx, |b, _| {
        b.detached_panel_windows.insert(
            (group.clone(), name.into()),
            window.window_handle().downcast().unwrap(),
        );
    });
    cx.new(|cx| {
        DetachedWindow::new(
            backend,
            group,
            name.into(),
            content.view,
            content.widths_reset,
            window,
            cx,
        )
    })
    .into()
}
