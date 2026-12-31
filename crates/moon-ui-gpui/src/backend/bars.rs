//! One live projection per group. The journal stores only explicit placements.
//! A frame borrows a snapshot, never the serialized preset or another window's draft.

#[cfg(test)]
mod tests;

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
};

use gpui::Context;
use moon_core::config::{
    KeySlot, LiteCfg, ORDER_SIZE_KEYS, SELL_PRESET_KEYS, WindowLayout,
    presets::{
        PresetMode, PresetState,
        actions::ButtonAction,
        edit::bars::{self as edit, BarOp},
        library::{Library, LibraryId, OwnBlock},
        sections::bars::{self, BarId, BarsSection, EffectiveRows, Item, RowState, controls},
    },
};

use crate::{
    Backend,
    chrome::lite::{self, LiteControl},
};

/// The only source of newcomer defaults is the same registry used by the editor shelf.
pub(crate) fn lite_default(key: &str) -> bool {
    LiteControl::from_key(key).is_some_and(LiteControl::lite_default)
}

/// Only explicit button grants extend a restricted strip. Even with unrestricted keys,
/// the first such grant determines whether to reserve a second cell beside B1.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct TradeSlots {
    pub(crate) sizes: [bool; ORDER_SIZE_KEYS],
    pub(crate) sells: [bool; SELL_PRESET_KEYS],
    pub(crate) first_size_button: Option<usize>,
}

impl TradeSlots {
    pub(crate) const ALL: Self = Self {
        sizes: [true; ORDER_SIZE_KEYS],
        sells: [true; SELL_PRESET_KEYS],
        first_size_button: None,
    };

    /// A library entry can be edited without rebuilding the host's layout.
    fn grant(&mut self, slot: KeySlot) {
        let cell = match slot {
            KeySlot::OrderSize(i) => {
                let cell = self.sizes.get_mut(i);
                if i > 0 && cell.is_some() {
                    self.first_size_button = Some(i.min(self.first_size_button.unwrap_or(i)));
                }
                cell
            }
            KeySlot::SellPreset(i) => self.sells.get_mut(i),
            _ => None,
        };
        if let Some(cell) = cell {
            *cell = true;
        }
    }
}

/// Look up the configured positions without turning a reveal or a covered tab into a layout edit.
#[derive(Debug)]
pub(crate) struct BarLayout {
    pub(crate) effective: EffectiveRows,
    pub(crate) revision: u64,
    pub(crate) slots: (usize, usize),
    /// Bounds when every chart strip is switched off. A covered tab still counts.
    pub(crate) without_chart: (usize, usize),
    /// Constant-time lookup by placement for retained paints and activation rechecks.
    links: HashMap<String, (BarId, LibraryId)>,
    /// Immutable local offsets into this projection, including hidden predecessors.
    positions: HashMap<String, usize>,
    follows_chart: bool,
    shown: u64,
    /// What a native painter owns, excluding controls that exist only in other rows.
    at_home: u64,
    /// The trading strip paints its own counts. Shortcut limits use all copies.
    pub(crate) toolbar_slots: (usize, usize),
    /// Only rows that differ from what the native painters would build need placement layout.
    custom: Vec<BarId>,
}

impl BarLayout {
    /// Every key has one home. Project just the placements in their own rows, then compare
    /// complete items to catch changes of order, identity and count within each row.
    pub(crate) fn new(effective: EffectiveRows, revision: u64) -> Self {
        let mut links = HashMap::new();
        let mut follows_chart = false;
        let mut shown = 0;
        let mut at_home = 0;
        let mut toolbar_slots = (0, 0);
        let mut positions = HashMap::new();
        let mut previous = None;
        let mut index = 0;
        for (row, item) in effective.rows.items() {
            if previous != Some(row) {
                previous = Some(row);
                index = 0;
            }
            positions.insert(item.place().as_str().to_owned(), index);
            index += 1;
            if !item.shown() {
                continue;
            }
            if matches!(row, BarId::Header | BarId::Trading)
                && (item.library_id().is_some()
                    || (controls::home(item.key()) == Some(BarId::Chart)
                        && item.key() != controls::GATHER))
            {
                follows_chart = true;
            }
            if let Some(id) = item.library_id() {
                links.insert(item.place().as_str().to_owned(), (row.clone(), id));
                continue;
            }
            let Some(control) = LiteControl::from_key(item.key()) else {
                continue;
            };
            let bit = control.bit();
            shown |= bit;
            if controls::home(item.key()).as_ref() == Some(row) {
                at_home |= bit;
                match (item.key(), item.count()) {
                    (controls::SIZES, Some(n)) => toolbar_slots.0 = n,
                    (controls::SELLS, Some(n)) => toolbar_slots.1 = n,
                    _ => {}
                }
            }
        }
        let slots = bars::bounds(&effective, &|_| RowState::Shown);
        let mut custom = Vec::new();
        if effective.stored {
            let native = bars::derive(
                &|key| LiteControl::from_key(key).is_some_and(|c| at_home & c.bit() != 0),
                toolbar_slots.0,
                toolbar_slots.1,
            );
            for bar in [BarId::Header, BarId::Trading, BarId::Chart, BarId::Detects] {
                if effective.rows.row(&bar) != native.row(&bar) {
                    custom.push(bar);
                }
            }
        }
        // A custom row draws each item's explicit count. Its aggregate remains the slot limit.
        if custom.contains(&BarId::Trading) {
            toolbar_slots = slots;
        }
        let without_chart = if effective.stored {
            bars::bounds(&effective, &|row| {
                if *row == BarId::Chart {
                    RowState::Off
                } else {
                    RowState::Shown
                }
            })
        } else {
            slots
        };
        Self {
            effective,
            revision,
            slots,
            without_chart,
            links,
            positions,
            follows_chart,
            shown,
            at_home,
            toolbar_slots,
            custom,
        }
    }

    /// One lookup per mounted trade widget. A stale row cannot use a neighbour's index.
    pub(crate) fn position(&self, row: &BarId, place: &str) -> Option<usize> {
        let index = *self.positions.get(place)?;
        (self.row(row).get(index)?.place().as_str() == place).then_some(index)
    }

    /// A placement changed to a different row or id invalidates an in-flight command.
    pub(crate) fn link(&self, row: &BarId, place: &str) -> Option<LibraryId> {
        let (current, id) = self.links.get(place)?;
        (current == row).then_some(*id)
    }

    /// The main shell owns these two rows even when both chart marks are in other windows.
    pub(crate) fn shell_follows_chart(&self) -> bool {
        self.follows_chart
    }

    /// A genuinely switched-off chart removes grants. A covered tab or folded row keeps them.
    pub(super) fn slot_counts(&self, chart: bool) -> (usize, usize) {
        if chart {
            self.slots
        } else {
            self.without_chart
        }
    }

    /// Resolve both strips in one pass over the current library. Keys, presses, painting
    /// and the selection tick must agree even between a peer edit and the next publication.
    pub(super) fn trade_slots(
        &self,
        blocks: Option<&HashSet<KeySlot>>,
        library: &Library,
        chart: bool,
    ) -> TradeSlots {
        let (sizes, sells) = self.slot_counts(chart);
        let mut allowed = TradeSlots {
            sizes: std::array::from_fn(|i| i < sizes),
            sells: std::array::from_fn(|i| i < sells),
            first_size_button: None,
        };
        for &slot in blocks.into_iter().flatten() {
            allowed.grant(slot);
        }
        for (row, id) in self.links.values() {
            if (chart || *row != BarId::Chart)
                && let Some(OwnBlock::Button(button)) = library.get(*id)
                && let Some(ButtonAction::Key(slot)) = button.action
            {
                allowed.grant(slot);
            }
        }
        allowed
    }

    /// Build a non-persistent projection for an inherited layout or the editor.
    pub(crate) fn inherited(choice: Option<&LiteCfg>, revision: u64) -> Self {
        Self::new(
            EffectiveRows {
                rows: bars::from_lite(choice, &lite_default),
                stored: false,
            },
            revision,
        )
    }

    /// The order belongs to the row, while an item's id belongs to its placement.
    pub(crate) fn row(&self, bar: &BarId) -> &[Item] {
        self.effective.rows.row(bar).unwrap_or_default()
    }

    /// Panel rows always need placement layout. Edits to unrelated rows leave native fit intact.
    pub(crate) fn is_native(&self, bar: &BarId) -> bool {
        !matches!(bar, BarId::Panel(_)) && !self.custom.contains(bar)
    }

    /// A duplicate keeps the control available after its first copy leaves.
    pub(crate) fn shows(&self, control: LiteControl) -> bool {
        self.shown & control.bit() != 0
    }

    /// A preview may reveal a missing control, but must never copy one back from another host.
    pub(crate) fn only_elsewhere(&self, control: LiteControl) -> bool {
        self.shown & !self.at_home & control.bit() != 0
    }
}

/// A destination can already grant a placement while its native hosts await registration.
#[derive(Default, PartialEq, Eq)]
pub(crate) struct RowHosts {
    pub closed: HashSet<String>,
    pub secondary_charts: Vec<String>,
}

/// Each mode owns different rows even when the previous placement order was identical.
#[derive(Default)]
pub(crate) struct BarCache {
    next: Cell<u64>,
    /// An owner handoff can hide a panel without changing a single stored placement.
    hosts: HashMap<String, (PresetMode, RowHosts)>,
    groups: RefCell<HashMap<String, (PresetMode, Rc<BarLayout>)>>,
}

impl BarCache {
    /// Publish at the same boundary as the visible own blocks. Reading the journal or
    /// traversing the docks on every quote would also make a tick race the election.
    pub(crate) fn publish_hosts(&mut self, group: &str, mode: PresetMode, hosts: RowHosts) {
        if hosts.closed.is_empty() && hosts.secondary_charts.is_empty() {
            if self.hosts.remove(group).is_none() {
                return;
            }
        } else {
            if self
                .hosts
                .get(group)
                .is_some_and(|(m, old)| *m == mode && *old == hosts)
            {
                return;
            }
            self.hosts.insert(group.to_owned(), (mode, hosts));
        }
        self.invalidate(group);
    }

    /// A changed local fallback or a closed draft retires only its own window's projection.
    pub(crate) fn invalidate(&mut self, group: &str) {
        self.groups.get_mut().remove(group);
    }

    /// The shared AUTO record can change without another group's Lite choice changing.
    fn invalidate_mode(&mut self, group: &str, mode: PresetMode) {
        match mode {
            PresetMode::Manual => self.invalidate(group),
            PresetMode::Auto => self
                .groups
                .get_mut()
                .retain(|_, (m, _)| *m != PresetMode::Auto),
        }
    }

    /// The first reader after a change resolves the complete list for all other readers.
    fn get(
        &self,
        group: &str,
        mode: PresetMode,
        build: impl FnOnce(u64) -> BarLayout,
    ) -> Rc<BarLayout> {
        if let Some((cached, rows)) = self.groups.borrow().get(group)
            && *cached == mode
        {
            return rows.clone();
        }
        let revision = self.next.get().wrapping_add(1);
        self.next.set(revision);
        let rows = Rc::new(build(revision));
        self.groups
            .borrow_mut()
            .insert(group.to_owned(), (mode, rows.clone()));
        rows
    }
}

/// Borrow just the layout inputs so a coordination tick can also edit the trade settings.
pub(super) struct BarSource<'a> {
    pub layout: &'a WindowLayout,
    pub presets: &'a PresetState,
    pub cache: &'a BarCache,
    pub charts: &'a HashMap<String, crate::chart_tabs::hosts::ChartHosts>,
    pub detached: &'a [(String, gpui::WindowHandle<moon_ui::Root>)],
}

impl<'a> BarSource<'a> {
    /// During a mode flip, capture still addresses the leaving mode.
    fn stored(&self, group: &str, mode: PresetMode) -> Option<&'a BarsSection> {
        match mode {
            PresetMode::Manual => self.presets.groups.get(group)?.live_manual.bars.as_ref(),
            PresetMode::Auto => self.presets.live_auto.bars.as_ref(),
        }
    }

    /// Read the live journal directly on a miss. An absent section must never cause a write.
    pub(super) fn bars(&self, group: &str) -> Rc<BarLayout> {
        let mode = super::workspace_scope::group_mode(self.layout, group).into();
        self.cache
            .get(group, mode, |revision| match self.stored(group, mode) {
                Some(rows) => BarLayout::new(
                    EffectiveRows {
                        rows: match self.cache.hosts.get(group) {
                            Some((m, hosts)) if *m == mode && !hosts.closed.is_empty() => {
                                rows.for_open_panels(&hosts.closed)
                            }
                            _ => rows.clone(),
                        },
                        stored: true,
                    },
                    revision,
                ),
                None => BarLayout::inherited(self.layout.lite_for(group), revision),
            })
    }

    /// Read installed hosts, including covered tabs, without leasing a rendering chart entity.
    /// An unopened window has no authoritative host list yet and must keep its selection.
    pub(super) fn chart_enabled(&self, group: &str) -> bool {
        if self.detached.iter().any(|(owner, _)| owner == group) {
            return true;
        }
        let Some(hosts) = self.charts.get(group).filter(|hosts| hosts.ordered) else {
            return true;
        };
        let mode = super::workspace_scope::group_mode(self.layout, group).into();
        // The Shell attaches the new dock on the next frame. Its eventual order already
        // includes all secondary charts, including tabs covered by another panel.
        let opening = self
            .cache
            .hosts
            .get(group)
            .filter(|(m, _)| *m == mode)
            .into_iter()
            .flat_map(|(_, hosts)| &hosts.secondary_charts);
        hosts.order.iter().chain(opening).any(|name| {
            let entry = super::blocks::entry(self.presets, group, name, mode);
            match entry.and_then(|e| e.settings.as_ref()) {
                Some(moon_core::config::presets::sections::blocks::BlockSettings::Chart(chart)) => {
                    chart.strip.unwrap_or(true)
                }
                _ => true,
            }
        })
    }
}

impl Backend {
    /// Project the same input stores for paint, live commands and the coordination tick.
    pub(super) fn bar_source(&self) -> BarSource<'_> {
        BarSource {
            layout: &self.layout,
            presets: &self.presets,
            cache: &self.bar_cache,
            charts: &self.preset_charts,
            detached: &self.detached_chart_windows,
        }
    }

    /// Borrow the departing mode's overrides without materializing an inherited list.
    pub(crate) fn stored_bars(&self, group: &str, mode: PresetMode) -> Option<&BarsSection> {
        self.bar_source().stored(group, mode)
    }

    /// Every host in a window shares the same immutable snapshot until a real change.
    pub(crate) fn bars(&self, group: &str) -> Rc<BarLayout> {
        self.bar_source().bars(group)
    }

    /// A parked panel is no longer reachable through any tab. Drop only that instance's row.
    pub(crate) fn remove_button_panel(&mut self, group: &str, name: &str, cx: &mut Context<Self>) {
        let mode = PresetMode::Manual;
        let Some(stored) = self.stored_bars(group, mode) else {
            return;
        };
        if stored.row(&BarId::Panel(name.into())).is_none() {
            return;
        }
        let mut rows = stored.clone();
        if edit::apply(&mut rows, &BarOp::RemovePanel(name.into()), 0).is_ok() {
            self.install_bars(group, mode, Some(rows), cx);
            self.bound_bar_selection(group);
        }
    }

    /// Publish an actual replacement or removal once. Never create an empty group on a reset.
    pub(crate) fn install_bars(
        &mut self,
        group: &str,
        mode: PresetMode,
        rows: Option<BarsSection>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.stored_bars(group, mode) == rows.as_ref() {
            return false;
        }
        let live = match mode {
            PresetMode::Manual => &mut self.presets.group_mut(group).live_manual,
            PresetMode::Auto => &mut self.presets.live_auto,
        };
        live.bars = rows;
        self.bars_changed(group, mode, cx);
        true
    }

    /// Dock-only reset also changes rows in place, after the normal adapters have run.
    pub(crate) fn bars_changed(&mut self, group: &str, mode: PresetMode, cx: &mut Context<Self>) {
        self.bar_cache.invalidate_mode(group, mode);
        self.presets.invalidate_rows();
        self.presets_dirty |= self.presets_writable;
        lite::publish_change(cx);
        cx.notify();
    }
}
