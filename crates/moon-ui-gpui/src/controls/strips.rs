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
use std::cell::Cell;

use super::fmt::{fmt_sell_pct, scroll_dy, wheel_step};
use super::toolbar::{EditorHost, PresetField};
use crate::window::input_hook::window_owns_pointer;
use crate::{Backend, design};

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

/// One snapshot of the selection, active input and the actual grants for this window.
/// A placement's hover belongs to its mounted control, never to a discarded width probe.
#[derive(Clone, Copy)]
pub(super) struct SizeFocus {
    selected: usize,
    editing: Option<usize>,
    button: Option<usize>,
    allowed: [bool; 6],
}

impl SizeFocus {
    /// Use the same grants for every contraction and the minimum zoom budget.
    pub(super) fn new(
        selected: usize,
        editing: Option<usize>,
        slots: crate::backend::bars::TradeSlots,
    ) -> Self {
        Self {
            selected: selected.min(5),
            editing: editing.filter(|&i| i < 6),
            button: slots.first_size_button,
            allowed: slots.sizes,
        }
    }

    /// Empty strips stay empty. Every visible strip needs a value, plus B1 for an own grant.
    pub(super) fn minimum(self) -> usize {
        1 + usize::from(self.button.is_some())
    }

    /// An inline input owns its address until it closes. Otherwise a late selection
    /// replaces only the last cell, leaving the earlier buttons within reach.
    fn last_slot(self, count: usize) -> usize {
        let last = count.max(self.minimum()) - 1;
        if let Some(slot) = self.editing.filter(|&slot| slot >= last) {
            slot
        } else if self.selected >= last {
            self.selected
        } else if count == 1 {
            self.button.unwrap_or(last)
        } else {
            last
        }
    }
}

/// Press and hover are distinct. A blur can repaint the tail before the pending
/// click on another column arrives, and leaving the window ends only the hover.
#[derive(Default)]
struct SizeTracking {
    held: Cell<Option<usize>>,
    pressed_tail: Cell<Option<(usize, usize)>>,
}

impl SizeTracking {
    /// Each column normally addresses its own slot. Only the last one can differ.
    fn accepts(&self, cell: usize, slot: usize) -> bool {
        let Some((last, pressed)) = self.pressed_tail.take() else {
            return false;
        };
        let original = if cell == last { pressed } else { cell };
        original == slot
    }

    /// Leaving the strip or the window restores the resting tail on the next draw.
    fn leave(owner: &Entity<Self>, cx: &mut App) {
        if owner.read(cx).held.take().is_some() {
            cx.notify(owner.entity_id());
        }
    }
}

/// Each painted placement owns its pointer state, including a duplicate in More.
pub(super) struct SizePointer {
    selected: usize,
    tracking: Entity<SizeTracking>,
}

/// Preset items fitted by MoonUI before the toolbar computes its row budget.
///
/// Rendering and budgeting consume the same resolved items, so Terminal does not mirror segment
/// padding, gaps, selected text weight, truncation, or pixel rounding.
#[derive(Clone)]
pub(super) struct FittedCells {
    items: [MoonSegmentItem; 6],
    /// Contiguous positions in the measured row, also absolute slots for fixed sells.
    slots: std::ops::Range<usize>,
    /// A size strip has one replaceable address, independent of the reserved width.
    tail: Option<usize>,
    /// Additional width reserved beyond the original last label, before any choice.
    pub(super) replacement_width: f32,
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

    /// Fit the requested prefix at one segment density.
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
            tail: None,
            replacement_width: 0.,
            density,
        }
    }

    /// A menu may be narrower than the six minimum cells. Split only between whole
    /// segments and retain the absolute index for the tooltip, edit, wheel and click.
    pub(super) fn lines(&self, room: f32) -> Vec<Self> {
        let mut cells = self.clone();
        let mut rows = Vec::new();
        let mut start = self.slots.start;
        let mut width = 0.;
        for index in self.slots.clone() {
            let item = self.items[index].resolved_width().min(room);
            cells.items[index] = self.items[index].clone().width(item);
            if index > start && width + item > room {
                rows.push(Self {
                    slots: start..index,
                    ..cells.clone()
                });
                start = index;
                width = 0.;
            }
            width += item;
        }
        if start < self.slots.end {
            rows.push(Self {
                slots: start..self.slots.end,
                ..cells
            });
        }
        rows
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
            tail: None,
            replacement_width: 0.,
            density: self.density,
        }
    }

    /// Charge the widest reachable replacement once. A refused shortcut cannot
    /// displace a sell button, and a valid one cannot move its neighbours.
    pub(super) fn for_size(&self, count: usize, focus: SizeFocus) -> Self {
        if count == 0 {
            return self.with_count(0);
        }
        let count = count.min(self.items.len());
        let mut cells = self.with_count(count.max(focus.minimum()));
        let last = cells.count() - 1;
        let tail = focus.last_slot(count);
        let width = self
            .items
            .iter()
            .enumerate()
            .skip(last)
            .filter(|(index, _)| *index == tail || focus.allowed[*index])
            .map(|(_, item)| item.resolved_width())
            .fold(0., f32::max);
        cells.replacement_width = (width - self.items[last].resolved_width()).max(0.);
        cells.items[last] = self.items[last].clone().width(width);
        cells.tail = Some(tail);
        cells
    }

    /// Keep the absolute index even when the last visible cell skips one or more slots.
    fn indices(&self) -> impl ExactSizeIterator<Item = usize> + Clone + use<> {
        let tail = self.tail;
        let end = self.slots.end;
        self.slots.clone().map(move |cell| {
            if cell + 1 == end {
                tail.unwrap_or(cell)
            } else {
                cell
            }
        })
    }

    /// The editor must replace the cell with its real address, including a substituted tail.
    pub(super) fn contains(&self, slot: usize) -> bool {
        self.indices().any(|index| index == slot)
    }

    /// Keep the substituted value until the pointer leaves the mounted strip. A new
    /// selection or input in the last column wins immediately, even during hover.
    pub(super) fn track_pointer(
        &mut self,
        editor: &EditorHost,
        selected: usize,
        editing: Option<usize>,
        allowed: [bool; 6],
        window: &mut Window,
        cx: &mut App,
    ) -> SizePointer {
        let owner = editor
            .place
            .as_ref()
            .map_or_else(|| window.current_view(), |p| p.mount);
        let tracking =
            window.use_keyed_state(("size-hover", owner), cx, |_, _| SizeTracking::default());
        let held = &tracking.read(cx).held;
        if let Some(slot) = held.get() {
            let last = self.count().saturating_sub(1);
            if window_owns_pointer(window)
                && selected < last
                && slot >= last
                && allowed[slot]
                && editing.is_none_or(|index| index < last)
            {
                self.tail = Some(slot);
            }
            held.set(self.tail);
        }
        SizePointer { selected, tracking }
    }

    /// The visible label and F-key tooltip use the same address as the click handler.
    pub(super) fn size_items(
        &self,
        sel: usize,
        interactive: bool,
        attached: bool,
    ) -> impl Iterator<Item = MoonSegmentItem> + '_ {
        self.slots
            .clone()
            .zip(self.indices())
            .map(move |(cell, index)| {
                self.items[index]
                    .clone()
                    .width(self.items[cell].resolved_width())
                    .selected(sel == index)
                    .disabled(!interactive)
                    .tooltip(size_hint(index, attached))
            })
    }

    /// How many cells are drawn.
    ///
    /// Returns:
    ///     The number of visible buttons, `0..=6`.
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

/// A shortcut or a preset switch may have removed the clicked cell since this frame was painted.
fn placed_group<'a>(
    target: Option<&'a (String, Option<CoreId>)>,
    backend: &Backend,
    place: Option<&super::toolbar::TradePlace>,
    index: usize,
    sell: bool,
) -> Option<&'a str> {
    let group = preset_group(target, backend, sell)?;
    super::toolbar::TradePlace::accepts_cell(place, backend, group, index, sell).then_some(group)
}

/// A detached strip has a working selector and wheel but no inline input.
fn size_hint(index: usize, attached: bool) -> String {
    let n = index + 1;
    if attached {
        t!("toolbar.size_hint", n = n, unit = super::toolbar::SIZE_UNIT).to_string()
    } else {
        t!("toolbar.detached_slot_hint", slot = format!("B{n}")).to_string()
    }
}

/// A second press on the active fixed sell returns to the main take profit.
fn sell_hint(index: usize, selected: bool, attached: bool) -> String {
    let n = index + 1;
    if attached {
        t!("toolbar.sell_hint", n = n).to_string()
    } else if selected {
        t!("toolbar.detached_main_tp_hint", n = n).to_string()
    } else {
        t!("toolbar.detached_slot_hint", slot = format!("S{n}")).to_string()
    }
}

/// Build the order-size preset strip.
///
/// Single click selects and persists a preset, double click requests inline editing, and
/// Ctrl+wheel changes the value by its order of magnitude. All gestures use the original
/// slot number even when the last cell has been replaced.
///
/// Args:
///     cells: MoonUI-fitted preset cells used by both rendering and toolbar budgeting.
///     allowed: Which absolute slots the current preset still accepts.
///     pointer: Selected slot and the placement tracking the last cell.
///     editing: A cell and field, only on the placement being edited.
///     backend: Application state receiving edits.
///     target: Group and optional private owner shown in this frame. None disables the strip.
///     editor: The owner and identity of this strip.
///
/// Returns:
///     The configured segmented control.
pub(super) fn size_strip(
    cells: &FittedCells,
    allowed: [bool; 6],
    pointer: SizePointer,
    editing: Option<(usize, Entity<MoonInputState>)>,
    backend: Entity<Backend>,
    target: Option<(String, Option<CoreId>)>,
    editor: EditorHost,
) -> impl IntoElement {
    let SizePointer {
        selected: sel,
        tracking,
    } = pointer;
    let interactive = target.is_some();
    let attached = editor.shell.is_some();
    let items = cells.size_items(sel, interactive, attached);

    let click_backend = backend.clone();
    let click_target = target.clone();
    let click_slots = cells.indices();
    let wheel_slots = cells.indices();
    let tail = cells.tail;
    let pressed = tracking.clone();
    let clicked = tracking.clone();
    let exit = tracking.clone();
    let motion = tracking.clone();
    let last = cells.count().saturating_sub(1);
    let scroll_place = editor.place.clone();
    let strip = preset_segment(
        "toolbar-size-presets",
        MoonAccent::Amber,
        cells,
        allowed,
        items,
    );
    let mut segment = strip
        .on_click(move |cell, event, window, app| {
            let Some(index) = click_slots.clone().nth(cell) else {
                return;
            };
            if matches!(event, ClickEvent::Mouse(_)) && !clicked.read(app).accepts(cell, index) {
                return;
            }
            let Some(group) = placed_group(
                click_target.as_ref(),
                click_backend.read(app),
                editor.place.as_ref(),
                index,
                false,
            ) else {
                return;
            };
            // The new selection can arrive before GPUI paints the replacement.
            // Recheck the live tail even when both pointer events saw the old frame.
            if Some(index) == tail {
                let current = click_backend.read(app).write_aligned_order_sizes(group).1;
                if current != sel && current != index && current >= cell {
                    return;
                }
            }
            match size_click_action(index, event.click_count()) {
                SizeClickAction::Select(index) => click_backend.update(app, |backend, cx| {
                    backend.set_order_size_sel(group, index);
                    backend.order_size_rev = backend.order_size_rev.wrapping_add(1);
                    cx.notify();
                }),
                SizeClickAction::Edit(index) => editor.edit(index, false, window, app),
            }
        })
        .on_scroll(move |cell, event, _, app| {
            let Some(index) = wheel_slots.clone().nth(cell) else {
                return;
            };
            let Some(up) = wheel_step_dir(event.modifiers, event.delta) else {
                return;
            };
            let Some(group) = placed_group(
                target.as_ref(),
                backend.read(app),
                scroll_place.as_ref(),
                index,
                false,
            ) else {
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

    if let Some((index, input)) = editing.filter(|(index, _)| allowed.get(*index) == Some(&true))
        && let Some(cell) = cells.indices().position(|slot| slot == index)
    {
        segment = segment.replace_item(
            cell,
            PresetField::wrap(
                MoonInput::new("toolbar-size-edit")
                    .state(&input)
                    .size(design::INPUT_SIZE),
            ),
        );
    }
    let content = crate::problem_report::covers::covered_cell(segment.render());
    moon_ui::h_flex()
        .flex_none()
        .id(("size-hit-area", tracking.entity_id()))
        .capture_any_mouse_down(move |event, _, cx| {
            if event.button == MouseButton::Left {
                pressed
                    .read(cx)
                    .pressed_tail
                    .set(tail.map(|slot| (last, slot)));
            }
        })
        // A window exit on X11 or Wayland clears the hold without changing
        // GPUI's element hover. The first move back can land on the same cell.
        .on_mouse_move(move |event, _, cx| {
            let held = &motion.read(cx).held;
            if held.get().is_none() && event.pressed_button.is_none() && !cx.has_active_drag() {
                held.set(tail);
            }
        })
        .on_hover(move |inside, _, cx| {
            if !inside {
                SizeTracking::leave(&tracking, cx);
            }
        })
        .child(
            crate::window::input_hook::window_mouse_hook::<MouseExitEvent>(
                move |_, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        SizeTracking::leave(&exit, cx);
                    }
                },
            ),
        )
        .child(explain_disabled(cells, content, interactive, allowed, "B"))
}

/// Build the fixed-sell preset strip beside the main take-profit button.
///
/// Single click engages a slot (or restores main TP when clicking the active slot), double click
/// engages the slot and requests inline editing, and Ctrl+wheel changes the group-owned
/// percentage. Manual-strategy mode disables all cells because the toolbar passes `None`.
///
/// Args:
///     cells: MoonUI-fitted preset cells used by both rendering and toolbar budgeting.
///     allowed: Which absolute slots the current preset still accepts.
///     sel_slot: Selected one-based fixed-sell slot.
///     editing: A cell and field, only on the placement being edited.
///     backend: Application state receiving edits.
///     target: Group and optional private owner shown in this frame. None disables the strip.
///     editor: The owner and identity of this strip.
///
/// Returns:
///     The configured segmented control.
pub(super) fn sell_strip(
    cells: &FittedCells,
    allowed: [bool; 6],
    sel_slot: Option<usize>,
    editing: Option<(usize, Entity<MoonInputState>)>,
    backend: Entity<Backend>,
    target: Option<(String, Option<CoreId>)>,
    editor: EditorHost,
) -> impl IntoElement {
    let interactive = target.is_some();
    let attached = editor.shell.is_some();
    let items = cells.slots.clone().map(|index| {
        let mut item = cells.items[index]
            .clone()
            .selected(sel_slot == Some(index + 1))
            .disabled(!interactive);
        if interactive {
            item = item.tooltip(sell_hint(index, sel_slot == Some(index + 1), attached));
        }
        item
    });

    let click_backend = backend.clone();
    let click_target = target.clone();
    let scroll_place = editor.place.clone();
    let click_slots = cells.slots.clone();
    let wheel_slots = cells.slots.clone();
    let strip = preset_segment(
        "toolbar-sell-presets",
        MoonAccent::Blue,
        cells,
        allowed,
        items,
    );
    let mut segment = strip
        .on_click(move |cell, event, window, app| {
            let Some(index) = click_slots.clone().nth(cell) else {
                return;
            };
            let Some(group) = placed_group(
                click_target.as_ref(),
                click_backend.read(app),
                editor.place.as_ref(),
                index,
                true,
            ) else {
                return;
            };
            let action = sell_click_action(index, sel_slot, event.click_count());
            click_backend.update(app, |backend, cx| {
                backend.edit_group_exit(group, action.exit_edit());
                backend.order_size_rev = backend.order_size_rev.wrapping_add(1);
                cx.notify();
            });
            if let SellClickAction::Edit(index) = action {
                editor.edit(index, true, window, app);
            }
        })
        .on_scroll(move |cell, event, _, app| {
            let Some(index) = wheel_slots.clone().nth(cell) else {
                return;
            };
            let Some(up) = wheel_step_dir(event.modifiers, event.delta) else {
                return;
            };
            let Some(group) = placed_group(
                target.as_ref(),
                backend.read(app),
                scroll_place.as_ref(),
                index,
                true,
            ) else {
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

    if let Some((index, input)) =
        editing.filter(|(index, _)| interactive && cells.contains(*index) && allowed[*index])
    {
        segment = segment.replace_item(
            index - cells.slots.start,
            PresetField::wrap(crate::problem_report::covers::covered_input(
                &input,
                MoonInput::new("toolbar-sell-edit")
                    .state(&input)
                    .size(design::INPUT_SIZE),
            )),
        );
    }
    explain_disabled(
        cells,
        segment.render().into_any_element(),
        interactive,
        allowed,
        "S",
    )
}

/// MoonUI disables the built-in tooltip along with the cell's handlers. Put only
/// the reason above a denied cell, using its fitted width, even on a wrapped line.
/// An unavailable trading target already has its own explanation on the caption.
fn explain_disabled(
    cells: &FittedCells,
    content: AnyElement,
    interactive: bool,
    allowed: [bool; 6],
    kind: &'static str,
) -> AnyElement {
    if !interactive || cells.indices().all(|i| allowed[i]) {
        return content;
    }
    let mut strip = moon_ui::h_flex().flex_none().relative().child(content);
    let mut offset = 0.;
    for (cell, i) in cells.slots.clone().zip(cells.indices()) {
        let width = cells.items[cell].resolved_width();
        if !allowed[i] {
            let reason = t!("toolbar.slot_silenced", slot = format!("{kind}{}", i + 1)).to_string();
            strip = strip.child(
                div()
                    .id((kind, i))
                    .absolute()
                    .left(px(offset))
                    .top_0()
                    .w(px(width))
                    .h_full()
                    .cursor_default()
                    .tooltip(crate::panels::common::text_tooltip(reason)),
            );
        }
        offset += width;
    }
    strip.into_any_element()
}

/// Build the mounted strip from the fitted cells, after width probes have been discarded.
fn preset_segment(
    id: &'static str,
    accent: MoonAccent,
    cells: &FittedCells,
    allowed: [bool; 6],
    items: impl Iterator<Item = MoonSegmentItem>,
) -> MoonSegmentedControl {
    let items = items.zip(cells.indices()).map(|(item, index)| {
        if allowed[index] {
            item
        } else {
            item.disabled(true)
        }
    });
    #[cfg(test)]
    let items = super::toolbar::ToolbarProbe::observe_items(id, cells.indices(), items);
    // MoonUI stores a pending press by column under this id. Replacing the
    // last address must not discard a press on a different column.
    MoonSegmentedControl::new(id)
        .accent(accent)
        .density(cells.density)
        .items(items)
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
        self.slots.clone().zip(self.indices()).map(|(cell, slot)| {
            self.items[slot]
                .clone()
                .width(self.items[cell].resolved_width())
        })
    }
}

#[cfg(test)]
impl Default for SizeFocus {
    /// Width probes without a preset use the full row with every shortcut available.
    fn default() -> Self {
        Self::new(0, None, crate::backend::bars::TradeSlots::ALL)
    }
}

#[cfg(test)]
mod tests;
