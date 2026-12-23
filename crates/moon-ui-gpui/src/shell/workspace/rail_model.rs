//! Responsive rail geometry, flattened items, and deferred topology guards.

use super::*;
use crate::shell::fleet_model::FleetModelKey;
use crate::workspace::{RosterGrouping, WorkspaceCoreAvailability, WorkspaceRosterSummary};
use moon_core::config::{AppConfig, ServerConfig, WorkspaceMembership};
use moon_core::feed::{ConnFault, CoreStartupStatus};
use moon_core::session::CoreStore;
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::net::IpAddr;

/// The inputs that affect rail membership, grouping, and the flattened headings.
pub(in crate::shell) struct RailInputs<'a> {
    pub(in crate::shell) config: &'a AppConfig,
    pub(in crate::shell) store: &'a CoreStore,
    pub(in crate::shell) venues: &'a HashMap<CoreId, CoreVenue>,
    pub(in crate::shell) group: &'a str,
    pub(in crate::shell) selected: Option<CoreId>,
    pub(in crate::shell) grouping: RosterGrouping,
    pub(in crate::shell) server_names: &'a HashMap<String, String>,
    pub(in crate::shell) availability: &'a dyn Fn(&ServerConfig) -> WorkspaceCoreAvailability,
    pub(in crate::shell) locale: &'a str,
    pub(in crate::shell) logos_ready: bool,
    /// Headings folded in every Auto window (`WindowLayout::auto_workspace_rail_folded`).
    pub(in crate::shell) folded: &'a BTreeSet<String>,
}

/// Live and configured facts used by one rail item and its group headings.
#[derive(PartialEq, Eq)]
struct RailCore<'a> {
    group: Cow<'a, str>,
    membership: WorkspaceMembership,
    availability: WorkspaceCoreAvailability,
    endpoint_override: Option<Cow<'a, str>>,
    endpoint: Option<IpAddr>,
    venue: Option<Cow<'a, CoreVenue>>,
    status: Option<Cow<'a, ConnStatus>>,
    fault: Option<Cow<'a, ConnFault>>,
    startup: Option<CoreStartupStatus>,
}

impl<'a> RailCore<'a> {
    /// Borrow each per-core dependency without building a roster row.
    fn read(inputs: &RailInputs<'a>, server: &'a ServerConfig) -> Self {
        let core = inputs.store.core(server.id);
        let by_server = inputs.grouping.by_server;
        Self {
            group: Cow::Borrowed(&server.group),
            membership: server.workspace_membership,
            availability: (inputs.availability)(server),
            endpoint_override: by_server
                .then_some(Cow::Borrowed(server.endpoint_override.as_str())),
            endpoint: core
                .filter(|_| by_server)
                .and_then(|core| core.endpoint)
                .map(|endpoint| endpoint.address),
            venue: inputs.venues.get(&server.id).map(Cow::Borrowed),
            status: core.map(|core| Cow::Borrowed(&core.status)),
            fault: core.and_then(|core| core.fault.as_ref()).map(Cow::Borrowed),
            startup: core.map(|core| core.startup),
        }
    }

    /// Own only the facts retained across renders.
    fn into_owned(self) -> RailCore<'static> {
        RailCore {
            group: Cow::Owned(self.group.into_owned()),
            membership: self.membership,
            availability: self.availability,
            endpoint_override: self
                .endpoint_override
                .map(|value| Cow::Owned(value.into_owned())),
            endpoint: self.endpoint,
            venue: self.venue.map(|value| Cow::Owned(value.into_owned())),
            status: self.status.map(|value| Cow::Owned(value.into_owned())),
            fault: self.fault.map(|value| Cow::Owned(value.into_owned())),
            startup: self.startup,
        }
    }
}

/// Per-window memo of the inputs and flattened virtual-list data.
#[derive(Default)]
pub(in crate::shell) struct RailMemo(Option<RailCache>);

/// Exact values that produced the cached model, including live membership in original order.
struct RailCache {
    fleet: FleetModelKey,
    cores: Vec<RailCore<'static>>,
    live: Vec<(CoreId, String)>,
    group: String,
    selected: Option<CoreId>,
    grouping: RosterGrouping,
    server_names: HashMap<String, String>,
    locale: String,
    logos_ready: bool,
    folded: BTreeSet<String>,
    model: Rc<RailModel>,
}

/// Virtual items and stable counts, shared across frames while the inputs agree.
pub(in crate::shell) struct RailModel {
    pub(in crate::shell) items: Rc<[RailItem]>,
    pub(in crate::shell) summary: WorkspaceRosterSummary,
}

impl RailMemo {
    /// Check borrowed source facts on every draw and rebuild the rail only on a change.
    pub(in crate::shell) fn resolve<'a>(
        &mut self,
        inputs: &RailInputs<'a>,
        live: impl ExactSizeIterator<Item = (CoreId, &'a str)> + Clone,
        build: impl FnOnce() -> RailModel,
    ) -> Rc<RailModel> {
        let cores = inputs
            .config
            .servers
            .iter()
            .map(|server| RailCore::read(inputs, server));
        if let Some(cache) = &self.0
            && cache.group == inputs.group
            && cache.selected == inputs.selected
            && cache.grouping == inputs.grouping
            && cache.locale == inputs.locale
            && cache.logos_ready == inputs.logos_ready
            && &cache.folded == inputs.folded
            && (!inputs.grouping.by_server || &cache.server_names == inputs.server_names)
            && cache.fleet.matches(inputs.config, inputs.store)
            && cache.live.len() == live.len()
            && cache
                .live
                .iter()
                .zip(live.clone())
                .all(|((id, group), (new_id, new_group))| *id == new_id && group == new_group)
            && cache
                .cores
                .iter()
                .zip(cores.clone())
                .all(|(old, new)| old == &new)
        {
            return cache.model.clone();
        }
        let model = Rc::new(build());
        self.0 = Some(RailCache {
            fleet: FleetModelKey::capture(inputs.config, inputs.store),
            cores: cores.map(RailCore::into_owned).collect(),
            live: live.map(|(id, group)| (id, group.to_owned())).collect(),
            group: inputs.group.to_owned(),
            selected: inputs.selected,
            grouping: inputs.grouping,
            server_names: if inputs.grouping.by_server {
                inputs.server_names.clone()
            } else {
                HashMap::new()
            },
            locale: inputs.locale.to_owned(),
            logos_ready: inputs.logos_ready,
            folded: inputs.folded.clone(),
            model: model.clone(),
        });
        model
    }
}

/// Minimum body width reserved for the active Auto dock tab while the rail is dragged.
const AUTO_DOCK_MIN_WIDTH: f32 = 420.0;

/// Fit one global rail preference into a particular window without changing the preference.
///
/// Args:
///     preferred: Persisted global logical width.
///     chrome_width: Current viewport width in rendered pixels.
///     scale: Current MoonUI scale used to convert between logical and rendered widths.
///
/// Returns:
///     The window-local logical width that preserves the minimum dock content area.
pub(super) fn fitted_auto_rail_width(preferred: f32, chrome_width: f32, scale: f32) -> f32 {
    let max_width = (chrome_width / scale.max(0.01) - AUTO_DOCK_MIN_WIDTH)
        .clamp(AUTO_WORKSPACE_RAIL_WIDTH_MIN, AUTO_WORKSPACE_RAIL_WIDTH_MAX);
    preferred.clamp(AUTO_WORKSPACE_RAIL_WIDTH_MIN, max_width)
}

/// Rendered dock width after the rail beside it changes from one preference to another.
pub(in crate::shell) fn width_beside_rail(
    dock: f32,
    current: f32,
    next: f32,
    chrome_width: f32,
    scale: f32,
) -> f32 {
    let rail = |preferred| fitted_auto_rail_width(preferred, chrome_width, scale) * scale;
    (dock + rail(current) - rail(next)).max(0.)
}

/// Format the bounded Icon-density summary while the full localized status remains in its tooltip.
///
/// Args:
///     configured: Number of configured cores represented by the rail.
///
/// Returns:
///     Decimal configured-core count without the wider ready/problem fractions.
pub(super) fn icon_workspace_summary(configured: usize) -> String {
    configured.to_string()
}

/// One flattened virtual-list item in the all-core rail.
// `Exchange` holds the logo and core list for one heading, shared by visible row renders.
#[derive(Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub(in crate::shell) enum RailItem {
    /// Current group aggregate scope.
    Overview { selected: bool },
    /// Machine heading of the optional server grouping, its name resolved before the virtual row
    /// closure.
    Server {
        /// Element identity, built once at flatten time and free of the address itself.
        id: SharedString,
        /// Custom name, `Server N`, or the unknown-server caption.
        label: SharedString,
        /// The one glyph Icon density draws: the ordinal for a default name, a custom name's first
        /// letter, `?` for the unknown block.
        short: SharedString,
        /// Position of this heading among the headings the roster has, counted as if nothing were
        /// folded — the run cell's stable identity.
        section: usize,
        /// Every core drawn under this machine, which its run cell commands.
        cores: Rc<[CoreId]>,
        /// Whether the block is folded, and what the fold hides.
        fold: HeadingFold,
    },
    /// Venue heading and its logo, both resolved before the virtual row closure.
    Exchange {
        /// Element identity, keyed on the venue (and its server block), never on the caption.
        id: SharedString,
        venue: Option<CoreVenue>,
        logo: Option<Arc<RenderImage>>,
        /// Position of this heading among the headings the roster has, counted as if nothing were
        /// folded — the run cell's stable identity.
        section: usize,
        /// Every core drawn under this heading, which its run cell commands.
        cores: Rc<[CoreId]>,
        /// Drawn one level in, under a server heading.
        nested: bool,
        /// Whether the section is folded, and what the fold hides.
        fold: HeadingFold,
    },
    /// Configured core row and whether its branch stem ends at this leaf.
    Core {
        row: WorkspaceRosterRow,
        is_last_in_section: bool,
        /// The one core this row commands, built once when the rail is flattened — the item builder
        /// runs per visible row on every frame and must not allocate.
        cores: Rc<[CoreId]>,
        /// Drawn one level in, under an exchange heading that is itself under a server heading.
        nested: bool,
    },
}

/// Fold state of one group heading, resolved when the rail is flattened so the per-row item
/// builder only clones it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) struct HeadingFold {
    /// Persisted identity in `WindowLayout::auto_workspace_rail_folded` — see [`server_fold_key`]
    /// and [`exchange_fold_key`].
    pub(in crate::shell) key: SharedString,
    /// Whether the rows under the heading are hidden.
    pub(in crate::shell) folded: bool,
    /// While folded: the worst status the summary's problem count includes among the hidden cores
    /// (`Problem` over `Unavailable`), so the fold never hides the list's only alarm.
    pub(in crate::shell) problem: Option<WorkspaceCoreStatus>,
    /// While folded: whether the selected core is one of the hidden rows, whose highlight would
    /// otherwise vanish from the list.
    pub(in crate::shell) selected: bool,
}

impl HeadingFold {
    /// Resolve one heading's fold from the shared folded set and the rows it would hide.
    ///
    /// Args:
    ///     key: The heading's persisted identity.
    ///     folded: Every folded identity.
    ///     rows: Every core row under the heading, nested sections included.
    ///
    /// Returns:
    ///     The fold, its two marks filled only while it is folded.
    fn resolve<'r>(
        key: String,
        folded: &BTreeSet<String>,
        rows: impl Iterator<Item = &'r WorkspaceRosterRow>,
    ) -> Self {
        let is_folded = folded.contains(&key);
        let mut fold = Self {
            key: SharedString::from(key),
            folded: is_folded,
            problem: None,
            selected: false,
        };
        if is_folded {
            for row in rows {
                fold.selected |= row.selected;
                fold.problem = match (fold.problem, row.status) {
                    (_, WorkspaceCoreStatus::Problem) => Some(WorkspaceCoreStatus::Problem),
                    (None, WorkspaceCoreStatus::Unavailable) => {
                        Some(WorkspaceCoreStatus::Unavailable)
                    }
                    (worst, _) => worst,
                };
            }
        }
        fold
    }
}

/// Persisted fold identity of a machine heading.
///
/// The address, never the `Server N` ordinal the element ids use: the ordinal follows how many
/// machines have reported so far and would move a fold onto a different machine, while the address
/// is what `core_server_names` already keys this machine by. Element ids stay address-free because
/// they surface in the published UI atlas; this key lives only in the local `layout.toml`.
///
/// Args:
///     server: The machine the block stands for.
///
/// Returns:
///     `server/<address>` or `server/unknown`.
pub(super) fn server_fold_key(server: RosterServer) -> String {
    match server {
        RosterServer::Address(address) => format!("server/{address}"),
        RosterServer::Unknown => "server/unknown".to_string(),
    }
}

/// Persisted fold identity of an exchange heading.
///
/// Keyed on the venue identity (code and DEX discriminator), never the caption or the heading's
/// position, so a renamed caption or a reordered roster cannot move the fold. Nested under its
/// machine's key, so the same exchange folded on one machine stays open on another.
///
/// Args:
///     server: The machine block holding the section, `None` with server grouping off.
///     venue: The section's venue, `None` for the "exchange not identified" section.
///
/// Returns:
///     `exchange/<code>-<dex>` or `exchange/unknown`, prefixed by the server key when nested.
pub(super) fn exchange_fold_key(server: Option<RosterServer>, venue: Option<&CoreVenue>) -> String {
    let venue = match venue {
        Some(venue) => format!("exchange/{}-{}", venue.id.code, venue.id.dex),
        None => "exchange/unknown".to_string(),
    };
    match server {
        Some(server) => format!("{}/{venue}", server_fold_key(server)),
        None => venue,
    }
}

/// The machine a core runs on, as the rail's server grouping keys it.
///
/// The address its feed reported wins: that is the one Core Status groups and names by. Until one
/// is known — the core is off, or a reconnect just cleared it (`CoreData::begin_connection_attempt`
/// drops the endpoint on every new attempt) — the address the core's own configuration names is
/// used instead, so a reconnecting core keeps its place rather than flickering into the unknown
/// block. That fallback never resolves a name, so a host name stays unknown until the feed reports;
/// a key naming no address falls back to localhost, the address the feed itself dials then.
///
/// Args:
///     server: The core's configuration.
///     core: Its live store entry, if any.
///
/// Returns:
///     The machine's address, or `None` when neither the feed nor the configuration names an IP.
pub(super) fn core_machine(
    server: &moon_core::config::ServerConfig,
    core: Option<&moon_core::session::store::CoreData>,
) -> Option<std::net::IpAddr> {
    if let Some(endpoint) = core.and_then(|core| core.endpoint) {
        return Some(endpoint.address);
    }
    let endpoint = moon_core::config::parse_endpoint_override(&server.endpoint_override).ok()?;
    let target = moon_core::config::target_from_key(server.key.expose(), endpoint.as_ref())?;
    match target.host {
        moon_core::config::CoreHost::Ip(ip) => Some(ip),
        moon_core::config::CoreHost::Name(_) => None,
    }
}

/// Flatten grouped roster blocks into virtual-list items, after the Overview row.
///
/// Args:
///     items: Destination, already holding the Overview row.
///     servers: Grouped roster blocks in display order.
///     server_label: Resolves a machine heading's caption and its Icon-density glyph.
///     server_id: Resolves a machine's identity fragment for element ids (`"unknown"` or an
///         ordinal), never its address.
///     logo: Resolves an exchange heading's logo, `None` while logos are still loading.
///     folded: Persisted identities of the folded headings, shared by every Auto window.
///
/// Returns:
///     Nothing; one `Server` item leads each server block when server grouping is on, one
///     `Exchange` item leads each exchange section when exchange grouping is on, and every heading
///     takes the next run-cell position in drawing order. A folded heading stays and the rows under
///     it are left out — a folded server drops its exchange headings too; run-cell positions are
///     counted as if nothing were folded, so a fold never hands one heading's press state to
///     another.
pub(super) fn append_roster_items(
    items: &mut Vec<RailItem>,
    servers: Vec<WorkspaceRosterServer>,
    server_label: impl Fn(RosterServer) -> (SharedString, SharedString),
    server_id: impl Fn(RosterServer) -> String,
    logo: impl Fn(Option<&CoreVenue>) -> Option<Arc<RenderImage>>,
    folded: &BTreeSet<String>,
) {
    let mut section = 0;
    for block in servers {
        let block_id = block.server.map(&server_id);
        if let Some(server) = block.server {
            let rows = || {
                block
                    .sections
                    .iter()
                    .flat_map(|section| section.rows.iter())
            };
            let cores: Rc<[CoreId]> = rows().map(|row| row.core).collect();
            let fold = HeadingFold::resolve(server_fold_key(server), folded, rows());
            let (label, short) = server_label(server);
            let block_folded = fold.folded;
            items.push(RailItem::Server {
                id: SharedString::from(format!(
                    "workspace-server-{}",
                    block_id.as_deref().unwrap_or_default()
                )),
                label,
                short,
                section,
                cores,
                fold,
            });
            section += 1;
            if block_folded {
                // Keep numbering the headings this fold hides, so the ones after it keep theirs.
                section += block
                    .sections
                    .iter()
                    .filter(|section| matches!(section.heading, RosterSectionHeading::Exchange(_)))
                    .count();
                continue;
            }
        }
        for roster_section in block.sections {
            let nested_core = match roster_section.heading {
                RosterSectionHeading::None => false,
                RosterSectionHeading::Exchange(venue) => {
                    // Unchanged from before server grouping existed when there is no server block,
                    // so a heading keeps its hover state and its atlas identity across the upgrade.
                    let venue_key = match venue.as_ref() {
                        Some(venue) => format!("{}-{}", venue.id.code, venue.id.dex),
                        None => "unknown".to_string(),
                    };
                    let id = match block_id.as_deref() {
                        Some(server) => format!("workspace-exchange-s{server}-{venue_key}"),
                        None => format!("workspace-exchange-{venue_key}"),
                    };
                    let cores: Rc<[CoreId]> =
                        roster_section.rows.iter().map(|row| row.core).collect();
                    let fold = HeadingFold::resolve(
                        exchange_fold_key(block.server, venue.as_ref()),
                        folded,
                        roster_section.rows.iter(),
                    );
                    let section_folded = fold.folded;
                    items.push(RailItem::Exchange {
                        id: SharedString::from(id),
                        logo: logo(venue.as_ref()),
                        venue,
                        section,
                        cores,
                        nested: block.server.is_some(),
                        fold,
                    });
                    section += 1;
                    if section_folded {
                        continue;
                    }
                    block.server.is_some()
                }
            };
            append_core_section_items(items, roster_section.rows, nested_core);
        }
    }
}

/// What every rail line needs to draw its run cell, resolved once per rail render.
#[derive(Clone, Copy)]
pub(super) struct RailRun {
    /// Slots every line of the rail reserves at the current density.
    pub(super) slots: RunSlots,
    /// Whether a group heading — exchange or server — also fills them for all its cores.
    pub(super) exchange_controls: bool,
}

/// Density-specific horizontal budget for one indented core leaf.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct CoreRailMetrics {
    pub(super) horizontal_padding: f32,
    pub(super) gap: f32,
    pub(super) connector_width: f32,
    pub(super) connector_elbow_width: f32,
    pub(super) dot_size: f32,
}

/// Return the horizontal geometry for a core leaf at one responsive rail density.
///
/// Args:
///     density: Current Full, Compact, or Icon rail rung.
///
/// Returns:
///     Padding, gap, connector, elbow, and status-dot sizes in logical pixels.
pub(super) fn core_rail_metrics(density: WorkspaceRailDensity) -> CoreRailMetrics {
    match density {
        WorkspaceRailDensity::Icon => CoreRailMetrics {
            horizontal_padding: 4.0,
            gap: 3.0,
            connector_width: 8.0,
            connector_elbow_width: 6.0,
            dot_size: 6.0,
        },
        WorkspaceRailDensity::Full | WorkspaceRailDensity::Compact => CoreRailMetrics {
            horizontal_padding: 9.0,
            gap: 7.0,
            connector_width: 13.0,
            connector_elbow_width: 9.0,
            dot_size: 7.0,
        },
    }
}

/// Append one section's cores while marking exactly its final core as the branch endpoint.
///
/// Args:
///     items: Flattened rail destination.
///     rows: Ordered configured cores belonging to one heading.
///     nested: Whether the rows sit one level in, under a nested exchange heading.
///
/// Returns:
///     Nothing; rows retain their order and only the last receives the terminal shape.
pub(super) fn append_core_section_items(
    items: &mut Vec<RailItem>,
    rows: Vec<WorkspaceRosterRow>,
    nested: bool,
) {
    let last_index = rows.len().checked_sub(1);
    items.extend(rows.into_iter().enumerate().map(|(index, row)| {
        let cores = Rc::from([row.core]);
        RailItem::Core {
            row,
            is_last_in_section: Some(index) == last_index,
            cores,
            nested,
        }
    }));
}

/// State capable of releasing a generation-scoped Auto topology guard.
pub(super) trait DeferredAutoTopologyGuard {
    /// Clear the guard only when no newer topology application superseded this callback.
    ///
    /// Args:
    ///     generation: Generation captured when the deferred callback was scheduled.
    fn release_auto_topology_guard(&mut self, generation: u64);
}

/// Defer a weak entity guard release until queued dock-event effects have been delivered.
///
/// Args:
///     entity: Weak owner so a closed window is never retained by the callback.
///     generation: Topology application generation to release.
///     cx: Entity context used to enqueue the callback after current effects.
///
/// Returns:
///     Nothing; a newer generation or dropped entity turns the callback into a no-op.
pub(super) fn defer_auto_topology_guard_release<T>(
    entity: WeakEntity<T>,
    generation: u64,
    cx: &mut Context<T>,
) where
    T: DeferredAutoTopologyGuard + 'static,
{
    cx.defer(move |app| {
        let _ = entity.update(app, |state, _| {
            state.release_auto_topology_guard(generation);
        });
    });
}

impl DeferredAutoTopologyGuard for Shell {
    fn release_auto_topology_guard(&mut self, generation: u64) {
        if self.auto_topology_guard_generation == generation {
            self.applying_auto_topology = false;
        }
    }
}

#[cfg(test)]
mod tests;
