//! Chart-tab input signature (`chart_tabs_sig`), a cheap hash of the `Backend` state that can
//! actually change this group's tab strip or stack. `ChartTabs` compares it in its backend observer
//! and skips the expensive pass when nothing changed.

use crate::Backend;

/// Hash Backend inputs that can change one group's chart-tab composition or commands.
///
/// Args:
///     b: Shared runtime state observed by `ChartTabs`.
///     group: Main window group whose relevant inputs are hashed.
///
/// Returns:
///     A cheap deterministic signature for early-return comparisons.
pub(super) fn chart_tabs_sig(b: &Backend, group: &str, host: &str) -> u64 {
    let mut sig = 0u64;
    if b.requested_host(group, false) == Some(host) {
        sig = b.pending_open_main_revision_for_group(group);
    }
    if b.requested_host(group, true) == Some(host) {
        let compare_revision = b.pending_open_compare_revision_for_group(group);
        if compare_revision != 0 {
            sig = sig.wrapping_mul(31).wrapping_add(compare_revision);
        }
    }
    sig = sig
        .wrapping_mul(31)
        .wrapping_add(u64::from(b.config.charts_split_by_core));
    // The Sells-to-zone mode is global and the tool picker is the one part of the UI that shows it
    // wherever the pointer happens to be, so the strip must repaint when it is armed or dropped.
    sig = sig
        .wrapping_mul(31)
        .wrapping_add(u64::from(b.sells_zone_armed()));
    // This revision is global rather than group-addressed because Shift+Esc closes every Main stack.
    sig = sig.wrapping_mul(31).wrapping_add(b.close_all_charts_rev);
    // Global as well: Center chart reaches every chart of every group.
    sig = sig.wrapping_mul(31).wrapping_add(b.center_chart_rev);
    for (g, owner, n, bucket) in &b.chart_repin_request {
        if g == group
            && (owner == host
                || (b.main_host(group) == Some(host)
                    && b.preset_charts
                        .get(group)
                        .and_then(|h| h.named(owner))
                        .is_none()))
        {
            sig = sig
                .wrapping_mul(31)
                .wrapping_add(*n as u64)
                .wrapping_mul(31)
                .wrapping_add(moon_core::util::fnv1a64(format!("{bucket:?}").as_bytes()));
        }
    }
    #[cfg(any(debug_assertions, moon_profile_debug, feature = "debug-tools"))]
    if b.debug_fill_main_chart_group.as_deref() == Some(group) {
        sig = sig
            .wrapping_mul(31)
            .wrapping_add(b.debug_fill_main_chart_rev);
    }
    if let Some(hosts) = b.preset_charts.get(group) {
        sig = sig.wrapping_mul(31).wrapping_add(hosts.revision);
    }
    let store = b.session.store();
    for s in b.session.sessions().iter().filter(|s| s.group == group) {
        // Include the core ID itself, not only `detects_rev`: adding or removing a group core must
        // change the signature so `ChartTabs::ingest` recomposes tabs even before a new core has
        // detects (`detects_rev=0`). The previous composition only affected it indirectly through
        // `*31`, which was fragile.
        sig = sig.wrapping_mul(31).wrapping_add(s.id);
        if let Some(d) = store.core(s.id) {
            sig = sig.wrapping_mul(31).wrapping_add(d.detects_rev);
            // The coin dropdown's ban list draws these rows, and the core's echo of a lift is what
            // removes one. Published only on a real change, so this costs a wake nobody wanted only
            // when a ban was actually placed or lifted.
            sig = sig.wrapping_mul(31).wrapping_add(d.temp_blacklist_rev);
            // And its favourites list, which the dropdown's own tab draws. Through the list's OWN
            // revision, not the whole configuration's: that one bumps for any of hundreds of core
            // settings, and a leverage change on a group core has no business recomposing the tab
            // strip.
            sig = sig.wrapping_mul(31).wrapping_add(d.fav_markets_rev);
        }
    }
    sig
}

/// A command leaving the previous addressee must not change its signature a second time.
impl super::ChartTabs {
    /// Compare only revisions sent to this host, even if a sibling was addressed later.
    pub(super) fn has_chart_command(&self, b: &Backend) -> bool {
        let ours = |group: &Option<String>, host: &str| {
            group.as_deref() == Some(&self.group) && host == self.host
        };
        (b.super_zoom_rev != self.last_super_zoom_rev
            && ours(&b.super_zoom_group, &b.super_zoom_host))
            || (b.switch_charts_rev != self.last_switch_charts_rev
                && ours(&b.switch_charts_group, &b.switch_charts_host))
            || (b.close_active_chart_rev != self.last_close_active_chart_rev
                && ours(&b.close_active_chart_group, &b.close_active_chart_host))
    }
}
