//! Assets window: the title bar and the singleton-open entry point.

use super::*;

/// Height of the Assets title bar, matching the Strategies tool window.
pub(super) const ASSETS_HEADER_H: f32 = 32.0;

/// Builds the Assets window title bar with its drag cluster and optional system controls.
///
/// Under the Facet skin the bar paints no fill, so the window backdrop's top light shows through,
/// and its bottom border becomes a rule that fades toward the window edges.
pub(super) fn assets_header(p: MoonPalette, cx: &App) -> impl IntoElement {
    let facet = design::is_facet(cx);
    h_flex()
        .id("assets-window-header")
        .relative()
        .flex_none()
        .w_full()
        .h(design::fit_h_px(cx, ASSETS_HEADER_H, 14.0, 9.0))
        .justify_between()
        .pl(design::ui_px(cx, design::titlebar_leading_inset()))
        .pr(design::ui_px(cx, design::HEADER_PAD_X))
        .when(!facet, |this| this.bg(rgb(p.shell_high)))
        .border_b(px(1.0))
        .border_color(rgb(p.border))
        .when(facet, |this| {
            design::facet_bottom_rule(this, design::facet_ink(p, design::FACET_CHROME_RULE))
        })
        .child(
            MoonWindowFrame::tool("assets-titlebar-title", 0.0)
                .title_cluster(
                    crate::persistence::panel_meta::panel_title("Assets").to_string(),
                    cx,
                )
                .h_full()
                .flex_1()
                .min_w_0(),
        )
        .when(design::show_custom_window_controls(), |this| {
            this.child(
                MoonWindowFrame::tool("assets-window-frame-visual", 0.0)
                    .controls(moon_ui::MoonWindowFrameControls::MinimizeMaximizeClose)
                    .header_height(ASSETS_HEADER_H)
                    .show_controls(true)
                    .visual_controls(cx),
            )
        })
}

/// Opens the singleton secondary Assets tool window covering all cores. `Backend.assets_window`
/// provides deduplication and focus of an existing window.
pub fn open(
    backend: Entity<Backend>,
    owner: Option<AnyWindowHandle>,
    owner_display: Option<DisplayId>,
    cx: &mut App,
) {
    // Focus the existing singleton instead of opening a duplicate.
    if let Some(handle) = backend.read(cx).assets_window
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    let title = |_: &App| t!("assets.window_title").to_string();
    let opts = crate::window::windowing::ToolWindow::Assets.tool_window_options(
        title(cx),
        backend.read(cx).layout.assets_window,
        size(px(900.0), px(560.0)),
        owner,
        owner_display,
        cx,
    );
    let b = backend.clone();
    let open_span = crate::diag::stall::span(crate::diag::stall::StallKind::Open, "assets");
    let opened = cx.open_window(opts, move |window, cx| {
        crate::window::windowing::configure_shell_clear_color(window, cx);
        let view = cx.new(|cx| AssetsView::new(b, AssetsScope::All, true, true, window, cx));
        cx.new(|cx| {
            crate::window::windowing::frame(
                Root::new(view, window, cx).background_policy(MoonBackgroundPolicy::Opaque),
            )
        })
    });
    drop(open_span);
    match opened {
        Ok(handle) => {
            backend.update(cx, |bk, _| bk.assets_window = Some(handle));
            crate::window::titles::track(handle.into(), owner.is_some(), title, cx);
            crate::window::windowing::activate_new_window(handle.into(), cx);
        }
        Err(error) => log::warn!("assets window could not be opened: {error:#}"),
    }
}
