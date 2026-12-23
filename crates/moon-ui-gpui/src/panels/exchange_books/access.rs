//! What this panel may do with a core: place orders, only show its books, or nothing.

use moon_core::config::WorkspaceMode;
use moon_core::session::CoreId;

use crate::Backend;

/// The order dispatch check stays the only source of the right to trade. The view-only state
/// never reaches it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CoreAccess {
    Trade,
    /// The core works in AUTO, so a MANUAL window shows its book without taking orders.
    View,
    None,
}

impl CoreAccess {
    /// Resolve one core for the window of `group`.
    pub(super) fn of(b: &Backend, group: &str, core: CoreId) -> Self {
        Self::decide(
            b.workspace_action_allows_core(Some(group), core),
            b.workspace_mode(group),
            b.core_belongs_to_group(group, core),
            b.core_displayed_in_group(group, core),
        )
    }

    /// Only the display membership may stand between a view-only core and trading. In AUTO
    /// the window keeps to its own cores.
    pub(super) fn decide(tradable: bool, mode: WorkspaceMode, member: bool, shown: bool) -> Self {
        if tradable {
            Self::Trade
        } else if mode == WorkspaceMode::Classic && member && !shown {
            Self::View
        } else {
            Self::None
        }
    }

    /// Whether the mode keeps a core that it does not show out of this panel. A view-only core
    /// contributes its book, so there the mode hides nothing.
    pub(super) fn hides(self, shown: bool) -> bool {
        !shown && self == Self::None
    }
}
