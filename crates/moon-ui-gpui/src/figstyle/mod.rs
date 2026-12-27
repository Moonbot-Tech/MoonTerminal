//! The figure settings surface: ONE panel, two things it can be aimed at.
//!
//! Universal by construction, in both directions. Across tools: what every figure has — line
//! colour, opacity, thickness, line kind, and a fill for the tools that enclose an area — is
//! rendered here once, and what differs per tool comes from the tool itself as a list of switches
//! ([`moon_core::figures::ToolSetting`]), so a ratio scale offers its levels and a rectangle offers
//! nothing without this module or the chart panel naming either. Across targets: the same rows
//! serve a figure already drawn ([`Target::Figure`], opened by right-click) and the style the NEXT
//! figure will be drawn with ([`Target::ToolDefaults`], opened from the toolbar's settings button).
//!
//! Only the WRITE differs between the two, and it differs in three functions — [`edit_style`],
//! [`edit_style_held`] and [`edit_switch`]. The first two write a style: `edit_style` for a click,
//! `edit_style_held` for a slider, which keeps the core's copy of an armed figure back while the
//! thumb moves and sends it once when the thumb is let go (the way a figure drag sends on
//! mouse-up), so a drag is not a stream of uploads and the core's echo of an earlier step cannot
//! pull the thumb back. A fourth writer, [`edit_hotkey_cycle`], belongs to the tool alone and is
//! offered for no figure at all: it carries Moonbot's `HotKey` switch, which says whether the
//! switch-figure hotkey stops on this tool. An authorized figure edit goes through
//! `Backend::edit_figure`, which persists the store and re-upserts an armed figure's blob; a stale
//! Alerts-owned figure is refused before that write. A tool default goes to `Backend::fig_style_mut` and
//! `Backend::set_tool_setting`, where the next draft picks it up. Every row calls one of those
//! funnels and knows only the explicit [`WorkspaceAuthority`] supplied by its host.
//!
//! Two asymmetries between the targets are deliberate and are NOT "the same rows drifting apart":
//! a host may retain its own arbitrary-color picker (`custom_color`); other hosts use the shared
//! MoonUI state adapter. A figure the core owns is offered no
//! fill, because the alert blob has no field for one and the next reconcile would revert it.
//!
//! The CONTAINER is the host's, not this module's: over a chart the panel is placed at the clicked
//! window point and snapped inside that window, in the tab strip it hangs under its button, and in
//! the Alerts table it is a `MoonPopover` anchored to the row's gear — that host takes [`rows`]
//! alone, because a popover paints its own surface. [`shell`] is the one frame this module owns,
//! carrying the surface and the input guards for the two hosts that float over a chart.

use gpui::*;
use moon_ui::{MoonButton, MoonButtonVariant, MoonCheckbox, MoonPalette, h_flex, v_flex};

use moon_core::figures::{
    DEFAULT_FILL_ALPHA, DrawStyle, Figure, FigureTool, LineKind, ToolSetting,
};
use moon_core::session::CoreId;
use rust_i18n::t;

use crate::Backend;
use crate::design;

mod slider;
use slider::{FigSlider, Scale};

/// WHICH figure the panel edits. Identity only — where the panel is put is the frame's business,
/// and each frame takes it as an argument, so a host that pins the panel to its own corner has no
/// coordinate to invent.
#[derive(Clone, PartialEq)]
pub(crate) struct FigStyleTarget {
    pub core: CoreId,
    pub market: String,
    pub id: u64,
}

/// What the panel is aimed at.
#[derive(Clone, PartialEq)]
pub(crate) enum Target {
    /// One figure already on a chart. Authorized edits reach the store, file, and core; a scoped
    /// host may refuse the write when this core is no longer visible.
    Figure(FigStyleTarget),
    /// The style and switches the next figure of this tool will be drawn with. Edits reach nothing
    /// already on the chart.
    ToolDefaults(FigureTool),
}

/// Workspace authority applied when a delayed figure-settings callback finally dispatches.
///
/// Chart and tool-default hosts are deliberately unscoped. A group-hosted Alerts popover carries
/// its owner so every style or switch write can reject a row that stopped belonging to the active
/// Auto workspace after the popover was rendered.
#[derive(Clone)]
pub(crate) enum WorkspaceAuthority {
    /// Preserve the existing chart and tool-default behavior.
    Unscoped,
    /// Revalidate a figure core against this group before writing.
    Group(String),
}

impl WorkspaceAuthority {
    /// Return the group/core pair that needs a live workspace check.
    ///
    /// Tool defaults have no core identity and unscoped chart editors intentionally retain their
    /// existing authority, so both return `None`.
    fn guarded_core<'a>(&'a self, target: &Target) -> Option<(&'a str, CoreId)> {
        match (self, target) {
            (Self::Group(group), Target::Figure(target)) => Some((group, target.core)),
            _ => None,
        }
    }

    /// Check the current backend authority for a delayed settings write.
    ///
    /// Returns `true` for explicitly unscoped callers and tool defaults, or the backend's current
    /// Auto-workspace decision for an Alerts-owned figure.
    fn allows(&self, backend: &Backend, target: &Target) -> bool {
        match self.guarded_core(target) {
            Some((group, core)) => backend.workspace_action_allows_core(Some(group), core),
            None => true,
        }
    }
}

/// Everything the panel draws, read once per render so the store is not borrowed while building
/// elements that will want to write to it.
struct Snapshot {
    style: DrawStyle,
    fills: bool,
    /// The tool's own fill hue, when its fills are not the style's to pick.
    scale_swatch: Option<[u8; 3]>,
    switches: Vec<ToolSetting>,
    /// The tool the hotkey row switches, and whether the switch-figure hotkey stops on it.
    /// `None` for a drawn figure, which is not a tool and has no place in a cycle of tools.
    hotkey_cycle: Option<(FigureTool, bool)>,
}

fn snapshot(backend: &Backend, target: &Target) -> Option<Snapshot> {
    match target {
        Target::Figure(t) => {
            let store = backend.figures.borrow();
            let fig: &Figure = store.get(t.core, &t.market, t.id)?;
            let def = fig.tool().def();
            Some(Snapshot {
                style: fig.style(),
                // A figure the core owns has no fill in its blob (`sync_remote_alerts` reads none),
                // so one set here would be reverted by the next reconcile — a control that changes
                // nothing.
                fills: def.fills && !fig.from_server,
                scale_swatch: def.scale_swatch.map(|f| f()),
                switches: fig.kind.shape().settings(),
                hotkey_cycle: None,
            })
        }
        Target::ToolDefaults(tool) => {
            let def = tool.def();
            Some(Snapshot {
                style: backend.fig_style(*tool),
                fills: def.fills,
                scale_swatch: def.scale_swatch.map(|f| f()),
                switches: backend.tool_settings(*tool),
                hotkey_cycle: Some((*tool, backend.tool_in_cycle(*tool))),
            })
        }
    }
}

/// Line thickness in logical px, in the half-pixel steps the figure window has always offered.
const THICKNESS: Scale = Scale {
    min: 0.5,
    max: 6.0,
    step: 0.5,
};

/// Line opacity in whole per cent, in steps of five. The 5% floor is deliberate: nothing brings a
/// vanished line back.
const LINE_OPACITY: Scale = Scale {
    min: 5.0,
    max: 100.0,
    step: 5.0,
};

/// Fill opacity in whole per cent, in steps of five. Zero is the "No fill" check; the factory 18%
/// is reached through that check, the scale swatch or a colour pick, never by the slider.
const FILL_OPACITY: Scale = Scale {
    min: 0.0,
    max: 100.0,
    step: 5.0,
};

/// An opacity byte as the whole per cent the panel shows.
fn alpha_pct(alpha: u8) -> f32 {
    (alpha as f32 / 255.0 * 100.0).round()
}

/// A whole per cent as the opacity byte stored for it; [`alpha_pct`] reads every percent back.
fn pct_alpha(pct: f32) -> u8 {
    (pct / 100.0 * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Puts `value` on `scale`'s grid and inside its range.
///
/// The slider already rounds a drag to the grid, but a wheel notch from an off-grid stored value
/// (a 39% line, the 18% factory fill) moves by whole steps from where it stands and lands off it.
/// Snapping here keeps every value a user can set one the stepper offered.
fn snap(value: f32, scale: Scale) -> f32 {
    ((value / scale.step).round() * scale.step).clamp(scale.min, scale.max)
}

/// Stores a slider's per cent into an opacity byte on `scale`'s grid.
///
/// A move that lands on the per cent the byte already shows writes nothing: a stored `100` reads
/// as 39%, and rewriting it as `99` because the thumb was touched in place would be an edit the
/// user did not make.
fn set_alpha(alpha: &mut u8, pct: f32, scale: Scale) -> bool {
    let pct = snap(pct, scale);
    // Zero is the one per cent that is a state, not a strength: a stray byte of 1 reads as 0% yet
    // still paints a fill, and a move to zero must clear it rather than agree with the caption.
    if pct == 0.0 {
        let changed = *alpha != 0;
        *alpha = 0;
        return changed;
    }
    if alpha_pct(*alpha) == pct {
        return false;
    }
    *alpha = pct_alpha(pct);
    true
}

/// Stores a slider's thickness on the half-pixel grid, inside the slider's range.
///
/// A figure brought over from Moonbot may sit outside that range or off the grid; it keeps its
/// value until the first move, which pulls it onto the grid.
fn set_thickness(style: &mut DrawStyle, value: f32) -> bool {
    let next = snap(value, THICKNESS);
    let changed = next != style.thickness;
    style.thickness = next;
    changed
}

/// Stores the line's opacity from its slider.
fn set_line_opacity(style: &mut DrawStyle, pct: f32) -> bool {
    set_alpha(&mut style.color[3], pct, LINE_OPACITY)
}

/// Stores the fill's opacity from its slider. Zero turns the fill off, anything above turns it on.
fn set_fill_opacity(style: &mut DrawStyle, pct: f32) -> bool {
    set_alpha(&mut style.fill[3], pct, FILL_OPACITY)
}

/// The id a control of this panel keeps its widget state under: one per figure or tool, so a
/// different target is seeded afresh and two backends never share state.
fn style_key(id_prefix: &str, backend: &Entity<Backend>, target: &Target) -> String {
    match target {
        Target::Figure(figure) => format!(
            "{id_prefix}-{}-{:?}-{}-{}",
            backend.entity_id(),
            figure.core,
            figure.market,
            figure.id,
        ),
        Target::ToolDefaults(tool) => format!("{id_prefix}-{}-{tool:?}", backend.entity_id()),
    }
}

/// The writes a slider makes: `edit` while the thumb moves, then one flush when it is let go.
///
/// A move updates the figure and the store but holds back the core's copy of an armed figure
/// ([`Wire::Hold`]): a drag crosses dozens of steps, and a core-owned figure is rebuilt from the
/// blob the core echoes, so an echo of an earlier step would pull the thumb back under the user's
/// hand. The release sends the final state once, the way a figure drag does on mouse-up. Both go
/// through [`edit_style_held`], so `authority` is checked on each and a stale Alerts row changes
/// nothing. The first closure returns whether the style changed, the second sends the held copy.
fn style_writer(
    backend: &Entity<Backend>,
    target: &Target,
    authority: &WorkspaceAuthority,
    edit: fn(&mut DrawStyle, f32) -> bool,
) -> (
    impl Fn(f32, &mut App) -> bool + 'static,
    impl Fn(&mut App) + 'static,
) {
    let write = {
        let backend = backend.clone();
        let target = target.clone();
        let authority = authority.clone();
        move |value: f32, app: &mut App| {
            backend.update(app, |b, bcx| {
                let changed =
                    edit_style_held(b, &target, &authority, Wire::Hold, |s| edit(s, value));
                if changed {
                    bcx.notify();
                }
                changed
            })
        }
    };
    let flush = {
        let backend = backend.clone();
        let target = target.clone();
        let authority = authority.clone();
        move |app: &mut App| {
            backend.update(app, |b, _| {
                edit_style_held(b, &target, &authority, Wire::Flush, |_| false);
            });
        }
    };
    (write, flush)
}

/// What a style edit does about the core's copy of an armed figure.
#[derive(Clone, Copy, PartialEq)]
enum Wire {
    /// Update the figure and re-upsert it, as every click does.
    Send,
    /// Update the figure only; a slider mid-drag, whose last state [`Wire::Flush`] sends.
    Hold,
    /// Apply no edit, only send the figure's current state to the core.
    Flush,
}

/// Applies a style edit to whichever target the panel is aimed at, sending it to the core at once.
///
/// The write path for every click-shaped control, so no row can reach past it and edit one target
/// while the panel is showing the other. `authority` is checked before the callback, so a stale
/// group-owned figure changes nothing. Returns whether an authorized edit changed anything, so a
/// refused click or one that moved nothing wakes no observer.
fn edit_style(
    b: &mut Backend,
    target: &Target,
    authority: &WorkspaceAuthority,
    f: impl FnOnce(&mut DrawStyle) -> bool,
) -> bool {
    if !authority.allows(b, target) {
        return false;
    }
    apply_style(b, target, Wire::Send, f)
}

/// [`edit_style`] for a slider: the same target, the same `authority` check, but the core's copy of
/// an armed figure is held back ([`Wire::Hold`]) or sent ([`Wire::Flush`]) rather than sent per
/// call. Returns whether an authorized edit changed anything; a flush never does.
fn edit_style_held(
    b: &mut Backend,
    target: &Target,
    authority: &WorkspaceAuthority,
    wire: Wire,
    f: impl FnOnce(&mut DrawStyle) -> bool,
) -> bool {
    if !authority.allows(b, target) {
        return false;
    }
    apply_style(b, target, wire, f)
}

/// The write itself, after the caller's authority check: `f` on the figure or tool default, and
/// `wire` for what then happens to the core's copy. A tool default has none, so a flush does
/// nothing to it.
fn apply_style(
    b: &mut Backend,
    target: &Target,
    wire: Wire,
    f: impl FnOnce(&mut DrawStyle) -> bool,
) -> bool {
    match (target, wire) {
        (Target::Figure(t), Wire::Send) => b.edit_figure(t.core, &t.market, t.id, |fig| {
            let mut style = fig.style();
            f(&mut style) && fig.set_style(style)
        }),
        (Target::Figure(t), Wire::Hold) => {
            b.figures.borrow_mut().edit(t.core, &t.market, t.id, |fig| {
                let mut style = fig.style();
                f(&mut style) && fig.set_style(style)
            })
        }
        (Target::Figure(t), Wire::Flush) => {
            b.reupsert_figure_alert(t.core, &t.market, t.id);
            false
        }
        (Target::ToolDefaults(_), Wire::Flush) => false,
        (Target::ToolDefaults(tool), _) => f(b.fig_style_mut(*tool)),
    }
}

/// Takes the tool in or out of the switch-figure cycle — Moonbot's `HotKey` checkbox.
///
/// The one write here that carries no [`WorkspaceAuthority`], and structurally rather than by
/// omission: it takes a [`FigureTool`] and no target at all, so there is no figure — stale or
/// otherwise — that it could reach. The row that calls it is rendered only for
/// [`Target::ToolDefaults`], which `WorkspaceAuthority::guarded_core` already answers `None` for.
///
/// Args:
///     backend: Application state holding the exclusion list, in `hotkeys.toml`.
///     tool: The tool whose participation is being switched.
///     on: Whether the hotkey should stop on this tool.
///     app: Application context for the deferred callback.
fn edit_hotkey_cycle(backend: &Entity<Backend>, tool: FigureTool, on: bool, app: &mut App) {
    backend.update(app, |b, bcx| {
        if b.set_tool_in_cycle(tool, on) {
            bcx.notify();
        }
    });
}

/// Applies one of the tool's own switches to whichever target the panel is aimed at.
///
/// `authority` is checked before either the figure or tool-default writer. Returns `false` when a
/// scoped figure is stale or the selected switch already has the requested value.
fn edit_switch(
    b: &mut Backend,
    target: &Target,
    authority: &WorkspaceAuthority,
    key: &str,
    on: bool,
) -> bool {
    if !authority.allows(b, target) {
        return false;
    }
    match target {
        Target::Figure(t) => b.edit_figure(t.core, &t.market, t.id, |fig| {
            fig.kind.shape_mut().set_setting(key, on)
        }),
        Target::ToolDefaults(tool) => b.set_tool_setting(*tool, key, on),
    }
}

/// The panel's content: every row, in the order a reader looks for them.
///
/// `None` when there is nothing to show — the figure was deleted from another window, or dropped
/// when its core disconnected while the panel was open.
/// `custom_color` is an optional host-owned picker. Other hosts use the shared MoonUI adapter
/// seeded from this target's stored RGB.
/// `authority` is cloned into every write callback so an Alerts-hosted surface can refuse a stale
/// core while chart and tool-default hosts remain explicitly unscoped.
pub(crate) fn rows<V: 'static>(
    backend: &Entity<Backend>,
    target: &Target,
    authority: WorkspaceAuthority,
    custom_color: Option<AnyElement>,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    let p = MoonPalette::active(cx);
    let snap = snapshot(backend.read(cx), target)?;
    let label = |s: &str| div().text_color(rgb(p.text_muted)).child(s.to_string());
    // One slider row: its widget state is keyed per target, and its writes go through the funnel.
    let slider = |id: &'static str,
                  scale: Scale,
                  value: f32,
                  caption: String,
                  edit: fn(&mut DrawStyle, f32) -> bool| {
        let (write, flush) = style_writer(backend, target, &authority, edit);
        FigSlider::new(
            style_key(id, backend, target),
            scale,
            value,
            caption,
            write,
            flush,
        )
    };

    let mut rows = v_flex().gap(design::ui_px(cx, 6.0));
    rows = rows
        .child(label(&t!("chart.fig.color")))
        .child(custom_color.unwrap_or_else(|| {
            color_picker(
                backend,
                target,
                &authority,
                "figset-color",
                snap.style.color,
                true,
            )
            .into_any_element()
        }))
        .child(label(&t!("chart.fig.thickness")))
        .child(slider(
            "figset-th",
            THICKNESS,
            snap.style.thickness,
            format!("{:.1}", snap.style.thickness),
            set_thickness,
        ))
        .child(label(&t!("chart.fig.opacity")))
        .child(slider(
            "figset-op",
            LINE_OPACITY,
            alpha_pct(snap.style.color[3]),
            format!("{}%", alpha_pct(snap.style.color[3])),
            set_line_opacity,
        ))
        .child(label(&t!("chart.fig.kind")))
        .child(kind_row(backend, target, &authority, snap.style.kind));

    // Moonbot puts its `HotKey` switch on the same line as the line kind, and it belongs to the
    // TOOL: a figure already drawn has no place in a cycle of tools, so the row is absent there
    // rather than shown disabled.
    if let Some((tool, on)) = snap.hotkey_cycle {
        rows = rows.child(hotkey_cycle_row(backend, tool, on, cx));
    }

    if snap.fills {
        rows = rows
            .child(label(&t!("chart.fig.fill")))
            .child(fill_row(backend, target, &authority, &snap, p, cx));
        rows = rows
            .child(label(&t!("chart.fig.fill_opacity")))
            .child(slider(
                "figset-fop",
                FILL_OPACITY,
                alpha_pct(snap.style.fill[3]),
                format!("{}%", alpha_pct(snap.style.fill[3])),
                set_fill_opacity,
            ));
    }

    // The tool's own switches, last: they are what makes this tool's settings different from every
    // other tool's, and a reader looks for the shared controls first.
    if !snap.switches.is_empty() {
        rows = rows.child(label(&t!("chart.fig.parts"))).child(switch_row(
            backend,
            target,
            &authority,
            &snap.switches,
        ));
    }
    Some(rows.into_any_element())
}

/// The shared look of the panel's frame: surface, border, radius, shadow, text size.
fn shell<V: 'static>(id: &'static str, cx: &mut Context<V>) -> Stateful<Div> {
    let p = MoonPalette::active(cx);
    div()
        .id(id)
        .absolute()
        .p(design::ui_px(cx, 8.0))
        .bg(rgb(p.surface))
        .border_1()
        .border_color(rgb(p.border))
        .rounded(design::r_container(cx))
        .shadow_lg()
        .text_size(design::t_body(cx))
        // The chart under the panel must take none of the panel's input, and BOTH frames float
        // over it: the tab strip's cluster is painted after the chart, so its copy of the panel
        // hangs over the plot exactly like the chart's own. Every button matters here — left-down
        // places a figure node, starts a pan or moves an ORDER, left-up finishes a draft,
        // right-down opens the chart's menu, and the wheel zooms the chart out from under a panel
        // still pinned to the old coordinates.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        // The right-button RELEASE too: the chart only suppresses that release when it saw the
        // press, and the press stops here — so without this the Main stack would leave fullscreen
        // when someone right-clicks the panel.
        .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        // And movement, or the crosshair, the figure hover and the draft preview would keep
        // tracking a cursor that is over a panel, not over the chart.
        .on_mouse_move(|_, _, cx| cx.stop_propagation())
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
}

/// Renders the panel over a chart, anchored at the point it was opened from.
///
/// `at` is that point in WINDOW coordinates — the same point the figure's context menu is opened
/// with — and the frame is deferred and snapped to the window, exactly as a menu is. That is what
/// replaced a hand-written clamp against the chart slot: the clamp had to know the slot's size, its
/// scale factor and a guess at how much of the panel must stay visible, and it still left the panel
/// running under the dock below, where the slot clipped it instead of scrolling it. The window is
/// the only box that can answer "does this fit", so it is asked. `authority` governs every delayed
/// write from the returned panel.
pub(crate) fn render<V: 'static>(
    backend: &Entity<Backend>,
    target: &FigStyleTarget,
    authority: WorkspaceAuthority,
    at: Point<Pixels>,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    let content = rows(
        backend,
        &Target::Figure(target.clone()),
        authority,
        None,
        cx,
    )?;
    Some(
        deferred(
            anchored()
                .position(at)
                .snap_to_window_with_margin(design::ui_px(cx, 8.0))
                .child(
                    shell("figstyle-panel", cx)
                        // Grows with the font, like the toolbar's copy of this panel.
                        .w(design::font_w_px(cx, 232.0))
                        // A ceiling, not a fit: a Fibonacci's eleven switches scroll inside it
                        // rather than making a panel taller than the window it must stay inside.
                        .max_h(design::ui_px(cx, 420.0))
                        .overflow_y_scroll()
                        .child(content),
                ),
        )
        .into_any_element(),
    )
}

/// Renders the panel under the toolbar button that opened it, for the tool's own defaults.
///
/// Positioned by its trigger rather than by the window: it hangs from a button in the tab strip,
/// which never moves out from under it. The height is a fixed cap and the content scrolls inside
/// it, which is what keeps a ratio scale's eleven switches reachable in a short window.
/// `authority` is explicit even though the toolbar currently supplies `Unscoped` tool defaults.
pub(crate) fn render_tool_defaults<V: 'static>(
    backend: &Entity<Backend>,
    tool: FigureTool,
    authority: WorkspaceAuthority,
    custom_color: Option<AnyElement>,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    let content = rows(
        backend,
        &Target::ToolDefaults(tool),
        authority,
        custom_color,
        cx,
    )?;
    Some(
        shell("figstyle-tool-panel", cx)
            .top_full()
            .left_0()
            .mt(design::ui_px(cx, 4.0))
            // Grow with font size; otherwise labels and values wrap at +6.
            .w(design::font_w_px(cx, 232.0))
            .max_h(design::ui_px(cx, 420.0))
            .overflow_y_scroll()
            .child(content)
            .into_any_element(),
    )
}

/// Pick arbitrary line or fill RGB through the existing authority-checked style writer.
/// Opacity remains independent; choosing a fill color enables a previously disabled fill.
fn color_picker(
    backend: &Entity<Backend>,
    target: &Target,
    authority: &WorkspaceAuthority,
    id_prefix: &'static str,
    current: [u8; 4],
    line: bool,
) -> impl IntoElement {
    let id = style_key(id_prefix, backend, target);
    let backend = backend.clone();
    let target = target.clone();
    let authority = authority.clone();
    crate::controls::color_picker::ColorPicker::new(
        id,
        [current[0], current[1], current[2]],
        move |color, app| {
            backend.update(app, |b, bcx| {
                let changed = edit_style(b, &target, &authority, |s| {
                    let slot = if line { &mut s.color } else { &mut s.fill };
                    let alpha = if !line && slot[3] == 0 {
                        DEFAULT_FILL_ALPHA
                    } else {
                        slot[3]
                    };
                    let next = [color[0], color[1], color[2], alpha];
                    let changed = *slot != next;
                    *slot = next;
                    changed
                });
                if changed {
                    bcx.notify();
                }
            });
        },
    )
}

/// The fill row: a no-fill switch plus either the RGB picker or, for a tool that colours itself
/// from a typed scale, a single cell that switches the fill back on in the scale's own hues. All
/// callbacks carry `authority` through the shared style-write funnel.
fn fill_row<V: 'static>(
    backend: &Entity<Backend>,
    target: &Target,
    authority: &WorkspaceAuthority,
    snap: &Snapshot,
    p: MoonPalette,
    cx: &mut Context<V>,
) -> impl IntoElement {
    let has_fill = snap.style.fill[3] > 0;
    let backend_off = backend.clone();
    let target_off = target.clone();
    let authority_off = authority.clone();
    let mut row = h_flex()
        .items_center()
        .gap(design::ui_px(cx, 3.0))
        .flex_wrap()
        .child(
            MoonCheckbox::new("figset-fill-off")
                .label(t!("chart.fig.no_fill").to_string())
                .checked(!has_fill)
                .on_change(move |off, _, app| {
                    backend_off.update(app, |b, bcx| {
                        if edit_style(b, &target_off, &authority_off, |s| {
                            let alpha = if *off { 0 } else { DEFAULT_FILL_ALPHA };
                            let changed = s.fill[3] != alpha;
                            s.fill[3] = alpha;
                            changed
                        }) {
                            bcx.notify();
                        }
                    });
                }),
        );
    if let Some([r, g, b]) = snap.scale_swatch {
        let backend_on = backend.clone();
        let target_on = target.clone();
        let authority_on = authority.clone();
        row = row.child(
            div()
                .id("figset-fill-scale")
                .w(design::ui_px(cx, 16.0))
                .h(design::ui_px(cx, 16.0))
                .rounded(design::ui_px(cx, 3.0))
                .bg(gpui::rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32))
                .border_2()
                .border_color(if has_fill {
                    rgb(p.accent)
                } else {
                    rgb(p.border)
                })
                .cursor_pointer()
                .tooltip(move |window, cx| {
                    crate::panels::common::text_tooltip(t!("chart.fig.scale_fill").to_string())(
                        window, cx,
                    )
                })
                .on_click(move |_, _w, app| {
                    backend_on.update(app, |b, bcx| {
                        if edit_style(b, &target_on, &authority_on, |s| {
                            if s.fill[3] != 0 {
                                return false;
                            }
                            s.fill[3] = DEFAULT_FILL_ALPHA;
                            true
                        }) {
                            bcx.notify();
                        }
                    });
                }),
        );
        return row.into_any_element();
    }
    row.child(color_picker(
        backend,
        target,
        authority,
        "figset-fill",
        snap.style.fill,
        false,
    ))
    .into_any_element()
}

/// The five line kinds as buttons rather than a dropdown: five is few enough to show at once, and
/// a row of chips needs no state of its own to live in the view that hosts this panel. Each button
/// carries `authority` through the shared style writer.
fn kind_row(
    backend: &Entity<Backend>,
    target: &Target,
    authority: &WorkspaceAuthority,
    current: LineKind,
) -> impl IntoElement {
    let mut row = h_flex().items_center().gap(px(3.0)).flex_wrap();
    for (i, kind) in LineKind::ALL.into_iter().enumerate() {
        let backend = backend.clone();
        let target = target.clone();
        let authority = authority.clone();
        let selected = kind == current;
        row = row.child(
            MoonButton::new(ElementId::Name(SharedString::from(format!(
                "figset-kind-{i}"
            ))))
            .label(kind.label())
            .variant(if selected {
                MoonButtonVariant::Blue
            } else {
                MoonButtonVariant::Ghost
            })
            .selected(selected)
            .on_click(move |_, _w, app| {
                backend.update(app, |b, bcx| {
                    if edit_style(b, &target, &authority, |s| {
                        let changed = s.kind != kind;
                        s.kind = kind;
                        changed
                    }) {
                        bcx.notify();
                    }
                });
            })
            .render(),
        );
    }
    row
}

/// Moonbot's `HotKey` switch for one tool: whether the switch-figure hotkey stops on it.
///
/// A checkbox rather than one more of [`switch_row`]'s chips: those are the TOOL's own switches,
/// which come from the tool and are rendered from its list, while this one is about the hotkey and
/// belongs to no tool's geometry.
///
/// Args:
///     backend: Application state, updated by the deferred callback.
///     tool: The tool this row switches.
///     on: Whether the tool currently takes part in the cycle.
///     cx: View context used for font-scaled geometry.
///
/// Returns:
///     The rendered row.
fn hotkey_cycle_row<V: 'static>(
    backend: &Entity<Backend>,
    tool: FigureTool,
    on: bool,
    cx: &mut Context<V>,
) -> AnyElement {
    let backend = backend.clone();
    h_flex()
        .id("figset-hotkey")
        .items_center()
        .gap(design::ui_px(cx, 6.0))
        .child(
            MoonCheckbox::new("figset-hotkey-cb")
                .checked(on)
                .label(t!("chart.fig.hotkey").to_string())
                .on_change(move |checked: &bool, _window, app| {
                    edit_hotkey_cycle(&backend, tool, *checked, app);
                }),
        )
        .tooltip(move |window, cx| {
            crate::panels::common::text_tooltip(t!("chart.fig.hotkey_tip").to_string())(window, cx)
        })
        .into_any_element()
}

/// The tool's own switches, as chips that read as pressed when on. Labelled by the tool, so this
/// row draws a ratio scale's levels without knowing what a level is. Each chip carries `authority`
/// through the shared switch writer and may refuse a stale group-owned figure.
fn switch_row(
    backend: &Entity<Backend>,
    target: &Target,
    authority: &WorkspaceAuthority,
    switches: &[ToolSetting],
) -> impl IntoElement {
    let mut row = h_flex().items_center().gap(px(3.0)).flex_wrap();
    for (i, s) in switches.iter().enumerate() {
        let backend = backend.clone();
        let target = target.clone();
        let authority = authority.clone();
        let key = s.key.clone();
        let on = s.on;
        row = row.child(
            MoonButton::new(ElementId::Name(SharedString::from(format!(
                "figset-switch-{i}"
            ))))
            .label(s.label.clone())
            .variant(if on {
                MoonButtonVariant::Blue
            } else {
                MoonButtonVariant::Ghost
            })
            .selected(on)
            .on_click(move |_, _w, app| {
                backend.update(app, |b, bcx| {
                    if edit_switch(b, &target, &authority, &key, !on) {
                        bcx.notify();
                    }
                });
            })
            .render(),
        );
    }
    row
}

#[cfg(test)]
mod tests;
