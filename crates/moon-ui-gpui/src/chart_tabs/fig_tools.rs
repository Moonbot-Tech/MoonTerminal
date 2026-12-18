//! Figure-drawing cluster in the tab strip: two buttons.
//!
//! The first PICKS the tool from a list — the ones Moonbot also draws first, in the order of the
//! core's own chart-object types, then a separator, then the ones only we have. Which group a tool
//! lands in is read from [`ToolDef::alertable`], the same flag that decides whether it can be armed
//! as an alert, so a tool moves between the groups by becoming sendable and never by being listed
//! somewhere by hand. The list opens with "Cursor", which is how drawing mode is left now that
//! there is no pencil: no tool selected means no drawing.
//!
//! The second opens that tool's SETTINGS — colour, thickness, opacity, line kind, fill and whatever
//! switches the tool itself declares. It is the same panel the right-click on a figure opens
//! (`crate::figstyle`), aimed at the tool's defaults instead of at one figure, so the two surfaces
//! cannot drift apart: a control added for a figure appears here by existing.

use gpui::*;
use moon_ui::{
    MoonButton, MoonButtonSize, MoonButtonVariant, MoonDropdown, MoonMenuItem, MoonMenuSize,
    MoonTheme, h_flex,
};

use moon_core::figures::{FigureTool, ToolDef};
use rust_i18n::t;

use super::ChartTabs;
use super::common::LayoutPopupHost as _;
use super::popup_slot::ChartPopup;
use crate::design;

/// Width of the tool field, in font-scaled units. A fifth narrower than it first shipped: the
/// longest name it has to hold is two short words, and the field sat half empty.
const PICKER_W: f32 = 134.0;

/// MoonUI popup padding on each side (`dropdown/layout.rs` `MENU_PADDING`). UI-scaled.
const MENU_PAD: f32 = 4.0;
/// MoonUI draws the menu border at `px(1.0)` per side and does not pass it through `tokens.ui`.
const MENU_BORDER_PX: f32 = 1.0;
/// MoonUI check column (`MENU_CHECK_WIDTH`). UI-scaled.
const MENU_CHECK: f32 = 12.0;
/// Gaps a row with no trailing mark pays: one before the label, one after the check column.
const MENU_ITEM_GAPS: f32 = 2.0;
/// Weight MoonUI's own row measurement uses, which is also what a checked row renders at.
const MENU_LABEL_WEIGHT: f32 = 600.0;

/// Glyph, the two spaces the rows are built with, then the localized name.
///
/// Args:
///     glyph: The tool's menu mark.
///     name: Localized tool name.
///
/// Returns:
///     The label string a menu row and the width measurement both use.
fn fig_menu_label(glyph: &str, name: impl std::fmt::Display) -> String {
    format!("{glyph}  {name}")
}

/// Every figure-tool menu label in the active locale, in row order, separators omitted.
///
/// Returns:
///     Cursor, Sells-to-zone, then each registry tool. Same strings the rows render.
fn fig_tool_menu_labels() -> Vec<String> {
    let mut labels = Vec::with_capacity(moon_core::figures::tools::REGISTRY.len() + 2);
    labels.push(fig_menu_label("↖", t!("chart.fig.cursor")));
    labels.push(fig_menu_label("✎", t!("chart.fig.sells_zone")));
    labels.extend(
        moon_core::figures::tools::REGISTRY
            .iter()
            .map(|def| fig_menu_label(def.glyph, t!(def.locale_key))),
    );
    labels
}

/// Design-reference outer width for [`MoonDropdown::menu_width_scaled`].
///
/// That setter multiplies by UI zoom (`tokens.ui(1.0)` for a density-tier menu) and then
/// ellipsizes any row that still sticks out. `content_px` is already rendered pixels, so the
/// zoom is divided back out. The result is at least [`PICKER_W`], the trigger's own design
/// width, so a short locale cannot open a menu narrower than the button. One rendered pixel
/// of slack is included in `content_px` by the caller: MoonUI truncates when the scaled width
/// compares strictly under the measured row.
///
/// Args:
///     content_px: Rendered width of the widest label plus the menu's own chrome, plus slack.
///     ui_scale: Active UI zoom, the factor `menu_width_scaled` applies. Non-finite or
///         sub-minimum values use MoonUI's own `tokens.ui` floor of 0.25.
///
/// Returns:
///     Design-reference outer menu width.
fn fig_tool_menu_design_width(content_px: f32, ui_scale: f32) -> f32 {
    let scale = if ui_scale.is_finite() {
        ui_scale.max(0.25)
    } else {
        0.25
    };
    let content = (content_px / scale).ceil();
    content.max(PICKER_W)
}

/// Outer menu width, in design px, for the figure-tool dropdown's active locale.
///
/// Measures the widest row at the menu tier's UI-zoomed size (mono, weight 600 — the dropdown
/// forces a monospaced menu and measures checked rows at 600), adds MoonUI's padding, border
/// and check column, and floors the result at the trigger's design width. Passed to
/// `menu_width_scaled`, which scales design px by UI zoom; the measurement is divided back by
/// that same zoom so the label is not scaled twice.
///
/// Args:
///     cx: Application context providing the theme, the density tier and the text system.
///
/// Returns:
///     Design-reference width for [`MoonDropdown::menu_width_scaled`].
fn fig_tool_menu_width(cx: &App) -> f32 {
    let tokens = MoonTheme::active_tokens(cx);
    let tier = match MoonMenuSize::from_theme(&tokens) {
        MoonMenuSize::Tier(tier) => tier,
        // `from_theme` only returns a tier. A custom size would measure on the font channel,
        // which this menu does not use.
        MoonMenuSize::Custom { .. } => design::CONTROL_TIER.nearest(&MoonMenuSize::SUPPORTED_TIERS),
    };
    let row = tier.control_metrics();
    let widest = fig_tool_menu_labels()
        .iter()
        .map(|label| {
            design::ui_text_width_zoomed(cx, label, row.font_size, MENU_LABEL_WEIGHT, true)
        })
        .fold(0.0_f32, f32::max);
    // Row chrome matches `menu_width_requirements` for an item with no trailing label:
    // horizontal padding, the check column, and two gaps. Outer chrome matches
    // `menu_outer_chrome`: UI-scaled padding plus the unscaled 1px border on each side.
    let chrome = design::ui_value(cx, MENU_PAD) * 2.0
        + MENU_BORDER_PX * 2.0
        + design::ui_value(cx, row.pad_x) * 2.0
        + design::ui_value(cx, MENU_CHECK)
        + design::ui_value(cx, row.gap) * MENU_ITEM_GAPS;
    fig_tool_menu_design_width((widest + chrome).ceil() + 1.0, design::ui_value(cx, 1.0))
}

/// The picker's face: what a click on the chart does now.
///
/// The Sells-to-zone mode borrows the Zone tool, so the picker must say which of the two is
/// running: it is the only part of the UI that shows the mode when the pointer is not over a
/// chart, and the two do very different things with the next pair of Ctrl+clicks.
///
/// Args:
///     sells_zone: Whether the Sells-to-zone mode is armed.
///     current: The tool a click places, `None` while drawing is off.
///     tool: The selected tool, whose name the face carries while it is current.
///
/// Returns:
///     The trigger label, glyph first.
fn trigger_label(sells_zone: bool, current: Option<FigureTool>, tool: FigureTool) -> String {
    let def = tool.def();
    match (sells_zone, current) {
        (true, _) => format!("✎  {}", t!("chart.fig.sells_zone")),
        (false, Some(_)) => format!("{}  {}", def.glyph, t!(def.locale_key)),
        (false, None) => format!("↖  {}", t!("chart.fig.cursor")),
    }
}

/// The drawing-tool pair as the strip draws it, for the Lite popup's preview: the picker at its
/// current face and the tool ⚙, neither able to open anything.
///
/// Args:
///     backend: Owner of the drawing state.
///     cx: Application context.
///
/// Returns:
///     The picker and the ⚙, side by side.
pub(super) fn fig_tools_preview(backend: &Entity<crate::Backend>, cx: &App) -> AnyElement {
    let (draw_mode, tool, sells_zone) = {
        let b = backend.read(cx);
        (b.fig_draw_mode, b.fig_tool, b.sells_zone_armed())
    };
    let current = (draw_mode && !sells_zone).then_some(tool);
    h_flex()
        .items_center()
        .gap(design::ui_px(cx, 2.0))
        .child(
            MoonDropdown::new("fig-tool")
                .label(trigger_label(sells_zone, current, tool))
                .trigger_caret(true)
                .trigger_variant(if draw_mode {
                    MoonButtonVariant::Blue
                } else {
                    MoonButtonVariant::Soft
                })
                .trigger_size(MoonButtonSize::density(cx))
                .trigger_width_scaled(PICKER_W),
        )
        .child(
            MoonButton::new("fig-settings")
                .label("⚙")
                .variant(MoonButtonVariant::Ghost)
                .disabled(current.is_none())
                .render(),
        )
        .into_any_element()
}

/// One tool's entry in the picker: its glyph and its name, checked when it is the current one.
fn tool_item(
    def: &'static ToolDef,
    current: Option<FigureTool>,
    backend: Entity<crate::Backend>,
) -> MoonMenuItem {
    let tool = def.tool;
    MoonMenuItem::with_key(
        SharedString::new_static(def.key),
        SharedString::from(fig_menu_label(def.glyph, t!(def.locale_key))),
    )
    .checked(current == Some(tool))
    .on_click(move |_, _, app| {
        backend.update(app, |b, bcx| {
            // Picking a tool is also how drawing is entered: choosing one and then being told to
            // turn something else on would be a step with no purpose.
            b.select_fig_tool(tool);
            bcx.notify();
        });
    })
}

impl ChartTabs {
    /// Render the figure-tool selector and explicitly unscoped tool-default settings surface.
    pub(super) fn render_fig_tools(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (draw_mode, tool, sells_zone) = {
            let b = self.backend.read(cx);
            (b.fig_draw_mode, b.fig_tool, b.sells_zone_armed())
        };
        // Nothing is the current tool while drawing is off — that IS what "Cursor" means, and the
        // trigger has to say so rather than showing a tool that no click would use. The
        // Sells-to-zone mode borrows the Zone tool, so while it runs the check mark belongs to the
        // MODE's entry instead: two ticks would give two answers to "what does a click do", and
        // clicking a ticked Zone would silently end the mode.
        let current = (draw_mode && !sells_zone).then_some(tool);

        // Cursor first, then the mode, then the two groups split on `alertable`. Both groups are
        // built from the registry in its own order, so this function names no tool.
        let backend_off = self.backend.clone();
        let backend_zone = self.backend.clone();
        let mut items = vec![
            MoonMenuItem::with_key(
                SharedString::new_static("cursor"),
                SharedString::from(fig_menu_label("↖", t!("chart.fig.cursor"))),
            )
            .checked(current.is_none() && !sells_zone)
            .on_click(move |_, _, app| {
                backend_off.update(app, |b, bcx| {
                    // Cursor means "no tool places anything", which an armed Sells-to-zone mode
                    // would contradict on the next click. Restored first so the tool the mode interrupted
                    // is the one that comes back when drawing is switched on again.
                    b.disarm_sells_zone();
                    b.fig_draw_mode = false;
                    bcx.notify();
                });
            }),
            // The mode itself, so it can be seen and left with the mouse: the hotkey is not the
            // only way out, and a ticked entry is what says "this is what a click does now".
            MoonMenuItem::with_key(
                SharedString::new_static("sells-zone"),
                SharedString::from(fig_menu_label("✎", t!("chart.fig.sells_zone"))),
            )
            .checked(sells_zone)
            .on_click(move |_, _, app| {
                backend_zone.update(app, |b, bcx| {
                    b.toggle_sells_zone_arm();
                    bcx.notify();
                });
            }),
        ];
        for group in [true, false] {
            let mut group_items = moon_core::figures::tools::REGISTRY
                .iter()
                .filter(|d| d.alertable == group)
                .map(|d| tool_item(d, current, self.backend.clone()))
                .peekable();
            if group_items.peek().is_some() {
                // A separator between what precedes and this group — never a leading one, and never
                // two in a row when a group turns out to be empty.
                items.push(MoonMenuItem::separator());
                items.extend(group_items);
            }
        }

        let trigger = trigger_label(sells_zone, current, tool);
        // `MoonDropdown` and not a pill in a popover: a popover always draws its own border and
        // padding AROUND its content, so a menu inside one reads as two frames, the outer one
        // larger than the inner. The dropdown is one frame and the product's own menu chrome.
        //
        // Its label is centred, which is not what this field wants, and that cannot be fixed from
        // here: the dropdown bakes its caret into the label string and the button centres the
        // whole result. Logged in `docs-internal/FORK_BUGS.md`; a `trigger_align` on MoonUI's side
        // is the fix.
        let picker = MoonDropdown::new("fig-tool")
            .label(trigger)
            .trigger_caret(true)
            .trigger_variant(if draw_mode {
                MoonButtonVariant::Blue
            } else {
                MoonButtonVariant::Soft
            })
            .trigger_size(MoonButtonSize::density(cx))
            .trigger_width_scaled(PICKER_W)
            .menu_width_scaled(fig_tool_menu_width(cx))
            .items(items);
        // `MoonDropdown` carries no tooltip of its own, so the hint hangs on a wrapper. It is the
        // only place the Ctrl gesture is written down now that the pencil's tooltip is gone.
        let picker = div()
            .id("fig-tool-tip")
            .tooltip(move |_window, cx| {
                let tip = if sells_zone {
                    t!("chart.fig.sells_zone_tip")
                } else {
                    t!("chart.fig.draw_tip")
                };
                cx.new(|_| moon_ui::MoonTooltipView::new(tip.to_string()))
                    .into()
            })
            .child(picker);

        // The settings button stays in the cluster. The hanging defaults panel is painted by
        // `render_fig_style_panel` after the chart-body dismiss layers so it hit-tests above them.
        let open = self.popup_shows(ChartPopup::FigStyle) && current.is_some();
        let settings = div()
            .relative()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                MoonButton::new("fig-settings")
                    .label("⚙")
                    .variant(if open {
                        MoonButtonVariant::Blue
                    } else {
                        MoonButtonVariant::Ghost
                    })
                    .selected(open)
                    // Nothing to aim it at with no tool armed: the panel would edit the defaults of
                    // a tool the trigger says is not selected.
                    .disabled(current.is_none())
                    .tooltip(t!("chart.fig.tool_settings").to_string())
                    .on_click(cx.listener(|this, _, _w, cx| {
                        this.toggle_chart_popup(ChartPopup::FigStyle, cx)
                    }))
                    .render(),
            );

        h_flex()
            .items_center()
            .gap(design::ui_px(cx, 2.0))
            .child(picker)
            .child(settings)
    }

    /// Hanging tool-defaults panel, painted after the chart-body dismiss layers.
    ///
    /// Disarming the tool closes it rather than leaving it parked over the chart.
    pub(super) fn render_fig_style_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (draw_mode, tool, sells_zone) = {
            let b = self.backend.read(cx);
            (b.fig_draw_mode, b.fig_tool, b.sells_zone_armed())
        };
        let current = (draw_mode && !sells_zone).then_some(tool);
        if !(self.popup_shows(ChartPopup::FigStyle) && current.is_some()) {
            return None;
        }
        crate::figstyle::render_tool_defaults(
            &self.backend,
            tool,
            crate::figstyle::WorkspaceAuthority::Unscoped,
            None,
            cx,
        )
    }
}

#[cfg(test)]
mod tests;
