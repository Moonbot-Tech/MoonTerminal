//! Replace the dock's paint with a measured projection of the editor's visible tree.

use gpui::{prelude::FluentBuilder, *};
use moon_core::config::presets::{
    DockId, PresetMode, PresetNode,
    allocate::TAB_HEIGHT,
    edit::{Divider, NodePath},
    ids::{BlockKind, kind_of},
};
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonDisclosureDirection, MoonPalette, MoonTabItem,
    MoonTabStrip, MoonTheme, MoonThemeScope, h_flex, v_flex,
};
use rust_i18n::t;
use std::collections::HashMap;

use super::{
    Editor, Screen, Shell, dividers, drag, empty, float::Projection, gate, overlay, pane,
    preview::Previews, strip,
};
use crate::{
    chrome::lite::LiteView,
    design,
    panels::{common::text_tooltip, instance::twin_label},
    persistence::panel_meta,
};

/// Header, body and overlay use the same screen entity, keyed by this edit rather than its group.
pub(in crate::shell) struct Mounted {
    screen: Entity<Screen>,
    frame: Option<gate::Frame>,
    width: f32,
    rail: Option<(f32, AnyElement)>,
    palette: MoonPalette,
}

/// GPUI has already divided pointer positions and the viewport by this host's zoom.
/// Only editor chrome needs compensation, never the scene or its hit targets.
pub(super) fn chrome_ratio(window: &Window, cx: &App) -> f32 {
    (design::window_look::common_zoom(cx) / window.content_zoom()).max(0.25)
}

/// Resolve the palette, measurements and controls *inside* the scope. Constructing them
/// before attaching the child would bake the scene's appearance into both editor surfaces.
#[derive(IntoElement)]
struct Chrome {
    screen: Entity<Screen>,
    frame: Option<gate::Frame>,
    pane_width: Option<f32>,
}

impl RenderOnce for Chrome {
    /// Mark the actual rendered bounds, in the same units as GPUI's pointer events.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        #[cfg(test)]
        super::tests::CHROME.with(|seen| {
            let mut surfaces = seen.get();
            surfaces[usize::from(self.pane_width.is_some())] = Some(p);
            seen.set(surfaces);
        });
        let body = match self.pane_width {
            Some(width) => pane::view(&self.screen, width, p, window, cx),
            None => strip::bar(&self.screen, p, window, cx),
        };
        gate::mark(body, &self.frame)
    }
}

/// Sync only on entry or an editor change. Hovering over a card does not rebuild preview panels.
pub(in crate::shell) fn mount(
    shell: &mut Shell,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Option<Mounted> {
    let editor = shell.editing.clone()?;
    let owner = cx.weak_entity();
    let screen = window.use_keyed_state(
        ("workspace-editor", editor.entity_id()),
        cx,
        |window, cx| Screen::new(owner, editor.clone(), window, cx),
    );
    if screen.read(cx).dirty {
        let mut previews = screen
            .update(cx, |state, _| state.previews.take())
            .unwrap_or_else(|| Previews::new(shell, cx));
        previews.opened = screen.read(cx).desk.opened;
        previews.sync(&editor, window, cx);
        #[cfg(test)]
        super::tests::SYNCS.with(|n| n.set(n.get() + 1));
        screen.update(cx, |state, cx| {
            state.preferences.refresh(editor.read(cx), cx);
            state.previews = Some(previews);
            state.dirty = false;
        });
    }
    overlay::prepare(&screen, shell, window, cx);
    let palette = MoonPalette::active(cx);
    let frame = gate::frame(shell.backend.read(cx), window);
    let state = screen.read(cx);
    let width = window.viewport_size().width.as_f32();
    let auto = editor.read(cx).mode == PresetMode::Auto;
    let pane = match &state.gesture {
        Some(drag::Gesture::Scale(hold)) => (hold.pane_width / window.content_zoom()).min(width),
        _ => pane::fitted(state.pane.width, width, auto, chrome_ratio(window, cx)),
    };
    let rail = if auto {
        let width = dividers::rail_width(state, width - pane, cx);
        let density = crate::workspace::workspace_rail_density(width);
        Some((width, shell.workspace_rail(density, palette, window, cx)))
    } else {
        None
    };
    Some(Mounted {
        screen,
        frame,
        width: pane,
        rail,
        palette,
    })
}

impl Mounted {
    /// Only the appearance pane or a saved private zoom needs a second row measurement.
    pub(in crate::shell) fn fit_scale(
        &self,
        shell: &Shell,
        lite: &LiteView,
        window: &mut Window,
        cx: &mut Context<Shell>,
    ) {
        let state = self.screen.read(cx);
        if state.pane.appearance_open()
            || state.editor.read(cx).record.draft.look().scale().is_some()
        {
            let editor = state.editor.clone();
            super::scale::preview(shell, &editor, lite, window, cx);
        }
    }

    /// Resolve only the draft's visibility preferences, without installing them in the backend.
    pub(in crate::shell) fn lite(&self, cx: &App) -> Option<LiteView> {
        self.screen.read(cx).draft_rows(cx)
    }

    /// The lock consumes preview input during capture. Inspect editor gestures before it runs.
    pub(in crate::shell) fn input(&self) -> AnyElement {
        drag::listen(&self.screen).into_any_element()
    }

    /// Both the geometry and the legacy additive font channel scale together. The scope
    /// inherits content zoom from the host, so their product is the common application zoom.
    fn chrome(&self, pane_width: Option<f32>, window: &Window, cx: &App) -> MoonThemeScope {
        let ratio = chrome_ratio(window, cx);
        let mut config = cx.global::<MoonTheme>().config.clone().with_ui_scale(ratio);
        for tokens in [&mut config.dark, &mut config.light] {
            tokens.scale.font *= ratio;
            tokens.scale.font_delta *= ratio;
        }
        MoonThemeScope::new(config)
            .id(if pane_width.is_some() {
                "editor-pane-theme"
            } else {
                "editor-strip-theme"
            })
            .flex_none()
            .child(Chrome {
                screen: self.screen.clone(),
                frame: self.frame.clone(),
                pane_width,
            })
    }

    /// Only the editor controls and the existing window frame pass the input gate.
    pub(in crate::shell) fn strip(&self, window: &mut Window, cx: &mut App) -> MoonThemeScope {
        self.chrome(None, window, cx).w_full()
    }

    /// The ordinary workspace's vertical scroll floor would put the inspector outside a short window.
    pub(in crate::shell) fn workspace(
        &mut self,
        toolbar: AnyElement,
        status: AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let p = self.palette;
        let mut row = h_flex().flex_1().min_h_0().w_full().overflow_hidden();
        if let Some((width, rail)) = self.rail.take() {
            row = row
                .child(
                    div()
                        .relative()
                        .flex_none()
                        .w(px(width))
                        .h_full()
                        .overflow_hidden()
                        .debug_selector(|| "editor-rail".into())
                        .child(rail)
                        .child(shield()),
                )
                .child(dividers::rail_grip(p));
        }
        let pane = self
            .chrome(Some(self.width), window, cx)
            .w(px(self.width))
            .h_full()
            .min_h_0();
        row = row.child(surface(self.screen.clone(), p)).child(pane);
        v_flex()
            .min_h_0()
            .flex_1()
            .w_full()
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w_full()
                    .child(self.screen.read(cx).editor.read(cx).buttons.lane(
                        moon_core::config::presets::sections::bars::BarId::Trading,
                        toolbar,
                    ))
                    .child(shield()),
            )
            .child(row)
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w_full()
                    .child(status)
                    .child(shield()),
            )
    }

    /// Carried views can extend over the chrome or inspector without taking focus.
    pub(in crate::shell) fn overlay(
        &self,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        overlay::paint(&self.screen, self.palette, window, cx)
    }
}

/// A covered panel has no live hover target, even on a stationary pointer.
fn shield() -> Div {
    div().absolute().inset_0().occlude()
}

/// Positions relative to the measured scene, independent of title height and window zoom.
pub(super) fn bounds([x, y, w, h]: [f32; 4]) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w.max(0.)), px(h.max(0.))))
}

/// Lay out an overlay exactly on its allocation without consuming the block's content area.
pub(super) fn at(r: Bounds<Pixels>) -> Div {
    div()
        .absolute()
        .left(r.left())
        .top(r.top())
        .w(r.size.width)
        .h(r.size.height)
}

/// Measure the available slot in this frame, before laying out the preview views.
/// Using last frame's size would make the first release after a resize land in the wrong slot.
fn surface(screen: Entity<Screen>, p: MoonPalette) -> Div {
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .debug_selector(|| "editor-scene".into())
        .child(
            canvas(
                move |frame, window, cx| {
                    let main = Projection::main(frame.size);
                    let floating = Projection::floating(screen.read(cx), frame.size, cx);
                    let editor = screen.read(cx).editor.clone();
                    let focused = editor.read(cx).record.draft.focused_window();
                    let active = floating.filter(|f| f.target == focused).unwrap_or(main);
                    if screen.read(cx).bounds.size != frame.size
                        || editor.read(cx).area != active.area
                        || active.target != focused
                    {
                        editor.update(cx, |e, c| {
                            let _ = e.record.draft.set_main_area(main.area);
                            e.focus_surface(active, c);
                        });
                    }
                    let mut counters = counters(&screen, window, cx);
                    let layout = Layout::measure(editor.read(cx), main, floating, &counters, cx);
                    let selected = editor.read(cx).selected.clone();
                    let previous = screen.read(cx).layout.navigation(selected.as_deref());
                    screen.update(cx, |state, cx| {
                        // The adjacent library fits its miniatures to this same height.
                        if state.bounds.size.height != frame.size.height {
                            cx.notify();
                        }
                        state.bounds = frame;
                        state.layout = layout;
                    });
                    let mut element = screen
                        .read(cx)
                        .layout
                        .draw(screen.read(cx), &mut counters, p, cx)
                        .into_any_element();
                    // The native toolbar allocates its leading slot during this prepaint only.
                    cx.set_global(Drawing(screen.downgrade()));
                    element.prepaint_as_root(frame.origin, frame.size.into(), window, cx);
                    cx.remove_global::<Drawing>();
                    if previous != screen.read(cx).layout.navigation(selected.as_deref()) {
                        let screen = screen.downgrade();
                        cx.defer(move |cx| {
                            let _ = screen.update(cx, |_, cx| cx.notify());
                        });
                    }
                    element
                },
                |_, mut element, window, cx| element.paint(window, cx),
            )
            .absolute()
            .size_full(),
        )
}

/// A scoped render context. Outside the scene even a chart of the same host draws its own tabs.
struct Drawing(WeakEntity<Screen>);
impl Global for Drawing {}

/// The native coin strip folds inside one slot. Reserve its far edge on every
/// editor frame, just like dock tabs, so its overflow never jumps on hover.
pub(crate) fn coin_row_width(name: &str, window: &Window, cx: &App) -> Option<Pixels> {
    let screen = cx.try_global::<Drawing>()?.0.upgrade()?;
    let state = screen.read(cx);
    if state.editor.read(cx).window != window.window_handle() {
        return None;
    }
    let leaf = state
        .layout
        .leaves
        .iter()
        .find(|l| l.name == name && l.tabs.is_empty() && l.overflow.is_none())?;
    Some(leaf.quick()?.left() - leaf.rect.left() - px(4.))
}

/// Only preview controls need a paint guard. Leave the live panel's element tree intact.
pub(crate) fn corner_control(control: impl IntoElement, cx: &App) -> AnyElement {
    let control = control.into_any_element();
    if cx.try_global::<Drawing>().is_some() {
        use crate::chrome::controls::ObserveBounds;
        Corner.track(control)
    } else {
        control
    }
}

/// Preserve each control's own flex and absolute geometry. A table menu can wrap to
/// a second line, and only the top-right pane of a chart grid can be under Quick.
struct Corner;

impl crate::chrome::controls::ObserveBounds for Corner {
    /// Compare the visible part in scene coordinates, including dock headers and scroll offsets.
    fn visible(&self, bounds: Bounds<Pixels>, window: &Window, cx: &App) -> bool {
        let Some(screen) = cx
            .try_global::<Drawing>()
            .and_then(|drawing| drawing.0.upgrade())
        else {
            return true;
        };
        let state = screen.read(cx);
        if state.editor.read(cx).window != window.window_handle() {
            return true;
        }
        let mut local = bounds.intersect(&window.content_mask().bounds);
        local.origin -= state.bounds.origin;
        let Some(surface) = state.layout.surface(local.center()) else {
            return true;
        };
        !state.layout.leaves[surface.leaves.clone()]
            .iter()
            .any(|leaf| {
                leaf.focused(state, cx)
                    && leaf
                        .quick()
                        .is_some_and(|actions| !local.intersect(&actions).is_empty())
            })
    }

    /// The headless fixture compares real painted faces before, during and after selection.
    fn record(&self, _bounds: Bounds<Pixels>, _: &mut Window, _: &mut App) {
        #[cfg(test)]
        super::tests::CORNERS.with_borrow_mut(|frame| {
            if let Some(frame) = frame {
                frame.push(_bounds);
            }
        });
    }
}

/// Chart and Detects previews share the draft only inside this window's scene prepaint.
/// Detached and peer windows retain their live layouts for the entire edit.
pub(crate) fn drawing_lite(window: AnyWindowHandle, cx: &App) -> Option<LiteView> {
    let screen = cx.try_global::<Drawing>()?.0.upgrade()?;
    let state = screen.read(cx);
    if state.editor.read(cx).window != window {
        return None;
    }
    state.draft_rows(cx)
}

impl Screen {
    /// The face and its matching shelf chip identify the same moving placement.
    pub(super) fn moving_button(
        &self,
    ) -> Option<&moon_core::config::presets::sections::bars::PlaceId> {
        match &self.gesture {
            Some(drag::Gesture::Control(d)) => d.moving_place(),
            _ => None,
        }
    }

    /// Only this scene gets placement marks. The picker's preview keeps the live behaviour.
    pub(super) fn draft_rows(&self, cx: &App) -> Option<LiteView> {
        let mut rows = self.preferences.lite()?;
        rows.editor = Some(self.editor.read(cx).buttons.carrying(self.moving_button()));
        Some(rows)
    }
}

/// Substitute the editor's controls inside the chart's actual tab slot, leaving its toolbar intact.
pub(crate) fn chart_strip(name: &str, window: &Window, cx: &App) -> Option<AnyElement> {
    let screen = cx.try_global::<Drawing>()?.0.upgrade()?;
    if screen.read(cx).editor.read(cx).window != window.window_handle() {
        return None;
    }
    let name = name.to_owned();
    let selector = format!("editor-chart-lead-{name}");
    Some(
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .debug_selector(move || selector)
            .child(
                canvas(
                    move |slot, window, cx| {
                        let state = screen.read(cx);
                        let mut local = slot.intersect(&state.bounds);
                        local.origin -= state.bounds.origin;
                        let leaf = state.layout.leaves.iter().find(|l| l.name == name)?;
                        local = local.intersect(&leaf.rect);
                        let scale = leaf.scale;
                        let mut controls = pane::chart::controls(
                            state.editor.read(cx),
                            &name,
                            local.map_size(|v| v / scale),
                            state.adding_tab.as_ref() == Some(&name),
                            cx,
                        );
                        if scale < 1. {
                            for control in &mut controls {
                                control.rect.origin -= local.origin;
                                control.rect = control.rect.map(|v| v * scale);
                                control.rect.origin += local.origin;
                            }
                        }
                        let p = MoonPalette::active(cx);
                        let mut row = div()
                            .relative()
                            .size_full()
                            .children(
                                controls
                                    .iter()
                                    .map(|control| control.face(local.origin, p, cx)),
                            )
                            .into_any_element();
                        screen.update(cx, |state, _| {
                            if let Some(leaf) =
                                state.layout.leaves.iter_mut().find(|l| l.name == name)
                            {
                                leaf.chart = controls;
                            }
                        });
                        row.prepaint_as_root(slot.origin, slot.size.into(), window, cx);
                        Some(row)
                    },
                    |_, row, window, cx| {
                        if let Some(mut row) = row {
                            row.paint(window, cx);
                        }
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .into_any_element(),
    )
}

/// A counter is laid out once before the strip chooses its visible interval.
struct Counter {
    element: AnyElement,
    size: Size<Pixels>,
}

impl Counter {
    /// Keep a readable label first and clip a very long row of coloured pills at the tab edge.
    fn draw(mut self, width: Pixels, name: String) -> Div {
        div()
            .flex_none()
            .w(width)
            .h(self.size.height)
            .overflow_hidden()
            .debug_selector(|| format!("editor-counter-{name}"))
            .child(
                canvas(
                    move |b, w, cx| {
                        self.element.prepaint_at(b.origin, w, cx);
                        self.element
                    },
                    |_, mut element, w, cx| element.paint(w, cx),
                )
                .size_full(),
            )
    }
}

/// Keep the screen unleased while asking each panel to render its actual title suffix.
fn counters(
    screen: &Entity<Screen>,
    window: &mut Window,
    cx: &mut App,
) -> HashMap<String, Counter> {
    use crate::panels::{CoreStatusView, NewsView};
    use moon_ui::Panel as _;
    let views = screen
        .read(cx)
        .previews
        .as_ref()
        .map(Previews::counter_views)
        .unwrap_or_default();
    views
        .into_iter()
        .filter_map(|(name, view)| {
            let mut element = match kind_of(&name)? {
                BlockKind::News => view
                    .downcast::<NewsView>()
                    .ok()?
                    .update(cx, |panel, c| panel.title_suffix(window, c)),
                BlockKind::CoreStatus => view
                    .downcast::<CoreStatusView>()
                    .ok()?
                    .update(cx, |panel, c| panel.title_suffix(window, c)),
                _ => None,
            }?;
            let size = element.layout_as_root(
                size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                window,
                cx,
            );
            Some((name, Counter { element, size }))
        })
        .collect()
}

/// Each leaf refers to exactly one mounted view, with every tab still available for dragging.
#[derive(Default)]
pub(super) struct Layout {
    pub leaves: Vec<Leaf>,
    surfaces: Vec<Surface>,
}

/// A front-to-back hit must stop at the floating window even where its dock is empty.
pub(super) struct Surface {
    pub projection: Projection,
    pub leaves: std::ops::Range<usize>,
    pub dividers: Vec<Divider>,
}

/// A tab's interval is also its insertion target.
pub(super) struct Tab {
    pub name: String,
    pub label: SharedString,
    pub rect: Bounds<Pixels>,
    pub index: usize,
}

/// A visible slot with its own dock strip and, optionally, chart-tab controls.
pub(super) struct Leaf {
    pub scale: f32,
    pub rect: Bounds<Pixels>,
    pub path: NodePath,
    pub name: String,
    pub bare: bool,
    pub members: Vec<String>,
    pub tabs: Vec<Tab>,
    pub overflow: Option<Bounds<Pixels>>,
    pub chart: Vec<pane::chart::Control>,
    quick_top: f32,
}

/// Buttons in the upper corner apply to the visible member, never to the strip.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Quick {
    Duplicate,
    Remove,
}

impl Layout {
    /// Only changes to the inspector's available selectors require another frame.
    fn navigation(&self, name: Option<&str>) -> Option<(bool, usize)> {
        let leaf = self
            .leaves
            .iter()
            .find(|leaf| Some(leaf.name.as_str()) == name)?;
        Some((
            leaf.has_overflow(),
            leaf.chart
                .iter()
                .filter(|control| matches!(control.action, pane::chart::Action::Open(_)))
                .count(),
        ))
    }

    /// Resolve allocator paths rather than replaying split calculations in the UI.
    fn measure(
        editor: &Editor,
        main: Projection,
        floating: Option<Projection>,
        counters: &HashMap<String, Counter>,
        cx: &App,
    ) -> Self {
        let draft = &editor.record.draft;
        let mut layout = Layout::default();
        for projection in std::iter::once(main).chain(floating) {
            let start = layout.leaves.len();
            layout.leaves.extend(
                draft
                    .slots_for(projection.target, projection.area)
                    .into_iter()
                    .filter_map(|slot| {
                        let mut node = &draft.view().dock_for(projection.target)?.center;
                        for &index in &slot.path {
                            let PresetNode::Split { children, .. } = node else {
                                return None;
                            };
                            node = &children.get(index as usize)?.0;
                        }
                        let rect = bounds(slot.rect);
                        if rect.is_empty() {
                            return None;
                        }
                        let (names, active, bare) = match node {
                            PresetNode::Panel { name, bare, .. } => {
                                (std::slice::from_ref(name), name, *bare)
                            }
                            PresetNode::Tabs { panels, active } => (
                                panels.as_slice(),
                                active
                                    .as_ref()
                                    .filter(|n| panels.contains(n))
                                    .or_else(|| panels.first())?,
                                false,
                            ),
                            _ => return None,
                        };
                        let entry = draft.view().blocks.entries.get(active);
                        let strip = names.len() > 1
                            || crate::panels::instance::editor_header(
                                active,
                                bare,
                                entry.and_then(|e| e.header),
                            );
                        // The controls and their text do not scale with the panel preview.
                        // Measure visible slots and place the overflow button in painted pixels.
                        let rect = projection.project(rect);
                        let (tabs, overflow) = if strip {
                            tab_layout(editor, names, active, rect, counters, cx)
                        } else {
                            (vec![], None)
                        };
                        // The native row changes height with typography. Only a bare chart with
                        // a visible strip needs to reserve it above the editor actions.
                        let has_strip = !matches!(entry.and_then(|e| e.settings.as_ref()),
                            Some(moon_core::config::presets::sections::blocks::BlockSettings::Chart(chart)) if chart.strip == Some(false));
                        let quick_top = if tabs.is_empty() && overflow.is_none() && kind_of(active) == Some(BlockKind::Chart) && has_strip {
                            design::tab_strip_h_value(cx) + 3.
                        } else {
                            3.
                        };
                        Some(Leaf {
                            quick_top,
                            scale: projection.scale,
                            rect,
                            path: slot.path,
                            name: active.clone(),
                            bare,
                            members: names.to_vec(),
                            tabs,
                            overflow,
                            chart: Vec::new(),
                        })
                    }),
            );
            layout.surfaces.push(Surface {
                projection,
                leaves: start..layout.leaves.len(),
                dividers: draft.dividers_for(projection.target, projection.area),
            });
        }
        layout
    }

    /// The same leaves and gaps serve the input dispatcher until the next paint.
    fn draw(
        &self,
        state: &Screen,
        counters: &mut HashMap<String, Counter>,
        p: MoonPalette,
        cx: &App,
    ) -> Div {
        let mut scene = div().relative().size_full().overflow_hidden();
        for surface in &self.surfaces {
            let projection = surface.projection;
            scene = scene.children(
                projection
                    .chrome(state, p, cx)
                    .map(|chrome| state.editor.read(cx).buttons.floating(chrome)),
            );
            if surface.leaves.is_empty() {
                scene = scene.child(
                    at(projection.body)
                        .overflow_hidden()
                        .child(empty::workspace(projection.body.size.height, p, cx)),
                );
            }
            for leaf in &self.leaves[surface.leaves.clone()] {
                scene = scene.child(leaf.draw(state, counters, p, cx));
            }
            for (index, gap) in surface.dividers.iter().enumerate() {
                scene = scene.child(dividers::gap(projection, index, gap, state, p));
            }
            scene = scene.children(projection.grips(state, p, cx));
            scene = scene.children(projection.readout(state, p, cx));
        }
        scene
    }

    /// Hit the frame first. A press on a header can never touch the dock underneath.
    pub fn surface(&self, pos: Point<Pixels>) -> Option<&Surface> {
        self.surfaces
            .iter()
            .rev()
            .find(|s| s.projection.frame().contains(&pos))
    }

    /// Resolve a delayed release by dock identity, independent of the current pointer.
    pub fn dock(&self, target: DockId) -> Option<&Surface> {
        self.surfaces.iter().find(|s| s.projection.target == target)
    }

    /// Ignore split containers and unused gutter pixels when finding a drop target.
    pub fn hit(&self, pos: Point<Pixels>) -> Option<&Leaf> {
        let surface = self.surface(pos)?;
        self.leaves[surface.leaves.clone()]
            .iter()
            .find(|leaf| leaf.rect.contains(&pos))
    }
}

/// Reuse the live strip's first differing setting, resolving names against the draft.
pub(super) fn title(editor: &Editor, name: &str, names: &[String], cx: &App) -> SharedString {
    // The draft can have copies the live dock has never seen. Use its own traversal order
    // for the public ordinal, including in the inspector and the overflow picker.
    if crate::problem_report::covers::active() {
        let title = panel_meta::panel_title(name);
        let panels = editor.record.draft.view().panel_names();
        if let Some(n) = twin_label::ordinal(name, panels.iter()) {
            return format!("{title} · {n}").into();
        }
        return title;
    }
    let entries = &editor.record.draft.view().blocks.entries;
    let b = editor.backend.read(cx);
    if let Some(title) = twin_label::own_title(name, names, &editor.group, b, |n| {
        editor
            .record
            .draft
            .own(&b.presets.library, entries.get(n)?.library_id()?)
    }) {
        return title;
    }
    let word = twin_label::distinguish(
        name,
        names,
        |n| entries.get(n),
        |uid| {
            b.config
                .servers
                .iter()
                .find(|s| s.uid == uid)
                .map(|s| s.name.clone())
        },
    );
    let title = panel_meta::instance_title(name, entries.get(name));
    if let Some(word) = word {
        return crate::display_text::flatten_lines(&format!("{title} · {word}")).into();
    }
    if kind_of(name) == Some(BlockKind::Buttons) {
        return title;
    }
    entries
        .get(name)
        .and_then(|e| e.label.as_deref())
        .filter(|s| !s.trim().is_empty())
        .map_or(title, |s| crate::display_text::flatten_lines(s).into())
}

/// Keep a contiguous interval containing the front tab. Only that tab can truncate.
fn tab_layout(
    editor: &Editor,
    names: &[String],
    active: &str,
    rect: Bounds<Pixels>,
    counters: &HashMap<String, Counter>,
    cx: &App,
) -> (Vec<Tab>, Option<Bounds<Pixels>>) {
    let length = rect.size.width.as_f32();
    let corner = if length >= 130. && rect.size.height >= px(27.) {
        64.
    } else {
        4.
    };
    let book = if kind_of(active) == Some(BlockKind::Books) {
        60.
    } else {
        0.
    };
    let room = (length - corner - book - 4.).max(0.);
    let height = rect.size.height.as_f32().min(TAB_HEIGHT);
    let label_size = if moon_ui::MoonTheme::active_tokens(cx).tier() == moon_ui::MoonSize::Xs {
        12.
    } else {
        10.
    };
    let labels: Vec<_> = names
        .iter()
        .map(|name| {
            let label = title(editor, name, names, cx);
            let weight = if name == active { 600. } else { 400. };
            let width = design::ui_text_width(cx, &label, label_size, weight, true).ceil()
                + design::ui_value(cx, 16.);
            let badge = counters
                .get(name)
                .map_or(0., |c| c.size.width.as_f32().ceil());
            (label, width.max(32.) + badge)
        })
        .collect();
    let crowded = names.len() > 1
        && (height < TAB_HEIGHT || labels.iter().map(|(_, w)| w).sum::<f32>() > room);
    let more = if crowded && room >= 24. && height >= 18. {
        24.
    } else {
        0.
    };
    let available = room - more;
    let selected = names
        .iter()
        .position(|name| name == active)
        .unwrap_or_default();
    let mut x = rect.left() + px(4.);
    let mut tabs = Vec::new();
    if height >= TAB_HEIGHT
        && available >= 32.
        && let Some((_, width)) = labels.get(selected)
    {
        let mut start = selected;
        let mut end = selected + 1;
        let mut rest = available - width;
        while start > 0 && labels[start - 1].1 <= rest {
            start -= 1;
            rest -= labels[start].1;
        }
        while end < names.len() && labels[end].1 <= rest {
            rest -= labels[end].1;
            end += 1;
        }
        for index in start..end {
            let (label, width) = &labels[index];
            let width = px(width.min(available));
            tabs.push(Tab {
                name: names[index].clone(),
                label: label.clone(),
                rect: Bounds::new(point(x, rect.top()), size(width, px(height))),
                index,
            });
            x += width;
        }
    }
    let overflow =
        (more > 0.).then(|| Bounds::new(point(x, rect.top()), size(px(more), px(height))));
    (tabs, overflow)
}

impl Leaf {
    /// Keep a full selector even below the height of the chevron itself.
    pub fn has_overflow(&self) -> bool {
        self.members.len() > 1 && self.tabs.len() < self.members.len()
    }

    /// Preserve a reachable centre even on a compressed one-line strip.
    pub fn strip_hit(&self, pt: Point<Pixels>) -> bool {
        !self.tabs.is_empty()
            && pt.y < self.rect.top() + px(TAB_HEIGHT).min(self.rect.size.height * 0.4)
    }

    /// Hover and selection share one predicate for the outline and any obscured controls.
    fn focused(&self, state: &Screen, cx: &App) -> bool {
        (state.editor.read(cx).selected.as_ref() == Some(&self.name)
            || state.hover.as_ref() == Some(&self.name))
            && !state.dragging_block()
    }

    /// Place the corner below the chart's tab controls unless the dock already has a title.
    pub fn quick(&self) -> Option<Bounds<Pixels>> {
        // Every pixel of a button row belongs to its controls. The inspector still has both actions.
        if kind_of(&self.name) == Some(BlockKind::Buttons) {
            return None;
        }
        let top = self.quick_top;
        if self.rect.size.width < px(130.)
            || self.rect.size.height < px(top + 24.)
            || self.scale < 0.7
        {
            return None;
        }
        Some(Bounds::new(
            point(self.rect.right() - px(59.), self.rect.top() + px(top)),
            size(px(55.), px(24.)),
        ))
    }

    /// A selected slot always displays the same two actions as the side form.
    fn draw(
        &self,
        state: &Screen,
        counters: &mut HashMap<String, Counter>,
        p: MoonPalette,
        cx: &App,
    ) -> AnyElement {
        let selected = state.editor.read(cx).selected.as_ref() == Some(&self.name);
        let moving = state.moving(&self.name);
        let mut root = at(self.rect)
            .debug_selector(|| format!("editor-block-{}", self.name))
            .overflow_hidden()
            .id(SharedString::from(format!("editor-leaf-{}", self.name)));
        let view = state.previews.as_ref().and_then(|s| s.view(&self.name));
        let book = view
            .clone()
            .and_then(|v| v.downcast::<crate::panels::ExchangeBooksPanel>().ok());
        let book_header = book.and_then(|book| {
            let left = self
                .overflow
                .map(|r| r.right())
                .or_else(|| self.tabs.last().map(|tab| tab.rect.right()))
                .unwrap_or(self.rect.left());
            let right = self
                .quick()
                .map_or(self.rect.right(), |quick| quick.left() - px(4.));
            let room = right - left;
            (room >= px(56.) && self.rect.size.height >= px(TAB_HEIGHT))
                .then_some((book, left, room))
        });
        let head = if self.tabs.is_empty() && book_header.is_none() && self.overflow.is_none() {
            0.
        } else {
            TAB_HEIGHT.min(self.rect.size.height.as_f32())
        };
        let body = div()
            .absolute()
            .left_0()
            .right_0()
            .top(px(head))
            .bottom_0()
            .debug_selector(|| format!("editor-preview-{}", self.name))
            .overflow_hidden();
        let body = if !moving && let Some(view) = view {
            body.child(view)
        } else {
            body.child(empty::placeholder(&self.name, p, cx))
        };
        let mut layer = shield()
            .cursor_grab()
            .debug_selector(|| format!("editor-outline-{}", self.name));
        if !self.tabs.is_empty() || self.overflow.is_some() {
            layer = layer.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(head))
                    .overflow_hidden()
                    .bg(rgb(p.shell_high)),
            );
            for tab in &self.tabs {
                let mut local = tab.rect;
                local.origin -= self.rect.origin;
                let counter = counters.remove(&tab.name);
                let extra = counter.as_ref().map_or(px(0.), |c| {
                    c.size.width.min((local.size.width - px(32.)).max(px(0.)))
                });
                let width = local.size.width - extra;
                layer = layer.child(
                    at(local)
                        .id(SharedString::from(format!("tab-{}", tab.name)))
                        .debug_selector(|| format!("editor-tab-{}", tab.name))
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .child(
                            div().w(width).flex_none().child(
                                MoonTabStrip::new("editor-dock-tabs")
                                    .padding_left(0.)
                                    .gap(0.)
                                    .item(
                                        MoonTabItem::new(tab.label.clone())
                                            .width(width.as_f32())
                                            .selected(tab.name == self.name),
                                    ),
                            ),
                        )
                        .children(counter.map(|c| c.draw(extra, tab.name.clone())))
                        .tooltip(text_tooltip(tab.label.clone())),
                );
            }
        }
        if let Some(mut more) = self.overflow {
            more.origin -= self.rect.origin;
            layer = layer.child(
                at(more)
                    .debug_selector(|| format!("editor-overflow-{}", self.name))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .child(
                        MoonButton::new("editor-dock-overflow")
                            .xsmall()
                            .ghost()
                            .leading_icon(MoonButtonIconSlot::caret(
                                MoonDisclosureDirection::DownUp,
                                false,
                            ))
                            .tooltip(t!("dock.ctl.overflow").to_string()),
                    ),
            );
        }
        if !moving && let Some((book, left, room)) = book_header {
            layer = layer.child(
                div()
                    .absolute()
                    .left(left - self.rect.left())
                    .top_0()
                    .w(room)
                    .h(px(head))
                    .overflow_hidden()
                    .child(book.read(cx).scene_header(room.as_f32(), cx))
                    .child(shield()),
            );
        }
        let focused = self.focused(state, cx);
        if focused && let Some(mut actions) = self.quick() {
            actions.origin -= self.rect.origin;
            layer = layer.child(
                at(actions)
                    .debug_selector(|| "editor-quick".into())
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded(px(6.))
                    .bg(rgb(p.panel_high))
                    .child(
                        MoonButton::new("duplicate")
                            .xsmall()
                            .ghost()
                            .icon("icons/copy.svg")
                            .tooltip(t!("editor.duplicate").to_string()),
                    )
                    .child(
                        MoonButton::new("remove")
                            .xsmall()
                            .ghost()
                            .icon("icons/close.svg")
                            .tooltip(t!("editor.remove").to_string()),
                    ),
            );
        }
        let outline = div()
            .absolute()
            .inset_0()
            .when(focused, |d| {
                d.border_2().border_color(design::moon_alpha(
                    p.accent,
                    if selected { 1. } else { 0.55 },
                ))
            })
            .when(!focused, |d| d.border_1().border_color(rgb(p.border)));
        root = root.child(body).child(layer.child(outline));
        root.when(moving, |d| d.opacity(0.35)).into_any_element()
    }
}
