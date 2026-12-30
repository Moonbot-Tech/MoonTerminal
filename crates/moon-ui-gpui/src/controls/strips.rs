//! Order-size (F1-F6) and fixed-sell (S1-S6) preset strips with native click, double-click,
//! Ctrl+wheel, tooltip, and inline-edit behavior.

use gpui::*;
use moon_core::feed::ClientSettingsEdit;
use moon_core::session::CoreId;
use moon_core::util::fmt::{Form, short};
use moon_ui::{
    MoonAccent, MoonInput, MoonInputState, MoonSegmentDensity, MoonSegmentItem,
    MoonSegmentedControl,
};
use rust_i18n::t;

use super::fmt::{fmt_sell_pct, scroll_dy, wheel_step};
use crate::{Backend, design, shell::Shell};

/// Base floor for a preset cell's fitted width.
const MIN_CELL_W: f32 = 34.0;
/// Base ceiling for a preset cell's fitted width.
///
/// An anomalous value cannot stretch the toolbar across the window; MoonUI truncates only the
/// visible label while the inline editor still exposes the complete value.
const MAX_CELL_W: f32 = 104.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Action selected by an order-size preset click.
enum SizeClickAction {
    Select(usize),
    Edit(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Action selected by a fixed-sell preset click.
enum SellClickAction {
    SelectFixed(usize),
    EngageMain,
    Edit(usize),
}

impl SellClickAction {
    /// The group-exit edit this click writes.
    ///
    /// Opening the editor engages the edited slot. The first click of a double click has already
    /// run as a single one, and on the engaged slot it handed the sell back to the main take
    /// profit; without this the percentage just edited would not be the one orders sell at.
    ///
    /// Returns:
    ///     The slot selection or the main take-profit engagement.
    fn exit_edit(self) -> ClientSettingsEdit {
        match self {
            Self::SelectFixed(slot) => ClientSettingsEdit::SelectFixedSellSlot(slot),
            Self::EngageMain => ClientSettingsEdit::EngageMainTakeProfit,
            Self::Edit(index) => ClientSettingsEdit::SelectFixedSellSlot(index + 1),
        }
    }
}

/// Resolve an order-size click without coupling click-count semantics to backend mutation.
///
/// Args:
///     index: Zero-based preset index.
///     click_count: Native click count reported by GPUI.
///
/// Returns:
///     Selection for a single click or inline editing for a double-or-later click.
fn size_click_action(index: usize, click_count: usize) -> SizeClickAction {
    if click_count >= 2 {
        SizeClickAction::Edit(index)
    } else {
        SizeClickAction::Select(index)
    }
}

/// Resolve a fixed-sell click without coupling click-count semantics to backend mutation.
///
/// Args:
///     index: Zero-based preset index.
///     selected_slot: Currently engaged one-based fixed-sell slot.
///     click_count: Native click count reported by GPUI.
///
/// Returns:
///     Inline editing for a double-or-later click, main take profit when the active slot is clicked,
///     or the one-based fixed-sell slot to engage.
fn sell_click_action(
    index: usize,
    selected_slot: Option<usize>,
    click_count: usize,
) -> SellClickAction {
    if click_count >= 2 {
        SellClickAction::Edit(index)
    } else if selected_slot == Some(index + 1) {
        SellClickAction::EngageMain
    } else {
        SellClickAction::SelectFixed(index + 1)
    }
}

/// Return the direction of one preset step, or `None` when the gesture must not edit a value.
///
/// Ctrl prevents an ordinary toolbar scroll from rewriting trading parameters. A non-zero
/// vertical delta excludes horizontal trackpad gestures.
///
/// Args:
///     modifiers: Keyboard modifiers captured with the wheel event.
///     delta: Two-dimensional wheel or trackpad delta.
///
/// Returns:
///     `Some(true)` for an upward step, `Some(false)` for a downward step, or `None`.
fn wheel_step_dir(modifiers: Modifiers, delta: ScrollDelta) -> Option<bool> {
    if !modifiers.control {
        return None;
    }
    let dy = scroll_dy(delta);
    if dy == 0.0 {
        return None;
    }
    Some(dy > 0.0)
}

/// Keep the previous window of F1–F6 cells until a slot outside it needs to be seen.
/// Reveal the input last so it stays mounted when both targets cannot fit together.
pub(super) fn size_slots(
    first: usize,
    count: usize,
    selected: usize,
    editing: Option<usize>,
) -> std::ops::Range<usize> {
    let count = count.min(6);
    if count == 0 {
        return 0..0;
    }
    let reveal = |start: usize, slot: usize| {
        let slot = slot.min(5);
        start.clamp((slot + 1).saturating_sub(count), slot.min(6 - count))
    };
    let start = reveal(first, selected);
    let start = editing.map_or(start, |slot| reveal(start, slot));
    start..start + count
}

/// Preset items fitted by MoonUI before the toolbar computes its row budget.
///
/// Rendering and budgeting consume the same resolved items, so Terminal does not mirror segment
/// padding, gaps, selected text weight, truncation, or pixel rounding. The size strip keeps
/// the same addresses while the selected amount and inline editor remain visible.
pub(super) struct FittedCells {
    items: [MoonSegmentItem; 6],
    /// One mapping for measurement, rendering, tooltips and input. Slot numbers never change.
    slots: std::ops::Range<usize>,
    /// Density the items were fitted at. The control must use the same one.
    density: MoonSegmentDensity,
}

impl FittedCells {
    /// Fit the preset labels through MoonUI at regular density.
    ///
    /// Args:
    ///     cx: Application context used by MoonUI for theme-aware measurement.
    ///     labels: The six complete preset values.
    ///     count: How many leading cells the strip draws; clamped to six.
    ///
    /// Returns:
    ///     Fitted items with stable, pre-render resolved widths.
    pub(super) fn fit(cx: &App, labels: [String; 6], count: usize) -> Self {
        Self::fit_density(cx, labels, count, MoonSegmentDensity::Regular)
    }

    /// Fit the preset labels at one segment density.
    ///
    /// Density is applied before [`MoonSegmentItem::fit_width`], so the resolved width includes
    /// the chrome the control will draw.
    ///
    /// Args:
    ///     cx: Application context used by MoonUI for theme-aware measurement.
    ///     labels: The six complete preset values.
    ///     count: How many leading cells the strip draws; clamped to six.
    ///     density: Cell density. Compact drops the inter-cell gap and the side padding.
    ///
    /// Returns:
    ///     Fitted items with stable, pre-render resolved widths.
    pub(super) fn fit_density(
        cx: &App,
        labels: [String; 6],
        count: usize,
        density: MoonSegmentDensity,
    ) -> Self {
        Self {
            items: labels.map(|label| {
                MoonSegmentItem::new("", label)
                    .density(density)
                    .fit_width(cx, MIN_CELL_W, MAX_CELL_W)
            }),
            slots: 0..count.min(6),
            density,
        }
    }

    /// Keep the fitted widths and draw fewer leading cells.
    ///
    /// Dropping the tail does not measure again: the cells were fitted once for this density.
    ///
    /// Args:
    ///     count: How many leading cells to keep, clamped to the cells already drawn.
    ///
    /// Returns:
    ///     The same fitted items with a shorter drawn prefix.
    pub(super) fn with_count(&self, count: usize) -> Self {
        Self {
            items: self.items.clone(),
            slots: 0..count.min(self.count()),
            density: self.density,
        }
    }

    /// Select the visible cells after this contraction has set their count.
    pub(super) fn for_size(
        mut self,
        first: usize,
        selected: usize,
        editing: Option<usize>,
    ) -> Self {
        self.slots = size_slots(first, self.count(), selected, editing);
        self
    }

    /// An empty row has no new address to remember.
    pub(super) fn first_slot(&self) -> Option<usize> {
        self.slots.clone().next()
    }

    /// Both the caption and its F-key tooltip name the real slot, even in a one-cell strip.
    pub(super) fn size_items(
        &self,
        sel: usize,
        interactive: bool,
    ) -> impl Iterator<Item = MoonSegmentItem> + '_ {
        let unit = super::toolbar::SIZE_UNIT;
        self.slots.clone().map(move |index| {
            self.items[index]
                .clone()
                .selected(sel == index)
                .disabled(!interactive)
                .tooltip(t!("toolbar.size_hint", n = index + 1, unit = unit).to_string())
        })
    }

    /// How many cells are drawn.
    ///
    /// Returns:
    ///     The drawn range length, `0..=6`.
    pub(super) fn count(&self) -> usize {
        self.slots.len()
    }

    /// Return the exact total width consumed by the drawn cells.
    ///
    /// Returns:
    ///     Combined fitted width in rendered pixels.
    pub(super) fn total_width(&self) -> f32 {
        self.items[self.slots.clone()]
            .iter()
            .map(MoonSegmentItem::resolved_width)
            .sum()
    }
}

/// Return the group's complete order-size labels, each a lone label (`500`, `1.5 k`).
///
/// The same spelling the chart prints the order in once it is placed, so a button and the line
/// it creates never name one size two ways.
///
/// Args:
///     values: Complete group-local USD-equivalent order-size values.
///
/// Returns:
///     Six formatted order-size labels.
pub(super) fn size_labels(values: [f64; 6]) -> [String; 6] {
    values.map(|v| short(v, Form::Label))
}

/// Return the group's complete fixed-sell percentage labels.
///
/// Args:
///     pcts: Complete group-local fixed-sell percentages.
///
/// Returns:
///     Six formatted percentage labels.
pub(super) fn sell_labels(pcts: [f64; 6]) -> [String; 6] {
    pcts.map(|pct| format!("{}%", fmt_sell_pct(pct)))
}

/// A detect can switch the active core before this frame is repainted.
/// Two cores using the same group presets still address the same values.
pub(super) fn preset_group<'a>(
    target: Option<&'a (String, Option<CoreId>)>,
    backend: &Backend,
    sell: bool,
) -> Option<&'a str> {
    let (group, shown) = target?;
    let owner = if sell {
        super::TradeMetric::Tp.target(backend, group)?.core
    } else {
        backend.size_owner(group)
    };
    (owner == *shown).then_some(group)
}

/// Build the order-size preset strip.
///
/// Single click selects and persists a preset, double click requests inline editing, and
/// Ctrl+wheel changes the value by its order of magnitude.
///
/// Args:
///     cells: MoonUI-fitted preset cells used by both rendering and toolbar budgeting.
///     sel: Selected zero-based preset index.
///     edit_ix: Zero-based cell to replace with the inline editor.
///     input: Shared editor state.
///     backend: Application state receiving edits.
///     target: Group and optional private owner shown in this frame. None disables the strip.
///     shell: The window that owns the editor.
///
/// Returns:
///     The configured segmented control.
pub(super) fn size_strip(
    cells: &FittedCells,
    sel: usize,
    edit_ix: Option<usize>,
    input: &Entity<MoonInputState>,
    backend: Entity<Backend>,
    target: Option<(String, Option<CoreId>)>,
    shell: Entity<Shell>,
) -> impl IntoElement {
    let interactive = target.is_some();
    let items = cells.size_items(sel, interactive);

    let click_backend = backend.clone();
    let click_target = target.clone();
    let click_slots = cells.slots.clone();
    let wheel_slots = cells.slots.clone();
    let mut segment = MoonSegmentedControl::new("toolbar-size-presets")
        .accent(MoonAccent::Amber)
        .density(cells.density)
        .items(items)
        .on_click(move |cell, event, window, app| {
            let Some(index) = click_slots.clone().nth(cell) else {
                return;
            };
            let Some(group) = preset_group(click_target.as_ref(), click_backend.read(app), false)
            else {
                return;
            };
            match size_click_action(index, event.click_count()) {
                SizeClickAction::Select(index) => click_backend.update(app, |backend, cx| {
                    backend.set_order_size_sel(group, index);
                    backend.order_size_rev = backend.order_size_rev.wrapping_add(1);
                    cx.notify();
                }),
                SizeClickAction::Edit(index) => {
                    shell.update(app, |s, cx| s.open_preset_edit(index, false, window, cx))
                }
            }
        })
        .on_scroll(move |cell, event, _, app| {
            let Some(index) = wheel_slots.clone().nth(cell) else {
                return;
            };
            let Some(up) = wheel_step_dir(event.modifiers, event.delta) else {
                return;
            };
            let Some(group) = preset_group(target.as_ref(), backend.read(app), false) else {
                return;
            };
            backend.update(app, |backend, cx| {
                // Seed from the SAME resolution the write targets, not the group-local getter: a
                // relative Ctrl+wheel step must be computed against the value about to be
                // overwritten, or it silently replaces a core preset with a value derived from the
                // group's generation (goal A2 FIX-1).
                let (sizes, _) = backend.write_aligned_order_sizes(group);
                let current = sizes[index];
                let next = wheel_step(current, up, 1.0);
                if next != current {
                    backend.set_order_size_value(group, index, next);
                    backend.order_size_rev = backend.order_size_rev.wrapping_add(1);
                    cx.notify();
                }
            });
        });

    if let Some(cell) = edit_ix.and_then(|index| cells.slots.clone().position(|slot| slot == index))
    {
        segment = segment.replace_item(
            cell,
            MoonInput::new("toolbar-size-edit")
                .state(input)
                .size(design::INPUT_SIZE),
        );
    }
    crate::problem_report::covers::covered_cell(segment.render())
}

/// Build the fixed-sell preset strip beside the main take-profit button.
///
/// Single click engages a slot (or restores main TP when clicking the active slot), double click
/// engages the slot and requests inline editing, and Ctrl+wheel changes the group-owned
/// percentage. Manual-strategy mode disables all cells because the toolbar passes `None`.
///
/// Args:
///     cells: MoonUI-fitted preset cells used by both rendering and toolbar budgeting.
///     sel_slot: Selected one-based fixed-sell slot.
///     edit_ix: Zero-based cell to replace with the inline editor.
///     input: Shared editor state.
///     backend: Application state receiving edits.
///     target: Group and optional private owner shown in this frame. None disables the strip.
///     shell: The window that owns the editor.
///
/// Returns:
///     The configured segmented control.
pub(super) fn sell_strip(
    cells: &FittedCells,
    sel_slot: Option<usize>,
    edit_ix: Option<usize>,
    input: &Entity<MoonInputState>,
    backend: Entity<Backend>,
    target: Option<(String, Option<CoreId>)>,
    shell: Entity<Shell>,
) -> impl IntoElement {
    let interactive = target.is_some();
    let items = (0..cells.count()).map(|index| {
        let mut item = cells.items[index]
            .clone()
            .selected(sel_slot == Some(index + 1))
            .disabled(!interactive);
        if interactive {
            item = item.tooltip(t!("toolbar.sell_hint", n = index + 1).to_string());
        }
        item
    });

    let click_backend = backend.clone();
    let click_target = target.clone();
    let mut segment = MoonSegmentedControl::new("toolbar-sell-presets")
        .accent(MoonAccent::Blue)
        .density(cells.density)
        .items(items)
        .on_click(move |index, event, window, app| {
            let Some(group) = preset_group(click_target.as_ref(), click_backend.read(app), true)
            else {
                return;
            };
            let action = sell_click_action(index, sel_slot, event.click_count());
            click_backend.update(app, |backend, cx| {
                backend.edit_group_exit(group, action.exit_edit());
                backend.order_size_rev = backend.order_size_rev.wrapping_add(1);
                cx.notify();
            });
            if let SellClickAction::Edit(index) = action {
                shell.update(app, |s, cx| s.open_preset_edit(index, true, window, cx));
            }
        })
        .on_scroll(move |index, event, _, app| {
            let Some(up) = wheel_step_dir(event.modifiers, event.delta) else {
                return;
            };
            let Some(group) = preset_group(target.as_ref(), backend.read(app), true) else {
                return;
            };
            backend.update(app, |backend, cx| {
                // Seed from the SAME resolution the write targets, not the group-local getter: a
                // relative Ctrl+wheel step must be computed against the S-slot value about to be
                // overwritten, not the group's generation while the write lands on the core's
                // (goal A2 FIX-2).
                let current = backend.write_aligned_group_exit(group).fixed_sell_pcts[index];
                let next = wheel_step(current, up, 0.5);
                if next != current {
                    backend.edit_group_exit(
                        group,
                        ClientSettingsEdit::SetFixedSellPct {
                            slot: index + 1,
                            pct: next,
                        },
                    );
                    backend.order_size_rev = backend.order_size_rev.wrapping_add(1);
                    cx.notify();
                }
            });
        });

    if let Some(index) = edit_ix.filter(|index| interactive && *index < cells.count()) {
        segment = segment.replace_item(
            index,
            crate::problem_report::covers::covered_input(
                input,
                MoonInput::new("toolbar-sell-edit")
                    .state(input)
                    .size(design::INPUT_SIZE),
            ),
        );
    }
    segment.render()
}

/// Test-only reads. They stay below the wheel handlers: a source test cuts the file at the
/// first `#[cfg(test)]`, and that cut must still contain both production wheel gates.
#[cfg(test)]
impl FittedCells {
    /// Density the items were fitted at.
    pub(super) fn density(&self) -> MoonSegmentDensity {
        self.density
    }

    /// The drawn cells, in order.
    pub(super) fn drawn_items(&self) -> impl Iterator<Item = MoonSegmentItem> + '_ {
        self.items[self.slots.clone()].iter().cloned()
    }
}

#[cfg(test)]
mod tests;
