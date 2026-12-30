//! Detachment history, window reconciliation and terminal ownership.

use std::collections::{BTreeMap, BTreeSet};

use super::{PresetWindow, WindowInventory, WindowNames, WindowsSection};
use crate::config::layout::GeomRect;
use crate::config::presets::{GroupPresets, PresetId, PresetMode, PresetState, PresetTopology};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// A detached panel can return only to the same preset's surviving reservation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PanelSlot {
    pub preset: PresetId,
    pub panel: String,
}

/// A local window and the optional return address that never travels in a portable file.
/// The rectangle is the last accepted logical wish relative to the selected display's work area.
/// Temporary fitting to another screen changes only the host's desktop bounds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenWindow {
    pub window: PresetWindow,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<PanelSlot>,
}

/// A claim belongs to one terminal and mode through the enclosing live workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowOrder {
    pub preset: PresetId,
    pub entered: u64,
}

/// A panel put back into the home dock leaves the list. An editor window stays available but off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowClose {
    Closed,
    Returned,
}

/// A pending delete has the same lifetime as the terminal's delete undo, never a disk lifetime.
/// An owner that deliberately closed everything leaves an authoritative empty list.
#[derive(Clone, Debug, PartialEq)]
pub struct DeletedWindows {
    preset: PresetId,
    late: Option<WindowHistory>,
}

/// A local address in the detached chart files. Portable windows carry only their own blocks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChartOrigin {
    pub host: String,
    pub num: u32,
    pub bucket: crate::config::ChartBucket,
}

/// Keep the exact native rectangle alongside the portable monitor-relative wish. A legacy panel
/// uses its dock name and book style. A chart also needs its original strip and bucket.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeWindow {
    pub rect: GeomRect,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chart: Option<ChartOrigin>,
}

/// One atomic journal image per terminal and mode. An empty first set is still a saved set.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowSession {
    pub open: Vec<OpenWindow>,
    pub kept_windows: Option<Vec<OpenWindow>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub origins: BTreeMap<Uuid, NativeWindow>,
    /// A locally added panel may never have had a place in the portable definition.
    /// Keep its actual neighbours and split fractions for the lifetime of its return slot.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub homes: BTreeMap<Uuid, PresetTopology>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<WindowOrder>,
    /// Host metadata indexed by preset id. Portable definitions intentionally have no return slots.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub remembered: BTreeMap<String, Vec<OpenWindow>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub closed: BTreeMap<Uuid, WindowClose>,
    /// A partial read must not become an authoritative capture, even across a second restart.
    #[serde(default)]
    pub incomplete: bool,
    #[serde(skip)]
    pub deleted: Option<DeletedWindows>,
}

/// Close obsolete hosts before creating replacements. A pure move, title change or tab selection
/// keeps the live dock. Moves are unfitted logical wishes relative to the indicated work area.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowActions {
    pub close: Vec<Uuid>,
    pub open: Vec<OpenWindow>,
    pub moves: Vec<(Uuid, GeomRect)>,
    pub update: Vec<OpenWindow>,
}

/// Write these sections together. The original definition still owns any detached return slot.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowCapture {
    pub dock: PresetTopology,
    pub windows: WindowsSection,
}

/// This terminal's selection and the result of electing a single owner for its physical hosts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowTarget<'a> {
    pub preset: &'a PresetId,
    pub windows: &'a WindowsSection,
    pub entered: u64,
    pub owner: bool,
}

/// Stage memory and the next image together before publishing the host actions.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowSwitch {
    pub remember: Option<WindowCapture>,
    pub next: WindowSession,
    pub actions: WindowActions,
}

/// Entry order is the order of selection, independent of focus or the order of a group map.
/// The scope is supplied by the terminal so AUTO overview and a pinned core remain distinct.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowClaim<'a, S> {
    pub group: &'a str,
    pub mode: PresetMode,
    pub preset: &'a PresetId,
    pub entered: u64,
    pub windows: &'a WindowsSection,
    pub scope: S,
}

/// Retire callbacks for the previous claim before installing the new owner's remembered state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ownership<'a, S> {
    pub retire: Option<&'a str>,
    pub owner: Option<&'a WindowClaim<'a, S>>,
}

impl<S> Ownership<'_, S> {
    /// A second terminal on the preset only parks its unmanaged desktop until the owner leaves.
    pub fn target<'a>(&self, claim: &WindowClaim<'a, S>) -> WindowTarget<'a> {
        WindowTarget {
            preset: claim.preset,
            windows: claim.windows,
            entered: claim.entered,
            owner: self.owner.is_some_and(|c| {
                c.group == claim.group
                    && c.mode == claim.mode
                    && c.preset == claim.preset
                    && c.entered == claim.entered
            }),
        }
    }
}

impl PresetState {
    /// Issue the next order from the last published journal. Persist it with the switch before
    /// admitting another selection. A saturated counter must never wrap ahead of the first owner.
    pub fn next_window_entry(&self) -> Option<u64> {
        self.groups
            .values()
            .flat_map(|group| [&group.live_manual, &group.live_auto])
            .filter_map(|live| Some(live.window_session.as_ref()?.claim.as_ref()?.entered))
            .max()
            .unwrap_or_default()
            .checked_add(1)
    }
}

/// An untouched or fully released desktop has no journal requirement. A kept empty list is
/// meaningful while managed, as is a damage marker while a repair is still outstanding.
pub(in crate::config::presets) fn is_empty(session: &Option<WindowSession>) -> bool {
    session.as_ref().is_none_or(|s| {
        s.open.is_empty()
            && s.kept_windows.is_none()
            && s.claim.is_none()
            && s.remembered.values().all(Vec::is_empty)
            && s.closed.is_empty()
            && !s.incomplete
    })
}

/// A deleted desktop may be the last reference to the lender of a chart or a panel's real dock.
#[derive(Clone, Debug, PartialEq)]
struct WindowHistory {
    hosts: Vec<OpenWindow>,
    origins: BTreeMap<Uuid, NativeWindow>,
    homes: BTreeMap<Uuid, PresetTopology>,
}

impl WindowHistory {
    /// Only archive addresses for hosts in this snapshot. Other selections continue to evolve.
    fn snapshot(live: &WindowSession, hosts: Vec<OpenWindow>) -> Self {
        let mut origins = BTreeMap::new();
        let mut homes = BTreeMap::new();
        for item in &hosts {
            let id = item.window.id;
            if let Some(origin) = live.origins.get(&id) {
                origins.insert(id, origin.clone());
            }
            if let Some(home) = live.homes.get(&id).filter(|_| item.slot.is_some()) {
                homes.insert(id, home.clone());
            }
        }
        Self {
            hosts,
            origins,
            homes,
        }
    }
}

/// One local history per terminal. The surrounding deletion record owns the mode and preset id.
#[derive(Clone, Debug)]
pub(in crate::config::presets) struct RemovedWindows(Vec<(String, WindowHistory)>);

/// AUTO shares a definition but not an owner's window positions or return addresses.
fn local_session(group: &mut GroupPresets, mode: PresetMode) -> &mut Option<WindowSession> {
    match mode {
        PresetMode::Manual => &mut group.live_manual.window_session,
        PresetMode::Auto => &mut group.live_auto.window_session,
    }
}

impl RemovedWindows {
    /// Archive only after the user file was successfully removed. Other presets stay untouched.
    pub(in crate::config::presets) fn take(
        state: &mut PresetState,
        mode: PresetMode,
        id: &PresetId,
    ) -> Self {
        let mut removed = Vec::new();
        for (name, group) in &mut state.groups {
            let pending = mode == PresetMode::Manual
                && group
                    .deleted_manual
                    .as_ref()
                    .is_some_and(|(preset, _)| preset == id);
            let session = local_session(group, mode);
            let Some(live) = session.as_mut() else {
                continue;
            };
            let active = pending || live.claim.as_ref().is_some_and(|claim| &claim.preset == id);
            let items = live.remembered.remove(&id.0);
            if active {
                live.deleted = Some(DeletedWindows {
                    preset: id.clone(),
                    late: None,
                });
            }
            if active || items.is_some() {
                let history = WindowHistory::snapshot(live, items.unwrap_or_default());
                if !active {
                    for host in &history.hosts {
                        live.release_addresses(host.window.id, None);
                    }
                }
                removed.push((name.clone(), history));
            }
            if !active && is_empty(session) {
                *session = None;
            }
        }
        Self(removed)
    }

    /// An import may have claimed the former id. Move only slots that referred to this preset.
    pub(in crate::config::presets) fn restore(
        &self,
        state: &mut PresetState,
        mode: PresetMode,
        old: &PresetId,
        new: &PresetId,
    ) {
        for (name, items) in &self.0 {
            let session = local_session(state.group_mut(name), mode)
                .get_or_insert_with(WindowSession::default);
            let deleted = session.deleted.take_if(|pending| &pending.preset == old);
            if deleted.is_some() {
                if let Some(claim) = session.claim.as_mut().filter(|c| &c.preset == old) {
                    claim.preset.clone_from(new);
                    remap_slots(&mut session.open, old, new);
                }
            }
            let WindowHistory {
                mut hosts,
                origins,
                homes,
            } = deleted
                .and_then(|pending| pending.late)
                .unwrap_or_else(|| items.clone());
            if !hosts.is_empty() {
                remap_slots(&mut hosts, old, new);
                session.remembered.insert(new.0.clone(), hosts);
                for (id, origin) in origins {
                    session.origins.entry(id).or_insert(origin);
                }
                for (id, home) in homes {
                    session.homes.entry(id).or_insert(home);
                }
            }
        }
    }
}

/// The panel may have been taken from another preset. Only the deleted home has changed ids.
fn remap_slots(hosts: &mut [OpenWindow], old: &PresetId, new: &PresetId) {
    for slot in hosts.iter_mut().filter_map(|host| host.slot.as_mut()) {
        if &slot.preset == old {
            slot.preset.clone_from(new);
        }
    }
}

/// A new selection expires the transient capture just like the adjacent deleted Manual sections.
pub(in crate::config::presets) fn expire_delete(group: &mut GroupPresets, mode: PresetMode) {
    let session = local_session(group, mode);
    if let Some(live) = session {
        live.deleted = None;
    }
    if is_empty(session) {
        *session = None;
    }
}

impl OpenWindow {
    /// Only a live reservation in the original definition can receive a detached panel.
    /// Editor-built windows have no such address, even if they contain just one panel.
    pub fn return_slot(&self, home: Option<(&PresetId, &PresetTopology)>) -> Option<&PanelSlot> {
        let slot = self.slot.as_ref()?;
        let (preset, dock) = home?;
        (&slot.preset == preset
            && dock.panel_names().contains(&slot.panel)
            && self.window.dock.panel_names().contains(&slot.panel))
        .then_some(slot)
    }

    /// Navigation, title and return metadata can change without rebuilding the dock.
    pub fn same_host(&self, next: &Self) -> bool {
        self.window.id == next.window.id
            && (self.window.dock == next.window.dock
                || self
                    .window
                    .dock
                    .clone()
                    .same_layout(next.window.dock.clone()))
    }
}

impl WindowSession {
    /// A first panel detached under a marked AUTO layout has no shared window definition.
    /// Its own return slot distinguishes that edit from an obsolete rectangle after a rewrite.
    pub fn has_panel_change(&self, id: &PresetId) -> bool {
        self.open
            .iter()
            .chain(self.remembered.get(&id.0).into_iter().flatten())
            .any(|item| {
                item.slot.as_ref().is_some_and(|s| &s.preset == id)
                    && self.homes.contains_key(&item.window.id)
                    && !self.closed.contains_key(&item.window.id)
            })
    }

    /// Only a user close changes the preset. Shutdown and programmatic host retirement never do.
    pub fn close(
        &mut self,
        id: Uuid,
        home: Option<(&PresetId, &PresetTopology)>,
    ) -> Option<PanelSlot> {
        let index = self.open.iter().position(|w| w.window.id == id)?;
        let slot = self.open.remove(index).return_slot(home).cloned();
        self.release_addresses(id, self.claim.as_ref().map(|c| c.preset.clone()));
        self.closed.insert(
            id,
            if slot.is_some() {
                WindowClose::Returned
            } else {
                WindowClose::Closed
            },
        );
        slot
    }

    /// A copied preset may share a window id with its source. Closing it must not forget
    /// the original's local addresses, even if the current selection has obsolete memory.
    fn release_addresses(&mut self, id: Uuid, closing: Option<PresetId>) {
        let retained = self
            .remembered
            .iter()
            .filter(|(preset, _)| closing.as_ref().is_none_or(|p| &p.0 != *preset))
            .flat_map(|(_, hosts)| hosts)
            .chain(&self.open)
            .chain(self.kept_windows.iter().flatten())
            .any(|host| host.window.id == id);
        if !retained {
            self.origins.remove(&id);
            self.homes.remove(&id);
        }
    }

    /// New captures take exactly the open windows. An existing preset also keeps its closed
    /// editor windows. A missing host alone says nothing about a user's intention.
    pub fn capture(
        &self,
        dock: &PresetTopology,
        previous: Option<&WindowsSection>,
    ) -> Option<WindowCapture> {
        if self.incomplete {
            return None;
        }
        let mut result = previous.cloned().unwrap_or_default();
        let mut current: BTreeMap<_, _> =
            self.open.iter().map(|w| (w.window.id, &w.window)).collect();
        result.windows.retain(|w| {
            current.contains_key(&w.id) || self.closed.get(&w.id) != Some(&WindowClose::Returned)
        });
        for window in &mut result.windows {
            if let Some(live) = current.remove(&window.id) {
                window.rect = live.rect;
                window.dock.clone_from(&live.dock);
                window.enabled = true;
            } else if self.closed.get(&window.id) == Some(&WindowClose::Closed) {
                window.enabled = false;
            }
        }
        let mut names = WindowNames::reserved(result.windows.iter());
        for item in &self.open {
            if let Some(window) = current.remove(&item.window.id) {
                result.windows.push(PresetWindow {
                    name: names.live(window.name.as_deref()),
                    ..window.clone()
                });
            }
        }
        let mut dock = dock.clone();
        let captured: BTreeSet<_> = result.panel_names().collect();
        dock.retain_panels(|name| !captured.contains(name));
        Some(WindowCapture {
            dock,
            windows: result,
        })
    }

    /// Compare a committed image with the actual hosts on a switch, restart or interrupted write.
    /// Supply the last accepted relative wishes in actual, never the temporary fitted desktop
    /// bounds. Repeating the plan against its own result is a no-op, even after a partial close.
    pub fn reconcile(&self, actual: &[OpenWindow]) -> WindowActions {
        let mut actions = WindowActions::default();
        let wanted: BTreeMap<_, _> = self.open.iter().map(|w| (w.window.id, w)).collect();
        let mut seen = BTreeSet::new();
        let duplicate: BTreeSet<_> = actual
            .iter()
            .map(|w| w.window.id)
            .filter(|id| !seen.insert(*id))
            .collect();
        let mut retained = BTreeSet::new();
        for host in actual {
            let id = host.window.id;
            if !seen.remove(&id) {
                continue;
            }
            if let Some(next) = wanted
                .get(&id)
                .filter(|next| !duplicate.contains(&id) && host.same_host(next))
            {
                if host.window.rect != next.window.rect {
                    actions.moves.push((id, next.window.rect));
                }
                if host.window.name != next.window.name
                    || host.window.dock != next.window.dock
                    || host.slot != next.slot
                {
                    actions.update.push((*next).clone());
                }
                retained.insert(id);
            } else {
                actions.close.push(id);
            }
        }
        actions.open.extend(
            self.open
                .iter()
                .filter(|w| !retained.contains(&w.window.id))
                .cloned(),
        );
        actions
    }

    /// Keep the first unmanaged desktop through any run of windowed presets. Only the identity
    /// of an adopted window removes it from that desktop, never a matching panel name.
    /// On restart, passing the same selection twice rebuilds a damaged image from its effective
    /// definition. A healthy committed image only needs reconcile against the hosts still alive.
    pub fn switch(
        &self,
        dock: &PresetTopology,
        old: Option<WindowTarget<'_>>,
        new: Option<WindowTarget<'_>>,
    ) -> WindowSwitch {
        if old.is_none() && new.is_none() {
            // No managed definition exists to fill the gap. These are all the recoverable hosts.
            let next = Self {
                incomplete: false,
                ..self.clone()
            };
            return WindowSwitch {
                remember: None,
                next,
                actions: WindowActions::default(),
            };
        }
        let departing = old.filter(|target| target.owner);
        let mut next = Self {
            remembered: self.remembered.clone(),
            deleted: self.deleted.clone(),
            ..Self::default()
        };
        let remember = departing.and_then(|target| {
            if let Some(pending) = next.deleted.as_mut().filter(|d| &d.preset == target.preset) {
                if !self.incomplete {
                    pending.late = Some(WindowHistory::snapshot(self, self.open.clone()));
                }
                return None;
            }
            self.capture(dock, Some(target.windows))
        });
        if let (Some(target), Some(_)) = (departing, &remember) {
            if self.open.is_empty() {
                next.remembered.remove(&target.preset.0);
            } else {
                next.remembered
                    .insert(target.preset.0.clone(), self.open.clone());
            }
        }

        let first =
            self.kept_windows
                .as_deref()
                .unwrap_or(if old.is_none() { &self.open } else { &[] });
        let mut adopted = BTreeSet::new();
        for set in departing
            .map(|target| target.windows)
            .into_iter()
            .chain(remember.as_ref().map(|capture| &capture.windows))
            .chain(
                new.filter(|target| target.owner)
                    .map(|target| target.windows),
            )
        {
            adopted.extend(set.windows.iter().map(|w| w.id));
        }
        let kept: Vec<_> = first
            .iter()
            .filter(|w| !adopted.contains(&w.window.id))
            .cloned()
            .collect();
        next.origins = kept
            .iter()
            .filter_map(|w| {
                let id = w.window.id;
                Some((id, self.origins.get(&id)?.clone()))
            })
            .collect();
        if let Some(target) = new {
            next.claim = Some(WindowOrder {
                preset: target.preset.clone(),
                entered: target.entered,
            });
            if target.owner {
                let repairing = self.incomplete
                    && old.is_some_and(|prior| {
                        prior.owner
                            && prior.preset == target.preset
                            && prior.entered == target.entered
                    });
                if repairing {
                    next.closed.clone_from(&self.closed);
                }
                let previous = next.remembered.get(&target.preset.0).into_iter().flatten();
                let same_preset = old.is_some_and(|prior| prior.preset == target.preset);
                let slots: BTreeMap<_, _> = first
                    .iter()
                    .chain(self.open.iter().filter(|_| same_preset))
                    .chain(previous)
                    .filter_map(|w| Some((w.window.id, w.slot.as_ref()?)))
                    .collect();
                next.open = target
                    .windows
                    .windows
                    .iter()
                    .filter(|w| w.enabled && !next.closed.contains_key(&w.id))
                    .map(|w| {
                        let slot = slots
                            .get(&w.id)
                            .copied()
                            .filter(|s| w.dock.panel_names().contains(&s.panel))
                            .cloned();
                        OpenWindow {
                            window: w.clone(),
                            slot,
                        }
                    })
                    .collect();
                if repairing {
                    next.overlay_survivors(&self.open);
                }
            }
            next.kept_windows = Some(kept);
        } else {
            next.open = kept;
        }
        // A tab lent to one preset can be docked in another. Its address stays with
        // the remembered window, while a parked legacy panel stays only in the first set.
        for item in next.remembered.values().flatten().chain(&next.open) {
            let id = item.window.id;
            if let Some(origin) = self.origins.get(&id).filter(|o| o.chart.is_some()) {
                next.origins.insert(id, origin.clone());
            }
            if let Some(home) = self.homes.get(&id).filter(|_| item.slot.is_some()) {
                next.homes.insert(id, home.clone());
            }
        }
        let actions = next.reconcile(&self.open);
        WindowSwitch {
            remember,
            next,
            actions,
        }
    }

    /// Only fill gaps from the effective preset. A surviving host is newer than its definition
    /// and a fresh detachment may have no corresponding definition record at all.
    fn overlay_survivors(&mut self, survivors: &[OpenWindow]) {
        let mut by_id: BTreeMap<_, _> = survivors.iter().map(|w| (w.window.id, w)).collect();
        let occupied: BTreeSet<_> = survivors
            .iter()
            .flat_map(|w| w.window.dock.panel_names())
            .collect();
        let mut titles = WindowNames::default();
        for item in &mut self.open {
            if let Some(live) = by_id.remove(&item.window.id) {
                item.clone_from(live);
            } else {
                // A detachment can move a panel into a host with a new id before a damaged
                // close record reaches disk. The surviving host owns the only live instance.
                item.window
                    .dock
                    .retain_panels(|name| !occupied.contains(name));
                if item
                    .slot
                    .as_ref()
                    .is_some_and(|slot| occupied.contains(&slot.panel))
                {
                    item.slot = None;
                }
            }
            item.window.name = titles.live(item.window.name.as_deref());
        }
        for live in survivors {
            if by_id.contains_key(&live.window.id) {
                let mut item = live.clone();
                item.window.name = titles.live(item.window.name.as_deref());
                self.open.push(item);
            }
        }
    }
}

/// Only a claim for this mode and preset can own its single physical set. A new selection by
/// the same terminal is a new claim, so an old callback cannot outlive a close and reopen.
pub fn ownership<'a, S>(
    mode: PresetMode,
    preset: &PresetId,
    previous: Option<&WindowClaim<'a, S>>,
    claims: &'a [WindowClaim<'a, S>],
) -> Ownership<'a, S> {
    let owner = claims
        .iter()
        .filter(|c| c.mode == mode && c.preset == preset)
        .min_by_key(|c| (c.entered, c.group));
    let retire = previous
        .filter(|old| {
            old.mode == mode
                && old.preset == preset
                && !owner.is_some_and(|new| new.entered == old.entered && new.group == old.group)
        })
        .map(|old| old.group);
    Ownership { retire, owner }
}

/// Recover good siblings from a damaged journal without admitting duplicate physical hosts.
fn live_hosts(items: &[Value]) -> Vec<OpenWindow> {
    let mut inventory = WindowInventory::default();
    let mut titles = WindowNames::default();
    let mut result = Vec::new();
    for raw in items {
        let mut raw = std::borrow::Cow::Borrowed(raw);
        if raw
            .pointer("/window/name")
            .is_some_and(|name| !name.is_string() && !name.is_null())
        {
            if let Some(window) = raw
                .to_mut()
                .get_mut("window")
                .and_then(Value::as_object_mut)
            {
                window.remove("name");
            }
        }
        if let Ok(mut item) = OpenWindow::deserialize(raw.as_ref()) {
            let w = &item.window;
            if w.enabled
                && raw
                    .pointer("/window/rect")
                    .is_some_and(|rect| super::check_rect(rect, w.rect).is_ok())
                && inventory.admit(w).is_ok()
            {
                if item
                    .slot
                    .as_ref()
                    .is_some_and(|s| !w.dock.panel_names().contains(&s.panel))
                {
                    item.slot = None;
                }
                item.window.name = titles.live(item.window.name.as_deref());
                result.push(item);
                continue;
            }
        }
        log::warn!("ignoring invalid or duplicate live preset window");
    }
    result
}

/// A malformed snapshot must not seal unrelated workspaces or count as an empty kept set.
pub(in crate::config::presets) fn read_live<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<WindowSession>, D::Error> {
    let raw = Value::deserialize(de)?;
    let Some(fields) = raw.as_object() else {
        if !raw.is_null() {
            log::warn!("ignoring invalid live window session");
        }
        return Ok(None);
    };
    let items = fields.get("open").and_then(Value::as_array);
    let open = items.map(|values| live_hosts(values)).unwrap_or_default();
    let mut incomplete = items.is_none_or(|values| values.len() != open.len())
        || fields
            .get("incomplete")
            .is_some_and(|v| v.as_bool() != Some(false));
    let kept_windows = fields
        .get("kept_windows")
        .and_then(Value::as_array)
        .and_then(|items| {
            let kept = live_hosts(items);
            (items.is_empty() || !kept.is_empty()).then_some(kept)
        });
    let claim = fields
        .get("claim")
        .and_then(|v| WindowOrder::deserialize(v).ok());
    let mut remembered = BTreeMap::new();
    if let Some(saved) = fields.get("remembered").and_then(Value::as_object) {
        for (preset, list) in saved {
            if let Some(items) = list.as_array() {
                remembered.insert(preset.clone(), live_hosts(items));
            } else {
                log::warn!("ignoring malformed window return list");
            }
        }
    }
    let mut closed = BTreeMap::new();
    if let Some(value) = fields.get("closed") {
        if let Some(records) = value.as_object() {
            for (id, kind) in records {
                match (Uuid::parse_str(id), WindowClose::deserialize(kind)) {
                    (Ok(id), Ok(kind)) if !open.iter().any(|w| w.window.id == id) => {
                        closed.insert(id, kind);
                    }
                    _ => incomplete = true,
                }
            }
        } else {
            incomplete = true;
        }
    }
    if incomplete {
        log::warn!("incomplete live preset windows, deferring capture until restored");
    }
    let mut origins = BTreeMap::new();
    if let Some(raw) = fields.get("origins").and_then(Value::as_object) {
        for item in kept_windows
            .iter()
            .flatten()
            .chain(&open)
            .chain(remembered.values().flatten())
        {
            let id = item.window.id;
            let Some(value) = raw.get(&id.to_string()) else {
                continue;
            };
            let Ok(origin) = NativeWindow::deserialize(value) else {
                log::warn!("ignoring malformed native window return address");
                continue;
            };
            if origin.chart.is_none()
                && kept_windows
                    .as_ref()
                    .is_some_and(|kept| !kept.iter().any(|w| w.window.id == id))
            {
                continue;
            }
            if origin.rect.w > 0
                && origin.rect.h > 0
                && value
                    .get("rect")
                    .is_some_and(|r| super::check_rect(r, origin.rect).is_ok())
                && origin.chart.as_ref().is_none_or(|address| {
                    address.num > 0
                        && crate::config::presets::ids::kind_of(&address.host)
                            == Some(crate::config::presets::ids::BlockKind::Chart)
                })
            {
                origins.insert(id, origin);
            } else {
                log::warn!("ignoring invalid native window return address");
            }
        }
    }
    let mut homes = BTreeMap::new();
    if let Some(raw) = fields.get("homes").and_then(Value::as_object) {
        for item in open.iter().chain(remembered.values().flatten()) {
            let id = item.window.id;
            let Some(slot) = &item.slot else { continue };
            let Some(value) = raw.get(&id.to_string()) else {
                continue;
            };
            if let Ok(home) = PresetTopology::deserialize(value) {
                if home.panel_names().contains(&slot.panel)
                    && [PresetMode::Manual, PresetMode::Auto]
                        .into_iter()
                        .any(|mode| super::super::validate_topology(&home, mode).is_ok())
                {
                    homes.insert(id, home);
                    continue;
                }
            }
            log::warn!("ignoring invalid panel return layout");
        }
    }
    Ok(Some(WindowSession {
        open,
        kept_windows,
        origins,
        homes,
        claim,
        remembered,
        closed,
        incomplete,
        deleted: None,
    }))
}

#[cfg(test)]
mod tests;
