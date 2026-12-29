//! The parameter grid of the "Entry/Exit" axis, laid out as the "By filter" grid is: a tick per
//! field that admits it to the search (the header's tick admits them all), the field's name —
//! a click selects it for "Search" on one field — the value the selected strategies hold, which
//! a click sends to В1, the variant column with its clear crosses (a box for a number, a dropdown
//! of the field's own values for a switch or a list), and the search range of each number field —
//! from, to, step and the reset (`ranges.rs`) — where the second variant column stood until
//! 2026-09-25.
//!
//! The rows come by the strategy editor's sections (`sections.rs`) — Strategy settings, Stops,
//! Sell order, SellShot, SellSpread, Delta Modifiers — each with every knob and every field a
//! strategy of the scope switches on, and a tick in its heading that admits all its knobs at
//! once. Only the knobs are live; a field the model reads but does not turn, or does not know at
//! all, is drawn greyed with the strategies' value, where Moonbot shows it. The sections the
//! model does not have at all (SellShot, SellSpread) are drawn muted, every row inactive, and
//! their heading says so; a section no row is left in is not drawn.
//!
//! The search still gates by group, Entry and Exit: a group the model does not reproduce well
//! enough (the share gate of the search settings) is not searched, and the first section holding
//! its knobs says so; where a kind in the scope has no entry model, the Entry knobs are drawn
//! fixed. A field the entry method does not read — the path-only fields under the shift — is
//! greyed out: varying it would move no column.

use crate::problem_report::covers;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonButtonVariant, MoonCheckbox, MoonDropdown, MoonInput, MoonInputEvent, MoonInputState,
    MoonMenuItem, MoonPalette, MoonSize, h_flex, v_flex,
};
use rust_i18n::t;

use super::super::super::AnalyticsView;
use super::super::shared::{collapse_caret, glyph_btn};
use super::axis::TicksAxis;
use super::sections::{GridRow, GridSection, RowRole, bare_order, layout};
use super::state::{NowValue, TicksData};
use crate::design;
use crate::design::{moon, moon_alpha};
use moon_core::db::tuner::ticks::params::{ParamGroup, ParamKind, ParamSection, TickParam};

/// Width of the strategy and variant cells, font-scaled px.
const CELL_W: f32 = 60.0;

/// A numeric field can also contain a formula or an uncommitted draft.
pub(super) fn private_parameter(key: &str, value: &str) -> bool {
    if !covers::active() || value.is_empty() || value == "—" {
        return false;
    }
    if super::super::public_number(value) {
        return money_parameter(key);
    }
    !["YES", "NO", "ON", "OFF", "TRUE", "FALSE"]
        .iter()
        .any(|word| value.eq_ignore_ascii_case(word))
}

/// Currency limits and order sizes stay private even if the editor holds a valid number.
pub(super) fn money_parameter(key: &str) -> bool {
    [
        "OrderSize",
        "OrderSizeStep",
        "MinReducedSize",
        "MinFreeBalance",
        "MaxBalance",
        "MaxPosition",
        "TotalLoss",
        "SessionProfitMin",
        "SessionProfitMax",
        "SessionStratMin",
        "SessionStratMax",
        // The Session filter uses account amounts.
        "FilterMin",
        "FilterMax",
    ]
    .iter()
    .any(|field| key.eq_ignore_ascii_case(field))
}

/// The tier of a variant cell's dropdown: the dense one, for a word to fit the numeric cell.
const CHOICE_TIER: MoonSize = MoonSize::Xs;

/// The localized current-value heading must fit the same slot as the strategy values below it.
fn current_column_width(cx: &App) -> Pixels {
    px(f32::from(design::font_w_px(cx, CELL_W)).max(
        design::ui_body_text_width(cx, &t!("analytics.ticks.pick.col_now"), 400.0).ceil() + 2.0,
    ))
}

/// Paint the current-value heading with the same font used to reserve its column width.
fn current_heading(cx: &App) -> AnyElement {
    div()
        .debug_selector(|| "ticks-current-heading".into())
        .w(current_column_width(cx))
        .flex_none()
        .text_center()
        .font_family(design::ui_font())
        .text_size(design::t_body(cx))
        .whitespace_nowrap()
        .child(t!("analytics.ticks.pick.col_now").to_string())
        .into_any_element()
}
/// Left inset of a field row, ui px: its tick sits under its section's tick, past the caret,
/// so the row reads as inside the section.
const ROW_INDENT: f32 = 26.0;
/// Preserve six caption-sized characters of the tooltip-backed field name beside ranges.
const NAME_MIN_W: f32 = 48.0;
/// The shipped row's clear control and trailing inset, in UI design pixels.
const CLEAR_W: f32 = 12.0;
const ROW_RIGHT: f32 = 4.0;
/// Five gaps separate the six cells of a row with editable ranges.
const ROW_GAP: f32 = 3.0;

/// Render-time range visibility and the active palette travel together through the grid rows.
#[derive(Clone, Copy)]
struct GridAppearance {
    ranges_visible: bool,
    palette: MoonPalette,
}
/// Id prefix of the variant cells' boxes in `TicksState::inputs`.
pub(super) const VARIANT_INPUT_PREFIX: &str = "v:";

/// Interactive field content; the renderer owns the widths of its numeric slots.
pub(super) struct FieldRowParts {
    pub checkbox: AnyElement,
    pub name: AnyElement,
    pub current: AnyElement,
    pub variant: AnyElement,
    pub clear: AnyElement,
}

/// Build the shipped field name, including its muted and selected states, without view state.
pub(super) fn field_name_el(
    key: &str,
    selected: bool,
    read: bool,
    odd: Option<ParamGroup>,
    p: MoonPalette,
) -> Stateful<Div> {
    let label = field_label(key);
    // One tooltip: an element takes no second.
    let tip = match odd {
        None => key.to_string(),
        Some(group) => {
            let why = match group {
                ParamGroup::Entry => t!("analytics.ticks.row_odd_entry"),
                ParamGroup::Exit => t!("analytics.ticks.row_odd_exit"),
            };
            format!("{key}\n\n{why}")
        }
    };
    div()
        .id(SharedString::from(format!("an-ticks-name-{key}")))
        .debug_selector(|| format!("an-ticks-name-{key}"))
        .flex_1()
        .min_w_0()
        .when(
            moon_core::db::tuner::ticks::params::formula_slot(key).is_none(),
            |el| el.truncate(),
        )
        .cursor_pointer()
        .font_family(design::ui_font())
        .tooltip(crate::panels::common::text_tooltip(tip))
        .text_color(moon(if selected {
            p.amber
        } else if !read {
            p.text_muted
        } else if odd.is_some() {
            p.blue
        } else {
            p.text
        }))
        .child(label)
}

/// Name virtual thresholds in the UI while retaining ordinal identity in the draft.
fn field_label(key: &str) -> String {
    match moon_core::db::tuner::ticks::params::formula_slot(key) {
        Some(slot) => t!("analytics.ticks.param.custom_ema_threshold", k = slot + 1).to_string(),
        None => key.to_string(),
    }
}

/// Build the real current-value cell without clipping values or localized status text.
pub(super) fn current_cell_el(
    key: &str,
    read: bool,
    now: Option<&NowValue>,
    p: MoonPalette,
    cx: &App,
) -> Stateful<Div> {
    let clickable = read && matches!(now, Some(NowValue::Same(value)) if !value.is_empty());
    let (text, mono) = match now {
        _ if !read => (t!("analytics.ticks.not_read").to_string(), false),
        Some(NowValue::Same(value)) if !value.is_empty() => (value.clone(), true),
        Some(NowValue::Differs) => (t!("analytics.time.cur_varies").to_string(), false),
        _ => ("—".to_string(), true),
    };
    let measured = if mono {
        design::mono_body_text_width(cx, &text, 400.0)
    } else {
        design::ui_body_text_width(cx, &text, 400.0)
    };
    div()
        .id(SharedString::from(format!("an-ticks-chip-{key}")))
        .debug_selector(|| format!("an-ticks-current-cell-{key}"))
        .w(px(f32::from(current_column_width(cx)).max(measured)))
        .flex_none()
        .whitespace_nowrap()
        .text_right()
        .font_family(if mono {
            design::mono()
        } else {
            design::ui_font()
        })
        .text_size(design::t_body(cx))
        .text_color(moon(if clickable { p.amber } else { p.text_muted }))
        .when(clickable, |el| {
            el.cursor_pointer()
                .hover(move |st| st.text_color(moon(p.text)))
        })
        .child(covers::covered_if(
            clickable && private_parameter(key, &text),
            text,
        ))
}

/// Build the shipped numeric input with its production font and density.
pub(super) fn variant_cell_el(key: &str, input: &Entity<MoonInputState>, cx: &App) -> Div {
    let editor = MoonInput::new(SharedString::from(format!("an-ticks-in-v-{key}")))
        .state(input)
        .size(design::INPUT_SIZE);
    div()
        .w(design::font_w_px(cx, CELL_W))
        .flex_none()
        .font_family(design::mono())
        .child(if covers::active() && money_parameter(key) {
            covers::covered_input(input, editor)
        } else {
            crate::analytics::tuner::number_input(input, editor, cx)
        })
}

/// The values a field can only be one of; `None` for a number, which is typed.
fn choices_of(kind: ParamKind) -> Option<&'static [&'static str]> {
    match kind {
        ParamKind::Num => None,
        ParamKind::Bool => Some(&["YES", "NO"]),
        ParamKind::Enum(options) => Some(options),
    }
}

/// What the dropdown of a variant cell reads while closed: the value, cut to the cell with its
/// caret kept, or a dash while the variant leaves the field as the strategy has it.
///
/// Fitted here and not by [`MoonDropdown::trigger_width_scaled`]: that one measures the label on
/// the legacy font channel, three pixels larger than a tier's button draws it, and would cut
/// "Trade" in a cell it fits.
fn choice_label(value: &str, cx: &App) -> String {
    const CARET: &str = " ▾";
    let metrics = CHOICE_TIER.control_metrics();
    let measure =
        |text: &str| design::ui_text_width_zoomed(cx, text, metrics.font_size, 400.0, true);
    let room = design::font_w(cx, CELL_W) - 2.0 * design::ui_value(cx, metrics.pad_x);
    let value = if value.is_empty() { "—" } else { value };
    let (value, _) = design::fit_text(value, room - measure(CARET), measure);
    format!("{value}{CARET}")
}

/// Build the variant cell of a field that is one of a fixed set of values: a dropdown of them
/// under a dash, which leaves the field as the strategy has it.
///
/// Args:
///     options: The field's values, in strategy spelling ([`choices_of`]).
///     value: The variant's value; empty when it changes nothing. One that is not among the
///         options is still shown, with no row marked.
///     on_pick: Takes the chosen value, empty for the dash.
fn choice_cell_el(
    key: &str,
    options: &[&'static str],
    value: &str,
    on_pick: impl Fn(&'static str, &mut App) + Clone + 'static,
    cx: &App,
) -> AnyElement {
    let value = value.trim();
    // A list of the core's may hold a blank of its own, which is what the dash already says.
    let named = options.iter().copied().filter(|one| !one.trim().is_empty());
    let items = std::iter::once("").chain(named).map(|option| {
        let on_pick = on_pick.clone();
        let label = if option.is_empty() { "—" } else { option };
        MoonMenuItem::with_key(format!("an-ticks-pick-{key}-{option}"), label)
            .selected(option.eq_ignore_ascii_case(value))
            .on_click(move |_, _, app| on_pick(option, app))
    });
    let menu = MoonDropdown::new(SharedString::from(format!("an-ticks-in-v-{key}")))
        .label(choice_label(value, cx))
        .trigger_variant(MoonButtonVariant::Soft)
        .trigger_size(CHOICE_TIER.into())
        .trigger_width(design::font_w(cx, CELL_W))
        .fit_menu_width(CELL_W, 560.0)
        .menu_max_height_ui(220.0)
        .items(items);
    let menu = if value.is_empty() {
        menu
    } else {
        menu.trigger_tooltip(value.to_string())
    };
    covers::covered_if(private_parameter(key, value), menu)
}

/// Render production field slots and their optional range with a single numeric-width contract.
pub(super) fn field_row_el(
    key: &str,
    selected: bool,
    parts: FieldRowParts,
    range: Option<AnyElement>,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let selector = format!("an-ticks-field-{key}");
    let cell = |role: &str, content: AnyElement| {
        div()
            .debug_selector(|| format!("an-ticks-{role}-cell-{key}"))
            .w(design::font_w_px(cx, CELL_W))
            .flex_none()
            .font_family(design::mono())
            .child(content)
    };
    h_flex()
        .debug_selector(|| selector.clone())
        .id(SharedString::from(selector))
        .w_full()
        .px(design::ui_px(cx, ROW_RIGHT))
        .pl(design::ui_px(cx, ROW_INDENT))
        .py(design::ui_px(cx, 2.0))
        .items_center()
        .gap(design::ui_px(cx, ROW_GAP))
        .border_t_1()
        .border_color(moon_alpha(p.border, 0.5))
        .text_size(design::t_body(cx))
        .when(selected, |row| row.bg(moon_alpha(p.amber, 0.08)))
        .child(parts.checkbox)
        .child(parts.name)
        .child(parts.current)
        .child(cell("variant", parts.variant))
        .child(parts.clear)
        .children(range)
        .into_any_element()
}

/// Render a read-only field with the same trailing slots as editable rows.
pub(super) fn fixed_row_el(
    key: &str,
    name: AnyElement,
    value: AnyElement,
    range: Option<AnyElement>,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex()
        .w_full()
        .px(design::ui_px(cx, ROW_RIGHT))
        .pl(design::ui_px(cx, ROW_INDENT))
        .py(design::ui_px(cx, 2.0))
        .items_center()
        .gap(design::ui_px(cx, ROW_GAP))
        .border_t_1()
        .border_color(moon_alpha(p.border, 0.5))
        .text_size(design::t_caption(cx))
        .child(
            div().flex_none().child(
                MoonCheckbox::new(SharedString::from(format!("an-ticks-fx-en-{key}")))
                    .checked(false)
                    .disabled(true)
                    .size(design::CONTROL_TIER),
            ),
        )
        .child(name)
        .child(
            div()
                .debug_selector(|| "an-ticks-fixed-current".into())
                .w(design::font_w_px(cx, CELL_W))
                .flex_none()
                .truncate()
                .text_right()
                .text_color(moon_alpha(p.text_muted, 0.8))
                .child(value),
        );
    row = row
        .child(div().w(design::font_w_px(cx, CELL_W)).flex_none())
        .child(div().w(design::ui_px(cx, 12.0)).flex_none())
        .children(range);
    row.into_any_element()
}

/// Minimum grid width preserving the same field slots before offering editable ranges.
pub(super) fn grid_range_min_width(cx: &App) -> Pixels {
    // MoonCheckbox's Sm box follows its 16px base, capped growth to the theme font delta.
    let tokens = moon_ui::MoonTheme::active_tokens(cx);
    let checkbox = px(tokens.ui(16.0).max(
        tokens
            .line_height(20.0)
            .min(tokens.ui(16.0) + tokens.scale.font_delta.max(0.0)),
    ));
    design::font_w_px(cx, CELL_W + NAME_MIN_W)
        + current_column_width(cx)
        + design::ui_px(cx, ROW_INDENT + ROW_RIGHT + ROW_GAP * 5.0 + CLEAR_W)
        + checkbox
        + super::ranges::block_w(cx)
}

/// Decide before layout whether the host preserves the field slots and editable ranges.
pub(super) fn ranges_fit(host_w: Pixels, cx: &App) -> bool {
    host_w >= grid_range_min_width(cx)
}

/// Draw the production section warning under its interactive heading, without clipping prose.
pub(super) fn section_body_el(
    header: AnyElement,
    id: &str,
    note: Option<(String, String)>,
    color: u32,
    cx: &App,
) -> AnyElement {
    v_flex()
        .w_full()
        .min_w_0()
        .child(header)
        .when_some(note, |column, (note, tip)| {
            let selector = format!("an-ticks-sec-note-{id}");
            column.child(
                div()
                    .debug_selector(|| selector.clone())
                    .id(SharedString::from(selector))
                    .w_full()
                    .min_w_0()
                    .px(design::ui_px(cx, 12.0))
                    .py(design::ui_px(cx, 4.0))
                    .font_family(design::ui_font())
                    .text_size(design::t_caption(cx))
                    .text_color(moon(color))
                    .tooltip(crate::panels::common::text_tooltip(tip))
                    .child(note),
            )
        })
        .into_any_element()
}

/// The scrolling body of Parameters: coverage, the field grid, then the finished result.
///
/// The result goes UNDER the grid (issue #1342). Above it, the card grew by a row with every field
/// whose value changed — plus warnings, Reset with its note, the write consent and the write
/// error — so typing a value pushed the field being typed into down from under the caret. Below
/// the grid it grows into empty space and moves no field.
///
/// Args:
///     accuracy: The model-coverage footer, once a tape has been read, or the backtest's line
///         about its library.
///     grid: The field grid with its section headings.
///     summary: The finished result card; `None` while it is pinned in the header whole.
///
/// Returns:
///     The body column the Parameters card scrolls.
pub(super) fn parameters_body_el(
    accuracy: Option<AnyElement>,
    grid: AnyElement,
    summary: Option<AnyElement>,
) -> AnyElement {
    v_flex()
        .w_full()
        .children(accuracy)
        .child(grid)
        .children(summary)
        .into_any_element()
}

impl AnalyticsView {
    /// Pin the toolbar and the search row (and a running search's status, or on "Backtest" the
    /// verdict of a finished one); coverage, the field grid and the finished result under it
    /// scroll together inside Parameters.
    pub(in crate::analytics::tuner) fn ticks_grid(
        &mut self,
        axis: TicksAxis,
        host_w: Pixels,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ranges_visible = ranges_fit(host_w - design::ui_px(cx, 2.0), cx);
        let appearance = GridAppearance {
            ranges_visible,
            palette: p,
        };
        let (header, pinned, summary) = self.ticks_parameters_parts(axis, host_w, p, cx);
        let cfg_row = self.shell_config_row(axis.kind(), p, window, cx);
        let data = self.ticks[axis].data.data().cloned();
        let schema_sig = super::sections::schema_signature(self.backend.read(cx).session.store());
        // A core's schema that arrived, changed or went after the latest load chose its keys
        // leaves the layout short of that core's fields and their values: ask the refresh gate
        // for the visible axis again, once per signature. Deferred — a load is not started from
        // inside a render.
        if self.ticks[axis]
            .keys_sig
            .is_some_and(|sig| sig != schema_sig)
            && self.ticks[axis].schema_reload != Some(schema_sig)
        {
            self.ticks[axis].schema_reload = Some(schema_sig);
            cx.defer_in(window, |this, _window, cx| {
                this.request_report_refresh(
                    crate::analytics::refresh::RefreshUrgency::User,
                    false,
                    cx,
                )
            });
        }
        if axis == TicksAxis::Backtest && self.has_big_chart() {
            let head = v_flex()
                .id("an-ticks-grid")
                .w_full()
                .child(header)
                .child(cfg_row)
                .children(pinned)
                .child(self.folded_fields(p, cx))
                .into_any_element();
            return super::super::layout::parameters_head(head, p, window, cx);
        }
        let entry_on = data.as_ref().is_some_and(|d| d.entry_modelled());
        // Before the first load there is no layout; the bare headings stand in for it.
        let sections: Arc<[GridSection]> = match data.as_ref() {
            Some(d) if !d.grid.is_empty() => d.grid.clone(),
            _ => layout(&bare_order(axis), &[], &[], &Default::default()).into(),
        };
        let live: Vec<&'static str> = sections
            .iter()
            .flat_map(GridSection::knobs)
            .filter(|k| knob_ticks(axis, k, entry_on))
            .map(|k| k.key)
            .collect();
        let mut grid = v_flex().w_full().flex_none().child(self.ticks_grid_header(
            axis,
            live,
            ranges_visible,
            p,
            cx,
        ));
        // A section left without a row — no knob of the scope's kinds, no field a strategy of it
        // switches on — is dropped once the scope is known; before that every heading stands,
        // the first carrying the scope's note.
        let scoped = data.as_ref().is_some_and(|d| !d.kinds.is_empty());
        let mut noted: Vec<ParamGroup> = Vec::new();
        let mut first = true;
        let sel = self.ticks[axis].active_field();
        for section in sections.iter().filter(|s| !scoped || !s.rows.is_empty()) {
            grid = grid.child(self.ticks_section_header(
                axis,
                section,
                data.as_deref(),
                first,
                &mut noted,
                appearance,
                cx,
            ));
            first = false;
            // A folded section keeps one row in sight: the field selected for "Search", so what
            // the button would search is never hidden.
            let open = self.ticks[axis].open_sections.contains(&section.section);
            // The knobs filed among the other group's are marked, so a search of one group does
            // not read as leaving the whole section alone.
            let odd = section.minority_group();
            for row in section
                .rows
                .iter()
                .filter(|r| open || sel == Some(r.key.as_str()))
            {
                let now = data.as_ref().and_then(|d| d.now.get(&row.key).cloned());
                grid = grid.child(match row.role {
                    RowRole::Knob(knob) if knob_live(knob, entry_on) => {
                        let odd = odd.filter(|group| *group == knob.group);
                        self.ticks_field_row(
                            axis,
                            knob,
                            sel == Some(knob.key),
                            odd,
                            now,
                            appearance,
                            window,
                            cx,
                        )
                    }
                    _ => self.ticks_fixed_row(axis, row, now, data.as_deref(), appearance, cx),
                });
            }
        }
        // Coverage is useful before a search too: it explains which trades can teach it.
        let accuracy = match axis {
            TicksAxis::Model => self.ticks_accuracy_row(p, cx),
            TicksAxis::Backtest => super::tapes::library::newer_el(p, cx),
        };
        // The finished result grows with every changed field, warning and detail row: pinned, it
        // took the whole card and left the fields a zero-height viewport, so it scrolls with
        // them, under the grid (`parameters_body_el`).
        let fixed = v_flex()
            .id("an-ticks-grid")
            .w_full()
            .child(header)
            .child(cfg_row)
            .children(pinned)
            .into_any_element();
        let body = parameters_body_el(accuracy, grid.into_any_element(), summary);
        super::super::layout::parameters(fixed, body, p, window, cx)
    }

    /// Apply a row, section or header checkbox change. Unticked fields are held by the
    /// search at В1's value where В1 has one, else at the strategy's, but for a value a switch
    /// the variant turns on needs (`search::deps`).
    fn ticks_set_checked(
        &mut self,
        axis: TicksAxis,
        fields: &[&'static str],
        on: bool,
        cx: &mut Context<Self>,
    ) {
        self.ticks[axis].set_checked(fields, on);
        self.persist_axis_settings(axis, cx);
        if axis == TicksAxis::Model {
            self.ticks_sync_entry_tape(cx);
        }
        cx.notify();
    }

    /// Open or fold one section of the grid.
    fn ticks_toggle_section(
        &mut self,
        axis: TicksAxis,
        section: ParamSection,
        cx: &mut Context<Self>,
    ) {
        if !self.ticks[axis].open_sections.remove(&section) {
            self.ticks[axis].open_sections.insert(section);
        }
        cx.notify();
    }

    /// The state of a tick that admits all of `keys`: `(checked, indeterminate)` — every one
    /// admitted to the search, or some but not all. No keys, no tick.
    fn ticks_tick_state(&self, axis: TicksAxis, keys: &[&'static str]) -> (bool, bool) {
        let on = keys
            .iter()
            .filter(|k| !self.ticks[axis].locked.contains(**k))
            .count();
        (
            !keys.is_empty() && on == keys.len(),
            on > 0 && on < keys.len(),
        )
    }

    /// The live master tick and plain field/current/V1/range headings share the field slots.
    fn ticks_grid_header(
        &self,
        axis: TicksAxis,
        keys: Vec<&'static str>,
        ranges_visible: bool,
        p: MoonPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (all_on, some_on) = self.ticks_tick_state(axis, &keys);
        let cell = |text: String, width: Pixels| {
            div()
                .w(width)
                .flex_none()
                .text_center()
                .truncate()
                .child(text)
        };
        let mut head = h_flex()
            .w_full()
            .px(design::ui_px(cx, ROW_RIGHT))
            .h(design::fit_h_px(cx, 26.0, 14.0, 5.0))
            .items_center()
            .gap(design::ui_px(cx, ROW_GAP))
            .text_size(design::t_body(cx))
            .text_color(moon(p.text_soft))
            .when(!design::is_facet(cx), |el| el.bg(moon(p.table_head)))
            .child(
                div().flex_none().child(
                    MoonCheckbox::new("an-ticks-en-all")
                        .checked(all_on)
                        .indeterminate(some_on)
                        .disabled(keys.is_empty())
                        .size(design::CONTROL_TIER)
                        .on_change({
                            let view = cx.entity();
                            let keys = keys.clone();
                            move |on: &bool, _w, app| {
                                let on = *on;
                                view.update(app, |this, cx| {
                                    this.ticks_set_checked(axis, &keys, on, cx)
                                });
                            }
                        }),
                ),
            )
            // The caption toggles the lot too, as the filter grid's does — a click target rather
            // than the checkbox's own label, which would widen the checkbox and push every
            // heading after it out of line. It answers as the box does: a half-set box reads as
            // ticked, so a click on either unticks all.
            .child(
                div()
                    .id("an-ticks-en-all-lbl")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(t!("analytics.ticks.pick.col_field").to_string())
                    .when(!keys.is_empty(), |el| {
                        el.cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ticks_set_checked(axis, &keys, !(all_on || some_on), cx);
                            }))
                    }),
            )
            .child(current_heading(cx));
        head = head
            .child(cell(
                t!(axis.words("analytics.ticks.pick.col_v1")).to_string(),
                design::font_w_px(cx, CELL_W),
            ))
            .child(
                glyph_btn(
                    "an-ticks-clr-col",
                    "✕",
                    t!("analytics.time.tip_clear_all").to_string(),
                    p.orange,
                    p,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.ticks_clear_variant(axis, cx))),
            )
            .when(ranges_visible, |head| {
                head.child(self.ticks_range_header(axis, cx))
            });
        head.into_any_element()
    }
}

/// What a search group's heading warns of, when it does — the kinds whose entry is taken from
/// the fact (not searched), or a share of reproduced trades under the gate (searched, but its
/// answer speaks for fewer trades) — with the colour to say it in. An unanswered tape read
/// stays neutral instead of reporting the temporary sample's reproduction share.
pub(super) fn group_note(
    state: &super::state::TicksState,
    group: ParamGroup,
    d: &TicksData,
    fit: usize,
    p: MoonPalette,
) -> Option<(String, u32)> {
    if group == ParamGroup::Entry && !d.entry_modelled() {
        return Some((
            t!(
                "analytics.ticks.entry_from_fact",
                kinds = d.unmodelled_kinds().join(", ")
            )
            .to_string(),
            p.text_muted,
        ));
    }
    // The backtest's sample is tapes: there is no share of repeated trades to speak of.
    if state.axis == TicksAxis::Backtest {
        return None;
    }
    let gate = state.gate();
    let (hits, n) = d.share_of(group);
    let name = match group {
        ParamGroup::Entry => t!("analytics.ticks.group_entry"),
        ParamGroup::Exit => t!("analytics.ticks.group_exit"),
    };
    if state.tape_reading {
        return Some((
            format!("{name}: {}", t!("analytics.ticks.fetch_reading")),
            p.text_muted,
        ));
    }
    // Answered, but no trade fit for the search — whatever the share and the gate: the search
    // has nothing to learn on and refuses the group (`TicksData::group_searchable`).
    if n > 0 && !d.group_searchable(group, fit) {
        // An exit nobody could check is named for why, not left to read as every trade missed.
        let why = (group == ParamGroup::Exit)
            .then(|| d.accuracy.none_checked_note())
            .flatten()
            .map_or_else(String::new, |note| format!(" — {note}"));
        return Some((
            format!("{name}: {}{why}", t!("analytics.ticks.vary_none")),
            p.orange,
        ));
    }
    match d.group_passes(group, gate) {
        Some(false) => Some((
            format!(
                "{name}: {}",
                t!(
                    "analytics.ticks.vary_gated",
                    hits = hits,
                    n = n,
                    gate = (gate * 100.0).round() as i64
                )
            ),
            p.orange,
        )),
        None => Some((
            format!("{name}: {}", t!("analytics.ticks.vary_unknown")),
            p.text_muted,
        )),
        Some(true) => None,
    }
}

impl AnalyticsView {
    /// A section's heading: the tick admitting all its live knobs, its name as the Strategies
    /// window titles it (the human gloss under that window's own preference), and the notes of
    /// the search groups first met in it (`noted` carries the groups an earlier heading already
    /// spoke for).
    fn ticks_section_header(
        &self,
        axis: TicksAxis,
        section: &GridSection,
        data: Option<&TicksData>,
        first: bool,
        noted: &mut Vec<ParamGroup>,
        appearance: GridAppearance,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let GridAppearance {
            ranges_visible,
            palette: p,
        } = appearance;
        let title = crate::strategies::sections::section_display_title(
            section.section.schema_title(),
            crate::strategies::settings::human_labels(&self.backend.read(cx).layout),
        );
        let entry_on = data.is_some_and(|d| d.entry_modelled());
        let keys: Vec<&'static str> = section
            .knobs()
            .filter(|k| knob_ticks(axis, k, entry_on))
            .map(|k| k.key)
            .collect();
        let (all_on, some_on) = self.ticks_tick_state(axis, &keys);
        let mut notes: Vec<(String, u32)> = Vec::new();
        // What the heading's tooltip says in place of a note: the short "not modelled" on the
        // row, what follows from it on hover.
        let mut unmodelled_tip = None;
        let modelled = section.section.modelled();
        if !modelled {
            notes.push((
                t!("analytics.ticks.section_unmodelled").to_string(),
                p.text_muted,
            ));
            unmodelled_tip = Some(t!("analytics.ticks.section_unmodelled_tip").to_string());
        }
        match data {
            // Only a LOADED empty scope says so; a load in flight or a failed one has its own
            // note in the table.
            Some(d) if d.kinds.is_empty() => {
                if first {
                    let text = t!(axis.words("analytics.ticks.no_deals")).to_string();
                    notes.push((text, p.text_muted));
                }
            }
            Some(d) => {
                for group in [ParamGroup::Entry, ParamGroup::Exit] {
                    if section.knobs().any(|k| k.group == group) && !noted.contains(&group) {
                        noted.push(group);
                        notes.extend(group_note(
                            &self.ticks[axis],
                            group,
                            d,
                            self.ticks[axis].sample(),
                            p,
                        ));
                    }
                }
            }
            None => {}
        }
        let color = if notes.iter().any(|(_, c)| *c == p.orange) {
            p.orange
        } else {
            p.text_muted
        };
        let note = (!notes.is_empty()).then(|| {
            let text = notes
                .iter()
                .map(|(text, _)| text.as_str())
                .collect::<Vec<_>>()
                .join(" · ");
            // The tooltip repeats the row with the unmodelled note spelled out: it is always
            // the first one pushed.
            let tip = match &unmodelled_tip {
                Some(long) => std::iter::once(long.as_str())
                    .chain(notes.iter().skip(1).map(|(text, _)| text.as_str()))
                    .collect::<Vec<_>>()
                    .join(" · "),
                None => text.clone(),
            };
            (text, tip)
        });
        let id = format!("{:?}", section.section);
        let which = section.section;
        let collapsed = !self.ticks[axis].open_sections.contains(&which);
        // The section's reset takes every number knob of it back to its automatic range.
        let numbers: Vec<&'static str> = section
            .knobs()
            .filter(|k| k.kind == ParamKind::Num)
            .map(|k| k.key)
            .collect();
        let reset = self.ticks_range_section_reset(axis, &id, numbers, cx);
        let live_keys: Vec<&str> = keys
            .iter()
            .copied()
            .filter(|key| !self.ticks[axis].locked.contains(*key))
            .collect();
        let (changed, live) =
            super::sections::changed_in(section, &live_keys, &self.ticks[axis].variant_changes());
        // The backtest shows the sections it searches nothing in too: "0 of 0" is no count.
        let counted = axis == TicksAxis::Model || live > 0;
        let status = if counted && self.ticks[axis].current_result().is_some() {
            t!("analytics.ticks.pick.sec_changed", k = changed, m = live).to_string()
        } else if live > 0 {
            t!("analytics.ticks.pick.sec_on").to_string()
        } else {
            t!("analytics.ticks.pick.sec_off").to_string()
        };
        let header = h_flex()
            .w_full()
            .px(design::ui_px(cx, 8.0))
            .py(design::ui_px(cx, 2.0))
            .gap(design::ui_px(cx, 6.0))
            .items_center()
            .bg(moon_alpha(p.table_head, 0.6))
            .border_t_1()
            .border_color(moon_alpha(p.border, 0.7))
            // Facet skin: the heading is lit from its top edge instead of filled, under a rule
            // that fades toward the card's edges.
            .when(design::is_facet(cx), |el| {
                design::facet_top_rule(
                    el.bg(design::facet_sheen(p, design::FACET_SECTION_SHEEN)),
                    design::facet_ink(p, design::FACET_PANEL_RULE),
                )
            })
            .text_size(design::t_caption(cx))
            .font_family(design::ui_font())
            .child(collapse_caret(
                SharedString::from(format!("an-ticks-sec-caret-{id}")),
                collapsed,
                t!("analytics.ticks.section_collapse").to_string(),
                t!("analytics.ticks.section_expand").to_string(),
                p,
                cx.listener(move |this, _, _, cx| this.ticks_toggle_section(axis, which, cx)),
            ))
            .child(
                div().flex_none().child(
                    MoonCheckbox::new(SharedString::from(format!("an-ticks-sec-{id}")))
                        .checked(all_on)
                        .indeterminate(some_on)
                        .disabled(keys.is_empty())
                        .size(design::CONTROL_TIER)
                        .on_change({
                            let view = cx.entity();
                            let keys = keys.clone();
                            move |on: &bool, _w, app| {
                                let on = *on;
                                view.update(app, |this, cx| {
                                    this.ticks_set_checked(axis, &keys, on, cx)
                                });
                            }
                        }),
                ),
            )
            // The name folds the section too, as a heading row does; the body step marks it
            // above the caption-sized rows it holds.
            .child(
                div()
                    .id(SharedString::from(format!("an-ticks-sec-title-{id}")))
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .text_size(design::t_body(cx))
                    .text_color(moon(if modelled { p.text } else { p.text_muted }))
                    .child(title)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ticks_toggle_section(axis, which, cx)
                    })),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(moon(p.text_muted))
                    .child(status),
            )
            .when(ranges_visible, |header| header.child(reset));
        section_body_el(header.into_any_element(), &id, note, color, cx)
    }

    /// A field the search does not turn: a greyed, disabled tick, the name with why in its
    /// tooltip, the strategies' value, and blanks where the variant cell and the range stand, so
    /// the columns stay in line.
    fn ticks_fixed_row(
        &self,
        axis: TicksAxis,
        row: &GridRow,
        now: Option<NowValue>,
        data: Option<&TicksData>,
        appearance: GridAppearance,
        cx: &Context<Self>,
    ) -> AnyElement {
        let GridAppearance {
            ranges_visible,
            palette: p,
        } = appearance;
        let key = &row.key;
        let (tip, name_color) = match row.role {
            RowRole::Fixed => (
                t!(axis.words("analytics.ticks.row_fixed")).to_string(),
                p.text_soft,
            ),
            RowRole::Outside => (t!("analytics.ticks.row_outside").to_string(), p.text_muted),
            RowRole::Unmodelled => (
                t!("analytics.ticks.row_unmodelled").to_string(),
                p.text_muted,
            ),
            // A knob of the entry group while a kind of the scope has no entry model.
            RowRole::Knob(_) => (
                t!(
                    "analytics.ticks.entry_from_fact",
                    kinds = data
                        .map(|d| d.unmodelled_kinds().join(", "))
                        .unwrap_or_default()
                )
                .to_string(),
                p.text_soft,
            ),
        };
        let value = match now {
            Some(NowValue::Same(value)) if !value.is_empty() => {
                covers::covered_if(!row.scalar || private_parameter(key, &value), value)
            }
            Some(NowValue::Differs) => t!("analytics.time.cur_varies")
                .to_string()
                .into_any_element(),
            _ => "—".into_any_element(),
        };
        fixed_row_el(
            key,
            div()
                .id(SharedString::from(format!("an-ticks-fx-{key}")))
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(moon(name_color))
                .tooltip(crate::panels::common::text_tooltip(format!(
                    "{key}\n\n{tip}"
                )))
                .child(key.to_string())
                .into_any_element(),
            value,
            ranges_visible.then(|| self.ticks_range_blank(cx)),
            p,
            cx,
        )
    }

    /// One field: its tick, its name, the strategies' value, the variant's box or dropdown with its
    /// clear cross, and its search range — a number's; a switch or a list has no range, and a blank
    /// keeps the columns in line.
    fn ticks_field_row(
        &mut self,
        axis: TicksAxis,
        knob: &'static TickParam,
        selected: bool,
        odd: Option<ParamGroup>,
        now: Option<NowValue>,
        appearance: GridAppearance,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let GridAppearance {
            ranges_visible,
            palette: p,
        } = appearance;
        let key = knob.key;
        let read = axis.reads(key);
        let on = !self.ticks[axis].locked.contains(key);
        let variant = match choices_of(knob.kind) {
            Some(options) => {
                let value = self.ticks[axis].variant.get(key);
                let view = cx.entity();
                let on_pick = move |value: &'static str, app: &mut App| {
                    view.update(app, |this, cx| {
                        // The marked row again is no edit: it would retire a pending consent.
                        let held = this.ticks[axis].variant.get(key);
                        if held.map_or("", String::as_str) != value {
                            this.ticks_set_cell(axis, key, value.to_string(), cx);
                        }
                    });
                };
                choice_cell_el(key, options, value.map_or("", String::as_str), on_pick, cx)
            }
            None => {
                let input = self.ticks_cell_input(axis, key, window, cx);
                variant_cell_el(key, &input, cx).into_any_element()
            }
        };
        let is_number = knob.kind == ParamKind::Num;
        let parts =
            FieldRowParts {
                checkbox: (div().flex_none().child(
                    MoonCheckbox::new(SharedString::from(format!("an-ticks-en-{key}")))
                        .checked(on && read)
                        .disabled(!read)
                        .size(design::CONTROL_TIER)
                        .on_change({
                            let view = cx.entity();
                            move |on: &bool, _w, app| {
                                view.update(app, |this, cx| {
                                    this.ticks_set_checked(axis, &[key], *on, cx)
                                });
                            }
                        }),
                ))
                .into_any_element(),
                name: (field_name_el(key, selected, read, odd, p).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.ticks[axis].selected_field = Some(key.to_owned());
                        this.persist_axis_settings(axis, cx);
                        cx.notify();
                    },
                )))
                .into_any_element(),
                current: current_cell_el(key, read, now.as_ref(), p, cx)
                    .when(read, |el| {
                        el.when_some(
                            now.and_then(|now| match now {
                                NowValue::Same(value) if !value.is_empty() => Some(value),
                                _ => None,
                            }),
                            |el, value| {
                                el.on_click(cx.listener(move |this, _, _, cx| {
                                    this.ticks_set_checked(axis, &[key], false, cx);
                                    this.ticks_set_cell(axis, key, value.clone(), cx);
                                }))
                            },
                        )
                    })
                    .into_any_element(),
                variant,
                clear: (glyph_btn(
                    SharedString::from(format!("an-ticks-clr-{key}")),
                    "✕",
                    t!("analytics.time.tip_clear").to_string(),
                    p.orange,
                    p,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.ticks_set_cell(axis, key, String::new(), cx)
                })))
                .into_any_element(),
            };
        let range = ranges_visible.then(|| {
            if is_number {
                self.ticks_range_cells(axis, key, p, window, cx)
            } else {
                self.ticks_range_blank(cx)
            }
        });
        field_row_el(key, selected, parts, range, p, cx)
    }

    /// Set one variant cell from outside its box — the strategy chip, a row's cross, a dropdown —
    /// and have the box, where there is one, show it.
    fn ticks_set_cell(
        &mut self,
        axis: TicksAxis,
        key: &str,
        value: String,
        cx: &mut Context<Self>,
    ) {
        self.set_ticks_variant(axis, key, value, cx);
        // The box is recreated from the stored value on the next frame.
        self.ticks[axis]
            .inputs
            .remove(&format!("{VARIANT_INPUT_PREFIX}{key}"));
        cx.notify();
    }

    /// The input box of one variant cell, created on first use from the stored value and
    /// kept across repaints; a change stores the value and rescores the columns.
    fn ticks_cell_input(
        &mut self,
        axis: TicksAxis,
        key: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<MoonInputState> {
        let id = format!("{VARIANT_INPUT_PREFIX}{key}");
        if let Some(state) = self.ticks[axis].inputs.get(&id) {
            return state.clone();
        }
        let value = self.ticks[axis]
            .variant
            .get(key)
            .cloned()
            .unwrap_or_default();
        let state = cx.new(|cx| MoonInputState::new(window, cx).default_value(value));
        cx.subscribe_in(
            &state,
            window,
            move |this, state, ev: &MoonInputEvent, _window, cx| {
                if matches!(
                    ev,
                    MoonInputEvent::Change
                        | MoonInputEvent::Blur
                        | MoonInputEvent::PressEnter { .. }
                ) {
                    let value = state.read(cx).value().to_string();
                    if this.ticks[axis].variant.get(key).map(String::as_str) != Some(value.as_str())
                    {
                        this.set_ticks_variant(axis, key, value, cx);
                    }
                    if !matches!(ev, MoonInputEvent::Change) {
                        cx.notify();
                    }
                }
            },
        )
        .detach();
        self.ticks[axis].inputs.insert(id, state.clone());
        state
    }
}

/// Whether a knob is drawn live: an Entry knob only while every kind of the scope has an entry
/// model, as the search varies it only then.
fn knob_live(knob: &TickParam, entry_on: bool) -> bool {
    knob.group != ParamGroup::Entry || entry_on
}

/// Whether a section's or the header's tick counts and toggles a knob: a live one the axis'
/// replay reads ([`TicksAxis::reads`]). A field it does not read is drawn unticked whatever `locked` says, and counting
/// it would leave the tick half-set with every visible box ticked.
pub(super) fn knob_ticks(axis: TicksAxis, knob: &TickParam, entry_on: bool) -> bool {
    knob_live(knob, entry_on) && axis.reads(knob.key)
}

#[cfg(test)]
mod tests;
