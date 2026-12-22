//! Core Status scope resolution.

use super::CoreStatusView;
use crate::Backend;
use crate::workspace::scope_marker::ScopeMarker;
use crate::workspace::{EffectiveCoreScope, RetainedCoreScope};
use moon_core::session::CoreId;
use moon_core::session::core_order::{CoreOrder, OrderedCores};

impl CoreStatusView {
    /// Return this panel group's cores in canonical order.
    ///
    /// Unfiltered by workspace-preset membership on purpose — the retained-selection callers
    /// (`toggle_exchange_cores`, `adopt_broadcast_core_filter`) reconcile `sel_cores` against this
    /// list independently of what is currently displayed. The interactive picker uses
    /// [`Self::displayed_scope_cores`] instead.
    pub(in crate::panels) fn scope_cores(&self, b: &Backend) -> OrderedCores {
        CoreOrder::new(&b.config).from_sessions(b.session.sessions(), |s| s.group == self.group)
    }

    /// Return this panel group's cores the active preset actually displays — what the `core_bar`
    /// picker should offer, so it agrees with the rows, which already route through
    /// `effective_workspace_scope`.
    pub(in crate::panels) fn displayed_scope_cores(&self, b: &Backend) -> OrderedCores {
        let preset = b.display_preset(crate::workspace::DisplayOwner::Group(&self.group));
        CoreOrder::new(&b.config).from_sessions(b.session.sessions(), |s| {
            s.group == self.group && b.core_displayed(preset, s.id)
        })
    }

    /// Resolve the effective core scope without overwriting the retained Classic filter.
    ///
    /// Args:
    ///     b: Backend snapshot containing workspace authority and live group membership.
    ///
    /// Returns:
    ///     Effective core scope used by status data and controls.
    pub(in crate::panels) fn effective_scope(&self, b: &Backend) -> EffectiveCoreScope {
        let retained: Vec<CoreId> = self.sel_cores.iter().copied().collect();
        let retained = if retained.is_empty() {
            RetainedCoreScope::All
        } else {
            RetainedCoreScope::Explicit(&retained)
        };
        b.effective_workspace_scope(&self.group, retained)
    }

    /// Build this panel's scope marker for the health strip and empty-state text.
    ///
    /// Args:
    ///     b: Backend snapshot containing workspace authority and live group membership.
    ///
    /// Returns:
    ///     A marker built from the membership boundary's own counts. Unlike Assets, every
    ///     instance here is scoped to a window group, so there is no unscoped variant to return
    ///     `None` for.
    pub(in crate::panels) fn scope_marker(&self, b: &Backend) -> ScopeMarker {
        let scope = self.effective_scope(b);
        ScopeMarker::new(
            b.display_preset(crate::workspace::DisplayOwner::Group(&self.group)),
            scope.membership_shown(),
            scope.membership_total(),
        )
    }

    /// Return canonically ordered core/name pairs in the current effective scope.
    ///
    /// Args:
    ///     b: Backend snapshot containing canonical configured core order.
    ///
    /// Returns:
    ///     Effective core/name pairs for queries and caches.
    pub(in crate::panels) fn query_cores(&self, b: &Backend) -> Vec<(CoreId, String)> {
        let scope = self.effective_scope(b);
        self.scope_cores(b)
            .into_iter()
            .filter(|(core, _)| scope.contains(*core))
            .collect()
    }
}
