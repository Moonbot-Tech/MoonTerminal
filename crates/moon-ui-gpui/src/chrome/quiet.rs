//! Header quiet-mode ("sleep") cluster: the work/sleep toggle and the ⚙ that opens its settings.
//!
//! Every host reserves the same fixed width for label, switch and gear. The label and switch
//! turn amber while asleep so a state change does not move any neighbour.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonPopoverPlacement, MoonTheme, MoonToggle, MoonToggleLabelSide, MoonToggleSize, h_flex,
};
use rust_i18n::t;

use crate::panels::common::popup_gear_trigger;
use crate::shell::header::Place;
use crate::{Backend, design};

/// The toggle's fixed label, drawn in both states.
fn toggle_label() -> String {
    t!("quiet.toggle").to_string()
}

/// Rendered width of the whole cluster, in the units the header lays its children out with.
///
/// Match the advances of the same label and track that the toggle renders.
///
/// Args:
///     cx: Application context used to measure the active typography and UI scale.
///
/// Returns:
///     Toggle (label + gap + track), the chrome gap, and the square gear button.
pub(crate) fn header_quiet_width(cx: &App) -> f32 {
    let m = MoonToggleSize::density_default(&MoonTheme::active_tokens(cx)).reference_metrics();
    design::ui_text_width_zoomed(cx, &toggle_label(), m.font_size, m.label_weight, false)
        + design::ui_value(cx, m.gap)
        + design::ui_value(cx, m.track_width)
        + design::ui_value(cx, design::CHROME_GAP)
        // The gear is `popup_gear_trigger`, icon-only at the control tier, so MoonUI draws it
        // square and its width IS its height.
        + design::action_control_h_value(cx)
}

/// Build the header's quiet-mode cluster.
///
/// Args:
///     backend: Shared authority for the quiet state and its persistence.
///     place: The specific toggle whose gear owns the settings popup.
///     content: Present exactly while the settings popover is open.
///     p: Active palette, supplying the amber that marks the sleeping state.
///     cx: Application context used to read state and scale metrics.
///
/// Returns:
///     The fixed-width toggle-plus-gear cluster.
pub(crate) fn header_quiet_cluster(
    backend: &Entity<Backend>,
    place: Place,
    content: Option<AnyElement>,
    p: moon_ui::MoonPalette,
    cx: &App,
) -> AnyElement {
    let open = content.is_some();
    let sleeping = backend.read(cx).quiet_sleeping();
    let tooltip = if sleeping {
        t!("quiet.tip_on")
    } else {
        t!("quiet.tip_off")
    }
    .to_string();
    let toggle_backend = backend.clone();
    h_flex()
        .flex_none()
        .items_center()
        .w(px(header_quiet_width(cx)))
        .gap(design::ui_px(cx, design::CHROME_GAP))
        .child(
            div()
                .id("header-quiet-tip")
                .flex()
                .items_center()
                .tooltip(crate::panels::common::text_tooltip(tooltip))
                .child(
                    MoonToggle::new("header-quiet")
                        .label(toggle_label())
                        .label_side(MoonToggleLabelSide::Left)
                        .mono(false)
                        .label_color(design::chrome_toggle_label_color(p, sleeping))
                        .checked(sleeping)
                        // Amber while asleep, matching the label: the switch is the larger target
                        // for the eye, so both have to carry the state or it reads as decoration.
                        // Awake it takes the toggle's own fill, which is the one that hovers.
                        .when_some(
                            design::chrome_toggle_tone(
                                sleeping,
                                true,
                                design::theme_installs_roles(cx),
                            ),
                            |t, tone| t.tone(tone),
                        )
                        // The click carries `checked`, but the authority is the backend: a schedule
                        // can have the terminal asleep with nothing switched on by hand, and only
                        // `toggle_quiet` knows whether that means "sleep now" or "wake this window".
                        .on_change(move |_checked, _window, cx| {
                            toggle_backend.update(cx, |b, bcx| b.toggle_quiet(bcx));
                        }),
                ),
        )
        // `BottomEnd`: this cluster sits near the window's right edge, and a start-anchored popup
        // of this width would open past it.
        .child(crate::chrome::terminal_chrome::header_gear_popover(
            "header-quiet-gear",
            MoonPopoverPlacement::BottomEnd,
            crate::shell::quiet_popup::CONTENT_W,
            content,
            // Control-tier icon-only gear: this cluster sits in the header row, not a dense strip.
            div()
                .when(place.disabled(), |gear| gear.opacity(0.5))
                .child(popup_gear_trigger(
                    "header-quiet-gear",
                    if place.disabled() {
                        t!("toolbar.edit_in_group").to_string()
                    } else {
                        t!("quiet.gear_tip").to_string()
                    },
                    open,
                )),
            move |open, window, cx| {
                place.update(open, cx, |s, cx| {
                    s.set_quiet_settings_open(open, window, cx)
                });
            },
        ))
        .into_any_element()
}
