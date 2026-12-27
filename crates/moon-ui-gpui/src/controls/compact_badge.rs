//! The "Compact" badge beside a core's name.
//!
//! A Compact core — MoonBot's extreme RAM savings mode — loads only the markets the whitelists of
//! its checked strategies name, so a coin missing from those lists is a coin the core cannot show
//! or trade. The core lists mark such a core with this one badge, so the mark reads the same in
//! the Core Status table, the Strategies tree, Settings → Connections and the Profit Monitor. A core
//! that is not Compact, or that never reported its mode, gets nothing: the caller decides from
//! `CoreData::is_compact` and simply does not add the badge.

use gpui::*;
use rust_i18n::t;

use moon_ui::{
    MoonBadge, MoonBadgeSize, MoonBadgeVariant, MoonPalette, MoonSize, MoonTheme, MoonTone,
};

/// The badge, with a tooltip that says what Compact means for the trader.
///
/// Sized at the dense-strip tier like the build letter in Core Status (`MoonSize::Xs`), so it
/// fits a list row without raising it, and `flex_none` so a truncating name beside it gives way
/// first.
///
/// Args:
///     id: Element id for the tooltip host; unique per row.
///     cx: Application context for the palette and density tokens.
///
/// Returns:
///     The badge element.
pub(crate) fn compact_badge(id: impl Into<ElementId>, cx: &App) -> AnyElement {
    div()
        .id(id.into())
        .flex_none()
        .tooltip(move |window, cx| {
            crate::panels::common::text_tooltip(t!("common.compact_badge_tip").to_string())(
                window, cx,
            )
        })
        .child(
            MoonBadge::new(t!("common.compact_badge").to_string())
                .variant(MoonBadgeVariant::Soft)
                .tone(MoonTone::Info)
                .size(MoonBadgeSize::Tier(MoonSize::Xs))
                .render_with_theme(MoonPalette::active(cx), MoonTheme::active_tokens(cx)),
        )
        .into_any_element()
}
