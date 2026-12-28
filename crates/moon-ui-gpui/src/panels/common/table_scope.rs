//! Resolve a table's picker inside the workspace and distinguish unavailable data from zero.

use std::collections::HashSet;

use gpui::{App, Entity};
use moon_core::config::WorkspaceMode;
use moon_core::config::presets::ids::{BlockKind, kind_of};
use moon_core::config::presets::sections::blocks::TableCores;

use crate::Backend;
use crate::panels::instance::BlockCx;
use crate::persistence::table_persist::TableBinding;
use crate::workspace::{EffectiveCoreScope, RetainedCoreScope, resolve_group_scope};

impl BlockCx {
    /// Resolve the entry inside the workspace boundary, including the AUTO rail.
    pub(crate) fn scope(&self, b: &Backend, retained: RetainedCoreScope<'_>) -> EffectiveCoreScope {
        if self.table(b).is_none() {
            return b.effective_workspace_scope(&self.group, retained);
        }
        self.narrow(
            b,
            b.effective_workspace_scope(&self.group, RetainedCoreScope::All),
        )
    }

    /// An empty intersection still names the rail. A pinned subset names its own core.
    pub(crate) fn header_scope(
        &self,
        b: &Backend,
        scope: EffectiveCoreScope,
    ) -> EffectiveCoreScope {
        if scope.is_workspace_owned()
            && let Some(table) = self.table(b)
        {
            if scope.ids().is_empty() {
                return b.effective_workspace_scope(&self.group, RetainedCoreScope::All);
            }
            if !matches!(table.cores, TableCores::All)
                && let [id] = scope.ids()
            {
                return resolve_group_scope(
                    WorkspaceMode::AutoTrading,
                    Some(*id),
                    scope.ids(),
                    RetainedCoreScope::All,
                )
                .with_membership_counts(scope.membership_shown(), scope.membership_total());
            }
        }
        scope
    }

    /// Intersect in group order without losing AUTO ownership or widening a stale selection.
    pub(crate) fn narrow(&self, b: &Backend, scope: EffectiveCoreScope) -> EffectiveCoreScope {
        let Some(table) = self.table(b) else {
            return scope;
        };
        let active;
        let selected = match &table.cores {
            TableCores::All => return scope,
            TableCores::Active => {
                active = b.active_trade_core(&self.group);
                active.as_slice()
            }
            TableCores::Uids(ids) => ids.as_slice(),
        };
        let ids: Vec<_> = scope
            .ids()
            .iter()
            .copied()
            .filter(|id| selected.contains(id))
            .collect();
        let mode = if scope.is_workspace_owned() {
            WorkspaceMode::AutoTrading
        } else {
            WorkspaceMode::Classic
        };
        let rail = ids.first().copied().filter(|_| scope.is_auto_core());
        resolve_group_scope(mode, rail, &ids, RetainedCoreScope::Explicit(&ids))
            .with_membership_counts(scope.membership_shown(), scope.membership_total())
    }

    /// Update the Classic picker without changing the window's trading selection.
    pub(crate) fn restore_selection(&self, b: &Backend, selection: &mut HashSet<u64>) {
        selection.clear();
        match self.table(b).map(|t| &t.cores) {
            Some(TableCores::Uids(ids)) => selection.extend(ids),
            Some(TableCores::Active) => selection.extend(b.active_trade_core(&self.group)),
            _ => {}
        }
    }

    /// A disconnected source can still have local results, including an empty completed query.
    pub(crate) fn missing(&self, b: &Backend, scope: &EffectiveCoreScope) -> Option<String> {
        let table = self.table(b)?;
        if scope.ids().is_empty() {
            let known = b.config.servers.iter().any(|s| {
                s.group == self.group
                    && match &table.cores {
                        TableCores::Uids(ids) => ids.contains(&s.uid),
                        _ => true,
                    }
            });
            let reason = if !known {
                rust_i18n::t!("tables.no_core")
            } else if b.valid_auto_workspace_core(&self.group).is_some() {
                rust_i18n::t!("tables.outside_scope")
            } else {
                rust_i18n::t!("telegram.mini_core_disconnected")
            };
            return Some(format!("— {reason}"));
        }
        let kind = kind_of(&self.name);
        if kind == Some(BlockKind::Figures) {
            return None;
        }
        let store = b.session.store();
        scope
            .ids()
            .iter()
            .all(|id| {
                store.core(*id).is_none_or(|data| {
                    data.status != moon_core::feed::ConnStatus::Ready
                        && match kind {
                            Some(BlockKind::Orders) => {
                                data.orders_table_rev == 0 && data.orders.is_empty()
                            }
                            Some(BlockKind::Assets) => data.assets_rev == 0,
                            Some(BlockKind::CoreStatus) => data.sys_rev == 0,
                            _ => true,
                        }
                })
            })
            .then(|| format!("— {}", rust_i18n::t!("telegram.mini_core_disconnected")))
    }
}

impl TableBinding {
    /// Persist the complete pick, including an exchange toggled as a unit.
    pub(crate) fn save_selection(
        &self,
        backend: &Entity<Backend>,
        selection: &mut HashSet<u64>,
        cx: &mut App,
    ) {
        if !self.writes_block(backend.read(cx)) {
            return;
        }
        let Some(next) = TableCores::from_selection(selection) else {
            self.restore_selection(backend.read(cx), selection);
            return;
        };
        self.edit_table(backend, cx, |table| table.cores = next);
    }
}
