//! Persisted Strategies display preferences and the controls that edit them.
//!
//! The settings popover owns only process-lifetime open state. Active-only is edited from the
//! filter row, and parameter mode from the parameters-pane header, because users change both while
//! reading their respective panes. All controls are built here so each preference keeps one
//! authority: every control reads resolved view state and writes its own optional `layout.toml`
//! key through the shared layout coordinator.

use gpui::*;
use moon_core::config::layout::{
    STRATEGIES_TREE_TEXT_STEP_DEFAULT, STRATEGIES_TREE_TEXT_STEP_MAX,
    STRATEGIES_TREE_TEXT_STEP_MIN, WindowLayout, clamp_strategies_tree_text_step,
};
use moon_ui::{
    MoonCheckbox, MoonGroupBox, MoonPalette, MoonPopover, MoonPopoverPlacement, MoonStepper,
    MoonTheme, h_flex, v_flex,
};
use rust_i18n::t;

use super::StrategiesView;
use crate::design;
use crate::panels::{
    COMPACT_CHECKBOX_WEIGHT, POPUP_GROUP_CAPTION_FONT, popup_close_button, popup_gear_trigger,
    popup_group, popup_group_inset_px, popup_title,
};

#[cfg(test)]
mod tests;

/// Resolved display preferences of the Strategies window.
///
/// `Eq` is dropped from the derive because `tree_text_step` is an `f32`; every other field stays
/// bool-typed and would still support it, but the struct derives as a whole.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct StrategiesPrefs {
    /// Whether core roots are grouped under exchange headings.
    pub(super) group_by_venue: bool,
    /// Whether unchecked live strategies are hidden from the tree.
    pub(super) active_only: bool,
    /// Local text-size step for the tree pane, on top of the global legacy font-delta channel.
    pub(super) tree_text_step: f32,
    /// Whether the parameters pane shows every section at once instead of one.
    pub(super) params_full: bool,
    /// Whether section and field rows carry the localized human name under Moonbot's identifier.
    pub(super) human_labels: bool,
    /// Whether a Compact core's root row carries the "Compact" badge.
    pub(super) compact_badge: bool,
    /// Whether focusing a formula field opens the formula-helper chip column beside the fields.
    pub(super) formula_helper: bool,
}

impl Default for StrategiesPrefs {
    /// Return the defaults applied when neither optional layout key has been written.
    ///
    /// Grouping preserves the established exchange hierarchy, active-only stays off so an upgrade
    /// does not silently hide strategies that were visible before the preference existed, the tree
    /// text step ships at zero so the pane renders at exactly the theme base, and full mode stays
    /// off for the same reason as active-only: an upgrade must not silently change what the pane
    /// shows. Human labels ship ON: they arrived on by construction, so keeping them is what
    /// leaves the pane unchanged. The Compact badge ships ON as a new display feature: it decorates
    /// rows that are already there and draws nothing on a core that is not Compact.
    ///
    /// The formula helper ships OFF, the one deliberate exception to "a display feature ships
    /// ON": the column opened by itself on every formula field and took a fixed slice of the
    /// pane from the fields, and the developer decided (#1524) that an upgrade hides it for
    /// everyone. Whoever wants the chips back turns them on once, and that choice is stored.
    fn default() -> Self {
        Self {
            group_by_venue: true,
            active_only: false,
            tree_text_step: STRATEGIES_TREE_TEXT_STEP_DEFAULT,
            params_full: false,
            human_labels: true,
            compact_badge: true,
            formula_helper: false,
        }
    }
}

impl StrategiesPrefs {
    /// Resolve saved optional values over the shipped defaults.
    ///
    /// Args:
    ///     layout: Persisted window layout.
    ///
    /// Returns:
    ///     Saved values, with each absent key retaining its own default.
    pub(super) fn restore(layout: &WindowLayout) -> Self {
        let mut prefs = Self::default();
        for row in &PREF_ROWS {
            if let Some(saved) = (row.saved)(layout) {
                (row.set)(&mut prefs, saved);
            }
        }
        prefs.tree_text_step = layout.strategies_tree_text_step();
        prefs
    }
}

/// One editable preference and the single layout key that persists it.
struct PrefRow {
    /// Stable element-identity suffix within the popup.
    id: &'static str,
    /// Locale key of the group caption this row belongs under.
    group: &'static str,
    /// Locale key of the descriptive checkbox label.
    label: &'static str,
    /// Read the resolved value from the view-owned preferences.
    read: fn(&StrategiesPrefs) -> bool,
    /// Apply a value to the view-owned preferences.
    set: fn(&mut StrategiesPrefs, bool),
    /// Read this preference's optional persisted value.
    saved: fn(&WindowLayout) -> Option<bool>,
    /// Write only this preference's optional persisted value.
    store: fn(&mut WindowLayout, bool),
}

/// Caption of the popup's display-preferences group.
const DISPLAY_GROUP: &str = "strat.settings.display";

/// Group core roots under exchange headings.
const GROUP_BY_VENUE: PrefRow = PrefRow {
    id: "group-by-venue",
    group: DISPLAY_GROUP,
    label: "strat.settings.group_by_venue",
    read: |prefs| prefs.group_by_venue,
    set: |prefs, value| prefs.group_by_venue = value,
    saved: |layout| layout.strategies_group_by_venue,
    store: |layout, value| layout.strategies_group_by_venue = Some(value),
};

/// Hide unchecked live strategies from the tree.
///
/// Edited from the filter row rather than the popup — it is a filter the user flips while reading
/// the tree — and named rather than indexed, so the writers that reach it cannot be repointed at
/// another preference by reordering a table.
const ACTIVE_ONLY: PrefRow = PrefRow {
    id: "active-only",
    group: DISPLAY_GROUP,
    label: "strat.settings.active_only",
    read: |prefs| prefs.active_only,
    set: |prefs, value| prefs.active_only = value,
    saved: |layout| layout.strategies_active_only,
    store: |layout, value| layout.strategies_active_only = Some(value),
};

/// Whether the parameters pane shows every section at once instead of one.
///
/// Edited from the parameters-pane header's mode switch rather than the popup, carrying the same
/// "edited elsewhere, persisted here" rationale as [`ACTIVE_ONLY`].
const PARAMS_FULL: PrefRow = PrefRow {
    id: "params-full",
    group: DISPLAY_GROUP,
    label: "strat.settings.params_full",
    read: |prefs| prefs.params_full,
    set: |prefs, value| prefs.params_full = value,
    saved: |layout| layout.strategies_params_full,
    store: |layout, value| layout.strategies_params_full = Some(value),
};

/// Show the localized human name under Moonbot's own identifier on section and field rows.
///
/// Off, a section reads `Main` instead of `Main · Основные` and a field row keeps only the name
/// the core speaks; the help tooltip stays either way.
const HUMAN_LABELS: PrefRow = PrefRow {
    id: "human-labels",
    group: DISPLAY_GROUP,
    label: "strat.settings.human_labels",
    read: |prefs| prefs.human_labels,
    set: |prefs, value| prefs.human_labels = value,
    saved: |layout| layout.strategies_human_labels,
    store: |layout, value| layout.strategies_human_labels = Some(value),
};

/// The human-labels preference as the layout holds it, for a section heading drawn outside the
/// Strategies window — the tuner's Entry/Exit grid names its sections as this window does.
pub(crate) fn human_labels(layout: &moon_core::config::WindowLayout) -> bool {
    (HUMAN_LABELS.saved)(layout).unwrap_or_else(|| StrategiesPrefs::default().human_labels)
}

/// Mark a Compact core's root row with the "Compact" badge — a core that loads only its checked
/// strategies' whitelisted markets, which is what an edit in this window changes.
const COMPACT_BADGE: PrefRow = PrefRow {
    id: "compact-badge",
    group: DISPLAY_GROUP,
    label: "strat.settings.compact_badge",
    read: |prefs| prefs.compact_badge,
    set: |prefs, value| prefs.compact_badge = value,
    saved: |layout| layout.strategies_compact_badge,
    store: |layout, value| layout.strategies_compact_badge = Some(value),
};

/// Open the formula-helper chip column when a formula field takes focus in per-section mode.
///
/// One checkbox covers the whole column, for every formula field alike; the chips themselves and
/// what a click on one appends stay as they are. Full mode never draws the column either way.
const FORMULA_HELPER: PrefRow = PrefRow {
    id: "formula-helper",
    group: DISPLAY_GROUP,
    label: "strat.settings.formula_helper",
    read: |prefs| prefs.formula_helper,
    set: |prefs, value| prefs.formula_helper = value,
    saved: |layout| layout.strategies_formula_helper,
    store: |layout, value| layout.strategies_formula_helper = Some(value),
};

/// Every preference, in the order `restore` resolves them. Persistence covers all of them wherever
/// their control lives.
const PREF_ROWS: [&PrefRow; 6] = [
    &GROUP_BY_VENUE,
    &ACTIVE_ONLY,
    &PARAMS_FULL,
    &HUMAN_LABELS,
    &COMPACT_BADGE,
    &FORMULA_HELPER,
];

/// The subset the settings popup renders, in display order.
const POPUP_ROWS: [&PrefRow; 4] = [
    &GROUP_BY_VENUE,
    &HUMAN_LABELS,
    &COMPACT_BADGE,
    &FORMULA_HELPER,
];

impl StrategiesView {
    /// Apply and persist one Strategies display preference.
    ///
    /// Args:
    ///     row: Preference metadata that owns the resolved and persisted fields.
    ///     value: New resolved value.
    ///     cx: View context used to update shared layout state and repaint.
    ///
    /// Returns:
    ///     Nothing; an unchanged value exits without touching layout state.
    fn write_pref(&mut self, row: &PrefRow, value: bool, cx: &mut Context<Self>) {
        if (row.read)(&self.prefs) == value {
            return;
        }
        (row.set)(&mut self.prefs, value);
        self.filter.active_only = self.prefs.active_only;
        let store = row.store;
        self.backend.update(cx, |backend, _| {
            store(&mut backend.layout, value);
            backend.layout_dirty = true;
        });
        cx.notify();
    }

    /// Apply and persist active-only from the filter-row toggle.
    ///
    /// Args:
    ///     value: New resolved value.
    ///     cx: View context used to persist and repaint when the preference changes.
    ///
    /// Returns:
    ///     Nothing; the shared setter ignores an unchanged value.
    fn set_active_only(&mut self, value: bool, cx: &mut Context<Self>) {
        self.write_pref(&ACTIVE_ONLY, value, cx);
        // `write_pref` already repaints; only a changed selection needs saving.
        if self.prune_selection_to_filter(cx) {
            self.persist_session(cx);
        }
    }

    /// Apply and persist the Strategies tree's local text-size step.
    ///
    /// A sibling of [`write_pref`](Self::write_pref) rather than a generalization of it:
    /// `PrefRow` is bool-typed in all four of its function-pointer fields and
    /// [`pref_group`] builds a `MoonCheckbox` from every row it walks, so folding a numeric
    /// stepper preference into that table would change what every existing row means.
    ///
    /// Args:
    ///     value: New step from the stepper control, not yet clamped.
    ///     cx: View context used to persist and repaint when the preference changes.
    ///
    /// Returns:
    ///     Nothing; an unchanged clamped value exits without touching layout state.
    fn set_tree_text_step(&mut self, value: f32, cx: &mut Context<Self>) {
        let value = clamp_strategies_tree_text_step(value);
        if self.prefs.tree_text_step == value {
            return;
        }
        self.prefs.tree_text_step = value;
        self.backend.update(cx, |backend, _| {
            backend.layout.strategies_tree_text_step = Some(value);
            backend.layout_dirty = true;
        });
        cx.notify();
    }

    /// Apply and persist the parameters-pane display mode from its header switch.
    ///
    /// Args:
    ///     value: `true` for full mode, `false` for per-section mode.
    ///     cx: View context used to persist and repaint when the preference changes.
    ///
    /// Returns:
    ///     Nothing; the shared setter ignores an unchanged value.
    pub(super) fn set_params_full(&mut self, value: bool, cx: &mut Context<Self>) {
        self.write_pref(&PARAMS_FULL, value, cx);
    }

    /// Build the filter-row active-only toggle: a labelled `Sm` checkbox.
    ///
    /// The caption is the checkbox's own MoonUI label, so a press on the box or the caption writes
    /// the same preference, and the control carries one tooltip spelling the preference out in full.
    ///
    /// Args:
    ///     cx: View context used to read the resolved preference and wire the callback.
    ///
    /// Returns:
    ///     The checkbox as one flex-none control.
    pub(super) fn active_only_toggle(&self, cx: &Context<Self>) -> AnyElement {
        let checked = (ACTIVE_ONLY.read)(&self.prefs);
        let view = cx.entity();
        div()
            .id("strategies-active-only")
            .flex_none()
            .tooltip(crate::panels::common::text_tooltip(
                t!(ACTIVE_ONLY.label).to_string(),
            ))
            .child(
                // The caption is the checkbox's own label, so a press on either toggles it.
                MoonCheckbox::new("strategies-active-only-mark")
                    .label(t!("strat.active_only").to_string())
                    .checked(checked)
                    .on_change(move |value: &bool, _window, app| {
                        let value = *value;
                        view.update(app, |this, cx| this.set_active_only(value, cx));
                    }),
            )
            .into_any_element()
    }

    /// Disable active-only through the same persisted setter used by the popup.
    ///
    /// Args:
    ///     cx: View context used to persist and repaint when the preference changes.
    ///
    /// Returns:
    ///     Nothing; the shared setter handles the already-disabled case.
    pub(super) fn disable_active_only_for_reveal(&mut self, cx: &mut Context<Self>) {
        self.set_active_only(false, cx);
    }

    /// Close the settings popup when it is currently open.
    ///
    /// Args:
    ///     cx: View context used to repaint after the state change.
    ///
    /// Returns:
    ///     Nothing; an already-closed popup exits without repainting.
    fn close_settings(&mut self, cx: &mut Context<Self>) {
        if !self.settings_open {
            return;
        }
        self.settings_open = false;
        cx.notify();
    }

    /// Build the settings popover anchored to its gear trigger.
    ///
    /// Args:
    ///     trigger: Button the popover anchors to.
    ///     palette: Active MoonUI palette.
    ///     cx: View context used to read preferences and wire callbacks.
    ///
    /// Returns:
    ///     The trigger with its controlled popover attached.
    pub(super) fn settings_popover(
        &self,
        trigger: impl IntoElement,
        palette: MoonPalette,
        cx: &Context<Self>,
    ) -> MoonPopover {
        let view = cx.entity();
        let mut popover = MoonPopover::new("strategies-settings-popover")
            .placement(MoonPopoverPlacement::BottomEnd)
            .close_on_content_click(false)
            .open(self.settings_open)
            .on_open_change({
                let view = view.clone();
                move |open, _window, app| {
                    view.update(app, |this, cx| {
                        this.settings_open = open;
                        cx.notify();
                    });
                }
            })
            .trigger(trigger);
        if !self.settings_open {
            return popover;
        }
        popover = popover
            .content_width(settings_content_width(cx))
            .content(settings_content(self.prefs, view, palette, cx));
        popover
    }
}

/// Measure the current locale's popup content at the metrics used to render it.
///
/// MoonPopover adds its own padding and border to this content width. The group-frame inset and
/// compact checkbox mark/gap are included here because they sit inside that content box.
///
/// Args:
///     cx: Application context providing locale, typography, and UI scaling.
///
/// Returns:
///     Rendered content-box width that keeps every title, caption, checkbox label, and stepper
///     label visible.
fn settings_content_width(cx: &App) -> f32 {
    let tokens = MoonTheme::active_tokens(cx);
    let title = t!("strat.settings.title");
    let group = t!(DISPLAY_GROUP);
    let title_width = popup_text_width(cx, &title, tokens.typography.mono_font_size, 400.0);
    // Measured MONO on purpose, unlike every other run in this function. This caption is rendered
    // by `popup_group` -> `MoonGroupBox::title()`, which MoonUI builds as `MoonText.mono(true)`
    // (`moon/group_box.rs:98-104`) with no builder override -- so the popup's own `ui_font()` root
    // never reaches it. Measure it proportionally and the width would describe a caption that is
    // not the one drawn.
    let group_width = design::ui_text_width(cx, &group, POPUP_GROUP_CAPTION_FONT, 600.0, true);
    let checkbox_label_width = POPUP_ROWS
        .iter()
        .map(|row| checkbox_face_width(cx, &t!(row.label), COMPACT_CHECKBOX_WEIGHT))
        .fold(0.0_f32, f32::max);
    let checkbox_leading = f32::from(design::ui_px(
        cx,
        crate::panels::common::CHECKBOX_METRICS.mark + crate::panels::common::CHECKBOX_METRICS.gap,
    ));
    let text_step_label_width = checkbox_face_width(cx, &t!("strat.settings.text_step"), 400.0);
    // Reserve the stepper's full width at the control tier; buttons and value cell share UI zoom.
    let height = design::CONTROL_TIER.control_metrics().height;
    // Match the stepper's value-width ratio at that tier; all widths follow UI zoom. The gap
    // between the checkbox mark and its label is the control tier's as well.
    let ratio = 52.0 / 22.0;
    let stepper_reserve_px = tokens
        .ui(height * 2.0 + (height * ratio).round() + crate::panels::common::CHECKBOX_METRICS.gap);
    settings_content_width_value(
        title_width,
        group_width,
        checkbox_label_width,
        checkbox_leading,
        text_step_label_width,
        stepper_reserve_px,
        popup_group_inset_px(cx),
    )
}

/// Measure one popup text run in the family this popup actually renders in.
///
/// The tree pane root stays `.font_family(design::mono())`, but `settings_content`'s own root now
/// applies `.font_family(design::ui_font())` on top of it, so every measurement here must use
/// the same proportional family the renderer will use — this is the only [`design::ui_text_width`]
/// call left in this file, so the family cannot diverge per call site again. It resolves through
/// the theme's UI TOKEN (`mono = false` -> `MoonTheme::active_tokens(cx).font_family(false)`,
/// `design::measure_font`), not the [`design::ui_font`] literal the popup root reaches for: if the
/// token ever stops being Inter, this measurement follows it, and the root's literal becomes
/// the thing to report.
///
/// Args:
///     cx: Application context providing active tokens and the text system.
///     text: Text to measure.
///     base_size: Unscaled base font size.
///     weight: Font weight represented as the GPUI numeric value.
///
/// Returns:
///     The summed glyph-advance estimate in pixels.
fn popup_text_width(cx: &App, text: &str, base_size: f32, weight: f32) -> f32 {
    design::ui_text_width(cx, text, base_size, weight, false)
}

/// Measure text set in the control-tier checkbox label's face, in the popup's proportional family.
///
/// That face follows the UI zoom but not the legacy font-delta channel (see
/// [`crate::panels::common::CHECKBOX_METRICS`]), so it is measured apart from
/// [`popup_text_width`], which adds that delta.
///
/// Args:
///     cx: Application context providing active tokens and the text system.
///     text: Text to measure.
///     weight: Font weight represented as the GPUI numeric value.
///
/// Returns:
///     The summed glyph-advance estimate in pixels.
fn checkbox_face_width(cx: &App, text: &str, weight: f32) -> f32 {
    design::ui_text_width_zoomed(
        cx,
        text,
        crate::panels::common::CHECKBOX_METRICS.font,
        weight,
        false,
    )
}

/// Pure arithmetic core of [`settings_content_width`], free of `cx` and the GPUI text system.
///
/// Split out so a later prover can assert on the `max`/`+` nesting directly: `title_w.max(group_
/// content + group_inset_px)`, never `(title_w.max(group_content)) + group_inset_px` — the two
/// read as nearly the same shape but diverge whenever the title alone is the wider of the two.
///
/// Args:
///     title_w: Measured popup title width.
///     group_caption_w: Measured display-group caption width.
///     widest_checkbox_label_w: Widest measured checkbox-row label width.
///     checkbox_leading_px: Reserved width of a checkbox's mark plus its label gap.
///     text_step_label_w: Measured tree-text-step row label width.
///     stepper_reserve_px: Reserved width of the tree-text-step row's stepper control.
///     group_inset_px: Reserved width of the group frame's own border and padding.
///
/// Returns:
///     Rendered content-box width that keeps every title, caption, checkbox label, and stepper
///     label visible.
fn settings_content_width_value(
    title_w: f32,
    group_caption_w: f32,
    widest_checkbox_label_w: f32,
    checkbox_leading_px: f32,
    text_step_label_w: f32,
    stepper_reserve_px: f32,
    group_inset_px: f32,
) -> f32 {
    let text_step_row_width = text_step_label_w + stepper_reserve_px;
    let group_content = group_caption_w
        .max(checkbox_leading_px + widest_checkbox_label_w)
        .max(text_step_row_width);
    title_w.max(group_content + group_inset_px)
}

/// Build the tree text-step row: its label, then a control-tier stepper.
///
/// A sibling of [`pref_group`]'s checkbox rows rather than a member of [`POPUP_ROWS`] — the
/// preference is numeric, not boolean, so it cannot share `PrefRow`'s bool-typed function
/// pointers.
///
/// Args:
///     prefs: Values displayed by the stepper.
///     view: Strategies entity receiving edits.
///     cx: Application context supplying scaled geometry.
///
/// Returns:
///     The label and stepper as one row spanning the group's full width.
fn tree_text_step_row(
    prefs: StrategiesPrefs,
    view: &Entity<StrategiesView>,
    cx: &App,
) -> AnyElement {
    let view = view.clone();
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(design::ui_px(
                    cx,
                    crate::panels::common::CHECKBOX_METRICS.font,
                ))
                .child(t!("strat.settings.text_step").to_string()),
        )
        .child(
            MoonStepper::new("strategies-tree-text-step")
                .min(STRATEGIES_TREE_TEXT_STEP_MIN)
                .max(STRATEGIES_TREE_TEXT_STEP_MAX)
                .step(1.0)
                .precision(0)
                .value(prefs.tree_text_step)
                .on_change(move |value: f32, _window, app| {
                    view.update(app, |this, cx| this.set_tree_text_step(value, cx));
                }),
        )
        .into_any_element()
}

/// Build the shared gear trigger for the Strategies settings popup.
///
/// Args:
///     open: Whether the popup is currently showing.
///
/// Returns:
///     A shared icon-only settings trigger with localized tooltip text.
pub(super) fn settings_trigger(open: bool) -> impl IntoElement {
    popup_gear_trigger(
        "strategies-settings",
        t!("strat.settings.title").to_string(),
        open,
    )
}

/// Render the popup body from the current resolved preferences.
///
/// Args:
///     prefs: Values displayed by the checkboxes.
///     view: Strategies entity receiving edits.
///     palette: Active MoonUI palette.
///     cx: Application context supplying scaled geometry.
///
/// Returns:
///     Title row and the display-preferences group.
fn settings_content(
    prefs: StrategiesPrefs,
    view: Entity<StrategiesView>,
    palette: MoonPalette,
    cx: &App,
) -> AnyElement {
    // MoonPopover owns the surface chrome; this root supplies only content and spacing. Every
    // title, caption, and checkbox label here is prose, so the popup flips to the UI face on
    // its own root rather than inheriting the tree pane's mono.
    v_flex()
        .id("strategies-settings-popup")
        .w_full()
        .font_family(design::ui_font())
        .gap(design::ui_px(cx, 8.0))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .child(popup_title(t!("strat.settings.title"), palette, cx))
                .child(popup_close_button("strategies-settings-close", {
                    let view = view.clone();
                    move |_, _window, app: &mut App| {
                        view.update(app, |this, cx| this.close_settings(cx));
                    }
                })),
        )
        .child(
            pref_group("strategies-display", DISPLAY_GROUP, prefs, &view)
                .child(tree_text_step_row(prefs, &view, cx)),
        )
        .into_any_element()
}

/// Build one captioned group from the rows in [`POPUP_ROWS`] that sit under this caption.
///
/// Args:
///     id: Stable group-box identity.
///     caption: Locale key shared by the group's rows.
///     prefs: Values displayed by the checkboxes.
///     view: Strategies entity receiving edits.
///
/// Returns:
///     Compact checkbox rows in preference-table order.
fn pref_group(
    id: &'static str,
    caption: &'static str,
    prefs: StrategiesPrefs,
    view: &Entity<StrategiesView>,
) -> MoonGroupBox {
    popup_group(id, t!(caption).to_string()).children(
        POPUP_ROWS
            .iter()
            .filter(|row| row.group == caption)
            .map(|row| {
                let target = view.clone();
                // `row` is a `&'static PrefRow`, so the handler carries the row itself instead of
                // an index back into the table.
                let row = *row;
                MoonCheckbox::new(SharedString::from(format!("strategies-pref-{}", row.id)))
                    .label(t!(row.label).to_string())
                    .checked((row.read)(&prefs))
                    .on_change(move |checked: &bool, _window, app| {
                        let checked = *checked;
                        target.update(app, |this, cx| this.write_pref(row, checked, cx));
                    })
                    .into_any_element()
            }),
    )
}
