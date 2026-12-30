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
    let panel = registry::find(name).expect("registered News panel");
    backend.update(cx, |b, _| {
        b.detached_panel_windows.insert(
            (group.clone(), name.into()),
            window.window_handle().downcast().unwrap(),
        );
    });
    cx.new(|cx| {
        DetachedWindow::new(
            backend.clone(),
            group.clone(),
            name.into(),
            |window, cx| panel.build_detached(&backend, &group, window, cx),
            window,
            cx,
        )
    })
    .into()
}
