//! Detachable detection-feed panel, ported from egui's `DetectRibbon`. It ingests group-core rows
//! for which `sound_alert || is_alert`. A row routed to a chart tab (`add_to_chart > 0`) is an
//! ordinary detect in every respect and joins the feed as well once `show_add_to_chart` is on;
//! while it is off, chart tabs show such rows alone, as they always did. Each `(core, market)` card
//! remains for its strategy `KeepAlert` seconds, or the Alerts panel duration when a figure
//! alert carries no strategy.
//! Auto shows every available core in the group. In a selected-core Auto workspace, clicking a
//! card from another core first selects that core. Left-click then opens the market on Main
//! without raising its window; right-click requests a custom comparison tab.
//!
//! **A second source, with no core behind it.** The crowd's rule (`crowd::service`) watches a
//! public statistics service and fires when one coin's rolling minute crosses both its lines. Such
//! a card has no core, no strategy and no server colour; what it does have besides the coin, the
//! money and the trades is BORROWED — the market of the first core in the group that trades the
//! coin lends it a chart, a venue and its price moves, and all of them are drawn. Both its clicks
//! open the coin the way every other bare ticker in the terminal opens: one core outright, several
//! through a picker. It is not scoped to a core, so no display preset can hide it: the crowd is not
//! one of this group's cores.
//!
//! The gear popup configures per-size dimensions, chart type, server rail, and field slots for each
//! group and persists them in `detects_view.toml`; see [`popup`]. Card layout and vector mini-charts
//! built from the snapshot captured at detection time live in [`cards`].

mod cards;
mod crowd;
mod popup;
pub(crate) use popup::lite_gear_preview;
mod rules;
mod selection;
mod snapshots;
mod strip;

pub(crate) use moon_app::detects::{FEED_SEATS, feed_admits, newest_per_market};

#[cfg(test)]
mod tests;

use crate::panels::instance::BlockCx;
use crate::panels::instance::PanelSubscription as _;
use moon_core::config::presets::ids::BlockKind;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

use crate::Backend;
use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_chart::paint::now_unix_ms;
use moon_core::config::{DETECT_RAIL_MAX, DetectViewCfg, WorkspaceMode};
use moon_core::session::CoreId;
use moon_ui::{
    MoonPalette, MoonSliderEvent, MoonSliderState, Panel, PanelEvent, PanelState, h_flex, v_flex,
};

use crate::workspace::scope_marker::ScopeMarker;

use crowd::DetectOrigin;
use moon_app::detects::detect_expired;
use rules::{
    crowd_card_yields, detection_core_visible, detection_route_visible, detects_sig,
    empty_feed_text, should_select_detection_core,
};

/// Number of latest five-minute OHLC buckets retained for a card's candle chart, approximately two
/// hours. At a typical 75-130 px chart width, 24 buckets leave roughly 3-5 px per outlined candle;
/// denser candles would visually collapse into solid bars.
const DETECT_THUMB_BARS: usize = 24;

/// Frozen state for one detection-feed card, ported from `src/dock/detects.rs::RibbonItem`.
pub(crate) struct DetectItem {
    origin: DetectOrigin,
    /// The reporting core's name, empty for a crowd card, which names its source at render.
    core_name: String,
    /// Full market key passed to Main or comparison-tab open requests.
    market: String,
    /// Coin label derived from the market without its quote suffix (`ADAUSDT` to `ADA`).
    base: String,
    /// THE key for "is this the same coin on another exchange" — `MarketLabel::identity`, which is
    /// the core's own `market_currency_canonic` where the catalog has one.
    ///
    /// Frozen with the card like every other field, and NOT derived from [`Self::base`]: no rule
    /// over a name can tell Bybit's `1kBONKPERP` from Binance's spelling of the same coin, or tell
    /// either from `1000SATS`, whose thousand is part of its real ticker. Only the catalog knows,
    /// and this is the field it answers with — the same one the arbitrage column borrows quotes by.
    identity: String,
    color: [u8; 3],
    /// Source-strategy kind ordinal from `DetectRow.kind`, used for the detection-type badge.
    kind: u8,
    /// Source-strategy direction from `DetectRow.is_short`, used for the badge outline.
    is_short: bool,
    /// `DetectRow.strat_name`: the strategy that fired this detect, empty when none did. Frozen
    /// with the card rather than resolved while rendering, like every other field here: the
    /// strategy can be renamed or deleted during the card's KeepAlert, and the card states what
    /// fired it, not what that strategy is called now.
    strat_name: String,
    /// `DetectRow.is_alert`: whether a drawn chart object fired this, not a strategy. The only
    /// case that legitimately has no [`Self::strat_name`], so the strategy field names it instead
    /// of leaving a hole.
    is_alert: bool,
    /// `DetectRow.add_to_chart`: the chart tab this detect also opens, `0` for none. Retained so
    /// that turning `show_add_to_chart` off hides these cards at once instead of leaving them for
    /// the rest of their `KeepAlert`.
    add_to_chart: u32,
    born_ms: f64,
    ttl_ms: f64,
    /// Chart, turnover, price changes and venue frozen together for this card.
    snapshot: moon_core::market::DetectSnapshot,
    /// Provider to borrow history from; crowd cards may have no matching market.
    snapshot_core: Option<CoreId>,
    /// Set during collection, consumed only after the final trim and expiry pass.
    snapshot_pending: bool,
    /// Unique incarnation across refreshes and even dismissal followed by the same detection.
    snapshot_generation: u64,
    /// Dropped with a superseded or pruned card; publication also validates its generation.
    snapshot_task: Option<Task<()>>,
}

impl DetectItem {
    /// The core that reported this card, or `None` for a crowd detection.
    fn core(&self) -> Option<CoreId> {
        match self.origin {
            DetectOrigin::Core(core) => Some(core),
            DetectOrigin::Crowd { .. } => None,
        }
    }

    /// What the crowd's minute was worth at the crossing, for a card the rule fired.
    fn crowd(&self) -> Option<(f64, u32)> {
        match self.origin {
            DetectOrigin::Crowd { profit, trades } => Some((profit, trades)),
            DetectOrigin::Core(_) => None,
        }
    }

    /// Whether any price history stood behind this card when it was frozen.
    ///
    /// The deltas and the chart come out of the SAME read: `DetectSnapshot` leaves both empty when
    /// the market has no retained history, and leaves the deltas at their `0.0` default while still
    /// filling in the venue. So emptiness here is the honest signal that a printed `0.00%` would be
    /// a flat day measured from nothing — a market name is not, and neither is having a core: a
    /// coin nobody has charted yet has both and no history at all.
    ///
    /// It is a floor, not a proof. A market holding a SINGLE five-minute bucket passes this and
    /// still reports both deltas as exactly zero, because the reader's own fallback compares that
    /// bucket with itself; the same fallback reports half an hour of movement under a 24-hour
    /// caption. Telling those apart needs the snapshot to say "no figure" instead of `0.0`, which
    /// is a change to what every card reads and not to what this one draws.
    fn has_price_history(&self) -> bool {
        !self.snapshot.bars.is_empty() || !self.snapshot.line.is_empty()
    }

    /// Stable element identity: what the card IS, never where it currently sits.
    ///
    /// The position shifts under a card whenever the queue drops its oldest or a replay re-sorts
    /// it, and a positional id would hand the element state — an open tooltip among it — to
    /// whichever detection inherits that slot.
    fn key(&self) -> String {
        match self.origin {
            DetectOrigin::Core(core) => format!("det-{core}-{}", self.market),
            DetectOrigin::Crowd { .. } => format!("det-crowd-{}", self.base),
        }
    }
}

/// Reverse queue positions selected under one workspace scope and route preference.
struct VisibleCards {
    cores: Vec<CoreId>,
    show_routed: bool,
    indices: Vec<usize>,
}

impl VisibleCards {
    /// Compute crowd suppression from the same admitted core cards that will be drawn.
    fn new(items: &VecDeque<DetectItem>, cores: Vec<CoreId>, show_routed: bool) -> Self {
        let admitted = |item: &DetectItem| {
            detection_core_visible(item.core(), &cores)
                && detection_route_visible(item.add_to_chart, show_routed)
        };
        let cored: HashSet<_> = items
            .iter()
            .filter(|item| item.core().is_some() && admitted(item))
            .map(|item| item.identity.as_str())
            .collect();
        let indices = items
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, item)| {
                admitted(item)
                    && (item.crowd().is_none() || !crowd_card_yields(&item.identity, &cored))
            })
            .map(|(index, _)| index)
            .collect();
        Self {
            cores,
            show_routed,
            indices,
        }
    }

    /// Refresh when the live scope or the route preference changes; queue mutations clear the slot.
    fn get<'a>(
        slot: &'a mut Option<Self>,
        items: &VecDeque<DetectItem>,
        cores: Vec<CoreId>,
        show_routed: bool,
    ) -> &'a [usize] {
        if !slot.as_ref().is_some_and(|selection| {
            selection.cores == cores && selection.show_routed == show_routed
        }) {
            *slot = Some(Self::new(items, cores, show_routed));
        }
        &slot
            .as_ref()
            .expect("visible card selection initialized")
            .indices
    }

    /// Expire cards and clear the selection only when the queue changes.
    fn prune(slot: &mut Option<Self>, items: &mut VecDeque<DetectItem>, now_ms: f64) -> bool {
        let before = items.len();
        items.retain(|it| !detect_expired(now_ms, it.born_ms, it.ttl_ms));
        let changed = items.len() != before;
        if changed {
            *slot = None;
        }
        changed
    }
}

/// Retain the group's detection queue and present it under the group's active preset.
pub struct DetectsPanel {
    block: BlockCx,
    backend: Entity<Backend>,
    group: String,
    /// Card dimensions can change without ingestion advancing.
    last_view: DetectViewCfg,
    items: VecDeque<DetectItem>,
    visible_cards: Option<VisibleCards>,
    last_seq: HashMap<CoreId, u64>,
    /// How far this panel has read the crowd rule's own ring. See [`DetectsPanel::ingest_crowd`].
    crowd_cursor: u64,
    last_sig: (u64, bool),
    prune_timer_armed: bool,
    /// Dropping or covering a preview cancels its pending countdown immediately.
    preview_timer: Option<gpui::Task<()>>,
    focus: FocusHandle,
    /// The popup always edits the active card size.
    popup_open: bool,
    /// The group window that docks this panel: Lite's reveal is aimed at a window, and the Lite
    /// observer has none in hand. Known from construction, so a panel that has never been drawn
    /// (behind another tab) still arms its flash when «Show» brings it forward.
    window: AnyWindowHandle,
    /// Lite repaint bookkeeping for the gear (`chrome::lite::LiteHost`).
    lite: crate::chrome::lite::LiteHost,
    /// Popup sliders for card width, height, server rail, and gradient. Opening or switching a tab
    /// seeds them from that size's configuration; `Change` events write back to the same size.
    w_slider: Entity<MoonSliderState>,
    h_slider: Entity<MoonSliderState>,
    rail_slider: Entity<MoonSliderState>,
    grad_slider: Entity<MoonSliderState>,
    /// Value of `show_add_to_chart` at the previous ingest, so that the pass which sees it turn on
    /// can replay each core's ring instead of waiting for the next unrelated detect.
    showed_add_to_chart: bool,
    /// Monotonic snapshot incarnation shared by ordinary and crowd cards in this panel.
    snapshot_generation: u64,
    /// Strip mode («DetectsStrip»): one line of coin names, no card snapshots, no gear.
    /// Fixed at construction, before the first ingest.
    strip: bool,
    /// The strip's repaint gate: a hidden strip defers its clock repaints to one catch-up.
    strip_gate: crate::panels::RenderGate,
}

const DEFAULT_SERVER_COLOR: [u8; 3] = [0xff, 0xb3, 0x47];

impl DetectsPanel {
    /// Build a group collector whose retained cards are scoped only at presentation time. The one
    /// thing ingestion itself decides is whether chart-routed detects are wanted at all, and it
    /// replays the ring when that answer changes, so no card is lost to the cursor.
    ///
    /// Args:
    ///     backend: Shared terminal state and workspace authority.
    ///     group: Window group whose detection feeds are continuously ingested.
    ///     window: The group window that docks the panel, which Lite's «Show» aims its flash at.
    ///     cx: Panel context used to register data, workspace, and settings observers.
    ///
    /// Returns:
    ///     Initialized detection panel with group-wide cursors and retained cards.
    pub fn new(
        backend: Entity<Backend>,
        group: String,
        window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::for_block(
            backend,
            BlockCx::first(BlockKind::Detects, &group),
            window,
            false,
            cx,
        )
    }

    /// The one-line strip of the same feed («DetectsStrip»); see [`strip`].
    pub fn new_strip(
        backend: Entity<Backend>,
        group: String,
        window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::for_block(
            backend,
            BlockCx::first(BlockKind::DetectsStrip, &group),
            window,
            true,
            cx,
        )
    }

    /// Use the block's card settings before the first feed read, including a one-line strip.
    pub(crate) fn for_block(
        backend: Entity<Backend>,
        block: BlockCx,
        window: AnyWindowHandle,
        strip: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let group = block.group.clone();
        crate::shell::editor::gate::on_begin(&block, &backend, window, cx, |this, _| {
            this.popup_open = false;
        });
        let initial_sig = detects_sig(backend.read(cx), &group);
        cx.observe(&backend, |this, backend, cx| {
            if this.block.is_preview() && this.strip_gate.defer_if_inactive() {
                return;
            }
            let _stall =
                crate::diag::stall::span(crate::diag::stall::StallKind::Observe, "detects:feed");
            let now = now_unix_ms();
            let sig = detects_sig(backend.read(cx), &this.group);
            let view = this.view_cfg(cx);
            let mut changed = Self::view_changed(&mut this.last_view, view);
            if sig != this.last_sig || view.show_add_to_chart != this.showed_add_to_chart {
                this.last_sig = sig;
                changed |= this.ingest(backend.read(cx), now);
            }
            changed |= this.prune(now);
            if changed {
                this.start_snapshots(cx);
                this.arm_prune_timer(cx);
                cx.notify();
            }
        })
        .until_release(cx);
        // The crowd's rule wakes ONLY this: its own channel, notified when a coin crosses, which
        // on an ordinary market is a few times an hour. Nothing about it goes through the backend,
        // whose notification would repaint seventeen views for a card in one panel.
        let crowd_detects = backend.read(cx).crowd().read(cx).detect_revision();
        cx.observe(&crowd_detects, |this, _revision, cx| {
            if this.block.is_preview() && this.strip_gate.defer_if_inactive() {
                return;
            }
            let now = now_unix_ms();
            let mut changed = this.ingest_crowd(now, cx);
            changed |= this.prune(now);
            if changed {
                this.start_snapshots(cx);
                this.arm_prune_timer(cx);
                cx.notify();
            }
        })
        .until_release(cx);
        let workspace_revision = backend.read(cx).workspace_revision();
        cx.observe(&workspace_revision, |_this, _revision, cx| {
            // Detection cursors and retained cards remain group-wide. A scope change only alters
            // presentation, so repaint without ingesting or discarding anything.
            cx.notify();
        })
        .until_release(cx);
        let initial_backend = backend.clone();
        let mk_slider = |cx: &mut Context<Self>, min: f32, max: f32, step: f32| {
            cx.new(|_| MoonSliderState::new().max(max).min(min).step(step))
        };
        let w_slider = mk_slider(cx, 20.0, 320.0, 2.0);
        let h_slider = mk_slider(cx, 20.0, 320.0, 2.0);
        let rail_slider = mk_slider(cx, 0.0, f32::from(DETECT_RAIL_MAX), 1.0);
        // The gradient slider spans the maximum card width. Configuration clamps its effective
        // value to the selected card width, and the caption displays that clamped value.
        let grad_slider = mk_slider(cx, 0.0, 320.0, 2.0);
        // A preset can change the active size while the popup stays open.
        for (sl, apply) in [
            (
                &w_slider,
                (|c: &mut moon_core::config::DetectSizeCfg, v: f32| c.w = v.round() as u16)
                    as fn(&mut moon_core::config::DetectSizeCfg, f32),
            ),
            (&h_slider, |c, v| c.h = v.round() as u16),
            (&rail_slider, |c, v| c.rail_w = v.round() as u8),
            (&grad_slider, |c, v| c.rail_grad = v.round() as u16),
        ] {
            cx.subscribe(sl, move |this, _, ev: &MoonSliderEvent, cx| {
                if let MoonSliderEvent::Change(v) = ev {
                    let v = v.end();
                    this.write_view(cx, |cfg| apply(cfg.size_cfg_mut(cfg.size_clamped()), v));
                }
            })
            .detach();
        }
        let mut this = Self {
            block,
            last_view: backend.read(cx).detects_view.group(&group),
            backend,
            group,
            items: VecDeque::new(),
            visible_cards: None,
            last_seq: HashMap::new(),
            // From zero rather than from the ring's head: the ring holds at most a minute's worth
            // of live cards, and a panel opened just after a crossing should show it exactly as it
            // shows a core detection that fired a moment before the panel existed.
            crowd_cursor: 0,
            last_sig: initial_sig,
            prune_timer_armed: false,
            preview_timer: None,
            focus: cx.focus_handle(),
            popup_open: false,
            window,
            lite: crate::chrome::lite::LiteHost::default(),
            w_slider,
            h_slider,
            rail_slider,
            grad_slider,
            // Seeded from the signature's own copy of the setting, so the field means what it says
            // from the first pass on. That pass needs no replay either way: its cursors are empty,
            // so it walks the rings regardless.
            showed_add_to_chart: initial_sig.1,
            snapshot_generation: 0,
            strip,
            strip_gate: crate::panels::RenderGate::default(),
        };
        // Lite: the toolbar gear follows the group's Lite choice and flashes when «Show»
        // points at it in this panel's window. Repaints only when the gear's own answer changed.
        cx.observe_global::<crate::chrome::lite::LiteBus>(|this, cx| {
            let (backend, window) = (this.backend.clone(), this.window);
            crate::chrome::lite::LiteHost::on_bus(
                this,
                cx,
                &backend,
                |this| &this.group,
                window,
                &[crate::chrome::lite::LiteControl::DetectsGear],
                |this| &mut this.lite,
            );
        })
        .until_release(cx);
        let now = now_unix_ms();
        this.last_view = this.view_cfg(cx);
        this.ingest(initial_backend.read(cx), now);
        this.ingest_crowd(now, cx);
        this.prune(now);
        this.start_snapshots(cx);
        this.arm_prune_timer(cx);
        this
    }

    /// Compare the full per-group view so a size-only edit invalidates the cards.
    pub(crate) fn view_changed(previous: &mut DetectViewCfg, next: DetectViewCfg) -> bool {
        std::mem::replace(previous, next) != next
    }

    /// Apply a changed display preference immediately and mark it for the shared deferred writer.
    /// An unchanged mutation emits neither a write request nor a notification.
    fn write_view(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut DetectViewCfg)) {
        if self.block.is_preview() {
            return;
        }
        let group = self.group.clone();
        let changed = self.backend.update(cx, |b, bcx| {
            let mut cfg = self.block_view(b);
            let before = cfg;
            f(&mut cfg);
            if cfg == before {
                return false;
            }
            if self.block.writes_block(b) {
                use moon_core::config::presets::sections::blocks::{BlockSettings, DetectsBlock};
                b.edit_block(
                    &group,
                    &self.block.name,
                    |entry| {
                        entry.settings = Some(BlockSettings::Detects(DetectsBlock {
                            view: Box::new(cfg),
                        }));
                    },
                    bcx,
                );
                return true;
            }
            b.detects_view.set_group(&group, cfg);
            b.detects_view_dirty = true;
            bcx.notify();
            true
        });
        if changed {
            cx.notify();
        }
    }

    /// Collect eligible core rows, select the historical surviving queue, then build only its cards.
    /// History is scheduled separately after both sources have trimmed and expired cards are pruned.
    fn ingest(&mut self, b: &Backend, now_ms: f64) -> bool {
        let mut changed = false;
        let show_add_to_chart = self.block_view(b).show_add_to_chart;
        let replayed = show_add_to_chart && !self.showed_add_to_chart;
        if show_add_to_chart != self.showed_add_to_chart {
            self.showed_add_to_chart = show_add_to_chart;
            changed = true;
            if show_add_to_chart {
                self.last_seq.clear();
            } else {
                self.items.retain(|it| it.add_to_chart == 0);
            }
        }
        let order = moon_core::session::core_order::CoreOrder::new(&b.config);
        let mut cores: Vec<_> = b
            .session
            .sessions()
            .iter()
            .filter(|s| s.group == self.group)
            .collect();
        order.sort_by(&mut cores, |session| session.id);
        let mut incoming = Vec::new();
        for session in cores {
            let id = session.id;
            let Some(d) = b.session.store().core(id) else {
                continue;
            };
            let color = crate::core_color::core_color(&b.config.servers, id)
                .unwrap_or(DEFAULT_SERVER_COLOR);
            let last = self.last_seq.get(&id).copied().unwrap_or(0);
            let fresh = newest_per_market(d.detects.iter().map(|det| &**det), last);
            if fresh.is_empty() {
                continue;
            }
            self.last_seq.insert(id, fresh[0].seq);
            for det in fresh.into_iter().rev() {
                let Some(ttl) = feed_admits(det, show_add_to_chart, b.alert_duration_s(), now_ms)
                else {
                    continue;
                };
                incoming.push(selection::Incoming {
                    core: id,
                    name: &session.name,
                    color,
                    row: det,
                    ttl_ms: ttl,
                });
            }
        }
        let selected = selection::select(&self.items, incoming, replayed);
        changed |= selected.len() != self.items.len()
            || selected.iter().any(|slot| slot.incoming.is_some());
        let mut held: Vec<_> = std::mem::take(&mut self.items)
            .into_iter()
            .map(Some)
            .collect();
        for slot in selected {
            let old = slot.held.and_then(|index| held[index].take());
            let Some(next) = slot.incoming else {
                self.items.push_back(old.expect("retained card"));
                continue;
            };
            let det = next.row;
            let label = b
                .session
                .market_source()
                .market_label(next.core, &det.market);
            let mut item = old.unwrap_or_else(|| DetectItem {
                origin: DetectOrigin::Core(next.core),
                core_name: next.name.to_string(),
                market: det.market.clone(),
                base: String::new(),
                identity: String::new(),
                color: next.color,
                kind: det.kind,
                is_short: det.is_short,
                strat_name: String::new(),
                is_alert: det.is_alert,
                add_to_chart: det.add_to_chart,
                born_ms: det.time_ms,
                ttl_ms: next.ttl_ms,
                snapshot: Default::default(),
                snapshot_core: Some(next.core),
                snapshot_pending: false,
                snapshot_generation: 0,
                snapshot_task: None,
            });
            item.born_ms = det.time_ms;
            item.ttl_ms = next.ttl_ms;
            item.color = next.color;
            item.base = label.display_coin().to_string();
            item.identity = label.identity();
            item.kind = det.kind;
            item.is_short = det.is_short;
            item.strat_name = det.strat_name.clone();
            item.is_alert = det.is_alert;
            item.add_to_chart = det.add_to_chart;
            // Invalidate before scheduling: an older completion cannot publish during this refresh.
            item.snapshot_generation = 0;
            item.snapshot_task = None;
            item.snapshot_pending = true;
            self.items.push_back(item);
        }
        if changed {
            self.visible_cards = None;
        }
        changed
    }

    /// Expiry changes suppression as well as the queue: a surviving crowd card may now appear.
    fn prune(&mut self, now_ms: f64) -> bool {
        VisibleCards::prune(&mut self.visible_cards, &mut self.items, now_ms)
    }

    /// Arms a one-second refresh timer while the queue is nonempty. On wake it clears the armed
    /// flag, prunes expired cards against wall-clock time, notifies so their countdowns update,
    /// and rearms itself. Pruning to zero stops the timer but still issues its FINAL
    /// notification: that render is the one that replaces the last card with the empty state.
    fn arm_prune_timer(&mut self, cx: &mut Context<Self>) {
        if self.block.is_preview() && self.strip_gate.defer_if_inactive() {
            return;
        }
        if self.prune_timer_armed || self.items.is_empty() {
            return;
        }
        self.prune_timer_armed = true;
        let timer = cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            executor.timer(Duration::from_millis(1000)).await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    let _stall = crate::diag::stall::span(
                        crate::diag::stall::StallKind::Observe,
                        "detects:prune",
                    );
                    this.prune_timer_armed = false;
                    let pruned = this.prune(now_unix_ms());
                    // Refresh countdowns while cards remain, and paint the transition to empty
                    // exactly once. Gating this on a non-empty queue alone left the LAST expired
                    // card painted until some unrelated notification arrived — harmless while an
                    // empty feed drew nothing, but it is now the render that puts the
                    // empty-state sentence on screen.
                    // A hidden strip skips its clock repaint; the gate replays one on activation.
                    if (pruned || !this.items.is_empty())
                        && !(this.strip && this.strip_gate.defer_if_inactive())
                    {
                        cx.notify();
                    }
                    this.arm_prune_timer(cx);
                });
            });
        });
        self.preview_timer =
            crate::panels::instance::keep_preview_task(self.block.is_preview(), timer);
    }

    /// Select a cross-core Auto target through the rail's setter before requesting its chart.
    /// Current availability and preset membership gate the switch. A stale target returns
    /// `false` so the caller leaves both the selection and the retained card alone.
    pub(crate) fn prepare_card_navigation(
        b: &mut Backend,
        group: &str,
        core: CoreId,
        cx: &mut Context<Backend>,
    ) -> bool {
        if !should_select_detection_core(
            b.workspace_mode(group),
            b.valid_auto_workspace_core(group),
            core,
        ) {
            return true;
        }
        b.core_displayed_in_group(group, core)
            && b.select_auto_workspace_core(group, Some(core), cx)
    }

    /// Remove an authorized card and request its market on the group's Main chart.
    ///
    /// Args:
    ///     core: Core captured by the rendered detection card.
    ///     market: Exact captured market.
    ///     cx: Panel context used to revalidate authority and update the queue.
    ///
    /// Returns:
    ///     Nothing; a stale callback leaves both the card and chart request unchanged.
    fn open(&mut self, core: CoreId, market: String, cx: &mut Context<Self>) {
        if self.block.is_preview() {
            return;
        }
        let group = self.group.clone();
        let authorized = self.backend.update(cx, |b, bcx| {
            let authorized = Self::prepare_card_navigation(b, &group, core, bcx)
                && b.open_on_main_if_authorized(Some(&group), (core, market.clone()), false);
            if authorized {
                bcx.notify();
            }
            authorized
        });
        if !authorized {
            return;
        }
        self.items
            .retain(|it| !(it.core() == Some(core) && it.market == market));
        self.visible_cards = None;
        self.arm_prune_timer(cx);
        cx.notify();
    }

    /// Remove an authorized card and request a custom comparison tab through `Backend`. The group's
    /// `ChartTabs` handler focuses an existing tab with the same coin label or creates a horizontal
    /// tab anchored on this market, adds its exact market from other group cores with at most one
    /// core per market-data provider, pins every chart, and enables anchor lock and broom mode.
    ///
    /// Args:
    ///     core: Core captured by the rendered detection card.
    ///     market: Exact captured market used as the comparison anchor.
    ///     cx: Panel context used to revalidate authority and update the queue.
    ///
    /// Returns:
    ///     Nothing; a stale callback leaves both the card and comparison request unchanged.
    fn open_compare(&mut self, core: CoreId, market: String, cx: &mut Context<Self>) {
        if self.block.is_preview() {
            return;
        }
        let group = self.group.clone();
        let authorized = self.backend.update(cx, |b, bcx| {
            let authorized = Self::prepare_card_navigation(b, &group, core, bcx)
                && b.open_compare_if_authorized(Some(&group), (core, market.clone()));
            if authorized {
                bcx.notify();
            }
            authorized
        });
        if !authorized {
            return;
        }
        self.items
            .retain(|it| !(it.core() == Some(core) && it.market == market));
        self.visible_cards = None;
        self.arm_prune_timer(cx);
        cx.notify();
    }

    /// The scope of this group's feed: its mode, its marker, the cores that display and how many
    /// are available at all.
    fn scope_facts(&self, b: &Backend) -> (WorkspaceMode, ScopeMarker, Vec<CoreId>, usize) {
        let scope = b.group_workspace_scope(&self.group);
        let available = scope.membership_total();
        let mode = b.workspace_mode(&self.group);
        let marker = ScopeMarker::new(Some(mode), scope.membership_shown(), available);
        (mode, marker, scope.ids().to_vec(), available)
    }

    /// Retained cards whose core is still available, for the sentence of an empty feed.
    ///
    /// Auto only needs the count when its preset hides every available core. Manual also uses it
    /// for the filtered-feed message under partial membership.
    fn retained_reachable(&self, b: &Backend, mode: WorkspaceMode, marker: &ScopeMarker) -> usize {
        if mode != WorkspaceMode::Classic && !marker.hides_everything() {
            return 0;
        }
        self.items
            .iter()
            .filter(|item| {
                item.core().is_some_and(|core| {
                    b.workspace_core_availability(&self.group, core)
                        .is_available()
                })
            })
            .count()
    }

    /// The display cursor may replay cards, but never emits feed actions.
    pub(crate) fn set_block(&mut self, block: BlockCx, cx: &mut Context<Self>) {
        self.block = block;
        self.last_view = self.view_cfg(cx);
        if self.block.is_preview() && self.strip_gate.defer_if_inactive() {
            return;
        }
        let backend = self.backend.clone();
        if self.ingest(backend.read(cx), now_unix_ms()) {
            self.start_snapshots(cx);
            self.arm_prune_timer(cx);
        }
        cx.notify();
    }

    /// The card feed and Main must agree about the view selected by a block.
    pub(crate) fn view_override(
        entry: Option<&moon_core::config::presets::sections::blocks::BlockEntry>,
    ) -> Option<&DetectViewCfg> {
        use moon_core::config::presets::sections::blocks::BlockSettings;
        match entry.and_then(|e| e.settings.as_ref()) {
            Some(BlockSettings::Detects(cards)) => Some(&cards.view),
            _ => None,
        }
    }

    /// A preview resolves its own entry without consulting the live block of the same name.
    fn block_view(&self, b: &Backend) -> DetectViewCfg {
        Self::view_override(self.block.entry(b))
            .copied()
            .unwrap_or_else(|| b.detects_view.group(&self.group))
    }

    /// The active card configuration, including a preset override.
    fn view_cfg(&self, cx: &App) -> DetectViewCfg {
        self.block_view(self.backend.read(cx))
    }
}

impl EventEmitter<PanelEvent> for DetectsPanel {}
impl Focusable for DetectsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Panel for DetectsPanel {
    /// Keep a weak view for the scene without changing the dock's ownership.
    fn on_added_to(
        &mut self,
        dock: gpui::WeakEntity<moon_ui::DockArea>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::panels::instance::live::attached(&self.block.name, &dock, cx);
    }

    fn panel_name(&self) -> &'static str {
        if self.strip {
            "DetectsStrip"
        } else {
            "Detects"
        }
    }
    /// Respect the title choice of this instance when it stands alone.
    fn show_dock_header(&self, cx: &App) -> bool {
        self.block.dock_header(self.backend.read(cx))
    }

    /// Visible tab caption. `panel_name` is the stable persistence key and stays untouched.
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        crate::persistence::panel_meta::tab_label(self.panel_name())
    }
    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        crate::persistence::panel_meta::panel_title(self.panel_name())
    }
    fn dump(&self, _cx: &App) -> PanelState {
        crate::persistence::dock_persist::panel_state_with_group(self.panel_name(), &self.group)
    }
    /// A preview has no background delivery obligations. Catch up from the rings on reveal.
    fn set_active(&mut self, active: bool, _window: &mut Window, cx: &mut Context<Self>) {
        crate::panels::instance::live::set_active(active, cx);
        if self.block.is_preview() {
            self.strip_gate.set_active(active);
            if !active {
                self.preview_timer = None;
                self.prune_timer_armed = false;
                for item in &mut self.items {
                    if item
                        .snapshot_task
                        .take()
                        .is_some_and(|task| !task.is_ready())
                    {
                        item.snapshot_pending = true;
                    }
                }
                return;
            }
            let now = now_unix_ms();
            let backend = self.backend.clone();
            self.ingest(backend.read(cx), now);
            self.ingest_crowd(now, cx);
            self.prune(now);
            self.start_snapshots(cx);
            self.arm_prune_timer(cx);
            cx.notify();
        } else if self.strip && self.strip_gate.set_active(active) {
            cx.notify();
        }
    }
}

impl DetectsPanel {
    /// Cards retain a snapshot of the owner's saved colours for the buffered list callback.
    pub(crate) fn card_theme(&self, b: &Backend, window: &Window) -> moon_core::config::ChartTheme {
        b.scene_look(&self.group, window)
            .saved_chart_theme(&b.config)
            .clone()
    }
}

impl Render for DetectsPanel {
    /// Render retained detection cards from the group's available cores in the active preset.
    ///
    /// Args:
    ///     _window: Drawing host, including the draft scene of an edited workspace.
    ///     cx: Panel context providing workspace scope, theme, and configuration.
    ///
    /// Returns:
    ///     Toolbar and filtered card grid without discarding out-of-scope retained cards, or the
    ///     toolbar above one centred sentence naming why the feed is empty.
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.strip {
            let now = now_unix_ms();
            let (mode, marker, feed_cores, available_cores) =
                self.scope_facts(self.backend.read(cx));
            let show_routed = self.view_cfg(cx).show_add_to_chart;
            let indices = VisibleCards::get(
                &mut self.visible_cards,
                &self.items,
                feed_cores,
                show_routed,
            )
            .to_vec();
            if indices.is_empty() {
                let retained = self.retained_reachable(self.backend.read(cx), mode, &marker);
                return strip::empty(
                    empty_feed_text(mode, &marker, retained, available_cores),
                    cx,
                );
            }
            return strip::render(&self.items, &indices, now, cx, |action| {
                cx.listener(move |this, event: &ClickEvent, window, cx| match &action {
                    strip::StripClick::Core(core, market) => this.open(*core, market.clone(), cx),
                    strip::StripClick::Crowd(coin) => {
                        this.open_crowd(coin, event.position(), window, cx)
                    }
                })
            });
        }
        let _stall = crate::diag::stall::span(crate::diag::stall::StallKind::Render, "detects")
            .with_window(|| _window.window_handle().window_id().as_u64());
        crate::diag::bump(&crate::diag::DETECTS_RENDER);
        let _render_us = crate::diag::scope(&crate::diag::DETECTS_RENDER_US);
        let p = MoonPalette::active(cx);
        let is_light = p.is_light();
        let cfg = self.view_cfg(cx);
        // Badge codes and kind colors plus direction outlines come from the active configuration
        // and theme. Cloning at most a few dozen entries is cheap for this infrequently rendered
        // feed.
        let badges = self.backend.read(cx).config.badges.clone();
        // The chart theme supplies colors for card candle and line vectors.
        let theme = self.card_theme(self.backend.read(cx), _window);
        let now = now_unix_ms();
        let (mode, marker, feed_cores, available_cores) = self.scope_facts(self.backend.read(cx));

        // Place the gear-triggered configuration toolbar and divider above the feed. The band
        // holds nothing but the gear, so Lite hiding the gear drops the band and its rule with it,
        // and closes the popup it owned: a trigger that is not drawn can no longer close it.
        let lite = crate::chrome::lite::LiteView::resolve(
            self.backend.read(cx),
            &self.group,
            _window.window_handle(),
            cx,
        );
        let gear_shown = lite.shows(crate::chrome::lite::LiteControl::DetectsGear);
        if self.popup_open && !gear_shown {
            self.popup_open = false;
        }
        if self.popup_open {
            self.seed_sliders(&cfg, _window, cx);
        }
        let toolbar = gear_shown.then(|| popup::toolbar(self, &cfg, &lite, p, cx));
        #[cfg(test)]
        let toolbar = toolbar.map(crate::chrome::tests::record::detects);
        let divider = gear_shown.then(|| {
            crate::design::panel_rule(
                cx,
                p,
                div().w_full().h(px(1.0)).flex_none().bg(rgb(p.border)),
            )
        });

        // Render fixed-size cards in reverse insertion order in a wrapping grid. Newly inserted
        // markets appear first; a repeated core-market detection refreshes its existing position.
        let mut container = h_flex().flex_wrap().gap_1p5().content_start();
        let indices = VisibleCards::get(
            &mut self.visible_cards,
            &self.items,
            feed_cores,
            cfg.show_add_to_chart,
        );
        let shown = indices.len();
        for &index in indices {
            let it = &self.items[index];
            let secs = ((it.ttl_ms - (now - it.born_ms)) / 1000.0).ceil().max(0.0) as u32;
            let card = cards::card(it, secs, &cfg, &theme, &badges, p, is_light, cx)
                .id(SharedString::from(it.key()))
                .cursor_pointer();
            let card = match it.core() {
                Some(core) => {
                    let market = it.market.clone();
                    let market_rmb = it.market.clone();
                    card.on_click(cx.listener(move |this, _, _, cx| {
                        this.open(core, market.clone(), cx);
                    }))
                    // Right-click requests the custom comparison-tab workflow with lock and broom
                    // mode.
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, _, cx| {
                            this.open_compare(core, market_rmb.clone(), cx);
                            cx.stop_propagation();
                        }),
                    )
                }
                // Both buttons open the coin. Comparison is anchored on a core, and this card has
                // none — picking "whichever core happens to trade it" for a gesture the reader did
                // not aim at any core would be an invention, so the honest answer is the same
                // picker the left button raises.
                None => {
                    let coin = it.base.clone();
                    let coin_rmb = it.base.clone();
                    // `on_click`, like every core card: a picker raised on the press and left open
                    // under a held button is a different gesture from the one every other card here
                    // answers to.
                    card.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.open_crowd(&coin, event.position(), window, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            this.open_crowd(&coin_rmb, event.position, window, cx);
                            cx.stop_propagation();
                        }),
                    )
                }
            };
            container = container.child(card);
        }

        let retained_reachable = if shown == 0 {
            self.retained_reachable(self.backend.read(cx), mode, &marker)
        } else {
            0
        };

        // Replace the scroll box so the sentence centres in the remaining panel height.
        // A definite text width also lets the filtered and no-core variants wrap in a side dock.
        let body: AnyElement = if shown == 0 {
            v_flex()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .items_center()
                .justify_center()
                .px_3()
                .py_2()
                .font_family(crate::design::ui_font())
                .text_size(crate::design::t_body(cx))
                .text_color(rgb(p.text_soft))
                .child(div().w_full().text_center().child(empty_feed_text(
                    mode,
                    &marker,
                    retained_reachable,
                    available_cores,
                )))
                .into_any_element()
        } else {
            div()
                .id("detects-scroll")
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .p_2()
                .child(container)
                .into_any_element()
        };

        v_flex()
            .id(self.block.element_id("detects"))
            .relative()
            .size_full()
            .min_h(px(0.0))
            .track_focus(&self.focus)
            // Facet skin: the panel leaves its body unfilled so the dock's own surface shows.
            .when(!crate::design::is_facet(cx), |this| {
                this.bg(rgb(p.table_body))
            })
            .children(toolbar)
            .children(divider)
            .child(body)
            .into_any_element()
    }
}
