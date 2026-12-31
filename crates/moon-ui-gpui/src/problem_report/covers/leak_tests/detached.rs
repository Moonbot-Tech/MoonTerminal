//! A detached panel must cover its own title, independently of its dock body.

use super::*;
use crate::window::detached::DetachedWindow;

/// Exercise both a public News body and the private caption of a named button panel.
pub(super) fn panel(
    name: &'static str,
    backend: gpui::Entity<crate::Backend>,
    suffix: char,
    window: &mut Window,
    cx: &mut App,
) -> gpui::AnyView {
    let group = format!("GROUP_{suffix}");
    let panel = registry::find(name).expect("registered test panel");
    backend.update(cx, |b, _| {
        if name == "Buttons" {
            b.layout
                .workspace_mode_by_group
                .insert(group.clone(), moon_core::config::WorkspaceMode::Classic);
            b.presets
                .group_mut(&group)
                .live_manual
                .blocks
                .entries
                .entry(name.into())
                .or_default()
                .label = Some(format!("PANEL_{suffix}"));
        }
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
