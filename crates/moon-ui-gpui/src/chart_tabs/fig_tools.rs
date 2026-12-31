//! Figure-drawing cluster of a chart host's header: the tools, and the ⚙ of the one in hand.
//!
//! The tools are a row of buttons, one press each, and the dropdown they were before when the row
//! has no room for them ([`super::strip_fit`]). Both are built from [`pick_groups`]: "Cursor",
//! Sells-to-zone and the cut tool, then the tools Moonbot also draws, in the order of the core's own chart-object
//! types, then the ones only we have. Which group a tool lands in is read from
//! [`ToolDef::alertable`](moon_core::figures::ToolDef::alertable), the same flag that decides
//! whether it can be armed as an alert, so a tool moves between the groups by becoming sendable and
//! never by being listed somewhere by hand. "Cursor" is how drawing mode is left now that there is
//! no pencil: no tool selected means no drawing.
//!
//! The ⚙ opens that tool's SETTINGS — colour, thickness, opacity, line kind, fill and whatever
//! switches the tool itself declares. It is the same panel the right-click on a figure opens
//! (`crate::figstyle`), aimed at the tool's defaults instead of at one figure, so the two surfaces
//! cannot drift apart: a control added for a figure appears here by existing.
//!
//! What is in hand is one state of the whole terminal ([`FigState`]), so the docked strip and every
//! detached window show the same tool and any of them changes it.

use gpui::*;
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonSegment, MoonButtonSize, MoonButtonVariant,
    MoonDropdown, MoonMenuItem, MoonMenuSize, MoonPalette, MoonPopover, MoonPopoverPlacement,
    MoonSize, MoonTheme, h_flex,
};

use moon_core::figures::FigureTool;
use moon_core::figures::tools::REGISTRY;
use rust_i18n::t;

use super::common::LayoutPopupHost;
use super::popup_slot::ChartPopup;
use crate::{Backend, design};

/// Width of the tool field, in font-scaled units. A fifth narrower than it first shipped: the
/// longest name it has to hold is two short words, and the field sat half empty.
const PICKER_W: f32 = 134.0;
/// Width of the same field showing the mark alone: the glyph, the caret and the button's padding.
const MARK_W: f32 = 48.0;
/// Width of one tool button, UI-scaled: the strip's icon buttons are 20 square, and a glyph drawn
/// as text needs a little more air at its sides than an icon does.
const TOOL_W: f32 = 22.0;
/// Gap between the buttons of the cluster, UI-scaled.
const TOOL_GAP: f32 = 2.0;
/// Height of the short rule between two groups of tools, UI-scaled.
const TOOL_RULE_H: f32 = 12.0;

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

/// How the tools are drawn, widest first; the row they stand in decides
/// ([`super::strip_fit::StripFold`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FigForm {
    /// A button per tool.
    Buttons,
    /// The dropdown, naming the tool in hand.
    Picker,
    /// The dropdown, showing only that tool's mark.
    Mark,
}

/// What a click on the chart does, as the terminal holds it.
///
/// Also what a chart host remembers to know that its lit button moved: the backend notifies for
/// every reason there is, and only a change of THIS repaints the header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FigState {
    /// Whether a Ctrl+click draws.
    draw_mode: bool,
    /// The selected tool, kept while drawing is off.
    tool: FigureTool,
    /// Whether the Sells-to-zone mode is armed.
    sells_zone: bool,
    /// Whether the cut tool is in hand. It stands over the other three.
    cut: bool,
}

impl FigState {
    /// Read the state from its owner.
    pub(super) fn read(b: &Backend) -> Self {
        Self {
            draw_mode: b.fig_draw_mode,
            tool: b.fig_tool,
            sells_zone: b.sells_zone_armed(),
            cut: b.cut_armed(),
        }
    }

    /// The entry that is lit.
    ///
    /// Nothing is the current tool while drawing is off — that IS what "Cursor" means. The
    /// Sells-to-zone mode borrows the Zone tool, so while it runs the light belongs to the MODE's
    /// entry instead: two would give two answers to "what does a click do", and clicking a lit
    /// Zone would silently end the mode.
    fn current(self) -> FigPick {
        if self.cut {
            return FigPick::Cut;
        }
        match (self.sells_zone, self.draw_mode) {
            (true, _) => FigPick::SellsZone,
            (false, true) => FigPick::Tool(self.tool),
            (false, false) => FigPick::Cursor,
        }
    }

    /// The tool whose settings the ⚙ edits, `None` when none is in hand.
    fn armed_tool(self) -> Option<FigureTool> {
        match self.current() {
            FigPick::Tool(tool) => Some(tool),
            FigPick::Cursor | FigPick::SellsZone | FigPick::Cut => None,
        }
    }

    /// The hint on every entry. It is the only place the Ctrl gesture is written down now that the
    /// pencil's tooltip is gone; while Sells-to-zone runs that gesture means something else.
    fn hint(self) -> String {
        if self.cut {
            t!("chart_cut.tip").to_string()
        } else if self.sells_zone {
            t!("chart.fig.sells_zone_tip").to_string()
        } else {
            t!("chart.fig.draw_tip").to_string()
        }
    }

    /// The hint under the entry's name, where its face shows only a mark. The cut tool is no
    /// drawing and says what it does before it is taken too.
    fn tip(self, pick: FigPick) -> String {
        let hint = match pick {
            FigPick::Cut => t!("chart_cut.tip").to_string(),
            FigPick::Cursor | FigPick::SellsZone | FigPick::Tool(_) => self.hint(),
        };
        format!("{}\n{hint}", pick.name())
    }
}

/// One entry of the cluster: a menu row of the dropdown and a button of the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FigPick {
    /// Leave drawing.
    Cursor,
    /// The Sells-to-zone mode.
    SellsZone,
    /// The cut tool: a stretch of the chart into a file or a set.
    Cut,
    /// A tool of the registry.
    Tool(FigureTool),
}

impl FigPick {
    /// The entry's stable key, the tail of its element id.
    fn key(self) -> &'static str {
        match self {
            Self::Cursor => "cursor",
            Self::SellsZone => "sells-zone",
            Self::Cut => "cut",
            Self::Tool(tool) => tool.def().key,
        }
    }

    /// The entry's mark.
    fn glyph(self) -> &'static str {
        match self {
            Self::Cursor => "↖",
            Self::SellsZone => "✎",
            Self::Cut => "#",
            Self::Tool(tool) => tool.def().glyph,
        }
    }

    /// The icon a button wears in place of the mark: the one the Backtest page cuts its tapes with.
    fn icon(self) -> Option<&'static str> {
        (self == Self::Cut).then_some("icons/frame.svg")
    }

    /// The entry's localized name.
    fn name(self) -> String {
        match self {
            Self::Cursor => t!("chart.fig.cursor").to_string(),
            Self::SellsZone => t!("chart.fig.sells_zone").to_string(),
            Self::Cut => t!("chart_cut.tool").to_string(),
            Self::Tool(tool) => t!(tool.def().locale_key).to_string(),
        }
    }

    /// Glyph, two spaces, name: a menu row and the dropdown's face.
    fn label(self) -> String {
        format!("{}  {}", self.glyph(), self.name())
    }

    /// Take this entry in hand.
    fn take(self, backend: &Entity<Backend>, app: &mut App) {
        backend.update(app, |b, bcx| {
            match self {
                Self::Cursor => {
                    // Cursor means "no tool places anything", which an armed Sells-to-zone mode or
                    // the cut tool would contradict on the next click. Restored first so the tool the mode
                    // interrupted is the one that comes back when drawing is switched on again.
                    b.end_tool_modes();
                    b.fig_draw_mode = false;
                }
                // The mode itself, so it can be seen and left with the mouse: the hotkey is not
                // the only way out.
                Self::SellsZone => b.toggle_sells_zone_arm(),
                Self::Cut => b.toggle_cut(),
                // Picking a tool is also how drawing is entered: choosing one and then being told
                // to turn something else on would be a step with no purpose.
                Self::Tool(tool) => b.select_fig_tool(tool),
            }
            bcx.notify();
        });
    }
}

/// Every entry, group by group: Cursor and the two modes, then the two groups split on `alertable`.
///
/// Both tool groups are the registry in its own order, so nothing here names a tool, and a group
/// that turns out empty is dropped, so no separator stands alone.
fn pick_groups() -> &'static [Vec<FigPick>] {
    // The registry and grouping never depend on the selection, presentation or locale.
    static GROUPS: std::sync::LazyLock<Vec<Vec<FigPick>>> = std::sync::LazyLock::new(|| {
        let tools = |alertable: bool| {
            REGISTRY
                .iter()
                .filter(|def| def.alertable == alertable)
                .map(|def| FigPick::Tool(def.tool))
                .collect::<Vec<_>>()
        };
        let mut groups = vec![
            vec![FigPick::Cursor, FigPick::SellsZone, FigPick::Cut],
            tools(true),
            tools(false),
        ];
        groups.retain(|group| !group.is_empty());
        groups
    });
    &GROUPS
}

/// Every figure-tool menu label in the active locale, separators omitted.
///
/// Returns:
///     The same strings the rows render.
fn fig_tool_menu_labels() -> Vec<String> {
    pick_groups()
        .iter()
        .flatten()
        .copied()
        .map(FigPick::label)
        .collect()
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

/// The dropdown the cluster folds into.
///
/// `MoonDropdown` and not a pill in a popover: a popover always draws its own border and padding
/// AROUND its content, so a menu inside one reads as two frames, the outer one larger than the
/// inner. The dropdown is one frame and the product's own menu chrome.
///
/// Its label is centred, which is not what this field wants, and that cannot be fixed from here:
/// the dropdown bakes its caret into the label string and the button centres the whole result.
/// Logged in `docs-internal/FORK_BUGS.md`; a `trigger_align` on MoonUI's side is the fix.
///
/// The face says which entry is lit: with the pointer off the chart it is the only part of the UI
/// that tells the Sells-to-zone mode from the Zone tool it borrows, and the two do very different
/// things with the next pair of Ctrl+clicks.
///
/// Args:
///     prefix: The host's element-id prefix.
///     state: What is in hand.
///     named: Whether the face carries the entry's name beside its mark.
///     choose: Validates the live placement before changing drawing mode.
///     cx: Application context.
fn dropdown(
    prefix: &str,
    state: FigState,
    named: bool,
    choose: impl Fn(FigPick, &mut App) + Clone + 'static,
    cx: &App,
) -> AnyElement {
    let current = state.current();
    let (face, width, tip) = if named {
        (current.label(), PICKER_W, state.hint())
    } else {
        (current.glyph().to_string(), MARK_W, state.tip(current))
    };
    let mut items = Vec::new();
    for group in pick_groups() {
        if !items.is_empty() {
            items.push(MoonMenuItem::separator());
        }
        items.extend(group.iter().copied().map(|pick| {
            let choose = choose.clone();
            MoonMenuItem::with_key(
                SharedString::new_static(pick.key()),
                SharedString::from(pick.label()),
            )
            .checked(current == pick)
            .on_click(move |_, _, app| choose(pick, app))
        }));
    }
    MoonDropdown::new(SharedString::from(format!("{prefix}fig-tool")))
        .trigger_tooltip(tip)
        .label(face)
        .trigger_caret(true)
        .trigger_variant(if state.draw_mode || state.cut {
            MoonButtonVariant::Blue
        } else {
            MoonButtonVariant::Soft
        })
        .trigger_size(MoonButtonSize::density(cx))
        .trigger_width_scaled(width)
        .menu_width_scaled(fig_tool_menu_width(cx))
        .items(items)
        .into_any_element()
}

/// The cluster's entries as buttons, their marks at body size: at the Xs tier's own an arrow head is
/// two pixels, and beside the strip's icons the row read as dust. The lit one is Blue like the
/// strip's open popup buttons.
///
/// Args:
///     prefix: The host's element-id prefix.
///     state: What is in hand.
///     choose: Validates the live placement before changing drawing mode.
///     cx: Application context.
///
/// Returns:
///     The buttons with a short rule between two groups.
fn buttons(
    prefix: &str,
    state: FigState,
    choose: impl Fn(FigPick, &mut App) + Clone + 'static,
    cx: &App,
) -> Vec<AnyElement> {
    let p = MoonPalette::active(cx);
    let width = design::ui_value(cx, TOOL_W);
    let mut out = Vec::new();
    for group in pick_groups() {
        if !out.is_empty() {
            out.push(design::vline(cx, TOOL_RULE_H, p.border_hover).into_any_element());
        }
        out.extend(group.iter().copied().map(|pick| {
            let lit = state.current() == pick;
            let choose = choose.clone();
            let button = MoonButton::new(SharedString::from(format!(
                "{prefix}fig-tool-{}",
                pick.key()
            )));
            let button = match pick.icon() {
                Some(icon) => button.leading_icon(MoonButtonIconSlot::new(icon)),
                None => button
                    .segment(MoonButtonSegment::new(pick.glyph()).font_size(design::BODY_TEXT)),
            }
            .size(MoonSize::Xs)
            .width(width)
            .padding_x(0.0)
            .variant(if lit {
                MoonButtonVariant::Blue
            } else {
                MoonButtonVariant::Ghost
            })
            .selected(lit)
            .tooltip(state.tip(pick))
            .on_click(move |_, _, app| choose(pick, app))
            .render()
            .into_any_element();
            #[cfg(test)]
            let button = super::tests::cut_paint::trace(button, pick == FigPick::Cut, lit);
            button
        }));
    }
    out
}

/// The ⚙ of the tool in hand, sized to stand beside the form the tools are drawn in.
///
/// Args:
///     prefix: The host's element-id prefix.
///     state: What is in hand.
///     form: How the tools are drawn.
///     open: Whether the settings panel is showing.
///     cx: Application context.
fn settings_button(
    prefix: &str,
    state: FigState,
    form: FigForm,
    open: bool,
    cx: &App,
) -> MoonButton {
    let button = MoonButton::new(SharedString::from(format!("{prefix}fig-settings")))
        .label("⚙")
        .variant(if open {
            MoonButtonVariant::Blue
        } else {
            MoonButtonVariant::Ghost
        })
        .selected(open)
        // Nothing to aim it at with no tool armed: the panel would edit the defaults of a tool the
        // lit entry says is not selected.
        .disabled(state.armed_tool().is_none())
        .tooltip(t!("chart.fig.tool_settings").to_string());
    if form != FigForm::Buttons {
        button
    } else {
        button
            .size(MoonSize::Xs)
            .width(design::ui_value(cx, TOOL_W))
            .padding_x(0.0)
    }
}

/// The tools in the form `form` names and the ⚙ after them.
fn cluster(
    prefix: &str,
    state: FigState,
    form: FigForm,
    settings: AnyElement,
    choose: impl Fn(FigPick, &mut App) + Clone + 'static,
    cx: &App,
) -> AnyElement {
    let tools = match form {
        FigForm::Buttons => buttons(prefix, state, choose, cx),
        FigForm::Picker | FigForm::Mark => {
            let named = form == FigForm::Picker;
            vec![dropdown(prefix, state, named, choose, cx)]
        }
    };
    h_flex()
        .flex_none()
        .items_center()
        .gap(design::ui_px(cx, TOOL_GAP))
        .children(tools)
        .child(settings)
        .into_any_element()
}

/// Rendered width of the cluster in the form `form` names, for the row's budget.
pub(crate) fn fig_tools_width(form: FigForm, cx: &App) -> f32 {
    let gap = design::ui_value(cx, TOOL_GAP);
    let dropdown = |field| design::font_w(cx, field) + gap + design::glyph_btn_w(cx);
    match form {
        FigForm::Buttons => {}
        FigForm::Picker => return dropdown(PICKER_W),
        FigForm::Mark => return dropdown(MARK_W),
    }
    let groups = pick_groups();
    // The ⚙ is one more button, and a rule stands between each two groups.
    let buttons = groups.iter().map(Vec::len).sum::<usize>() + 1;
    let rules = groups.len() - 1;
    buttons as f32 * design::ui_value(cx, TOOL_W)
        + rules as f32
        + (buttons + rules - 1) as f32 * gap
}

/// The inactive drawing cluster shown when the destination has no selected chart.
///
/// Args:
///     backend: Owner of the drawing state.
///     form: How the strip draws them now.
///     cx: Application context.
///
/// Returns:
///     The tools and the ⚙, side by side.
pub(super) fn fig_tools_preview(backend: &Entity<Backend>, form: FigForm, cx: &App) -> AnyElement {
    let state = FigState::read(backend.read(cx));
    let settings = settings_button("", state, form, false, cx)
        .render()
        .into_any_element();
    cluster("", state, form, settings, |_, _| {}, cx)
}

/// Render the drawing cluster of a chart host's header.
///
/// Args:
///     host: The chart host, whose popup slot the ⚙ toggles.
///     prefix: The host's element-id prefix, empty for the docked strip.
///     form: What the row has room for.
///     cx: Host context.
pub(super) fn render_fig_tools<H: LayoutPopupHost>(
    host: &H,
    prefix: &'static str,
    form: FigForm,
    place: super::placed::Placement,
    cx: &mut Context<H>,
) -> AnyElement {
    let state = FigState::read(host.backend().read(cx));
    let tool = state.armed_tool();
    let open = place.owns(host) && host.popup_shows(ChartPopup::FigStyle) && tool.is_some();
    let view = cx.entity();
    let pick_place = place.clone();
    let pick_view = view.downgrade();
    let choose = move |pick: FigPick, app: &mut App| {
        if let Some(view) = pick_view.upgrade().filter(|v| pick_place.accepts(v, app)) {
            let backend = view.read(app).backend().clone();
            pick.take(&backend, app);
        }
    };
    // An unarmed gear has no settings to open. Keep the same disabled button and tooltip
    // without constructing a popup host or its window state on every chart repaint.
    let trigger = div()
        .debug_selector(|| "chart-style-gear".into())
        .child(settings_button(prefix, state, form, open, cx).render());
    let Some(tool) = tool else {
        return cluster(prefix, state, form, trigger.into_any_element(), choose, cx);
    };
    // Keep the tool defaults between the More menu and their own colour picker in
    // MoonUI's popup tree. The chart body still dismisses the editor on a missed press.
    let mut settings =
        MoonPopover::new(SharedString::from(format!("{prefix}fig-settings-popover")))
            .placement(MoonPopoverPlacement::BottomEnd)
            .width(design::font_w(cx, 232.))
            .offset(0., 2.)
            .close_on_content_click(false)
            .overlay_closable(false)
            .open(open)
            .on_open_change(move |open, _, app| {
                place.report(&view, open, app, |this, cx| {
                    this.report_chart_popup(ChartPopup::FigStyle, open, cx);
                });
            })
            .trigger(trigger);
    if open
        && let Some(content) = crate::figstyle::render_tool_defaults(
            host.backend(),
            tool,
            crate::figstyle::WorkspaceAuthority::Unscoped,
            None,
            cx,
        )
    {
        settings = settings.content(content);
    }
    cluster(prefix, state, form, settings.into_any_element(), choose, cx)
}

/// Follow a change of what is in hand, made anywhere: by the other host, a hotkey, Escape.
///
/// Called from each host's backend observer, which runs for every reason the backend has; the
/// header is repainted only when its lit button moved. The settings panel belongs to an ARMED
/// tool: putting it down — through Cursor, Sells-to-zone or a per-tool hotkey — closes it HERE, so
/// the slot cannot survive to re-open a panel nobody asked for the next time a tool is armed.
///
/// Args:
///     host: The chart host.
///     seen: Where the host keeps the state its header was last asked to show.
///     cx: Host context.
pub(super) fn follow_fig_state<H: LayoutPopupHost>(
    host: &mut H,
    seen: impl FnOnce(&mut H) -> &mut FigState,
    cx: &mut Context<H>,
) {
    let state = FigState::read(host.backend().read(cx));
    if state.armed_tool().is_none() {
        host.close_chart_popup(ChartPopup::FigStyle, cx);
    }
    if std::mem::replace(seen(host), state) != state {
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
