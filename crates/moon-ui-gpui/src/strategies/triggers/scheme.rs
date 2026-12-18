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

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::feed::SchemaField;
use moon_core::feed::trigger_keys::{CoreKeys, EdgeRole, SetVia, StrategyKeys, TRIGGER_FIELDS};
use moon_core::session::CoreId;
use moon_ui::{MoonPalette, h_flex, v_flex};
use rust_i18n::t;

use super::chips::{ChipRole, glyph, key_label, role_color};
use super::layout::{self, BlockInput, LaneInput, Layout, Node, Rect};
use super::{Narrow, Scope};
use crate::design;
use crate::design::{moon, moon_alpha};
use crate::strategies::{Key, StrategiesView};

/// Width of a folded plaque.
const PLAQUE_W: f32 = 184.0;
/// Width of the open plaque, wide enough for a field editor row.
const PLAQUE_OPEN_W: f32 = 420.0;
/// Height of a plaque's header.
const HEAD_H: f32 = 28.0;
/// Height of one port row.
const PORT_H: f32 = 18.0;
/// Padding above and below the port rows.
const PORTS_PAD: f32 = 6.0;
/// Padding above and below the open plaque's fields.
const FORM_PAD: f32 = 6.0;
/// Room for the "no fields" note of an open plaque whose kind the schema does not describe.
const NOTE_H: f32 = 24.0;
/// Room left of the scheme for the scroll bar and the frame.
const SIDE_PAD: f32 = 24.0;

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

/// One link to draw, in scheme coordinates.
pub(super) struct Line {
    pub(super) from: (f32, f32),
    pub(super) to: (f32, f32),
    pub(super) role: EdgeRole,
    pub(super) live: bool,
}

/// What the scheme draws.
pub(super) struct SchemeModel {
    pub(super) layout: Layout<CoreId>,
    /// Each lane's core display name.
    pub(super) lane_names: Vec<String>,
    /// Each block's title: the setters at its head, or `None` for the loose block.
    pub(super) block_titles: Vec<Option<String>>,
    pub(super) plaques: Vec<Plaque>,
    pub(super) lines: Vec<Line>,
}

impl SchemeModel {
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
    let tracked: HashSet<u64> = map.tracked().map(|s| s.id).collect();
    let mut ids: HashSet<u64> = HashSet::new();
    match narrow {
        None => ids.extend(tracked.iter().copied()),
        Some(n) => {
            for id in &n.ids {
                match map.bundle_of(*id) {
                    Some(b) => ids.extend(b.ids.iter().copied()),
                    None if keyless || tracked.contains(id) => {
                        ids.insert(*id);
                    }
                    None => {}
                }
            }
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
    pub(super) scope: Scope,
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
    pub(super) map: &'a dyn Fn(CoreId) -> Option<Rc<CoreKeys>>,
}

/// Derive the scheme.
pub(super) fn build(input: SchemeInputs<'_>) -> SchemeModel {
    struct Pending {
        core: CoreId,
        id: u64,
        ins: Vec<Port>,
        outs: Vec<Port>,
        fields: Option<Vec<SchemaField>>,
    }
    let mut lanes: Vec<LaneInput<CoreId>> = Vec::new();
    let mut titles_per_lane: Vec<Vec<Option<String>>> = Vec::new();
    let mut pending: HashMap<(CoreId, u64), Pending> = HashMap::new();
    let mut edges: Vec<(CoreId, moon_core::feed::trigger_keys::Edge)> = Vec::new();
    for (core, narrow) in &input.scope.cores {
        let Some(map) = (input.map)(*core) else {
            continue;
        };
        let ids = drawn(&map, narrow.as_ref(), input.keyless);
        if ids.is_empty() {
            continue;
        }
        let shown: HashSet<u64> = ids.iter().copied().collect();
        let mut node = |id: u64| {
            let (ins, outs) = map.strategies.get(&id).map(ports).unwrap_or_default();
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
            pending.insert(
                (*core, id),
                Pending {
                    core: *core,
                    id,
                    ins,
                    outs,
                    fields,
                },
            );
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
            let links: Vec<(u64, u64)> = map
                .edges
                .iter()
                .filter(|e| e.from != e.to && set.contains(&e.from) && set.contains(&e.to))
                .map(|e| (e.from, e.to))
                .collect();
            // The bundle's head: strategies no link inside it starts or blacklists. A ring has
            // none, and is named by its first members instead.
            let unfed: Vec<u64> = members
                .iter()
                .copied()
                .filter(|id| !links.iter().any(|(_, to)| to == id))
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
                links: column_links(&map, &set),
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
                links: Vec::new(),
            });
        }
        edges.extend(
            map.edges
                .iter()
                .filter(|e| e.from != e.to && shown.contains(&e.from) && shown.contains(&e.to))
                .map(|e| (*core, *e)),
        );
        lanes.push(LaneInput { key: *core, blocks });
        titles_per_lane.push(titles);
    }
    let layout = layout::layout(&lanes, (input.width - SIDE_PAD).max(PLAQUE_W));
    let lane_of: HashMap<CoreId, usize> = layout
        .lanes
        .iter()
        .enumerate()
        .map(|(i, (core, _))| (*core, i))
        .collect();
    let mut plaques = Vec::new();
    for (lane, id, rect) in &layout.plaques {
        let core = layout.lanes[*lane].0;
        let Some(p) = pending.remove(&(core, *id)) else {
            continue;
        };
        let map = (input.map)(core);
        let s = map.as_ref().and_then(|m| m.strategies.get(id));
        let (name, kind, short) = (input.row)(core, *id).unwrap_or_default();
        plaques.push(Plaque {
            core: p.core,
            id: p.id,
            rect: *rect,
            lane: *lane,
            name,
            kind,
            short,
            on: s.is_none_or(|s| s.on),
            idle: s.is_some_and(|s| s.idle.is_some()),
            issues: map.as_ref().map_or(0, |m| m.issues_of(*id).count()),
            ins: p.ins,
            outs: p.outs,
            fields: p.fields,
        });
    }
    let find = |core: CoreId, id: u64| plaques.iter().find(|p| p.core == core && p.id == id);
    let lines = edges
        .iter()
        .filter_map(|(core, e)| {
            let (a, b) = (find(*core, e.from)?, find(*core, e.to)?);
            let out = a.outs.iter().position(|p| p.key() == Some(e.key))?;
            let start = e.role == EdgeRole::Start;
            let inp = b
                .ins
                .iter()
                .position(|p| p.key() == Some(e.key) && matches!(p, Port::Start { .. }) == start)?;
            Some(Line {
                from: (a.rect.x + a.rect.w, a.rect.y + port_y(out)),
                to: (b.rect.x, b.rect.y + port_y(inp)),
                role: e.role,
                live: e.live,
            })
        })
        .collect();
    let lane_names = layout
        .lanes
        .iter()
        .map(|(core, _)| (input.core_name)(*core))
        .collect();
    let block_titles = layout
        .blocks
        .iter()
        .map(|(lane, bi, _)| {
            let core = layout.lanes[*lane].0;
            lane_of
                .get(&core)
                .and_then(|l| titles_per_lane.get(*l))
                .and_then(|t| t.get(*bi))
                .cloned()
                .flatten()
        })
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
/// `(setter, listener)`. A blacklist or sell link is still drawn, but it does not move a plaque:
/// two masters that blacklist each other are peers, and laid out by that link one would sit a
/// column after the other as if it fed it.
pub(super) fn column_links(map: &CoreKeys, members: &HashSet<u64>) -> Vec<(u64, u64)> {
    map.edges
        .iter()
        .filter(|e| {
            e.role == EdgeRole::Start
                && e.from != e.to
                && members.contains(&e.from)
                && members.contains(&e.to)
        })
        .map(|e| (e.from, e.to))
        .collect()
}

/// Signature of the scheme's inputs beyond the pane's own.
pub(super) fn scheme_sig(pane: u64, open: Option<Key>, width: f32, row_h: f32) -> u64 {
    let mut h = DefaultHasher::new();
    pane.hash(&mut h);
    open.hash(&mut h);
    // Bucketed so a window being dragged does not rebuild on every pixel.
    ((width / 16.0) as i64).hash(&mut h);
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
        let view = cx.entity();
        // Plaques first: their field editors need the context mutably.
        let plaques: Vec<AnyElement> = (0..model.plaques.len())
            .map(|i| self.plaque(&view, model, i, window, cx))
            .collect();
        let px_ = |v: f32| design::ui_px(cx, v);
        let mut inner = div()
            .relative()
            .w(px_(model.layout.w))
            .h(px_(model.layout.h));
        for (i, (_, lane)) in model.layout.lanes.iter().enumerate() {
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
                            .font_family(design::mono())
                            .text_color(moon(p.text))
                            .child(model.lane_names[i].clone()),
                    ),
            );
        }
        for ((_, _, frame), title) in model.layout.blocks.iter().zip(&model.block_titles) {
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
                            .pt(px_(4.0))
                            .truncate()
                            .text_size(design::t_caption(cx))
                            .text_color(moon(p.text_muted))
                            .child(text),
                    ),
            );
        }
        inner = inner.child(lines_canvas(model.clone(), p));
        inner = inner.children(plaques);
        div()
            .id("strat-trig-scheme")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px_(12.0))
            .py(px_(8.0))
            .child(inner)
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
        let core_name = model.lane_names.get(pl.lane).cloned().unwrap_or_default();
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
                .px(px_(8.0))
                .gap(px_(6.0))
                .items_center()
                .border_b_1()
                .border_color(moon(p.border))
                .cursor_pointer()
                // The name keeps its room; the kind gives way and truncates instead.
                .child(
                    div()
                        .flex_1()
                        .min_w(px_(72.0))
                        .truncate()
                        .font_family(design::mono())
                        .text_color(moon(if pl.on { p.text } else { p.text_soft }))
                        .child(pl.name.clone()),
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
                .tooltip(crate::panels::common::text_tooltip(
                    t!("strat.trig_plaque_tip").to_string(),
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
                    .justify_between()
                    .gap(px_(6.0))
                    .child(match pl.ins.get(r) {
                        Some(port) => {
                            self.port(view, &core_name, (core, id), port, r as u16 * 2, window, cx)
                        }
                        None => div().into_any_element(),
                    })
                    .child(match pl.outs.get(r) {
                        Some(port) => self.port(
                            view,
                            &core_name,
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
            .flex_none()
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
        let mut row = h_flex().gap(px_(4.0)).items_center();
        row = match out {
            // Listens: key first, at the left edge where the link arrives.
            false => row.pl(px_(8.0)).children(key_el).child(note_el),
            // Sets: key last, at the right edge where the link leaves.
            true => row.pr(px_(8.0)).child(note_el).children(key_el),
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

/// The links, painted under the plaques.
fn lines_canvas(model: Rc<SchemeModel>, p: MoonPalette) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let o = bounds.origin;
            for line in &model.lines {
                let color = match line.role {
                    EdgeRole::Start => p.green,
                    EdgeRole::Block | EdgeRole::Sell => p.red,
                };
                let alpha = if line.live { 0.9 } else { 0.3 };
                let width = if line.role == EdgeRole::Sell {
                    2.2
                } else {
                    1.5
                };
                let mut pb = PathBuilder::stroke(px(width));
                if line.role == EdgeRole::Block {
                    pb = pb.dash_array(&[px(5.0), px(4.0)]);
                }
                let (x1, y1) = line.from;
                let (x2, y2) = line.to;
                let a = point(o.x + px(x1), o.y + px(y1));
                let b = point(o.x + px(x2), o.y + px(y2));
                // Forward links bend over half their run; a link back to the left (stacked
                // layers, a ring) leaves and enters with a short fixed bend instead of sweeping
                // across the scheme.
                let dx = match x2 >= x1 {
                    true => ((x2 - x1) * 0.5).max(36.0),
                    false => 40.0,
                };
                pb.move_to(a);
                pb.cubic_bezier_to(b, point(a.x + px(dx), a.y), point(b.x - px(dx), b.y));
                if let Ok(path) = pb.build() {
                    window.paint_path(path, moon_alpha(color, alpha));
                }
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}
