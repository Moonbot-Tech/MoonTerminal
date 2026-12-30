//! The scheme: strategies as plaques joined by their trigger-key links, one lane per core, one
//! block per bundle.
//!
//! A plaque carries what its strategy listens to on the left (▸ starts, ⊘ blacklists) and what it
//! sets on the right (⚑ $ + −); a link runs from the setter's key to the listener's key. The tree
//! decides what is drawn: a selected strategy shows its own bundle only (or itself alone, even
//! with no keys) and its plaque opens its «Triggers Master / Slave» fields for editing in place —
//! the window's own field editors and drafts, saved by the window's Apply. A folder shows the
//! bundles of its strategies, a core root that core, nothing selected every core.
//!
//! Everything the scheme derives — who is drawn, where, and the links — is a [`SchemeModel`],
//! rebuilt only when the maps, the selection or the width move; a hover repaint builds elements.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use crate::problem_report::covers::{Alias, covered_if, covered_name};
use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::feed::SchemaField;
use moon_core::feed::trigger_keys::{CoreKeys, EdgeRole, SetVia, StrategyKeys, TRIGGER_FIELDS};
use moon_core::session::CoreId;
use moon_ui::{
    MoonPalette, MoonScrollAxis, MoonScrollbarVisibility, h_flex,
    moon_scrollbar_overlay_with_palette, v_flex,
};
use rust_i18n::t;

use super::chips::{ChipRole, glyph, key_label, role_color};
use super::layout::{self, BlockInput, LaneInput, Layout, Node, Rect};
use super::{Narrow, ScopedCore};
use crate::design;
use crate::design::{moon, moon_alpha};
use crate::strategies::{Key, StrategiesView};

#[cfg(test)]
mod tests;
mod wires;

use wires::{Line, Stroke, lines_canvas};

/// Minimum width for the name, strategy kind and both banks of ports before wrapping.
const PLAQUE_W: f32 = 248.0;
/// Width of the open plaque, wide enough for a field editor row.
const PLAQUE_OPEN_W: f32 = 420.0;
/// Height of a plaque's header.
const HEAD_H: f32 = 34.0;
/// Height of one port row.
const PORT_H: f32 = 22.0;
/// Padding above and below the port rows.
const PORTS_PAD: f32 = 6.0;
/// Padding above and below the open plaque's fields.
const FORM_PAD: f32 = 6.0;
/// Room for the "no fields" note of an open plaque whose kind the schema does not describe.
const NOTE_H: f32 = 24.0;
/// Room left of the scheme for the scroll bar and the frame.
const SIDE_PAD: f32 = 12.0;
/// Vertical inset of the full scroll surface, included when culling the previous page.
const VERTICAL_PAD: f32 = 8.0;
/// Keep one editable column available even when a wide tree is restored on a small display.
pub(in crate::strategies) const MIN_PANE_W: f32 =
    PLAQUE_OPEN_W + 2.0 * (SIDE_PAD + layout::BLOCK_PAD);

/// One row on a plaque's left (listens) or right (sets) side.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Port {
    /// Starts on `key` for `secs`.
    Start { key: u16, secs: u32 },
    /// Blacklisted by `key` for `secs`; `sell` sells the position too.
    Block { key: u16, secs: u32, sell: bool },
    /// Sets `key` on the event.
    Set { key: u16, via: SetVia },
    /// Clears these keys on its own trigger.
    Clear(Vec<u16>),
    /// Clears every key below and/or above its own.
    Wipe { below: bool, above: bool },
}

impl Port {
    /// The key a link attaches to, if any.
    fn key(&self) -> Option<u16> {
        match self {
            Port::Start { key, .. } | Port::Block { key, .. } | Port::Set { key, .. } => Some(*key),
            Port::Clear(_) | Port::Wipe { .. } => None,
        }
    }
}

/// One plaque to draw.
pub(super) struct Plaque {
    pub(super) core: CoreId,
    pub(super) id: u64,
    pub(super) rect: Rect,
    pub(super) lane: usize,
    pub(super) name: String,
    pub(super) kind: String,
    pub(super) short: bool,
    pub(super) on: bool,
    pub(super) idle: bool,
    pub(super) issues: usize,
    pub(super) ins: Vec<Port>,
    pub(super) outs: Vec<Port>,
    /// The open plaque's editable fields, in schema order; `None` when folded.
    pub(super) fields: Option<Vec<SchemaField>>,
}

/// What the scheme draws.
pub(super) struct SchemeModel {
    pub(super) layout: Layout<CoreId>,
    /// Each lane's core display name.
    pub(super) lane_names: Vec<String>,
    /// Each block's title: the setters at its head, or `None` for the loose block.
    pub(super) block_titles: Vec<Option<String>>,
    pub(super) plaques: Vec<Plaque>,
    lines: Vec<Line>,
}

impl SchemeModel {
    /// Opening a plaque narrows the graph to its bundle. Keeping the old absolute
    /// scroll offset can then leave the editor many pages above the visible area.
    /// Return to the same strategy on collapse, without jumping on a map refresh.
    fn reveal_after(&self, previous: Option<&Self>) -> Option<f32> {
        let editor = |model: &Self| {
            model
                .plaques
                .iter()
                .find(|p| p.fields.is_some())
                .map(|p| (p.core, p.id))
        };
        let was = previous.and_then(editor);
        let now = editor(self);
        if now == was {
            return None;
        }
        let key = now.or(was)?;
        let plaque = self.plaques.iter().find(|p| (p.core, p.id) == key)?;
        Some((plaque.rect.y - layout::LANE_HEAD - layout::BLOCK_HEAD).max(0.0))
    }

    /// A new folder or core begins at its header. Expanding back to all cores
    /// and reflowing columns on resize keep a visible card at the same screen y.
    /// Prefer the open form only when it was actually on screen.
    pub(super) fn scroll_after(
        &self,
        previous: Option<&Self>,
        selection_changed: bool,
        narrowed: bool,
        top: f32,
        height: f32,
    ) -> Option<f32> {
        // A parent folder can still contain the former editor. Only a new
        // editor should take precedence over that folder's own heading.
        if selection_changed && narrowed {
            return Some(self.reveal_after(None).unwrap_or(0.0));
        }
        if let Some(y) = self.reveal_after(previous) {
            return Some(y);
        }
        let old = previous?;
        if !selection_changed && self.layout.w == old.layout.w {
            return None;
        }
        let visible = Viewport {
            top: top - VERTICAL_PAD,
            bottom: top - VERTICAL_PAD + height,
        };
        let anchor = old
            .plaques
            .iter()
            .filter(|p| visible.intersects(p.rect.y, p.rect.y + p.rect.h))
            .min_by(|a, b| {
                b.fields
                    .is_some()
                    .cmp(&a.fields.is_some())
                    .then_with(|| a.rect.y.total_cmp(&b.rect.y))
                    .then_with(|| a.rect.x.total_cmp(&b.rect.x))
            });
        let Some(anchor) = anchor else {
            return selection_changed.then_some(0.0);
        };
        let dest = self
            .plaques
            .iter()
            .find(|p| p.core == anchor.core && p.id == anchor.id)?;
        Some((top + dest.rect.y - anchor.rect.y).max(0.0))
    }

    /// Keep a focused editor and a controlled key popup mounted across wheel and thumb jumps.
    /// Ordinary cards outside the viewport never construct their controls.
    fn visible_plaques(
        &self,
        viewport: Viewport,
        popup: Option<Key>,
    ) -> impl Iterator<Item = usize> + '_ {
        self.plaques.iter().enumerate().filter_map(move |(i, pl)| {
            (pl.fields.is_some()
                || popup == Some((pl.core, pl.id))
                || viewport.intersects(pl.rect.y, pl.rect.y + pl.rect.h))
            .then_some(i)
        })
    }

    /// Whether strategy `id`'s plaque on `core` still shows `key` at port `slot` (row × 2, plus 1
    /// on the setting side).
    pub(super) fn has_port(&self, core: CoreId, id: u64, slot: u16, key: u16) -> bool {
        let row = usize::from(slot / 2);
        self.plaques
            .iter()
            .find(|p| p.core == core && p.id == id)
            .and_then(|p| match slot % 2 {
                1 => p.outs.get(row),
                _ => p.ins.get(row),
            })
            .is_some_and(|port| port.key() == Some(key))
    }
}

/// The ports of one strategy: what it listens to, then what it sets.
fn ports(s: &StrategyKeys) -> (Vec<Port>, Vec<Port>) {
    let ins = s
        .starts
        .iter()
        .map(|st| Port::Start {
            key: st.key,
            secs: st.secs,
        })
        .chain(s.blocks.iter().map(|b| Port::Block {
            key: b.key,
            secs: b.secs,
            sell: b.sell,
        }))
        .collect();
    let mut outs: Vec<Port> = s
        .sets
        .iter()
        .map(|x| Port::Set {
            key: x.key,
            via: x.via,
        })
        .collect();
    if !s.clears.is_empty() {
        outs.push(Port::Clear(s.clears.clone()));
    }
    if s.clear_below || s.clear_above {
        outs.push(Port::Wipe {
            below: s.clear_below,
            above: s.clear_above,
        });
    }
    (ins, outs)
}

/// A plaque's height for its port rows and, when open, its field rows.
fn plaque_h(ins: usize, outs: usize, fields: Option<usize>, row_h: f32) -> f32 {
    let rows = ins.max(outs);
    let ports = match rows {
        0 => 0.0,
        n => 2.0 * PORTS_PAD + n as f32 * PORT_H,
    };
    let form = match fields {
        None => 0.0,
        Some(0) => NOTE_H,
        Some(n) => 2.0 * FORM_PAD + n as f32 * row_h,
    };
    2.0 + HEAD_H + ports + form
}

/// The y of port row `i`, from the plaque's top.
fn port_y(i: usize) -> f32 {
    1.0 + HEAD_H + PORTS_PAD + i as f32 * PORT_H + PORT_H / 2.0
}

/// The strategies drawn on one core: every one the selection covers, grown to their bundles.
///
/// Args:
///     map: The core's map.
///     narrow: How the selection narrows the core, `None` for all of it.
///     keyless: Whether a selected strategy with no keys is drawn (a strategy selection is; a
///         folder's key-less strategies are not).
fn drawn(map: &CoreKeys, narrow: Option<&Narrow>, keyless: bool) -> Vec<u64> {
    let Some(narrow) = narrow else {
        return map.tracked().map(|s| s.id).collect();
    };
    let mut ids: HashSet<_> = if keyless {
        narrow.ids.clone()
    } else {
        map.tracked()
            .map(|s| s.id)
            .filter(|id| narrow.ids.contains(id))
            .collect()
    };
    // A folder can contain every listener of one key. Expand its bundle just once.
    for bundle in &map.bundles {
        if bundle.ids.iter().any(|id| narrow.ids.contains(id)) {
            ids.extend(&bundle.ids);
        }
    }
    map.order
        .iter()
        .copied()
        .filter(|id| ids.contains(id))
        .collect()
}

/// Inputs to [`build`] that come from the window rather than the maps.
pub(super) struct SchemeInputs<'a> {
    /// Reuse the pane's exact scope and map revisions, even during a resize.
    pub(super) cores: &'a [ScopedCore],
    pub(super) keyless: bool,
    /// The strategy whose plaque is open.
    pub(super) open: Option<Key>,
    pub(super) width: f32,
    /// Height of one field editor row.
    pub(super) row_h: f32,
    pub(super) core_name: &'a dyn Fn(CoreId) -> String,
    /// A strategy's row: name, kind, short.
    pub(super) row: &'a dyn Fn(CoreId, u64) -> Option<(String, String, bool)>,
    /// The trigger fields of a strategy's kind, in schema order.
    pub(super) fields: &'a dyn Fn(CoreId, u64) -> Vec<SchemaField>,
}

/// Derive the scheme.
pub(super) fn build(input: SchemeInputs<'_>) -> SchemeModel {
    let mut lanes: Vec<LaneInput<CoreId>> = Vec::new();
    let mut titles_per_lane: Vec<Vec<Option<String>>> = Vec::new();
    let mut plaques = Vec::new();
    let mut index = HashMap::new();
    for (core, map, narrow) in input.cores {
        let ids = drawn(map, narrow.as_ref(), input.keyless);
        if ids.is_empty() {
            continue;
        }
        let shown: HashSet<u64> = ids.iter().copied().collect();
        let mut node = |id: u64| {
            let strategy = map.strategies.get(&id);
            let (ins, outs) = strategy.map(ports).unwrap_or_default();
            let fields = (input.open == Some((*core, id))).then(|| (input.fields)(*core, id));
            let w = match fields {
                Some(_) => PLAQUE_OPEN_W,
                None => PLAQUE_W,
            };
            let h = plaque_h(
                ins.len(),
                outs.len(),
                fields.as_ref().map(Vec::len),
                input.row_h,
            );
            let (name, kind, short) = (input.row)(*core, id).unwrap_or_default();
            index.insert((*core, id), plaques.len());
            plaques.push(Plaque {
                core: *core,
                id,
                rect: Rect::default(),
                lane: lanes.len(),
                name,
                kind,
                short,
                on: strategy.is_none_or(|s| s.on),
                idle: strategy.is_some_and(|s| s.idle.is_some()),
                issues: map.issues_of(id).count(),
                ins,
                outs,
                fields,
            });
            Node { id, w, h }
        };
        let mut blocks = Vec::new();
        let mut titles = Vec::new();
        let mut placed: HashSet<u64> = HashSet::new();
        for bundle in &map.bundles {
            let members: Vec<u64> = bundle
                .ids
                .iter()
                .copied()
                .filter(|id| shown.contains(id))
                .collect();
            if members.len() < 2 {
                continue;
            }
            let set: HashSet<u64> = members.iter().copied().collect();
            let fed: HashSet<u64> = map
                .edges
                .iter()
                .filter(|e| e.from != e.to && set.contains(&e.from) && set.contains(&e.to))
                .map(|e| e.to)
                .collect();
            // The bundle's head: strategies no link inside it starts or blacklists. A ring has
            // none, and is named by its first members instead.
            let unfed: Vec<u64> = members
                .iter()
                .copied()
                .filter(|id| !fed.contains(id))
                .collect();
            let heads: Vec<String> = match unfed.is_empty() {
                true => &members,
                false => &unfed,
            }
            .iter()
            .filter_map(|id| (input.row)(*core, *id).map(|r| r.0))
            .take(2)
            .collect();
            titles.push(Some(heads.join(", ")));
            placed.extend(members.iter().copied());
            blocks.push(BlockInput {
                nodes: members.iter().map(|id| node(*id)).collect(),
                start_keys: bundle
                    .keys
                    .iter()
                    .filter(|key| {
                        map.keys
                            .get(key)
                            .is_some_and(|usage| !usage.starters.is_empty())
                    })
                    .count(),
                links: column_links(map, &set),
            });
        }
        let loose: Vec<u64> = ids
            .iter()
            .copied()
            .filter(|id| !placed.contains(id))
            .collect();
        if !loose.is_empty() {
            titles.push(None);
            blocks.push(BlockInput {
                nodes: loose.iter().map(|id| node(*id)).collect(),
                start_keys: 0,
                links: Vec::new(),
            });
        }
        lanes.push(LaneInput { key: *core, blocks });
        titles_per_lane.push(titles);
    }
    let mut layout = layout::layout(&lanes, input.width - 2.0 * SIDE_PAD);
    layout.fill_rows();
    for (lane, id, rect) in &layout.plaques {
        let core = layout.lanes[*lane].0;
        plaques[index[&(core, *id)]].rect = *rect;
    }
    let find = |core: CoreId, id: u64| index.get(&(core, id)).map(|&i| &plaques[i]);
    // The layer index is only needed while routing, not on subsequent frames.
    let layers = std::mem::take(&mut layout.layers);
    let lines = wires::route(
        &layout.blocks,
        input
            .cores
            .iter()
            .flat_map(|(core, map, _)| map.edges.iter().map(move |e| (core, e)))
            .filter(|(_, e)| e.from != e.to)
            .filter_map(|(core, e)| {
                let (a, b) = (find(*core, e.from)?, find(*core, e.to)?);
                let out = a.outs.iter().position(|p| p.key() == Some(e.key))?;
                let start = e.role == EdgeRole::Start;
                let inp = b.ins.iter().position(|p| {
                    p.key() == Some(e.key) && matches!(p, Port::Start { .. }) == start
                })?;
                Some((
                    wires::channel(
                        e.key,
                        layers.get(&(a.lane, a.id)),
                        layers.get(&(b.lane, b.id)),
                    ),
                    Line {
                        from: (a.rect.x + a.rect.w, a.rect.y + port_y(out)),
                        to: (b.rect.x, b.rect.y + port_y(inp)),
                        stroke: Stroke::Link(e.role),
                        live: e.live,
                    },
                ))
            }),
    );
    let lane_names = layout
        .lanes
        .iter()
        .map(|(core, _)| crate::display_text::flatten_lines(&(input.core_name)(*core)))
        .collect();
    let block_titles = layout
        .blocks
        .iter()
        .map(|(lane, bi, _, _)| titles_per_lane[*lane][*bi].take())
        .collect();
    SchemeModel {
        layout,
        lane_names,
        block_titles,
        plaques,
        lines,
    }
}

/// The links that set a bundle's columns: start links between its drawn `members`, as
/// `(setter, listener, key)`. A blacklist or sell link is still drawn, but it does not move a plaque:
/// two masters that blacklist each other are peers, and laid out by that link one would sit a
/// column after the other as if it fed it.
pub(super) fn column_links(map: &CoreKeys, members: &HashSet<u64>) -> Vec<(u64, u64, u16)> {
    map.edges
        .iter()
        .filter(|e| {
            e.role == EdgeRole::Start
                && e.from != e.to
                && members.contains(&e.from)
                && members.contains(&e.to)
        })
        .map(|e| (e.from, e.to, e.key))
        .collect()
}

/// Keep resize work in small steps without losing the space reserved for an editor.
pub(super) fn layout_width(width: f32) -> f32 {
    let spare = (width - MIN_PANE_W).max(0.0);
    width - spare % 4.0
}

/// Signature of the scheme's inputs beyond the pane's own.
pub(super) fn scheme_sig(pane: u64, open: Option<Key>, width: f32, row_h: f32) -> u64 {
    let mut h = DefaultHasher::new();
    pane.hash(&mut h);
    open.hash(&mut h);
    width.to_bits().hash(&mut h);
    row_h.to_bits().hash(&mut h);
    h.finish()
}

/// The trigger fields of a strategy's kind, in schema order.
pub(super) fn trigger_fields(
    store: &moon_core::session::CoreStore,
    core: CoreId,
    id: u64,
) -> Vec<SchemaField> {
    let Some(cd) = store.core(core) else {
        return Vec::new();
    };
    let Some(row) = cd.strategies.iter().find(|r| r.id == id) else {
        return Vec::new();
    };
    let Some(kind) = cd
        .schema
        .as_ref()
        .and_then(|s| s.kinds.iter().find(|k| k.ordinal == row.kind_ordinal))
    else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    kind.sections
        .iter()
        .flat_map(|s| s.fields.iter())
        .filter(|f| TRIGGER_FIELDS.contains(&f.name.as_str()) && seen.insert(f.name.clone()))
        .cloned()
        .collect()
}

/// A lane's accent: cores take the palette's series colours in turn.
pub(super) fn lane_color(lane: usize, p: &MoonPalette) -> u32 {
    [p.blue, p.accent, p.green, p.amber, p.red][lane % 5]
}

/// Vertical range in the same design units as the cached layout.
#[derive(Clone, Copy)]
struct Viewport {
    top: f32,
    bottom: f32,
}

impl Viewport {
    /// The new scroll offset is available at render time, before GPUI clamps it to the
    /// resized content. The whole window bounds both the visible area and that last-page
    /// correction, including on the very first frame when the scroller has no bounds yet.
    fn for_scroll(offset: f32, window_h: f32, content_h: f32) -> Self {
        let start = (-offset).max(0.0);
        Self {
            top: start.min((content_h - window_h).max(0.0)) - VERTICAL_PAD,
            bottom: start + window_h + VERTICAL_PAD,
        }
    }

    /// A wire may span the whole screen with both ports offscreen.
    fn intersects(self, a: f32, b: f32) -> bool {
        a.min(b) <= self.bottom && a.max(b) >= self.top
    }
}

impl StrategiesView {
    /// Draw the scheme.
    pub(super) fn scheme_body(
        &mut self,
        model: &Rc<SchemeModel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = MoonPalette::active(cx);
        if model.plaques.is_empty() {
            return div()
                .p(design::ui_px(cx, 16.0))
                .text_color(moon(p.text_muted))
                .child(t!("strat.trig_empty").to_string())
                .into_any_element();
        }
        let scroll = self.triggers.scheme_scroll.clone();
        let scale = design::ui_value(cx, 1.0);
        let viewport = Viewport::for_scroll(
            f32::from(scroll.offset().y) / scale,
            f32::from(window.viewport_size().height) / scale,
            model.layout.h,
        );
        let popup = self
            .triggers
            .open_cell
            .and_then(|(core, _, anchor)| anchor.map(|(id, _)| (core, id)));
        let view = cx.entity();
        let plaques: Vec<AnyElement> = model
            .visible_plaques(viewport, popup)
            .map(|i| self.plaque(&view, model, i, window, cx))
            .collect();
        let scrollbar = moon_scrollbar_overlay_with_palette(
            "strat-trig-scrollbar",
            &scroll,
            MoonScrollAxis::Vertical,
            MoonScrollbarVisibility::Hover,
            p,
            window,
            cx,
        );
        let px_ = |v: f32| design::ui_px(cx, v);
        let mut inner = div()
            .relative()
            .flex_none()
            .w(px_(model.layout.w))
            .h(px_(model.layout.h));
        for (i, (core, lane)) in model.layout.lanes.iter().enumerate() {
            if !viewport.intersects(lane.y, lane.y + layout::LANE_HEAD) {
                continue;
            }
            let color = lane_color(i, &p);
            inner = inner.child(
                h_flex()
                    .absolute()
                    .left(px_(lane.x))
                    .top(px_(lane.y))
                    .w(px_(lane.w))
                    .h(px_(layout::LANE_HEAD))
                    .items_center()
                    .gap(px_(8.0))
                    .border_t_1()
                    .border_color(moon(p.border))
                    .child(div().w(px_(3.0)).h(px_(14.0)).bg(moon(color)))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(design::mono())
                            .text_color(moon(p.text))
                            .child(covered_name(
                                Alias::Core(*core),
                                model.lane_names[i].clone(),
                            )),
                    ),
            );
        }
        for ((_, _, frame, _), title) in model.layout.blocks.iter().zip(&model.block_titles) {
            if !viewport.intersects(frame.y, frame.y + frame.h) {
                continue;
            }
            let text = match title {
                Some(heads) => t!("strat.trig_bundle", names = heads).to_string(),
                None => t!("strat.trig_loose").to_string(),
            };
            inner = inner.child(
                div()
                    .absolute()
                    .left(px_(frame.x))
                    .top(px_(frame.y))
                    .w(px_(frame.w))
                    .h(px_(frame.h))
                    .rounded(px_(4.0))
                    .border_1()
                    .border_color(moon_alpha(p.border, 0.7))
                    .child(
                        div()
                            .px(px_(layout::BLOCK_PAD))
                            .pt(px_(6.0))
                            .truncate()
                            .text_size(design::t_caption(cx))
                            .text_color(moon(p.text_muted))
                            .child(covered_if(title.is_some(), text)),
                    ),
            );
        }
        inner = inner.child(lines_canvas(model.clone(), p));
        inner = inner.children(plaques);
        let content = div()
            .id("strat-trig-scheme")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .px(px_(SIDE_PAD))
            .py(px_(VERTICAL_PAD))
            .child(inner);
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(content)
            .children(scrollbar)
            .into_any_element()
    }

    /// One plaque.
    fn plaque(
        &mut self,
        view: &Entity<Self>,
        model: &Rc<SchemeModel>,
        i: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pl = &model.plaques[i];
        let (core, id) = (pl.core, pl.id);
        // The open plaque's editors first: they need the context mutably. The strategy's row,
        // open edit and dependency values are read once for the plaque, not once per field.
        let editors: Option<Vec<AnyElement>> = pl.fields.as_ref().map(|fields| {
            let Some(ctx) = self.plaque_context((core, id), cx) else {
                return Vec::new();
            };
            fields
                .iter()
                .map(|f| self.plaque_field((core, id), f, &ctx, window, cx))
                .collect()
        });
        let p = MoonPalette::active(cx);
        let px_ = |v: f32| design::ui_px(cx, v);
        let selected = self.sel.contains(&(core, id));
        let core_name = &model.lane_names[pl.lane];
        let color = lane_color(pl.lane, &p);
        let flags = h_flex()
            .flex_none()
            .gap(px_(4.0))
            .text_size(design::t_caption(cx))
            .when(!pl.on, |r| {
                r.child(
                    div()
                        .text_color(moon(p.text_muted))
                        .child(t!("strat.trig_off").to_string()),
                )
            })
            .when(pl.idle, |r| {
                r.child(div().text_color(moon(p.amber)).child("⊘"))
            })
            .when(pl.issues > 0, |r| {
                r.child(div().text_color(moon(p.amber)).child("⚠"))
            });
        let head = {
            let view = view.clone();
            h_flex()
                .id(SharedString::from(format!("trig-plaque-head-{core}-{id}")))
                .h(px_(HEAD_H))
                .flex_none()
                .px(px_(12.0))
                .gap(px_(8.0))
                .items_center()
                .border_b_1()
                .border_color(moon(p.border))
                .cursor_pointer()
                .hover(move |style| style.bg(moon_alpha(p.accent, 0.08)))
                // The name keeps its room; the kind gives way and truncates instead.
                .child(
                    div()
                        .flex_1()
                        .min_w(px_(72.0))
                        .truncate()
                        .font_family(design::mono())
                        .text_color(moon(if pl.on { p.text } else { p.text_soft }))
                        .child(covered_name(Alias::Strategy(core, id), pl.name.clone())),
                )
                .child(
                    div()
                        .flex_shrink(1.0)
                        .min_w_0()
                        .truncate()
                        .px(px_(4.0))
                        .rounded(px_(2.0))
                        .border_1()
                        .border_color(moon(p.border))
                        .text_size(design::t_caption(cx))
                        .text_color(moon(if pl.short { p.red } else { p.green }))
                        .child(format!("{}{}", pl.kind, if pl.short { "·S" } else { "·L" })),
                )
                .child(flags)
                .tooltip(crate::panels::common::text_tooltip_with_detail(
                    t!("strat.trig_plaque_tip").to_string(),
                    format!("{} · {}", pl.name, pl.kind),
                ))
                .on_click(move |_, window, app| {
                    view.update(app, |this, cx| this.triggers_pick((core, id), window, cx));
                })
        };
        let rows = pl.ins.len().max(pl.outs.len());
        let port_rows: Vec<Div> = (0..rows)
            .map(|r| {
                h_flex()
                    .h(px_(PORT_H))
                    .items_center()
                    .justify_between()
                    .gap(px_(6.0))
                    .child(match pl.ins.get(r) {
                        Some(port) => {
                            self.port(view, core_name, (core, id), port, r as u16 * 2, window, cx)
                        }
                        None => div().into_any_element(),
                    })
                    .child(match pl.outs.get(r) {
                        Some(port) => self.port(
                            view,
                            core_name,
                            (core, id),
                            port,
                            r as u16 * 2 + 1,
                            window,
                            cx,
                        ),
                        None => div().into_any_element(),
                    })
            })
            .collect();
        let form = editors.map(|editors| {
            let col = v_flex()
                .px(px_(4.0))
                .py(px_(FORM_PAD))
                .border_t_1()
                .border_color(moon(p.border));
            match editors.is_empty() {
                true => col.child(
                    div()
                        .h(px_(NOTE_H - 2.0 * FORM_PAD))
                        .text_size(design::t_caption(cx))
                        .text_color(moon(p.text_muted))
                        .child(t!("strat.trig_no_fields").to_string()),
                ),
                false => col.children(editors),
            }
        });
        v_flex()
            .id(SharedString::from(format!("trig-plaque-{core}-{id}")))
            .absolute()
            .left(px_(pl.rect.x))
            .top(px_(pl.rect.y))
            .w(px_(pl.rect.w))
            .h(px_(pl.rect.h))
            .overflow_hidden()
            .rounded(px_(4.0))
            .border_1()
            .border_color(match selected {
                true => moon(p.accent),
                false => moon(p.border),
            })
            // Opaque even when switched off: a link passing behind must not show through.
            .bg(moon(if pl.on { p.panel } else { p.surface }))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px_(3.0))
                    .bg(moon(color)),
            )
            .child(head)
            .when(rows > 0, |d| {
                d.child(
                    v_flex()
                        .py(px_(PORTS_PAD))
                        .font_family(design::mono())
                        .text_size(design::t_caption(cx))
                        .children(port_rows),
                )
            })
            .children(form)
            .into_any_element()
    }

    /// One port row half: its glyph and key (a button opening the key popup) and its note.
    ///
    /// Args:
    ///     slot: The port's place on the plaque — row × 2, plus 1 on the setting (right) side —
    ///         so two ports showing one key (a self-blocker sets and blacklists it) open one popup
    ///         each.
    ///     window: The window the key popup opens in; its height caps the popup.
    fn port(
        &self,
        view: &Entity<Self>,
        core_name: &str,
        (core, id): Key,
        port: &Port,
        slot: u16,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let out = slot % 2 == 1;
        let p = MoonPalette::active(cx);
        let px_ = |v: f32| design::ui_px(cx, v);
        let map = self.triggers.map(core);
        let dead = port
            .key()
            .is_some_and(|k| map.is_some_and(|m| m.key_dead(k)));
        let (role, note) = match port {
            Port::Start { secs, .. } => (
                Some(ChipRole::Start),
                t!("strat.trig_secs", n = secs).to_string(),
            ),
            Port::Block { secs, sell, .. } => (
                Some(ChipRole::Block { sell: *sell }),
                match sell {
                    true => format!(
                        "{} · {}",
                        t!("strat.trig_secs", n = secs),
                        t!("strat.trig_sell")
                    ),
                    false => t!("strat.trig_secs", n = secs).to_string(),
                },
            ),
            Port::Set { via, .. } => (Some(ChipRole::Set(*via)), String::new()),
            Port::Clear(keys) => (
                None,
                format!(
                    "✕ {}",
                    keys.iter()
                        .map(u16::to_string)
                        .collect::<Vec<_>>()
                        .join(" ")
                ),
            ),
            Port::Wipe { below, above } => (
                None,
                format!(
                    "✕ {}",
                    match (below, above) {
                        (true, true) => t!("strat.trig_wipe_all"),
                        (true, false) => t!("strat.trig_wipe_below"),
                        _ => t!("strat.trig_wipe_above"),
                    }
                ),
            ),
        };
        let note_el = div()
            .id(SharedString::from(format!("trig-note-{core}-{id}-{slot}")))
            .min_w_0()
            .truncate()
            .when(!note.is_empty(), |n| {
                n.tooltip(crate::panels::common::text_tooltip_value(note.clone()))
            })
            .text_color(moon(match role {
                None => p.blue,
                Some(_) => p.text_muted,
            }))
            .child(note);
        let key_el = match (role, port.key()) {
            (Some(role), Some(key)) => {
                let trigger = key_label(
                    SharedString::from(format!("trig-port-{core}-{id}-{slot}")),
                    format!("{}{key}", glyph(role)),
                    role_color(role, &p),
                    false,
                    dead,
                    0.0,
                    cx,
                )
                .cursor_pointer()
                .hover(move |s| s.border_color(moon(p.accent)))
                .into_any_element();
                Some(
                    self.key_popup(
                        view,
                        core,
                        core_name,
                        key,
                        Some((id, slot)),
                        trigger,
                        window,
                        cx,
                    )
                    .into_any_element(),
                )
            }
            _ => None,
        };
        let mut row = h_flex().min_w_0().gap(px_(6.0)).items_center();
        row = match out {
            // Listens: key first, at the left edge where the link arrives.
            false => row.pl(px_(12.0)).children(key_el).child(note_el),
            // Sets: key last, at the right edge where the link leaves.
            true => row.pr(px_(12.0)).child(note_el).children(key_el),
        };
        row.into_any_element()
    }

    /// What every field editor of the open plaque reads: the strategy's row, its open edit and
    /// its dependency values.
    fn plaque_context(&self, key: Key, cx: &App) -> Option<PlaqueContext> {
        let store = self.backend.read(cx).session.store();
        let cd = store.core(key.0)?;
        let row = cd.strategies.iter().find(|r| r.id == key.1)?.clone();
        let sections = cd.schema.as_ref().and_then(|s| {
            s.kinds
                .iter()
                .find(|k| k.ordinal == row.kind_ordinal)
                .map(|k| k.sections.as_slice())
        });
        let values = crate::strategies::logic::row_values(self, Some(key), &row, sections);
        let pending: HashMap<Key, moon_core::feed::StrategyEditRow> = cd
            .strategy_edit(key.1)
            .cloned()
            .map(|p| (key, p))
            .into_iter()
            .collect();
        Some(PlaqueContext {
            rows: vec![(key, std::sync::Arc::new(row))],
            pending,
            values,
        })
    }

    /// One field editor of the open plaque: the window's own field row, so the draft, the unsaved
    /// highlight and the Apply path are the Parameters tab's.
    fn plaque_field(
        &mut self,
        key: Key,
        f: &SchemaField,
        ctx: &PlaqueContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = &ctx.rows[0].1;
        let value =
            crate::strategies::logic::edited_field_value(self, key, row, f, ctx.pending.get(&key));
        let active = self.rules.field_active(&f.name, &ctx.values);
        let phase = crate::strategies::logic::field_pending_phase(&ctx.rows, &ctx.pending, f);
        self.field_row(
            f,
            &[key],
            Some(value),
            active,
            phase,
            Some(None),
            window,
            cx,
        )
    }
}

/// What the open plaque's field editors read, gathered once per plaque.
struct PlaqueContext {
    rows: Vec<(Key, std::sync::Arc<moon_core::feed::StrategyRow>)>,
    pending: HashMap<Key, moon_core::feed::StrategyEditRow>,
    values: crate::strategies::rules::Values,
}
