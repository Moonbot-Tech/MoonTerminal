//! The header's self-update button.
//!
//! The button sits after the header's drag spacer, before the ticker, as a rigid section of its
//! own. The manual-strategy buttons to its left fit themselves against the width the header
//! actually laid their stretch out at (`terminal_chrome::strat_room_row`), so the button's CURRENT
//! label is already outside that room and the names stop at its left edge (#1191) without any
//! estimate of the button kept here.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{MoonButton, MoonButtonVariant, MoonPalette};
use rust_i18n::t;

use crate::design;
use crate::update::{UpdateController, UpdateState};

/// The text on the button for `state`, or `None` while no update is offered.
pub(crate) fn update_button_label(state: &UpdateState) -> Option<String> {
    if !state.visible() {
        return None;
    }
    let version = state.version().map(|v| v.to_string()).unwrap_or_default();
    Some(if state.busy() {
        t!("update.installing").to_string()
    } else if matches!(state, UpdateState::Failed { .. }) {
        t!("update.retry").to_string()
    } else if matches!(state, UpdateState::Opened(_)) {
        t!("update.opened").to_string()
    } else {
        t!("update.available", version = version).to_string()
    })
}

/// The update cluster: the button (tooltip-wrapped) and the divider that separates it from the
/// ticker. `None` while no update is offered, so no empty separator is drawn.
pub(crate) fn update_cluster(
    backend: &Entity<crate::Backend>,
    updater: &Entity<UpdateController>,
    p: MoonPalette,
    cx: &App,
    width: f32,
) -> Option<Div> {
    let state = updater.read(cx).state();
    let label = update_button_label(&state)?;
    let tooltip = match &state {
        UpdateState::Failed { message, .. } => t!("update.failed", error = message).to_string(),
        UpdateState::Opened(_) => t!("update.opened_tooltip").to_string(),
        _ if cfg!(target_os = "macos") => t!("update.tooltip_image").to_string(),
        _ => t!("update.tooltip").to_string(),
    };
    let updater = updater.clone();
    let backend = backend.clone();
    Some(cluster(
        label,
        &state,
        tooltip,
        p,
        cx,
        width,
        move |_, window, cx| {
            if !cfg!(target_os = "macos") && backend.read(cx).core_moves.in_progress() {
                let updater = updater.clone();
                crate::window::quit_confirm::warn_move(window, cx, move |_, cx| {
                    UpdateController::start_install(&updater, cx)
                });
            } else {
                UpdateController::start_install(&updater, cx);
            }
        },
    ))
}

/// Section holding the button and its trailing divider, exactly as the header lays it out.
pub(in crate::chrome) fn cluster(
    label: String,
    state: &UpdateState,
    tooltip: String,
    p: MoonPalette,
    cx: &App,
    width: f32,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let compact = !design::header_update_label_visible(cx, width);
    let (label, tooltip) = if compact {
        (String::new(), format!("{label}\n{tooltip}"))
    } else {
        (label, tooltip)
    };
    design::chrome_section(cx)
        .child(update_button(label, state, tooltip, on_click))
        .when(!compact, |row| row.child(design::chrome_divider(cx, p)))
}

/// The button itself, split out so the layout test renders exactly what the header renders.
fn update_button(
    label: String,
    state: &UpdateState,
    tooltip: String,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    // An offered update is the only call to action this header ever grows, and it appears
    // on a window whose every other control is `Panel` — so neutral panel chrome is
    // exactly what a user scanning the row does not stop on.
    //
    // `Green` rather than the `Blue` primary variant, and the reason is contrast, not
    // taste. Every tinted MoonUI variant paints its LABEL in the accent colour over a
    // ~10% wash of it, so the label's legibility is the palette token's own contrast
    // against this header. In the light theme `Blue` resolves to `p.accent` `#009DFF`
    // (`button.rs:866`, `tokens.rs:190`) — about 2.5:1 on `shell_high`, far under the
    // 4.5:1 floor, and this label is 10px `Micro`. `Amber` `#B97824` is no better at
    // ~3.6:1. `Green` is the one accent MoonUI gave a light-specific foreground,
    // `green_text` `#0E6E45` (`tokens.rs:186`, `success_fg` at `button.rs:868`), which
    // clears the floor at roughly 6:1 while staying the accent in the dark theme. It is
    // also the right semantic: something good is available, not something wrong.
    //
    // Every other state keeps `Panel` deliberately. Installing/Restarting already read as
    // busy through `loading(busy)`, and Failed already reads through its retry label —
    // accenting those would advertise an action that is either underway or just refused.
    let variant = if matches!(state, UpdateState::Available(_)) {
        MoonButtonVariant::Green
    } else {
        MoonButtonVariant::Panel
    };
    div()
        .id("terminal-update-tooltip")
        .debug_selector(|| "terminal-update".into())
        .flex_none()
        .tooltip(crate::panels::common::text_tooltip(tooltip))
        .child(
            MoonButton::new("terminal-update")
                .when(label.is_empty(), |button| {
                    button.leading_icon(moon_ui::MoonButtonIconSlot::new("icons/arrow-up.svg"))
                })
                .label(label)
                .variant(variant)
                .loading(state.busy())
                .on_click(on_click)
                .render(),
        )
}

#[cfg(test)]
mod tests;
