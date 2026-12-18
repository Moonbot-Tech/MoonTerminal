//! Lite mode on the dock panels: which tabs the dock draws, the «Show» flash on a tab, and the
//! previews of the panel controls for the "Controls display" popup.
//!
//! A panel takes part by answering MoonUI's `Panel::visible` through [`visible`] and putting
//! [`tab_flash`] in its `title_suffix`. The dock then leaves a hidden tab out of its strip, gives
//! a fully hidden group's space to its neighbours, and stands the first visible tab in for a hidden
//! front tab — without touching the saved layout, so Full puts every tab back where it was.
//! Nothing here keeps state: the answer is read from `layout.lite` and the reveal on every frame
//! the dock draws, and the Shell, which observes the Lite channel, is what redraws the dock.

use gpui::*;
use moon_ui::{MoonText, MoonTheme, moon_active_tab_underline_scaled};
use rust_i18n::t;

use crate::Backend;
use crate::chrome::lite::{self, LiteControl, LitePreviewCtx};

/// The answer a dock panel gives to `Panel::visible`.
///
/// Args:
///     backend: Owner of the persisted Lite configuration.
///     panel_name: The panel's stable persistence name.
///     group: The group whose window docks the panel.
///     cx: Application context.
///
/// Returns:
///     Whether the dock draws the panel's tab this frame.
pub(crate) fn visible(backend: &Entity<Backend>, panel_name: &str, group: &str, cx: &App) -> bool {
    lite::dock_panel_shown(backend.read(cx), panel_name, group, cx)
}

/// The «Show» flash for a panel's tab, for its `title_suffix`, or `None` when none runs.
///
/// A panel with a suffix of its own shows this INSTEAD of it for the two seconds of the flash:
/// the blinking mark is what the operator was sent to find.
pub(crate) fn tab_flash(panel_name: &str, group: &str, cx: &App) -> Option<AnyElement> {
    lite::dock_tab_flash(panel_name, group, cx)
}

/// Build the preview of a dock tab or a panel control for the Lite popup.
///
/// Args:
///     control: A [`LiteControl`] of the panels or dock-tabs section.
///     ctx: What the popup gathered for its previews.
///     cx: Application context.
///
/// Returns:
///     The tab as the dock draws it (its caption in the dock's tab type, with the front tab's
///     underline), or the Detects gear; `None` for a control of another section.
pub(crate) fn lite_preview(
    control: LiteControl,
    ctx: &LitePreviewCtx<'_>,
    cx: &App,
) -> Option<AnyElement> {
    if control == LiteControl::DetectsGear {
        return Some(
            crate::panels::popup_gear_trigger(
                "detects-view-gear",
                t!("detects.cfg.title").to_string(),
                false,
            )
            .into_any_element(),
        );
    }
    let name = control.dock_panel_name()?;
    let label = crate::persistence::panel_meta::panel_title(name);
    let tokens = MoonTheme::active_tokens(cx);
    // The dock's own tab host, in its own values (`moon/dock/tab_panel.rs`): mono caption at
    // 10/13, the front tab's weight and colour, and the shared underline.
    Some(
        div()
            .relative()
            .h(px(moon_ui::MoonTabStrip::strip_height(&tokens)))
            .flex()
            .flex_none()
            .items_center()
            .px(px(tokens.ui(8.0)))
            .child(
                div().mt(px(tokens.ui(2.0))).child(
                    MoonText::new(label)
                        .color(ctx.p.text)
                        .font_size(10.0)
                        .line_height(13.0)
                        .weight(600.0)
                        .mono(true)
                        .render(),
                ),
            )
            .child(moon_active_tab_underline_scaled(ctx.p, tokens))
            .into_any_element(),
    )
}
