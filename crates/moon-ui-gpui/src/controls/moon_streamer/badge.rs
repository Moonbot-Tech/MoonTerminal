//! The Moon Streamer badge beside a core's name in Core Status.
//!
//! Only a core that receives or distributes gets one: most cores use no streamer, and a column
//! for them all would squeeze every core name in a narrow dock. The badge says "stream" in its tone
//! and adds words only when something is wrong — red for a silent stream or a server that could
//! not open its port, the case where the core loses trades — with both block lines in its tooltip.

use gpui::*;
use rust_i18n::t;

use moon_core::feed::MoonStreamerReport;
use moon_ui::{
    MoonBadge, MoonBadgeSize, MoonBadgeVariant, MoonPalette, MoonSize, MoonTheme, MoonTone,
    MoonTooltipView,
};

use super::text::{self, Tone};

/// Share the exact localized badge wording with the Core Status width calculation.
pub(crate) fn stream_label(report: &MoonStreamerReport) -> Option<(Tone, String)> {
    if !report.in_use() {
        return None;
    }
    let (tone, problem) = text::status_cell(report)?;
    let label = match problem {
        Some(status) => t!("core_status.stream.badge", status = status).to_string(),
        None => t!("core_status.stream.badge_ok").to_string(),
    };
    Some((tone, label))
}

/// The badge for one core, or `None` when it uses no streamer or says nothing about it.
///
/// Sized like the Compact badge beside it (`MoonSize::Xs`) and `flex_none`, so a truncating name
/// gives way first.
///
/// Args:
///     id: Element id for the tooltip host; unique per row.
///     report: What the core last reported about Moon Streamer.
///     cx: Application context for the palette and density tokens.
///
/// Returns:
///     The badge element, or `None`.
pub(crate) fn stream_badge(
    id: impl Into<ElementId>,
    report: &MoonStreamerReport,
    cx: &App,
) -> Option<AnyElement> {
    let (tone, label) = stream_label(report)?;
    let tip = text::status_tooltip(report).unwrap_or_default();
    let tone = match tone {
        Tone::Muted => MoonTone::Muted,
        Tone::Good => MoonTone::Positive,
        Tone::Warn => MoonTone::Warning,
        Tone::Bad => MoonTone::Danger,
    };
    Some(
        div()
            .id(id.into())
            .flex_none()
            .tooltip(move |_window, cx| cx.new(|_| MoonTooltipView::new(tip.clone())).into())
            .child(
                MoonBadge::new(label)
                    .variant(MoonBadgeVariant::Soft)
                    .tone(tone)
                    .size(MoonBadgeSize::Tier(MoonSize::Xs))
                    .render_with_theme(MoonPalette::active(cx), MoonTheme::active_tokens(cx)),
            )
            .into_any_element(),
    )
}
