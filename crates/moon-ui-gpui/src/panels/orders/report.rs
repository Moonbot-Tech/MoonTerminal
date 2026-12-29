//! The table publishes matching rows and all rejection reasons together.
//! A later report can discard finished tasks without evaluating the masks again.
use super::*;
use moon_core::problem_report::input::{self, Filter, PanelFacts, TableFacts, TableRow};

/// A window never owns a panel through this index. Closed panels expire independently.
#[derive(Default)]
struct Visible(Vec<Registration>);
impl Global for Visible {}

/// Several splits can be active dock tabs. Only one was last used in this window.
struct Registration {
    host: WindowId,
    panel: WeakEntity<OrdersPanel>,
    selected: std::cell::Cell<bool>,
}

/// Remember the host without causing a hidden panel to poll its feed.
pub(super) fn register(window: &Window, cx: &mut Context<OrdersPanel>) {
    let weak = cx.weak_entity();
    let index = cx.default_global::<Visible>();
    index.0.retain(|r| r.panel.upgrade().is_some());
    index.0.push(Registration {
        host: window.window_handle().window_id(),
        panel: weak,
        selected: Default::default(),
    });
}

/// Record interaction without notifying a view or changing its focus or trading target.
pub(super) fn select(window: &Window, cx: &Context<OrdersPanel>) {
    let Some(index) = cx.try_global::<Visible>() else {
        return;
    };
    for r in &index.0 {
        if r.host == window.window_handle().window_id() {
            r.selected.set(r.panel.entity_id() == cx.entity_id());
        }
    }
}

/// Both modes count execution kinds after the other predicates.
pub(super) fn kind_allows(kind: OrderKind, row: &OrderRow) -> bool {
    match kind {
        OrderKind::All => true,
        OrderKind::Real => !row.emulator,
        OrderKind::Emu => row.emulator,
    }
}

/// The masks stay in the panel. Only presence and rejection counts leave it.
pub(super) struct Filters<'a> {
    ids: &'a [CoreId],
    current: Option<(CoreId, &'a str)>,
    coin: &'a str,
    strategy: &'a StrategyQuery,
    origin: OrderOrigin,
}

impl<'a> Filters<'a> {
    /// Resolve the target once for this table revision.
    pub(super) fn new(
        panel: &'a OrdersPanel,
        scope: &'a EffectiveCoreScope,
        view: &OrdersViewState,
        current: Option<(CoreId, &'a str)>,
    ) -> Self {
        Self {
            ids: scope.ids(),
            current: current.filter(|_| view.only_current_market),
            coin: &panel.coin_query,
            strategy: &panel.strategy_query,
            origin: view.origin,
        }
    }

    /// Keep a missing chart distinct from an explicitly empty core scope.
    pub(super) fn rejections<'b>(
        &'b self,
        id: CoreId,
        row: &'b OrderRow,
    ) -> impl Iterator<Item = Filter> + 'b {
        [
            Filter::Cores,
            Filter::CurrentMarket,
            Filter::Coin,
            Filter::Strategy,
            Filter::Source(source(self.origin)),
        ]
        .into_iter()
        .filter(move |f| match f {
            Filter::Cores => !self.ids.contains(&id),
            Filter::CurrentMarket => self
                .current
                .is_some_and(|(core, market)| core != id || market != row.market),
            Filter::Coin => !coin_filter::matches_coin(&row.coin, self.coin),
            Filter::Strategy => !strategy_mask::matches_strategy_mask(row, self.strategy),
            Filter::Source(_) => {
                self.origin != OrderOrigin::All
                    && !self
                        .origin
                        .admits(origin::is_manual_order(row.strat_id, &row.strat))
            }
            Filter::Kind(_) | Filter::Group => false,
        })
    }

    /// Evaluate predicates once at publication. The existing final kind pass still owns display.
    pub(super) fn admit(
        &self,
        id: CoreId,
        row: &OrderRow,
        kind: OrderKind,
        hidden: &mut Hidden,
    ) -> bool {
        hidden.record(id, row, kind, self.rejections(id, row))
    }
}

/// Retain identities only, never masks or private row contents.
#[derive(Default)]
pub(super) struct Hidden(HashMap<CoreId, Rejected>);

/// One row can account for several independent filter explanations.
#[derive(Default)]
struct Rejected {
    tasks: Vec<u64>,
    filters: Vec<(Filter, Vec<u64>)>,
}

impl Hidden {
    /// An excluded core has no cached publication. Count all live predicates without
    /// comparing the rows to a publication or counting group exclusion twice.
    fn outside(
        id: CoreId,
        rows: Option<&[OrderRow]>,
        reason: Filter,
        filters: &Filters<'_>,
        kind: OrderKind,
        facts: &mut PanelFacts,
    ) {
        let Some(rows) = rows else {
            facts.table.rows.push(TableRow {
                uid: id,
                shown: Some(0),
                ..Default::default()
            });
            return;
        };
        let mut hidden = Self::default();
        for row in rows.iter().filter(|r| !r.job_is_done) {
            let other = filters.rejections(id, row).filter(|f| *f != Filter::Cores);
            hidden.record(id, row, kind, std::iter::once(reason).chain(other));
        }
        hidden.compare(id, &[], None, facts);
    }

    /// Return the original pre-kind decision and count each hidden task exactly once.
    fn record(
        &mut self,
        id: CoreId,
        row: &OrderRow,
        kind: OrderKind,
        reasons: impl Iterator<Item = Filter>,
    ) -> bool {
        let mut reasons = reasons.peekable();
        let admit = reasons.peek().is_none();
        let mode = (!kind_allows(kind, row)).then_some(Filter::Kind(public_kind(kind)));
        if !row.job_is_done && (!admit || mode.is_some()) {
            let item = self.0.entry(id).or_default();
            item.tasks.push(row.uid);
            for reason in reasons.chain(mode) {
                if let Some((_, ids)) = item.filters.iter_mut().find(|(f, _)| *f == reason) {
                    ids.push(row.uid);
                } else {
                    item.filters.push((reason, vec![row.uid]));
                }
            }
        }
        admit
    }

    /// Compare ids, not just totals. Unconfirmed stores cannot contradict a cached publication.
    fn compare(
        &self,
        id: CoreId,
        shown: &[u64],
        store: Option<&[OrderRow]>,
        facts: &mut PanelFacts,
    ) {
        let finished: HashSet<_> = store
            .into_iter()
            .flatten()
            .filter(|r| r.job_is_done)
            .map(|r| r.uid)
            .collect();
        let rejected = self.0.get(&id);
        let mut row = TableRow {
            uid: id,
            shown: Some(shown.iter().filter(|uid| !finished.contains(*uid)).count()),
            hidden: Some(rejected.map_or(0, |h| {
                h.tasks
                    .iter()
                    .filter(|uid| !finished.contains(*uid))
                    .count()
            })),
            ..Default::default()
        };
        if let Some(hidden) = rejected {
            let start = facts.filters.len();
            for (reason, ids) in &hidden.filters {
                let count = ids.iter().filter(|uid| !finished.contains(*uid)).count();
                if count != 0 {
                    facts.filters.push((id, *reason, count));
                }
            }
            if let [(_, reason, _)] = &facts.filters[start..] {
                row.hidden_by = Some(*reason);
            }
        }
        if let Some(store) = store {
            let mut cached: HashSet<_> = shown
                .iter()
                .copied()
                .chain(rejected.into_iter().flat_map(|h| h.tasks.iter().copied()))
                .collect();
            cached.retain(|uid| !finished.contains(uid));
            for live in store.iter().filter(|r| !r.job_is_done) {
                if !cached.remove(&live.uid) {
                    row.only_store.push(live.uid);
                }
            }
            row.only_panel.extend(cached);
            row.only_panel.sort_unstable();
        }
        facts.table.rows.push(row);
    }
}

/// Preserve execution type independently of origin.
fn public_kind(kind: OrderKind) -> input::OrderKind {
    match kind {
        OrderKind::All => input::OrderKind::All,
        OrderKind::Real => input::OrderKind::Real,
        OrderKind::Emu => input::OrderKind::Emulated,
    }
}

/// A manual strategy still counts as manual.
fn source(origin: OrderOrigin) -> input::OrderSource {
    match origin {
        OrderOrigin::All => input::OrderSource::All,
        OrderOrigin::Auto => input::OrderSource::Auto,
        OrderOrigin::Manual => input::OrderSource::Manual,
    }
}

impl OrdersPanel {
    /// Resolve the menu and the counts in dock order, independent of registration order.
    pub(super) fn report_copy(&self, cx: &App) -> Option<usize> {
        crate::panels::instance::twin_label::copy_number(&self.group, &self.block.name, cx)
    }

    /// Prefer the row's table over the last used split, within the originating window only.
    pub(crate) fn report(
        backend: &Backend,
        windows: &[WindowId],
        pressed: Option<(WindowId, usize)>,
        press_window: Option<WindowId>,
        cx: &App,
    ) -> Option<Vec<PanelFacts>> {
        let index = cx.try_global::<Visible>()?;
        let mut panels = Vec::new();
        for id in windows {
            let start = panels.len();
            for registration in index.0.iter().filter(|r| r.host == *id) {
                let Some(entity) = registration.panel.upgrade() else {
                    continue;
                };
                let panel = entity.read(cx);
                if !panel.gate.is_active() || !std::ptr::eq(panel.backend.read(cx), backend) {
                    continue;
                }
                let detached = backend
                    .detached_panel_windows
                    .values()
                    .any(|w| w.window_id() == *id);
                let scope = panel.effective_scope(backend);
                let view = &panel.view;

                let mut facts = PanelFacts {
                    table: TableFacts {
                        in_press_window: press_window.map(|window| window == *id),
                        copy: panel.report_copy(cx),
                        detached: Some(detached),
                        all_cores: Some(
                            matches!(
                                scope.label(),
                                crate::workspace::EffectiveScopeLabel::All
                                    | crate::workspace::EffectiveScopeLabel::Overview
                            ) && scope.membership_shown() == scope.membership_total()
                                && scope.ids().len() == scope.membership_shown(),
                        ),
                        own_group: Some(!panel.group.is_empty()),
                        kind: Some(public_kind(view.kind)),
                        coin_mask: Some(!panel.coin_query.is_empty()),
                        strategy_mask: Some(!panel.strategy_mask.is_empty()),
                        source: Some(source(view.origin)),
                        current_market: Some(view.only_current_market),
                        rows: Vec::new(),
                    },
                    filters: Vec::new(),
                };
                let mut shown = HashMap::<CoreId, Vec<u64>>::new();
                for entry in panel.cached_entries.iter() {
                    shown.entry(entry.core).or_default().push(entry.row.uid);
                }
                let store = backend.session.store();
                let filters = Filters::new(panel, &scope, view, panel.current_market(backend));
                for s in &backend.config.servers {
                    let rows = store
                        .core(s.id)
                        .filter(|d| d.orders_confirmed)
                        .map(|d| d.orders.as_slice());
                    if !scope.ids().contains(&s.id) {
                        let reason = if s.group == panel.group {
                            Filter::Cores
                        } else {
                            Filter::Group
                        };
                        Hidden::outside(s.id, rows, reason, &filters, view.kind, &mut facts);
                        continue;
                    }
                    panel.cached_hidden.compare(
                        s.id,
                        shown.get(&s.id).map_or(&[], Vec::as_slice),
                        rows,
                        &mut facts,
                    );
                }
                let chosen = match pressed {
                    Some((host, n)) if host == *id => facts.table.copy == Some(n),
                    _ => registration.selected.get(),
                };
                panels.push((chosen, facts));
            }
            panels[start..].sort_by_key(|(chosen, p)| (!chosen, p.table.copy));
        }
        (!panels.is_empty()).then(|| panels.into_iter().map(|(_, p)| p).collect())
    }
}

#[cfg(test)]
mod tests;
