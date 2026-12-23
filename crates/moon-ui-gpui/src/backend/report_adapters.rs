//! Warning display settings and report valuation adapters.

use crate::Backend;
use gpui::{App, Context, Entity};
use moon_core::config::ServerConfig;
use moon_core::db::valuation::ValuationMode;
use moon_core::db::{CoreNames, CoreNamesExt};
use moon_core::session::CoreId;
use moon_core::session::core_order::CoreOrder;
use moon_core::session::core_order::OrderedCores;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// Offset epoch and configured server identities that determine the measured axis.
type AxisKey = (u64, u64);

/// Hash precisely the configured mapping from live core ids to durable report identities.
fn axis_servers_key(servers: impl Iterator<Item = (CoreId, u64)>) -> u64 {
    let mut key = std::collections::hash_map::DefaultHasher::new();
    for server in servers {
        server.hash(&mut key);
    }
    key.finish()
}

/// Return the shared axis only when both its display zone and source inputs match.
fn axis_cache_lookup(
    entries: &[(jiff::tz::TimeZone, AxisKey, Arc<moon_core::db::ReportAxis>)],
    zone: &jiff::tz::TimeZone,
    key: AxisKey,
) -> Option<Arc<moon_core::db::ReportAxis>> {
    entries.iter().find_map(|(cached_zone, cached_key, axis)| {
        (cached_zone == zone && *cached_key == key).then(|| axis.clone())
    })
}

/// Put the configured names into a `(uid, name)` list read from the report database.
///
/// The database keeps the name a core had at its newest trade, so the list is stale from a rename
/// until the next one. A core that is not configured keeps the stored name.
///
/// Args:
///     names: Names configured now.
///     cores: The list, renamed in place.
pub(crate) fn apply_core_names(names: &CoreNames, cores: &mut [(u64, String)]) {
    for (uid, name) in cores {
        let shown = names.resolve(*uid, name).to_string();
        *name = shown;
    }
}

/// Wake what shows a core's name without polling the config, when saved rows renamed a core.
///
/// The report surfaces compare the names on the report revision, which nothing else would move: a
/// rename commits no rows. The native titles are written once and again only on request.
///
/// Args:
///     before: The saved rows before the change.
///     after: The rows in force now.
///     reports: The report-derived consumers' wake channel.
///     cx: Application context.
pub(super) fn publish_core_names(
    before: &[ServerConfig],
    after: &[ServerConfig],
    reports: &Entity<crate::ReportRevision>,
    cx: &mut App,
) {
    if CoreNames::from_servers(before) == CoreNames::from_servers(after) {
        return;
    }
    reports.update(cx, |_, cx| cx.notify());
    crate::window::titles::rewrite(cx);
}

impl Backend {
    /// The core-warning axis toggles (CPU / memory / connectivity / ping).
    pub(crate) fn warn_axes(&self) -> moon_core::config::layout::WarnAxesCfg {
        self.layout.warn_axes
    }

    /// Store the core-warning axis toggles from the Core Status gear popup and mark layout dirty.
    ///
    /// The engine reads these at the next tick, so a disabled axis stops opening episodes at once;
    /// the read paths also filter its persisted history out, so it also disappears from the charts.
    pub(crate) fn set_warn_axes(&mut self, axes: moon_core::config::layout::WarnAxesCfg) {
        if self.layout.warn_axes != axes {
            self.layout.warn_axes = axes;
            self.layout_dirty = true;
            // A toggle shifts which episodes charts should draw without opening/closing one, so push
            // the revision forward to invalidate the cached marks on every chart.
            self.warn.bump_rev();
        }
    }

    /// The group's active trading core as a SURFACE may address it: `None` in Auto Overview.
    ///
    /// [`Self::active_trade_core`] falls through to the group's FIRST core in Overview, where the
    /// header draws no per-core cluster at all — an address the user never chose and no popup,
    /// settings page or bulk command may write to. Every surface that resolves a core for a write
    /// asks this rather than the bare method, so the gate is one line rather than a copy at some
    /// of the call sites.
    pub(crate) fn scoped_trade_core(&self, group: &str) -> Option<CoreId> {
        if self.is_auto_overview_scope(group) {
            None
        } else {
            self.active_trade_core(group)
        }
    }

    /// Return the group's cores in canonical order for the header selector.
    pub(crate) fn group_cores(&self, group: &str) -> OrderedCores {
        CoreOrder::new(&self.config).from_sessions(self.session.sessions(), |s| s.group == group)
    }

    /// Which conversion every quote-money surface currently applies.
    ///
    /// One application-wide setting rather than one per panel: the many simultaneous Report hosts —
    /// a docked tab per group window, a detached window per group, the scoped standalone window,
    /// and Analytics — must not present the same period under two conversions. It also makes the
    /// worker's demand signal exact: one setting, one flag, no reference counting to leak.
    ///
    /// Returns:
    ///     The saved valuation mode.
    pub(crate) fn valuation_mode(&self) -> ValuationMode {
        self.config.report_valuation_mode
    }

    /// Current name of every configured core ([`moon_core::db::CoreNames::from_servers`]).
    pub(crate) fn report_core_names(&self) -> moon_core::db::CoreNames {
        moon_core::db::CoreNames::from_servers(&self.config.servers)
    }

    /// The time axis every replicated report timestamp is DISPLAYED on.
    ///
    /// Built from the retained per-core snapshots rather than by reading `reports.sqlite`, because
    /// this is called while rendering: a database read per frame would put a file-system round trip
    /// inside the paint path, and the numbers it would return are already in memory — the writer
    /// publishes `FeedMsg::TimeOffset` only AFTER its transaction commits, so a core whose snapshot
    /// carries an offset is a core whose segment is already durable.
    ///
    /// This axis carries ONE segment per core, the one in force. The read paths load the full
    /// segment history from the table inside their own pinned snapshot; they need it because they
    /// convert instants across all of history, while a panel only ever renders what is current.
    /// The two therefore agree on exactly the thing they share, which is the CURRENT offset.
    ///
    /// A core with no measurement contributes no segment, so it converts as the identity -- the
    /// same answer the uncorrected terminal gave, which is the only assumption that cannot make an
    /// honest UTC core worse.
    ///
    /// # Known limitation: ONE segment, so no offset HISTORY
    ///
    /// The durable table keeps an append-only segment list and picks the segment covering each
    /// row's own instant. This axis carries only the CURRENT segment per core, because it is built
    /// from the retained live snapshot rather than from SQLite -- and `ReportAxis` extends its
    /// earliest segment backward without bound, so every historical row is corrected by the offset
    /// in force TODAY.
    ///
    /// For a core whose offset never moves -- which is every fixed-offset fleet, and every case
    /// the reported bug was about -- that is exactly correct. It goes wrong only once a core's
    /// offset actually CHANGES, i.e. across a DST transition or a machine that moved zone: rows
    /// from before the change then render one delta out, and the Report's period bounds shift with
    /// them, so the grid and the filter stay consistent with each other while both sit an hour off
    /// for the older half of the year. The error is bounded by the offset delta and never
    /// compounds.
    ///
    /// Fixing it means publishing the DURABLE axis as a backend-level artifact refreshed off the
    /// database thread, since this function is called from render paths and must not read SQLite.
    /// That is a deliberate follow-up, not an oversight.
    ///
    /// Args:
    ///     zone: The user's selected display zone.
    ///
    /// Returns:
    ///     The axis to render and to build period bounds on.
    pub(crate) fn report_axis(&self, zone: &jiff::tz::TimeZone) -> moon_core::db::ReportAxis {
        (*self.report_axis_arc(zone)).clone()
    }

    /// Hash the configured identity mapping; names and unrelated settings do not affect the axis.
    fn report_axis_key(&self) -> AxisKey {
        (
            self.session.store().time_offset_epoch(),
            axis_servers_key(
                self.config
                    .servers
                    .iter()
                    .map(|server| (server.id, server.uid)),
            ),
        )
    }

    /// Return a cheap invalidation token for the measured axis in this display zone.
    pub(crate) fn report_axis_rev(&self, zone: &jiff::tz::TimeZone) -> u64 {
        let mut revision = std::collections::hash_map::DefaultHasher::new();
        // A zone is identified by its IANA id; `TimeZone` itself has no `Hash`.
        (self.report_axis_key(), zone.iana_name()).hash(&mut revision);
        revision.finish()
    }

    /// Share one measured axis per zone until an offset or configured identity changes.
    pub(crate) fn report_axis_arc(
        &self,
        zone: &jiff::tz::TimeZone,
    ) -> Arc<moon_core::db::ReportAxis> {
        let key = self.report_axis_key();
        if let Some(axis) = axis_cache_lookup(&self.report_axes.borrow(), zone, key) {
            return axis;
        }
        let store = self.session.store();
        let measured = self
            .config
            .servers
            .iter()
            .filter_map(|server| {
                let core = store.core(server.id)?;
                let offset_secs = core.time_offset.offset_secs?;
                Some((
                    server.uid,
                    vec![moon_core::db::OffsetSegment {
                        from_utc: core.time_offset.observed_at_utc.div_euclid(1_000),
                        offset_secs,
                    }],
                ))
            })
            .collect();
        let axis = Arc::new(moon_core::db::ReportAxis::from_measured(
            measured,
            zone.clone(),
        ));
        let mut entries = self.report_axes.borrow_mut();
        entries.retain(|(cached_zone, _, _)| cached_zone != zone);
        entries.push((zone.clone(), key, axis.clone()));
        axis
    }

    /// Activate the valuation mode a Settings save just committed.
    ///
    /// The value itself is already in `config`, written by the save. Two things do not follow from
    /// that on their own:
    ///
    /// * the worker only fetches current rates while the mode demands them, so this activation
    ///   point sets the demand flag rather than leaving it to each view;
    /// * every open surface reads the mode without polling it. They observe the report revision,
    ///   which nothing else would move here — a mode switch changes no rows, so neither generation
    ///   advances. Without this wake they would keep rendering the previous mode's numbers under
    ///   the new mode's label until some unrelated data change happened along.
    ///
    /// Args:
    ///     cx: Backend context used to publish the revision the other surfaces observe.
    pub(crate) fn apply_valuation_mode(&mut self, cx: &mut Context<Self>) {
        if let Some(valuation) = &self.valuation {
            valuation.set_current_wanted(self.valuation_mode() == ValuationMode::Current);
        }
        self.report_revision.update(cx, |_, cx| cx.notify());
    }
}

#[cfg(test)]
mod tests;
