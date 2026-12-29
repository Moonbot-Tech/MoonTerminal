//! [ReportPanel] filters, controlled row selection, row actions, column toggles, and export.

use super::keys::ReportKey;
use super::selection::ReportRowKey;
use super::state::{ReportPreferenceWrite, schedule_report_preference};
use super::*;
use crate::controls::coin_menu::{
    CoinMenuCtx, ReportRowMenu, copy_ticker,
    multi::{
        MultiFacts, MultiReportActions, ReportSelectionAction, capped_trade_rows, copy_tickers,
        distinct_tickers, multi_count, open_multi_coin_menu,
    },
    open_chart_target, with_hint,
};
use crate::trade_window::open_record::RecordTarget;

/// A local legacy id is never a replication id. Both clocks belong to the filter of this publication.
fn published_details(
    cols: &[String],
    values: &[Value],
    core: u64,
    key: Option<ReportRowKey>,
    axis: &moon_core::db::ReportAxis,
) -> crate::controls::coin_menu::ReportDetails {
    use crate::controls::coin_menu::ReportDetails;
    let number = |name: &str| {
        let value = values.get(cols.iter().position(|col| col == name)?)?;
        match value {
            Value::Text(text) => text.trim().parse::<i64>().ok(),
            other => as_i64(other),
        }
    };
    let open = number("buydate").filter(|s| *s > 0);
    let close = number("closedate").filter(|s| *s > 0);
    let offset_secs = close.or(open).and_then(|s| axis.offset_secs(core, s));
    let stamp = |secs: i64| {
        let offset = axis.offset_secs(core, secs).unwrap_or_default();
        secs.checked_sub(i64::from(offset))?.checked_mul(1000)
    };
    ReportDetails {
        copy: None,
        newrecid: match key {
            Some(ReportRowKey::Replicated { rec_id, .. }) => Some(rec_id),
            _ => None,
        },
        report_uid: number("reportuid").filter(|n| *n != 0),
        task: number("taskid").filter(|n| *n != 0),
        short: match number("isshort") {
            Some(0) => Some(false),
            Some(1) => Some(true),
            _ => None,
        },
        opened: open.and_then(stamp),
        closed: close.and_then(stamp),
        offset_secs,
    }
}

/// Refuse the entire selection before queueing any core if one replica is still catching up.
fn selection_sync_error(
    targets: &std::collections::HashMap<u64, Vec<i64>>,
    epochs: &std::collections::HashMap<u64, i32>,
) -> Option<&'static str> {
    targets
        .keys()
        .any(|id| epochs.get(id).copied().unwrap_or_default() == 0)
        .then_some("report.selection.syncing")
}

/// Route a right-click either to the clicked row or to the current multi-selection.
#[derive(Debug, Eq, PartialEq)]
enum RowMenuKind {
    Single,
    Multi,
}

/// Preserve a multi-selection only when the click lands on one of its members.
fn row_menu_kind(selection: &ReportSelection, key: ReportRowKey) -> RowMenuKind {
    if selection.len() > 1 && selection.contains(Some(key)) {
        RowMenuKind::Multi
    } else {
        RowMenuKind::Single
    }
}

/// Select the right-clicked row, or clear the selection when a legacy row has no stable key.
fn select_context_row(selection: &mut ReportSelection, key: Option<ReportRowKey>) {
    match key {
        Some(key) => selection.select_only(Some(key)),
        None => selection.clear(),
    }
}

/// Workspace authority captured while an export destination picker is open.
#[derive(Clone, Debug, Eq, PartialEq)]
struct ReportExportScopeIdentity {
    /// This group's semantic scope, or `None` for an explicit standalone Report.
    workspace_scope: Option<EffectiveCoreScope>,
    /// Deterministic effective core ids represented by the export request.
    core_ids: Vec<CoreId>,
}

/// Return whether a post-picker export still belongs to its originating scope.
///
/// Args:
///     requested: Scope captured before opening the native path picker.
///     current: Scope rebuilt from the live panel and Backend after the picker returns.
///
/// Returns:
///     `true` only when this group's scope and effective core membership still match.
fn report_export_scope_is_current(
    requested: &ReportExportScopeIdentity,
    current: &ReportExportScopeIdentity,
) -> bool {
    requested == current
}

impl ReportPanel {
    /// Verify that another workspace event preserves this panel's selection and export authority.
    pub(crate) fn firetest_foreign_workspace(
        panel: Entity<Self>,
        cx: &mut App,
        done: impl FnOnce(Result<(), String>) + 'static,
    ) {
        let key = selection::ReportRowKey::Replicated {
            core_uid: 0,
            rec_id: 123,
        };
        let (before, scope, revision) = panel.update(cx, |panel, cx| {
            panel.selection.select_all(&[Some(key)]);
            (
                panel.query_seq,
                panel.export_scope_identity(cx),
                panel.backend.read(cx).workspace_revision(),
            )
        });
        revision.update(cx, |revision, cx| revision.advance(cx));
        cx.defer(move |cx| {
            let panel = panel.read(cx);
            let result = if panel.query_seq == before
                && panel.selection.contains(Some(key))
                && report_export_scope_is_current(&scope, &panel.export_scope_identity(cx))
            {
                Ok(())
            } else {
                Err("unrelated workspace event reset Report selection, query or export".into())
            };
            done(result);
        });
    }

    /// Toggle a core in the retained Classic or standalone multi-selection.
    ///
    /// `None` is the All toggle and clears the explicit selection back to the empty-means-all
    /// state. `Some(uid)` toggles one core. Group Auto mode owns the effective scope and leaves this
    /// retained selection unchanged.
    ///
    /// Args:
    ///     uid: Core to toggle, or `None` for the All row.
    ///     cx: Panel context used to request a filtered database query.
    ///
    /// Returns:
    ///     Nothing; Classic or standalone mode schedules a requery, while group Auto is a no-op.
    pub(super) fn toggle_core(&mut self, uid: Option<u64>, cx: &mut Context<Self>) {
        if let Some(universe) = self.overview_universe(self.backend.read(cx)) {
            // Start from what the combo shows, so a stale persisted set never survives a click.
            self.overview_cores =
                super::overview_narrow::shown_selection(&universe, &self.overview_cores);
            if crate::controls::toggle_core_selection(&mut self.overview_cores, uid) {
                self.after_overview_narrowing_change(cx);
            }
            return;
        }
        if self
            .workspace_scope(self.backend.read(cx))
            .is_some_and(|scope| scope.is_workspace_owned())
        {
            return;
        }
        if !crate::controls::toggle_core_selection(&mut self.sel_cores, uid) {
            return;
        }
        self.block
            .save_selection(&self.backend, &mut self.sel_cores, cx);
        self.reconcile_strategy_core(cx);
        self.request_requery(cx);
    }

    /// Toggle one exchange section in the retained Classic or standalone core filter.
    ///
    /// Empty means All before the click, so the first exchange selection becomes explicit. A
    /// fully selected exchange is removed without changing selections from other exchanges.
    /// Database cores that disappeared after rendering are ignored. Auto Overview edits its
    /// Report-only narrowing instead; a selected Auto core leaves the
    /// retained selection unchanged.
    ///
    /// Args:
    ///     exchange_cores: Core ids captured from one rendered exchange section.
    ///     cx: Panel context used to request a filtered database query.
    ///
    /// Returns:
    ///     Nothing; a retained-scope change schedules one requery, while stale-only and group Auto
    ///     calls are no-ops.
    pub(super) fn toggle_exchange_cores(
        &mut self,
        exchange_cores: Vec<u64>,
        cx: &mut Context<Self>,
    ) {
        let overview = self.overview_universe(self.backend.read(cx));
        if overview.is_none()
            && self
                .workspace_scope(self.backend.read(cx))
                .is_some_and(|scope| scope.is_workspace_owned())
        {
            return;
        }
        let narrowing = overview.is_some();
        // Auto Overview edits its Report-only narrowing over the Overview's own cores, starting
        // from what the combo shows so a stale persisted set never survives a click.
        let (selected, available) = match overview {
            Some(universe) => {
                self.overview_cores =
                    super::overview_narrow::shown_selection(&universe, &self.overview_cores);
                (&mut self.overview_cores, universe.into_iter().collect())
            }
            None => (
                &mut self.sel_cores,
                self.cores.iter().map(|(core, _)| *core).collect(),
            ),
        };
        if crate::controls::toggle_exchange_cores(selected, &available, exchange_cores) {
            if narrowing {
                self.persist_filters(None, cx);
            } else {
                self.block
                    .save_selection(&self.backend, &mut self.sel_cores, cx);
                self.reconcile_strategy_core(cx);
            }
            self.request_requery(cx);
        }
    }

    /// Persist a changed Auto Overview narrowing and requery the Report under it.
    ///
    /// Args:
    ///     cx: Panel context used to persist and requery.
    fn after_overview_narrowing_change(&mut self, cx: &mut Context<Self>) {
        self.persist_filters(None, cx);
        self.request_requery(cx);
    }

    /// Handle a Core-cell click under standalone, Classic, or Auto authority.
    ///
    /// Standalone and Classic group Reports set the retained filter to the clicked core, or clear
    /// it when that core is already the sole selection. Group Auto ignores this shortcut because
    /// only the Shell rail owns selection.
    ///
    /// Args:
    ///     uid: Core identity from the clicked report row.
    ///     cx: Panel context used to request the replacement query.
    ///
    /// Returns:
    ///     Nothing; only a retained-filter change requests a local requery.
    pub(super) fn filter_to_core(&mut self, uid: u64, cx: &mut Context<Self>) {
        if self
            .workspace_scope(self.backend.read(cx))
            .is_some_and(|scope| scope.is_workspace_owned())
        {
            return;
        }
        self.sel_cores = crate::controls::next_core_filter(&self.sel_cores, &[uid], false);
        self.block
            .save_selection(&self.backend, &mut self.sel_cores, cx);
        self.reconcile_strategy_core(cx);
        self.request_requery(cx);
    }

    /// Replace the retained filter with the one the Profit Monitor broadcast.
    ///
    /// A STANDALONE Report never adopts. That window is opened already seeded with an exact core
    /// and strategy, and `reconcile_strategy_core` would drop the pinned strategy
    /// with no way back — the same reason every other revision observer here excludes it.
    ///
    /// For a group Report, `apply_core_broadcast` owns the release / ignore / intersect rule. The
    /// retained set is written even under Auto, where it is dormant; only the requery is skipped.
    ///
    /// Args:
    ///     cx: Panel context used to request the replacement query.
    ///
    /// Returns:
    ///     Nothing; standalone, a broadcast about other groups, and an unchanged selection all
    ///     requery nothing.
    pub(super) fn adopt_broadcast_core_filter(&mut self, cx: &mut Context<Self>) {
        if self.block.entry(self.backend.read(cx)).is_some() {
            return;
        }
        let broadcast = self.backend.read(cx).core_filter().clone();
        // Nothing published and nothing retained: leave before resolving any core list.
        if broadcast.is_empty() && self.sel_cores.is_empty() {
            return;
        }
        // An absent workspace scope IS the standalone window, the same authority every other
        // revision observer here reads. Resolved before the write: `is_workspace_owned` depends on
        // the group's mode, not on the retained set.
        let Some(scope) = self.workspace_scope(self.backend.read(cx)) else {
            return;
        };
        // Both universes, because neither alone is complete: `self.cores` comes from the report
        // database and is still EMPTY until the first metadata batch lands — a Report created while
        // a filter is on air would otherwise never join it — while the live group holds cores that
        // have traded nothing yet and so appear in no report row.
        let backend = self.backend.read(cx);
        let available: Vec<CoreId> = self
            .cores
            .iter()
            .map(|(core, _)| *core)
            .chain(
                backend
                    .group_cores(&self.group)
                    .into_iter()
                    .map(|(core, _)| core),
            )
            .filter(|core| backend.core_displayed_in_group(&self.group, *core))
            .collect();
        if !crate::controls::apply_core_broadcast(&mut self.sel_cores, &broadcast, available) {
            return;
        }
        if scope.is_workspace_owned() {
            return;
        }
        self.reconcile_strategy_core(cx);
        self.request_requery(cx);
    }

    /// Apply the exact set emitted by the grouped multi-strategy combobox.
    ///
    /// Strategy selection stays independent of the core selector. Exact keys already carry their
    /// core identity, while rewriting `sel_cores` here would shrink the available strategy scope
    /// after the first checkbox and prevent adding a strategy from another core.
    ///
    /// Args:
    ///     choices: Exact strategy values after one checkbox or core-group toggle.
    ///     cx: Panel context used to request the replacement query.
    ///
    /// Returns:
    ///     Nothing; unchanged selections are ignored. The emitting combobox already owns the
    ///     matching widget-state mutation.
    pub(super) fn set_strategy_choices(
        &mut self,
        choices: &[ReportStrategyChoice],
        cx: &mut Context<Self>,
    ) {
        let selected_strategies = exact_strategy_selection(choices);
        if self.selected_strategies == selected_strategies {
            return;
        }
        self.selected_strategies = selected_strategies;
        self.sync_standalone_window_title(cx);
        self.request_requery(cx);
    }

    /// Remove every exact strategy whose core is excluded by an explicit core selection.
    ///
    /// Args:
    ///     cx: Panel context used to synchronize the retained selector.
    ///
    /// Returns:
    ///     Nothing; an implicit All selection remains implicit All. Removing the final exact key
    ///     returns to All, matching the shared core selector's empty-selection convention.
    pub(super) fn reconcile_strategy_core(&mut self, cx: &mut Context<Self>) {
        let became_empty = if let Some(strategies) = &mut self.selected_strategies {
            if !self.sel_cores.is_empty() {
                strategies.retain(|strategy| self.sel_cores.contains(&strategy.core_uid));
            }
            strategies.is_empty()
        } else {
            false
        };
        if became_empty {
            self.selected_strategies = None;
        }
        self.sync_standalone_window_title(cx);
        self.queue_strategy_select_sync(false, cx);
    }

    /// Toggle all contextually available runtime columns.
    ///
    /// Keeping one available column prevents the table from becoming entirely empty. Columns
    /// hidden only by the current display lens retain their raw saved preference.
    ///
    /// Args:
    ///     cx: Panel context used to resolve workspace scope, persist, and repaint.
    ///
    /// Returns:
    ///     Nothing; an empty runtime schema leaves the saved set untouched.
    pub(super) fn toggle_all_columns(&mut self, cx: &mut Context<Self>) {
        let hide_core_name = self.hide_core_name_column(self.backend.read(cx));
        let visible = columns::toggled_all_columns(&self.cols, &self.visible, hide_core_name);
        if visible == self.visible {
            return;
        }
        self.visible = visible;
        self.persist_visible(cx);
        cx.notify();
    }

    /// Store this host context's six toolbar filters.
    ///
    /// Replaces one complete map entry per mutation because the six values form one filter set. The
    /// replacement still merges one value deliberately: unless this call represents an explicit
    /// period-menu pick, it carries the already-stored period forward. A strategy- or coin-scoped panel
    /// writes nothing — see [`ReportPanel::scoped`].
    ///
    /// The period is the ONE member that is not read off the live panel. `self.period` also shows
    /// the implicit "all" that typing a manual date produces, which is not a preset anybody chose
    /// and must not replace the stored one — so every caller but the period menu passes `None` and
    /// the stored value is carried through untouched.
    ///
    /// Args:
    ///     picked_period: The preset the user just chose from the menu, or `None` to keep whatever
    ///         is already stored.
    ///     cx: Panel context used to reach the backend layout.
    ///
    /// Returns:
    ///     Nothing; the marked layout is flushed by the shared debounced and quit save path.
    pub(super) fn persist_filters(
        &mut self,
        picked_period: Option<Period>,
        cx: &mut Context<Self>,
    ) {
        if self.scoped {
            return;
        }
        let id = filters_ctx_id(self.detached);
        let period_bucket =
            period_bucket_for_scope(self.workspace_scope(self.backend.read(cx)).as_ref());
        let prefs = {
            let backend = self.backend.read(cx);
            next_prefs_for_period_pick(
                self.block_filters(backend, &id).as_ref(),
                period_bucket,
                picked_period,
                &super::state::ReportFilterSet {
                    side: self.side,
                    kind: self.kind,
                    deleted_only: self.deleted_only,
                    show_open: self.show_open,
                    period_basis: self.period_basis,
                    period: self.period,
                    strategy_name_mask: self.strategy_name_mask.clone(),
                    enabled_strategies_only: self.enabled_strategies_only,
                },
            )
        };
        let mut prefs = prefs;
        let mut overview_cores: Vec<u64> = self.overview_cores.iter().copied().collect();
        overview_cores.sort_unstable();
        prefs.overview_cores = Some(overview_cores);
        if self.block.writes_block(self.backend.read(cx)) {
            self.save_block_filters(prefs, cx);
            return;
        }
        if self.autopilot {
            // A change to another filter must not copy the Auto switch into Manual.
            prefs.show_open =
                crate::persistence::table_persist::report_filters(self.backend.read(cx), &id)
                    .and_then(|stored| stored.show_open);
        }
        crate::persistence::table_persist::set_report_filters(&self.backend, &id, prefs, cx);
    }

    /// Select a direction filter, persist the changed set, and request fresh rows.
    ///
    /// Args:
    ///     s: Direction selected from the toolbar menu.
    ///     cx: Panel context used to persist and requery.
    ///
    /// Returns:
    ///     Nothing; selecting the current direction is a no-op.
    pub(super) fn set_side(&mut self, s: SideFilter, cx: &mut Context<Self>) {
        if self.side != s {
            self.side = s;
            self.persist_filters(None, cx);
            self.request_requery(cx);
        }
    }

    /// Record an explicit period-menu pick and apply a changed preset to the query.
    ///
    /// Persistence precedes the value guard because an explicit pick may match the implicit
    /// `Period::All` shown after a manual date while still replacing an older stored preset.
    ///
    /// Args:
    ///     p: Period preset explicitly selected from the toolbar menu.
    ///     cx: Panel context used to persist and requery.
    ///
    /// Returns:
    ///     Nothing; an unchanged displayed period is stored without issuing another query.
    pub(super) fn set_period(&mut self, p: Period, cx: &mut Context<Self>) {
        // Stored OUTSIDE the changed-value guard, because a menu pick that changes nothing on
        // screen can still change what is stored: the visible preset may be the implicit "all" a
        // typed date produced, in which case this click is the user replacing an older stored pick
        // with one that merely happens to match what is already displayed.
        self.persist_filters(Some(p), cx);
        if self.period != p {
            self.period = p;
            self.request_requery(cx);
        }
    }

    /// Close the coin-match popup without changing the typed report filter.
    ///
    /// Unlike chart tabs, dismissing this popup leaves its text intact.
    pub(super) fn close_coin_popup(&mut self, cx: &mut Context<Self>) {
        if self.coin_popup_open {
            self.coin_popup_open = false;
            // The next open starts from the defaults; only the TEXT survives a dismissal here.
            self.coin_expanded.clear();
            cx.notify();
        }
    }

    /// Records an explicit expansion override so the shared size-based defaults need no seeding.
    pub(super) fn toggle_coin_expanded(
        &mut self,
        key: crate::controls::coin_search::CoinGroupKey,
        cx: &mut Context<Self>,
    ) {
        if !self.coin_expanded.remove(&key) {
            self.coin_expanded.insert(key);
        }
        cx.notify();
    }

    /// Select an order-kind filter, persist the changed set, and request fresh rows.
    ///
    /// Args:
    ///     k: Order kind selected from the toolbar menu.
    ///     cx: Panel context used to persist and requery.
    ///
    /// Returns:
    ///     Nothing; selecting the current kind is a no-op.
    pub(super) fn set_kind(&mut self, k: ReportKind, cx: &mut Context<Self>) {
        if self.kind != k {
            self.kind = k;
            self.persist_filters(None, cx);
            self.request_requery(cx);
        }
    }
    /// Show or hide the full-width comment pane and remember the choice.
    ///
    /// Args:
    ///     cx: Panel context used to persist the flag and repaint.
    ///
    /// Returns:
    ///     Nothing. This is a display toggle: it changes no filter and triggers no query.
    pub(super) fn toggle_comment_pane(&mut self, cx: &mut Context<Self>) {
        self.show_comment = !self.show_comment;
        self.preference_revisions.comment = self.preference_revisions.comment.wrapping_add(1);
        let detached = self.detached;
        let show_comment = self.show_comment;
        if self
            .block
            .edit_settings(&self.backend, Some(&self.sel_cores), cx, |settings| {
                if let moon_core::config::presets::sections::blocks::BlockSettings::Report(report) =
                    settings
                {
                    report.show_comment = Some(show_comment);
                }
            })
        {
            cx.notify();
            return;
        }
        self.legacy_comment = show_comment;
        schedule_report_preference(
            cx,
            ReportPreferenceWrite::Comment {
                detached,
                visible: show_comment,
            },
        );
        cx.notify();
    }

    /// Toggle between active and deleted-only report rows.
    ///
    /// Args:
    ///     on: Whether the next query should show only soft-deleted trades.
    ///     cx: Panel context used to clear stale selection and request the query.
    ///
    /// Returns:
    ///     Nothing. Selection is cleared before the totals-row commands can flip to the opposite one.
    pub(super) fn set_deleted_only(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.deleted_only != on {
            self.deleted_only = on;
            self.selection.clear();
            self.persist_filters(None, cx);
            self.request_requery(cx);
        }
    }

    /// Keep only trades of strategies whose checkbox is on on the core today, or every trade.
    ///
    /// Rows, totals and the saved file follow it together because they share ONE
    /// [`ReportFilter`] — see [`ReportPanel::filter`] — so the export needs no switch of its own.
    /// The selection is kept: rows the filter drops leave it through `retain_visible` when the
    /// next result publishes, exactly as for any other narrowing filter.
    ///
    /// Args:
    ///     on: Whether the next query keeps only enabled strategies' trades.
    ///     cx: Panel context used to persist and request the query.
    ///
    /// Returns:
    ///     Nothing; re-selecting the current value is a no-op.
    pub(super) fn set_enabled_strategies_only(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.enabled_strategies_only != on {
            self.enabled_strategies_only = on;
            self.persist_filters(None, cx);
            self.request_requery(cx);
        }
    }

    /// Include or exclude still-running positions in the rows, the totals, and the export.
    ///
    /// One switch reaches all three because they share ONE `ReportFilter` — see
    /// [`ReportPanel::filter`] — so a footer that totals trades the table is not showing is not
    /// merely avoided here but unrepresentable. `scoped` still wins over this value; the
    /// precedence lives in [`super::row_scope_for`].
    ///
    /// Unlike [`Self::set_deleted_only`] this does NOT clear the selection. That one clears
    /// because the totals-row command flips between Delete and Restore and would otherwise act on
    /// rows from the opposite universe; nothing analogous exists on the lifecycle axis, and
    /// `retain_visible` already drops the vanished open rows when the next result publishes.
    /// Clearing here would discard a user's selection of CLOSED rows for nothing.
    ///
    /// Args:
    ///     on: Whether the next query includes still-running positions.
    ///     cx: Panel context used to persist and request the query.
    ///
    /// Returns:
    ///     Nothing; re-selecting the current value is a no-op.
    pub(super) fn set_show_open(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.show_open != on {
            self.show_open = on;
            if self.autopilot && !self.block.writes_block(self.backend.read(cx)) {
                self.backend.update(cx, |b, app| {
                    b.layout
                        .report_filters
                        .entry(AUTOPILOT_FILTERS.into())
                        .or_default()
                        .show_open = Some(on);
                    b.layout_dirty = true;
                    b.report_revision.update(app, |_, cx| cx.notify());
                });
            } else {
                self.persist_filters(None, cx);
            }
            self.request_requery(cx);
        }
    }

    /// Switch which timestamp the period bounds apply to, persist it, and request fresh rows.
    ///
    /// Args:
    ///     basis: Close or open date.
    ///     cx: Panel context used to persist and request the query.
    ///
    /// Returns:
    ///     Nothing; re-selecting the current value is a no-op.
    pub(super) fn set_period_basis(&mut self, basis: db::PeriodBasis, cx: &mut Context<Self>) {
        if self.period_basis != basis {
            self.period_basis = basis;
            self.persist_filters(None, cx);
            self.request_requery(cx);
        }
    }

    /// Apply one table-row click to the controlled Report selection.
    ///
    /// Args:
    ///     row: Current visible row index.
    ///     modifiers: Native modifier snapshot from the owning window.
    ///     cx: Panel context used to repaint the selection and its totals-row commands.
    ///
    /// Returns:
    ///     Nothing. Shift takes precedence over Ctrl/Command, and a plain click on the row that is
    ///     already the whole selection clears it — see [`ReportSelection::click`]. The release of a
    ///     double-click already resolved at its second press is ignored: it names whatever row slid
    ///     under the pointer, not the one the user double-clicked (#1598).
    pub(super) fn select_report_row(
        &mut self,
        row: usize,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self.data.data() else {
            return;
        };
        let key = data.row_keys.get(row).copied().flatten();
        if !self.double_click.row_clicked(key) {
            return;
        }
        self.selection
            .click(key, &data.row_keys, modifiers.shift, modifiers.secondary());
        cx.notify();
    }

    /// Feed one mouse press inside the panel to the double-click tracker, and open the trade when
    /// the press completes a double-click.
    ///
    /// Runs in the capture phase on the panel root, so it sees the press before the table or the
    /// comment pane does — including the second press that lands on the pane the first press just
    /// opened, which the table never hears about. Opening at the second PRESS is the moment the
    /// platform itself calls a double-click.
    ///
    /// Args:
    ///     event: The press, with the platform's click count.
    ///     cx: Panel context used to repaint the selection and open the trade window.
    pub(super) fn on_report_press(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(key) = self
            .double_click
            .press(event.button, event.click_count, event.modifiers)
        else {
            return;
        };
        // Resolved by identity, not by index: a query republished between the two presses can
        // reorder the rows. A row that is gone opens nothing rather than whatever took its index.
        let Some(row) = self.data.data().and_then(|data| {
            data.row_keys
                .iter()
                .position(|row_key| *row_key == Some(key))
        }) else {
            return;
        };
        self.selection.select_only(Some(key));
        cx.notify();
        self.open_trade_detail(row, cx);
    }

    /// Keep the double-clicked row selected.
    ///
    /// The table calls the row-select handler on both clicks of a double-click, so the second one
    /// hits the "click the sole selected row to deselect it" path and would leave a double-click
    /// with nothing selected. This runs after it, from the table's own double-click callback, and
    /// only for an unmodified double-click — the caller filters Shift and Ctrl out.
    ///
    /// Args:
    ///     row: Current visible row index.
    ///     cx: Panel context used to repaint the selection and its totals-row commands.
    pub(super) fn keep_report_row_selected(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(data) = self.data.data() else {
            return;
        };
        self.selection
            .select_only(data.row_keys.get(row).copied().flatten());
        cx.notify();
    }

    /// Select every stable row in the current filtered and sorted Report table.
    ///
    /// Args:
    ///     cx: Panel context used to read the event-time result and repaint the totals-row commands.
    ///
    /// Returns:
    ///     Nothing. The current table is capped by the report query's top-500 contract.
    pub(super) fn select_all_report_rows(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.data.data() else {
            return;
        };
        self.selection.select_all(&data.row_keys);
        cx.notify();
    }

    /// Clear the controlled Report row selection.
    ///
    /// Args:
    ///     cx: Panel context used to repaint the panel.
    ///
    /// Returns:
    ///     Nothing after the selection and Shift anchor have been cleared.
    pub(super) fn clear_report_selection(&mut self, cx: &mut Context<Self>) {
        self.selection.clear();
        cx.notify();
    }

    /// Write a whole value into the coin field as one programmatic substitution and requery.
    ///
    /// The mirror is updated before the input, so the `Change` event the input emits finds it
    /// already matching and neither reopens the match popup nor requests a second query. A
    /// coin-scoped window retitles here, because that event will not reach the subscription's
    /// own retitle.
    ///
    /// Args:
    ///     text: The complete new field value, such as `"PAID "` for an exact ticker.
    ///     window: Window hosting the input.
    ///     cx: Panel context.
    ///
    /// Returns:
    ///     Nothing; the period, strategies, cores and side are left exactly as they were.
    pub(super) fn set_coin_filter_text(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_coin_filter(text, None, window, cx);
    }

    /// Set an exact ticker set while keeping the current Report's other filters.
    fn set_exact_coin_filter(
        &mut self,
        coins: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_coin_filter(coins.join(", "), Some(coins), window, cx);
    }

    /// Apply a single field substitution and update the common database filter before requerying.
    fn apply_coin_filter(
        &mut self,
        text: String,
        exact_coins: Option<Vec<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.exact_coins = exact_coins;
        self.coin_query = text.clone();
        self.coin_popup_open = false;
        self.coin.update(cx, |input, input_cx| {
            input.set_value(text, window, input_cx)
        });
        self.sync_standalone_window_title(cx);
        self.request_requery(cx);
    }

    /// Build the row menu's "filter this report to the coin" entry, or `None` for a blank coin.
    ///
    /// MoonBot's «Фильтр PAID»: it narrows the report the user clicked in, keeping its period and
    /// strategies, through the same exact-ticker text a pick from the field's match list writes.
    /// The coin is the column as printed, so a row whose market no longer resolves still filters.
    ///
    /// Args:
    ///     coin: The row's coin column text.
    ///     cx: Panel context whose entity the entry updates.
    ///
    /// Returns:
    ///     The menu entry, placed by the shared menu among its coin actions.
    fn coin_filter_item(
        &self,
        coin: &str,
        hint: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<MoonMenuItem> {
        let coin = coin.trim();
        if coin.is_empty() {
            return None;
        }
        let text = super::exact_coin_field_text(coin);
        let view = cx.entity();
        Some(with_hint(
            MoonMenuItem::with_key(
                "rep-row-coin-filter",
                t!("coin_menu.coin_filter", coin = coin).to_string(),
            )
            .on_click(move |_, window, app| {
                window.close_context_menu(app);
                let text = text.clone();
                view.update(app, |this, cx| this.set_coin_filter_text(text, window, cx));
            }),
            hint,
        ))
    }

    /// Choose the row or selection menu before resolving any action targets.
    pub(super) fn open_row_menu(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self
            .data
            .data()
            .and_then(|data| data.row_keys.get(row))
            .copied()
        else {
            return;
        };
        if key.is_some_and(|key| row_menu_kind(&self.selection, key) == RowMenuKind::Multi) {
            self.open_selected_rows_menu(window, cx);
        } else {
            select_context_row(&mut self.selection, key);
            cx.notify();
            self.open_single_row_menu(row, window, cx);
        }
    }

    /// Build single-row actions against the current snapshot and capture stable click targets.
    fn open_single_row_menu(&self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let keys = self.report_keys(cx);
        let backend = self.backend.clone();
        let trade_log = self.trade_log_request(row, cx).map(|request| {
            let item = MoonMenuItem::with_key(
                "rep-row-trade-log",
                t!("report.trade_log.open").to_string(),
            )
            .on_click(move |_, window, app| {
                window.close_context_menu(app);
                trade_log::open_trade_log(request.clone(), backend.clone(), window, app);
            });
            with_hint(item, keys.hint(ReportKey::TradeLog))
        });
        // The DISCOVERABLE path to the trade window: a double-click is invisible, and it is also
        // the only place a "why not" can be shown at all, since a double-click has nowhere to put
        // one.
        let detail_view = cx.entity();
        // Resolved HERE, not in the callback. A Report refresh republishes the rows while the menu
        // is open, so a retained row INDEX would let the action land on a different trade; the
        // resolved target is carried instead, exactly as the trade-log entry above carries its
        // request.
        let trade_window = match self.trade_detail_target(row, cx) {
            Some(target) => {
                let item = MoonMenuItem::with_key(
                    "rep-row-trade-window",
                    super::trade_detail::menu_label(),
                )
                .on_click(move |_, window, app| {
                    window.close_context_menu(app);
                    let target = target.clone();
                    detail_view.update(app, |this, cx| this.open_trade_detail_target(target, cx));
                });
                with_hint(item, keys.hint(ReportKey::OpenWindow))
            }
            None => MoonMenuItem::with_key(
                "rep-row-trade-window",
                t!("trade_window.blocked.unresolved").to_string(),
            )
            .disabled(true),
        };
        let coin = self.row_ticker(row);
        let filter = self.coin_filter_item(&coin, keys.hint(ReportKey::FilterCoin), cx);
        let Some(ctx) = self.row_menu_context(
            row,
            Some(ReportRowMenu {
                details: self.report_details(row, cx),
                trade_window,
                trade_log,
                filter,
                chart_hint: keys.hint(ReportKey::ShowOnChart),
                copy_hint: keys.hint(ReportKey::CopyTicker),
            }),
            cx,
        ) else {
            return;
        };
        crate::controls::open_coin_menu(
            ctx,
            self.backend.clone(),
            window.mouse_position(),
            window,
            cx,
        );
    }

    /// Freeze the source table alongside the published keys, including for a later replay.
    pub(super) fn report_details(
        &self,
        row: usize,
        cx: &App,
    ) -> crate::controls::coin_menu::ReportDetails {
        use crate::controls::coin_menu::ReportDetails;
        let Some(data) = self.data.data() else {
            return ReportDetails::default();
        };
        let (Some(values), Some(&core)) = (data.rows.get(row), data.core_uids.get(row)) else {
            return ReportDetails::default();
        };
        let mut details = published_details(
            &self.cols,
            values,
            core,
            data.row_keys.get(row).copied().flatten(),
            &data.filter.axis,
        );
        if !self.standalone && !self.detached {
            details.copy =
                crate::panels::instance::twin_label::copy_number(&self.group, &self.block.name, cx);
        }
        details
    }

    /// Resolve a row against the filter that actually published it and the current workspace.
    fn row_menu_context(
        &self,
        row: usize,
        report: Option<ReportRowMenu>,
        cx: &App,
    ) -> Option<CoinMenuCtx> {
        let data = self.data.data()?;
        Some(columns::row_coin_menu_ctx(
            data.rows.get(row)?,
            &self.cols,
            columns::ReportCoinMenuScope {
                target: columns::ReportCoinTarget::from_row(data, row),
                selected_cores: self.effective_core_ids(self.backend.read(cx)),
                workspace_group: (!self.standalone).then(|| self.group.clone()),
            },
            report,
            &self.backend,
            cx,
        ))
    }

    /// Map the retained identities back to the current rows in visible selection order.
    fn selected_row_indices(&self) -> Vec<usize> {
        let Some(data) = self.data.data() else {
            return Vec::new();
        };
        data.row_keys
            .iter()
            .enumerate()
            .filter_map(|(row, &key)| self.selection.contains(key).then_some(row))
            .collect()
    }

    /// Read one printed ticker from the current Report table.
    fn row_ticker(&self, row: usize) -> String {
        self.data
            .data()
            .and_then(|data| data.rows.get(row))
            .map_or_else(String::new, |values| {
                columns::row_coin_text(values, &self.cols)
            })
    }

    /// Capture actionable trade-window targets up to the host's limit.
    fn selected_trade_targets(&self, rows: &[usize], cx: &App) -> Vec<RecordTarget> {
        capped_trade_rows(rows)
            .iter()
            .filter_map(|&row| self.trade_detail_target(row, cx))
            .collect()
    }

    /// Submit the captured trade windows through the single-row opener and report a clipped batch.
    fn open_selected_trade_windows(
        &mut self,
        targets: &[RecordTarget],
        clipped: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for target in targets {
            self.open_trade_detail_target(target.clone(), cx);
        }
        if clipped {
            window.push_notification(
                MoonNotification::info(multi_count(
                    "coin_menu.multi.windows_requested",
                    targets.len(),
                )),
                cx,
            );
        }
    }

    /// Capture the selection once so a refreshed table cannot retarget an open menu.
    fn open_selected_rows_menu(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.data.data().is_none() {
            return;
        }
        let rows = self.selected_row_indices();
        let targets = self.selected_trade_targets(&rows, cx);
        let clipped = rows.len() > capped_trade_rows(&rows).len();
        let coins = distinct_tickers(rows.iter().map(|&row| self.row_ticker(row)));
        let mut seen = HashSet::new();
        let contexts: Vec<_> = rows
            .iter()
            .filter_map(|&row| {
                let context = self.row_menu_context(row, None, cx)?;
                seen.insert((
                    context.core,
                    self.row_ticker(row).trim().to_ascii_uppercase(),
                    context.market.to_ascii_uppercase(),
                ))
                .then_some(context)
            })
            .collect();
        let view = cx.entity();
        let trade_windows: Option<ReportSelectionAction> = (!targets.is_empty()).then(|| {
            let view = view.clone();
            Box::new(move |window: &mut Window, app: &mut App| {
                view.update(app, |this, cx| {
                    this.open_selected_trade_windows(&targets, clipped, window, cx);
                });
            }) as ReportSelectionAction
        });
        let filter_coins = coins.clone();
        let filter = Box::new(move |window: &mut Window, app: &mut App| {
            view.update(app, |this, cx| {
                this.set_exact_coin_filter(filter_coins.clone(), window, cx)
            });
        });
        open_multi_coin_menu(
            MultiFacts {
                rows: rows.len(),
                coins,
            },
            &contexts,
            MultiReportActions {
                trade_windows,
                filter,
            },
            &self.backend,
            window,
            cx,
        );
    }

    /// Execute a Report shortcut against the current selection using the menu's action functions.
    pub(super) fn run_report_key(
        &mut self,
        action: ReportKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let rows = self.selected_row_indices();
        let Some(action) = keys::for_selection(action, rows.len()) else {
            return false;
        };
        let row = rows[0];
        match action {
            ReportKey::OpenWindow => {
                let targets = self.selected_trade_targets(&rows, cx);
                if targets.is_empty() {
                    return false;
                }
                self.open_selected_trade_windows(
                    &targets,
                    rows.len() > capped_trade_rows(&rows).len(),
                    window,
                    cx,
                );
            }
            ReportKey::ShowOnChart => {
                return self.row_menu_context(row, None, cx).is_some_and(|ctx| {
                    !ctx.market.is_empty() && open_chart_target(&ctx, &self.backend, cx)
                });
            }
            ReportKey::TradeLog => {
                let Ok(request) = self.trade_log_request(row, cx) else {
                    return false;
                };
                trade_log::open_trade_log(request, self.backend.clone(), window, cx);
            }
            ReportKey::FilterCoin | ReportKey::CopyTicker => {
                let coins = distinct_tickers(rows.iter().map(|&row| self.row_ticker(row)));
                let Some(coin) = coins.first() else {
                    return false;
                };
                match (action, rows.len()) {
                    (ReportKey::FilterCoin, 1) => {
                        self.set_coin_filter_text(super::exact_coin_field_text(coin), window, cx)
                    }
                    (ReportKey::FilterCoin, _) => self.set_exact_coin_filter(coins, window, cx),
                    (ReportKey::CopyTicker, 1) => copy_ticker(coin, window, cx),
                    _ => copy_tickers(&coins, window, cx),
                }
            }
        }
        true
    }

    /// Resolve one report row into everything the log scan needs, or say why it cannot be done.
    ///
    /// Args:
    ///     row: Index into the current snapshot's rows.
    ///     cx: Panel context used to read the row and the core's configured name.
    ///
    /// Returns:
    ///     The scan request, or the locale key naming the reason this row has no log to show — the
    ///     two reasons are different facts about the row and the menu says which one it is.
    fn trade_log_request(
        &self,
        row: usize,
        cx: &App,
    ) -> Result<trade_log::TradeLogRequest, &'static str> {
        let (data, values) = self
            .data
            .data()
            .and_then(|data| data.rows.get(row).map(|values| (data, values)))
            .ok_or("report.trade_log.no_task")?;
        let column = |name: &str| {
            self.cols
                .iter()
                .position(|col| col == name)
                .and_then(|ix| values.get(ix))
        };
        // A `taskid` stored as text is still a task number; `as_i64` deliberately leaves text alone
        // for the cells that must render it verbatim, so this call site parses it itself.
        let task_id = column("taskid")
            .and_then(|value| match value {
                Value::Text(text) => text.trim().parse().ok(),
                other => as_i64(other),
            })
            .unwrap_or(0);
        if task_id == 0 {
            return Err("report.trade_log.no_task");
        }
        let core_uid = data.core_uids.get(row).copied().unwrap_or(0);
        let config_name = self
            .backend
            .read(cx)
            .config
            .servers
            .iter()
            .find(|server| server.id == core_uid)
            .map(|server| server.name.as_str());
        // Report dates are unix seconds; the log files are named from milliseconds.
        let secs_to_ms = |v: Option<i64>| v.unwrap_or(0).saturating_mul(1000);
        // With no name for the core there is no file to open at all, and the dialog could only ever
        // report "nothing found" for a reason it does not know — so that is refused below, named.
        let request = trade_log::trade_log_request(
            &column("core_name").map(value_to_string).unwrap_or_default(),
            config_name,
            &column("coin").map(value_to_string).unwrap_or_default(),
            task_id,
            secs_to_ms(column("buydate").and_then(as_i64)),
            secs_to_ms(column("closedate").and_then(as_i64)),
            moon_core::util::now_unix_ms_i64(),
        );
        if request.labels.is_empty() {
            return Err("report.trade_log.no_core");
        }
        Ok(request)
    }

    /// Copy selected rows as spreadsheet-friendly TSV in current visual order.
    ///
    /// Args:
    ///     window: Owning window used to show the completion notification.
    ///     cx: Panel context used for table state and clipboard access.
    ///
    /// Returns:
    ///     Nothing when data, selection, or visible columns are empty.
    pub(super) fn copy_report_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(data) = self.data.data() else {
            return;
        };
        let hide_core_name = self.hide_core_name_column(self.backend.read(cx));
        let source_indices =
            columns::effective_visible_columns(&self.cols, &self.visible, hide_core_name)
                .map(|(index, _)| index)
                .collect::<Vec<_>>();
        let indices = selection::ordered_source_indices(
            &self.cols,
            &source_indices,
            self.table_state.read(cx),
        );
        if self.selection.len() == 0 || indices.is_empty() {
            return;
        }
        let text = selection::selected_tsv(
            data,
            &self.cols,
            &indices,
            &self.selection,
            // The SAME axis the grid renders on: a copied row and the row it was copied from
            // must not disagree, which they would the moment one of the two stopped being
            // corrected.
            self.report_axis().as_ref(),
            &self.display_zone,
        );
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        window.push_notification(
            MoonNotification::success(
                t!("report.selection.copied", n = self.selection.len()).to_string(),
            ),
            cx,
        );
    }

    /// Queue soft-delete or restore after revalidating every selected row against live scope.
    ///
    /// Args:
    ///     deleted: `true` sends the protocol's delete flag; `false` sends restore.
    ///     window: Owning window used for queued/failure notifications.
    ///     cx: Panel context used to access sessions and repaint retained selection.
    ///
    /// Returns:
    ///     Nothing. Local queue acceptance is not treated as a core acknowledgement, so selected
    ///     rows remain selected until `ReportEvent::RowsDeleted` refreshes them out of this view.
    pub(super) fn mutate_report_selection(
        &mut self,
        deleted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self.data.data() else {
            return;
        };
        let targets = self.selection.mutation_targets(data);
        if targets.is_empty() {
            return;
        }
        if let Some(key) = selection_sync_error(&targets, &data.epochs) {
            window.push_notification(MoonNotification::error(t!(key).to_string()), cx);
            return;
        }
        let workspace_group = (!self.standalone).then(|| self.group.clone());
        let mut queued = 0usize;
        let mut failed = false;
        self.backend.update(cx, |backend, _| {
            if targets.iter().any(|(core_uid, _)| {
                !backend.workspace_action_allows_core(workspace_group.as_deref(), *core_uid)
            }) {
                failed = true;
                return;
            }
            for (core_uid, rec_ids) in targets {
                let count = rec_ids.len();
                // The epoch the rows were read under travels with them (MoonBot 7.74 F6+); a
                // replica without one cannot bind the change, and the session sends nothing.
                let epoch = data.epochs.get(&core_uid).copied().unwrap_or(0);
                // Folded into ranges by the session: a large filtered selection can have the
                // same mostly-consecutive id shape as a strategy purge.
                match backend
                    .session
                    .set_report_rows_deleted_ids(core_uid, epoch, deleted, rec_ids)
                {
                    Ok(()) => queued += count,
                    Err(_) => failed = true,
                }
            }
        });
        if queued > 0 {
            let note = if deleted {
                t!("report.selection.delete_queued", n = queued).to_string()
            } else {
                t!("report.selection.restore_queued", n = queued).to_string()
            };
            window.push_notification(MoonNotification::success(note), cx);
        }
        if failed {
            window.push_notification(
                MoonNotification::error(t!("report.delete_send_failed").to_string()),
                cx,
            );
        }
    }

    /// Toggle a column by name, clear invisible selection when needed, and persist the result.
    ///
    /// Hiding the last column writes an empty `app_meta` set but does not erase a prior per-context
    /// entry, which may restore that older non-empty set when the panel is recreated.
    ///
    /// # Arguments
    ///
    /// * `name` - Runtime report column name to show or hide.
    /// * `cx` - Panel context used to persist and redraw the new state.
    ///
    /// # Returns
    ///
    /// Nothing; callbacks for a column unavailable in the current display context are ignored.
    pub(super) fn toggle_column(&mut self, name: String, cx: &mut Context<Self>) {
        let hide_core_name = self.hide_core_name_column(self.backend.read(cx));
        if !self
            .cols
            .iter()
            .any(|column| column == &name && columns::column_is_available(column, hide_core_name))
        {
            return;
        }
        if self.visible.contains(name.as_str()) {
            self.visible.remove(&name);
        } else {
            self.visible.insert(name);
        }
        if columns::effective_visible_columns(&self.cols, &self.visible, hide_core_name)
            .next()
            .is_none()
        {
            self.selection.clear();
        }
        self.persist_visible(cx);
        cx.notify();
    }

    /// Return export columns in runtime order for the selected visible-or-complete mode.
    ///
    /// Args:
    ///     all_cols: Whether to ignore the visible-column selection.
    ///     cx: Application context used to resolve the current workspace display lens.
    ///
    /// Returns:
    ///     Runtime column names in source order.
    fn export_columns(&self, all_cols: bool, cx: &App) -> Vec<String> {
        if all_cols {
            (*self.cols).clone()
        } else {
            let hide_core_name = self.hide_core_name_column(self.backend.read(cx));
            columns::effective_visible_columns(&self.cols, &self.visible, hide_core_name)
                .map(|(_, column)| column.clone())
                .collect()
        }
    }

    /// Capture the current effective export authority without applying workspace state to a
    /// standalone strategy- or coin-scoped Report.
    ///
    /// Args:
    ///     cx: Application context used to read Backend and workspace revision state.
    ///
    /// Returns:
    ///     Group scope plus effective ids, or explicit standalone ids without workspace authority.
    fn export_scope_identity(&self, cx: &App) -> ReportExportScopeIdentity {
        let backend = self.backend.read(cx);
        ReportExportScopeIdentity {
            workspace_scope: self.report_scope(backend),
            core_ids: self.effective_core_ids(backend),
        }
    }

    /// Export the requested filter, sort, columns and time zone to the chosen destination.
    ///
    /// `all_cols` selects the full runtime schema instead of visible columns. A
    /// `NotReady` or `Failed` read aborts before any file write; completion or
    /// failure is reported in the originating window. Group scope is captured before the picker
    /// and revalidated afterward. Standalone explicit scope does not
    /// inherit workspace generation changes.
    ///
    /// Args:
    ///     fmt: CSV or XLSX destination format.
    ///     all_cols: Whether to export the complete runtime schema instead of visible columns.
    ///     window: Originating window for the path picker and completion notification.
    ///     cx: Panel context used to capture the request and recheck its scope.
    ///
    /// Returns:
    ///     Nothing; cancellation, released panels, empty columns, or stale scope write no file.
    pub(super) fn export_report(
        &mut self,
        fmt: export::Format,
        all_cols: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cols = self.export_columns(all_cols, cx);
        if cols.is_empty() {
            log::warn!("report export has no columns (table empty?)");
            return;
        }
        let requested_scope = self.export_scope_identity(cx);
        let filter = self.filter(cx);
        let sort_key = self.sort_key.clone();
        let sort_desc = self.sort_desc;
        let zone = self.display_zone.clone();
        let suggested = export::suggested_name(&filter, fmt, all_cols, &filter.axis, &zone);
        let handle = window.window_handle();
        let rx = cx.prompt_for_new_path(&export::default_dir(), Some(&suggested));
        cx.spawn(async move |this, cx| {
            // A cancelled or closed destination dialog requires no notification.
            let Ok(Ok(Some(path))) = rx.await else {
                return;
            };
            let Ok(current) = cx.update(|cx| {
                this.update(cx, |this, cx| {
                    let current_scope = this.export_scope_identity(cx);
                    report_export_scope_is_current(&requested_scope, &current_scope)
                })
            }) else {
                return;
            };
            let result = if current {
                cx.background_spawn(async move {
                    let path =
                        crate::persistence::with_ending(path, &suggested, std::path::Path::exists);
                    export::run(
                        &path,
                        fmt,
                        &cols,
                        &filter,
                        &sort_key,
                        sort_desc,
                        &filter.axis,
                        &zone,
                    )
                })
                .await
            } else {
                Err(anyhow::anyhow!(
                    t!("report.export.scope_changed").to_string()
                ))
            };
            let note = match result {
                Ok(n) => {
                    log::info!("report exported {n} rows");
                    MoonNotification::success(t!("report.export.ok", n = n).to_string())
                }
                Err(e) => {
                    log::error!("report export failed: {e:#}");
                    // Do not auto-hide: the user must notice that the requested
                    // export did not complete.
                    MoonNotification::error(format!("{e}"))
                        .title(t!("report.export.fail").to_string())
                        .autohide(false)
                }
            };
            cx.update(|app| {
                let _ = handle.update(app, |_, window, app| {
                    use moon_ui::MoonWindowExt as _;
                    window.push_notification(note, app);
                });
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests;
