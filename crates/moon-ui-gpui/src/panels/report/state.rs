//! [ReportPanel] construction, retained table state, and per-context column layout.

use super::*;
use crate::panels::instance::PanelSubscription as _;
use crate::persistence::table_persist;
use moon_core::strategy_query::StrategyQuery;

/// Every core's hide/restore refusal count, as the Report panel compares it.
///
/// Args:
///     backend: Backend whose session store holds the per-core counts.
///
/// Returns:
///     `(core uid, CoreData::report_rows_rejected)` for each core in the store.
pub(in crate::panels) fn row_rejection_counts(backend: &Backend) -> Vec<(u64, u64)> {
    backend
        .session
        .store()
        .cores()
        .map(|(core, data)| (core, data.report_rows_rejected))
        .collect()
}

/// Insert or refresh a scoped strategy before the periodic metadata snapshot contains it.
///
/// Args:
///     strategies: Current exact strategy choices.
///     key: Scoped strategy identity.
///     name: Scoped display name.
///
/// Returns:
///     Nothing; an existing exact key receives the latest display name.
fn upsert_strategy_choice(
    strategies: &mut Vec<ReportStrategy>,
    key: ReportStrategyKey,
    name: String,
) {
    if let Some(strategy) = strategies.iter_mut().find(|strategy| strategy.key == key) {
        strategy.name = name;
    } else {
        strategies.push(ReportStrategy { key, name });
    }
}

/// One host context's six live toolbar filters.
///
/// NAMED rather than positional: `deleted_only` and `show_open` are adjacent booleans on a surface
/// whose numbers are money, and a tuple lets a construction or destructuring site swap them with no
/// type error at all. Shaped after `strategies::settings::StrategiesPrefs`, this repository's
/// settled form for several boolean preferences travelling together.
///
/// `PartialEq` alone, which is exactly what the tuple carried — so the single `applied != current`
/// comparison the restore path is built around survives the change untouched. `Debug` is
/// deliberately absent: it would demand the same from `ReportKind` and `Period`, and nothing here
/// prints this set.
///
/// Visible to `crate::panels` rather than to this module alone, because
/// [`super::next_prefs_for_period_pick`] takes it and carries that same visibility; a narrower
/// type there is a private-interface warning, and this repository does not silence warnings.
#[derive(Clone, PartialEq)]
pub(in crate::panels) struct ReportFilterSet {
    /// Direction filter.
    pub(super) side: SideFilter,
    /// Order-kind filter — a trade's ORIGIN.
    pub(super) kind: ReportKind,
    /// Show ONLY soft-deleted trades when set; hide them when clear.
    pub(super) deleted_only: bool,
    /// Show still-running positions alongside closed trades — a trade's LIFECYCLE, an axis
    /// independent of [`Self::kind`].
    pub(super) show_open: bool,
    /// Which timestamp the period bounds apply to.
    pub(super) period_basis: db::PeriodBasis,
    /// Period preset.
    pub(super) period: Period,
    /// Auto strategy-name mask.
    pub(super) strategy_name_mask: String,
    /// Keep only trades of strategies whose checkbox is on on the core today.
    pub(super) enabled_strategies_only: bool,
}

/// Decode one stored filter set over the values a panel is currently showing.
///
/// Pure, and separate from the panel, so the DECISION — which stored field wins and which falls
/// back — is testable without a GPUI window; `ReportPanel` is a binary-crate view that cannot be
/// constructed headlessly, so a rule left inline here would only ever be checked by reading the
/// source as text.
///
/// A field that is absent, or carries an id this build does not know, keeps the CURRENT value
/// rather than resetting to a type default: "not stored" and "stored as something I cannot read"
/// are both "no instruction", and a filter must not silently change what the user is looking at
/// on the strength of a value nobody could read.
///
/// Args:
///     stored: The persisted entry for this host context.
///     period_bucket: Live workspace bucket used to choose the stored period.
///     current: What the panel is showing now, used for every field the entry cannot supply.
///
/// Returns:
///     The set to apply.
pub(super) fn applied_filters(
    stored: &moon_core::config::ReportFilterPrefs,
    period_bucket: ReportPeriodBucket,
    current: ReportFilterSet,
) -> ReportFilterSet {
    ReportFilterSet {
        side: stored
            .side
            .as_deref()
            .and_then(side_from_id)
            .unwrap_or(current.side),
        kind: stored
            .kind
            .as_deref()
            .and_then(ReportKind::from_id)
            .unwrap_or(current.kind),
        deleted_only: stored.deleted_only.unwrap_or(current.deleted_only),
        show_open: stored.show_open.unwrap_or(current.show_open),
        period_basis: stored
            .period_basis
            .as_deref()
            .and_then(period_basis_from_id)
            .unwrap_or(current.period_basis),
        period: apply_period_from_prefs(stored, period_bucket, current.period),
        strategy_name_mask: stored
            .strategy_name_mask
            .clone()
            .unwrap_or(current.strategy_name_mask),
        enabled_strategies_only: stored
            .enabled_strategies_only
            .unwrap_or(current.enabled_strategies_only),
    }
}

/// Highest one-shot Report column migration this build knows how to apply.
const REPORT_COLUMNS_MIGRATION: u32 = 1;

/// Append every column added since the `v2` schema to each saved per-context set under `prefix`.
///
/// The column list is `db::COLUMNS_ADDED_SINCE_V2`, shared with the `app_meta` half of the same
/// repair, so the two stores cannot restore different sets. Pure, so the decision is testable
/// without a window: the caller owns the guard and the write.
///
/// Args:
///     sets: Every table's stored visible-column set, keyed by context id.
///     prefix: Context-id prefix selecting the one table to migrate.
///
/// Returns:
///     Nothing; `sets` is rewritten in place.
pub(super) fn migrate_visible_sets(
    sets: &mut std::collections::HashMap<String, Vec<String>>,
    prefix: &str,
) {
    crate::persistence::table_persist::append_added_columns(
        sets,
        prefix,
        db::COLUMNS_ADDED_SINCE_V2,
    );
}

/// Initial Report metadata loaded away from the GPUI application thread.
struct ReportInitialMetadata {
    cores: Vec<(u64, String)>,
    visible: Option<Vec<String>>,
    columns: Vec<String>,
    sort_key: String,
    sort_desc: bool,
    dock_comment: bool,
    detached_comment: bool,
}

impl ReportInitialMetadata {
    /// Open the retained metadata connection and read initial preferences on a background worker.
    ///
    /// Returns:
    ///     Loaded values, with the same safe defaults used when the Report database is unavailable.
    fn load() -> Self {
        let connection = db::open_reader().ok();
        let cores = connection
            .as_ref()
            .and_then(|connection| db::distinct_cores(connection).ok())
            .unwrap_or_default();
        let visible = connection
            .as_ref()
            .map(|c| db::load_visible(c).unwrap_or_default());
        let columns = connection
            .as_ref()
            .and_then(|connection| db::display_columns(connection).ok())
            .unwrap_or_default();
        let (sort_key, sort_desc) = connection
            .as_ref()
            .and_then(|c| db::load_sort(c))
            .unwrap_or_else(|| ("buydate".to_string(), true));
        let dock_comment = connection
            .as_ref()
            .and_then(|connection| db::load_comment_pane(connection, false))
            .unwrap_or(true);
        let detached_comment = connection
            .as_ref()
            .and_then(|connection| db::load_comment_pane(connection, true))
            .unwrap_or(true);
        Self {
            cores,
            visible,
            columns,
            sort_key,
            sort_desc,
            dock_comment,
            detached_comment,
        }
    }
}

/// Per-panel user-edit generations for asynchronously loaded Report preferences.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct ReportPreferenceRevisions {
    /// Visible-column edits performed after initial metadata loading began.
    pub(super) visible: u64,
    /// Sort edits performed after initial metadata loading began.
    pub(super) sort: u64,
    /// Comment-pane edits performed after initial or host-specific loading began.
    pub(super) comment: u64,
}

/// One complete independently persisted Report preference authority.
pub(super) enum ReportPreferenceWrite {
    /// Full ordered visible-column set.
    Visible(Vec<String>),
    /// Atomic sort key and direction pair.
    Sort { key: String, desc: bool },
    /// Comment-pane visibility for one docked or detached host class.
    Comment { detached: bool, visible: bool },
}

static REPORT_PREFERENCE_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static REPORT_VISIBLE_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static REPORT_SORT_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static REPORT_DOCK_COMMENT_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static REPORT_WINDOW_COMMENT_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static REPORT_PREFERENCE_WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

/// One Report preference write, ready to run on whichever thread ends up owning it.
type ReportPreferenceJob = Box<dyn FnOnce() + Send>;

/// Preference writes held back until the replica's startup integrity check has decided.
static REPORT_PREFERENCE_PARKED: Mutex<Vec<ReportPreferenceJob>> = Mutex::new(Vec::new());

/// Hold a preference write until the startup integrity check decides, then run it.
///
/// Every parked write shares ONE waiting thread: the first one starts it, the rest only queue
/// behind it, so a user who keeps changing columns through a ten-minute check costs a vector
/// entry per change rather than a thread. The jobs run in the order they were parked, and each
/// still drops itself when a newer request has superseded it.
///
/// Args:
///     job: The write, complete with its own staleness check and write-access wait.
fn park_report_preference(job: ReportPreferenceJob) {
    {
        let mut parked = REPORT_PREFERENCE_PARKED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        parked.push(job);
        if parked.len() > 1 {
            return;
        }
    }
    let spawned = std::thread::Builder::new()
        .name("report-preference".into())
        .spawn(|| {
            // The outcome is each job's to read: a closed gate makes every one of them return.
            let _ = db::report_recovery::wait_for_write_access();
            let jobs = std::mem::take(
                &mut *REPORT_PREFERENCE_PARKED
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            );
            for job in jobs {
                job();
            }
        });
    if let Err(error) = spawned {
        // Best effort, like the write itself. Emptied, so the next change starts a thread again
        // instead of queueing behind one that never ran.
        REPORT_PREFERENCE_PARKED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        log::warn!("report preferences were not saved: their writer thread did not start: {error}");
    }
}

/// Return the process-wide last-write marker for one independent preference authority.
///
/// Args:
///     write: Preference command whose storage key class selects the marker.
///
/// Returns:
///     Shared sequence marker for visible columns, sort, or one comment host class.
fn preference_sequence(write: &ReportPreferenceWrite) -> &'static AtomicU64 {
    match write {
        ReportPreferenceWrite::Visible(_) => &REPORT_VISIBLE_SEQUENCE,
        ReportPreferenceWrite::Sort { .. } => &REPORT_SORT_SEQUENCE,
        ReportPreferenceWrite::Comment {
            detached: false, ..
        } => &REPORT_DOCK_COMMENT_SEQUENCE,
        ReportPreferenceWrite::Comment { detached: true, .. } => &REPORT_WINDOW_COMMENT_SEQUENCE,
    }
}

/// Persist one complete Report preference authority on a serialized background path.
///
/// A newer request marks the older one stale before either can acquire the shared write lock. If
/// an older request already owns the lock, the newer request necessarily writes after it. This
/// preserves last-write-wins ordering across every live Report panel without blocking GPUI.
///
/// The write waits for the replica's startup integrity check, which on a large file runs for
/// minutes. While that verdict is pending the write is parked ([`park_report_preference`]): on
/// the background executor it would hold one worker per preference change, and that pool is
/// fixed-size on Linux — a few clicks on a column header during the check would stall every
/// query behind them.
///
/// Args:
///     cx: Application context used only to clone the background executor.
///     write: Complete visible-column, sort-pair, or host-specific comment preference.
///
/// Returns:
///     Nothing; database unavailability keeps the same best-effort preference semantics.
pub(super) fn schedule_report_preference(cx: &App, write: ReportPreferenceWrite) {
    let request = REPORT_PREFERENCE_SEQUENCE
        .fetch_add(1, Ordering::AcqRel)
        .wrapping_add(1);
    let latest = preference_sequence(&write);
    latest.store(request, Ordering::Release);
    let job = move || {
        let _guard = REPORT_PREFERENCE_WRITE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if latest.load(Ordering::Acquire) != request {
            return;
        }
        if db::report_recovery::wait_for_write_access().is_err() {
            return;
        }
        let Ok(connection) = db::open_reader() else {
            return;
        };
        match write {
            ReportPreferenceWrite::Visible(columns) => {
                let columns = columns.iter().map(String::as_str).collect::<Vec<_>>();
                db::save_visible(&connection, &columns);
            }
            ReportPreferenceWrite::Sort { key, desc } => {
                db::save_sort(&connection, &key, desc);
            }
            ReportPreferenceWrite::Comment { detached, visible } => {
                db::save_comment_pane(&connection, detached, visible);
            }
        }
    };
    if db::report_recovery::write_access_pending() {
        park_report_preference(Box::new(job));
        return;
    }
    cx.background_executor()
        .spawn(async move { job() })
        .detach();
}

/// Decide which asynchronously loaded preferences are still untouched by the user.
///
/// Args:
///     current: Current per-panel user-edit generations.
///     expected: Generations captured before the metadata read began.
///     allow_app_visible: Whether a context-specific column set does not already outrank app meta.
///
/// Returns:
///     Independent apply decisions for visible columns, sort, and comment visibility.
fn metadata_apply_plan(
    current: ReportPreferenceRevisions,
    expected: ReportPreferenceRevisions,
    allow_app_visible: bool,
) -> (bool, bool, bool) {
    (
        allow_app_visible && current.visible == expected.visible,
        current.sort == expected.sort,
        current.comment == expected.comment,
    )
}

/// Take the configured core names in force and rename the listed cores with them.
///
/// Args:
///     held: Names the panel was built with, replaced when they moved.
///     names: Names configured now.
///     cores: The panel's `(uid, name)` list; a core that is not configured keeps its name.
///
/// Returns:
///     Whether a configured name moved.
pub(super) fn adopt_core_names(
    held: &mut db::CoreNames,
    names: db::CoreNames,
    cores: &mut [(u64, String)],
) -> bool {
    if *held == names {
        return false;
    }
    crate::backend::apply_core_names(&names, cores);
    *held = names;
    true
}

/// Whether the interface language differs from `held`, which takes the language in force.
pub(super) fn locale_moved(held: &mut String) -> bool {
    let locale = rust_i18n::locale();
    if **held == *locale {
        return false;
    }
    *held = locale.to_string();
    true
}

impl ReportPanel {
    /// Borrow the Classic picker without broadcasting or changing its selection.
    pub(crate) fn editor_selection(&self) -> &std::collections::HashSet<u64> {
        &self.sel_cores
    }

    /// The comment switch is local to this report instance.
    pub(crate) fn editor_comment(&self) -> bool {
        self.show_comment
    }

    /// Take the core list read from the report database, under the configured names.
    pub(super) fn set_stored_cores(&mut self, mut cores: Vec<(u64, String)>) {
        crate::backend::apply_core_names(&self.last_core_names, &mut cores);
        self.cores = cores;
    }

    /// Apply or undo the built-in's report default outside the layout fingerprint.
    /// A saved choice outlives every switch. Only a reset returns it to the default.
    pub(crate) fn apply_preset_filters(
        layout: &mut moon_core::config::WindowLayout,
        previous: &moon_core::config::presets::PresetState,
        next: &mut moon_core::config::presets::PresetState,
        undo_open: Option<bool>,
    ) -> bool {
        // The section adapters have already installed incoming blocks on the live backend.
        if previous
            .live_auto
            .blocks
            .entries
            .get("Report")
            .is_some_and(|entry| {
                matches!(
                    entry.settings,
                    Some(moon_core::config::presets::sections::blocks::BlockSettings::Report(_))
                )
            })
        {
            return false;
        }
        let switched = previous.active_auto != next.active_auto;
        let first = previous.pending_auto_apply && !next.pending_auto_apply;
        let reset = previous.reset_generation != next.reset_generation
            && next
                .undo
                .as_ref()
                .is_some_and(|undo| undo.preset == next.active_auto);
        if next.active_auto.0 == moon_core::config::presets::BUILTIN_FULL_AUTO
            && (switched || first || reset || undo_open.is_some())
        {
            let filters = layout
                .report_filters
                .entry(AUTOPILOT_FILTERS.into())
                .or_default();
            if reset && let Some(undo) = next.undo.as_mut() {
                undo.autopilot_show_open = Some(filters.show_open.unwrap_or(true));
            }
            let kept = if reset { None } else { filters.show_open };
            filters.show_open = Some(undo_open.or(kept).unwrap_or(true));
            return true;
        }
        false
    }

    /// A retained dock can change modes or receive a reset without reconstructing the panel.
    pub(super) fn sync_open_positions(&mut self, cx: &Context<Self>) -> bool {
        if self.scoped || self.detached || self.block.entry(self.backend.read(cx)).is_some() {
            return false;
        }
        let b = self.backend.read(cx);
        let autopilot = b.workspace_mode(&self.group)
            == moon_core::config::WorkspaceMode::AutoTrading
            && b.presets.active_auto.0 == moon_core::config::presets::BUILTIN_FULL_AUTO;
        if !self.autopilot && !autopilot {
            return false;
        }
        self.autopilot = autopilot;
        let dock;
        let key = if autopilot {
            AUTOPILOT_FILTERS
        } else {
            dock = filters_ctx_id(self.detached);
            &dock
        };
        let open = b
            .layout
            .report_filters
            .get(key)
            .and_then(|prefs| prefs.show_open)
            .unwrap_or(true);
        std::mem::replace(&mut self.show_open, open) != open
    }

    /// Resolve a missing preference or an unsupported import exactly like the dock.
    pub(crate) fn preset_visible_columns(keys: &[String]) -> Vec<String> {
        let local: Vec<_> = keys
            .iter()
            .filter(|name| db::DISPLAY_COLUMNS.contains(&name.as_str()))
            .cloned()
            .collect();
        if local.is_empty() {
            DEFAULT_VISIBLE
                .iter()
                .map(|name| name.to_string())
                .collect()
        } else {
            local
        }
    }

    /// Refresh the comment-pane preference after this panel changes host context.
    ///
    /// Args:
    ///     detached: Host context whose preference should be loaded.
    ///     expected: Current value; a user edit before completion must win.
    ///     expected_revision: User-edit generation captured before the background read.
    ///     cx: Panel context used to run the blocking read on the background executor.
    ///
    /// Returns:
    ///     Nothing; stale results and unavailable databases leave the current value unchanged.
    fn reload_comment_preference(
        &mut self,
        detached: bool,
        expected: bool,
        expected_revision: u64,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            let preference = executor
                .spawn(async move {
                    db::open_reader()
                        .ok()
                        .and_then(|connection| db::load_comment_pane(&connection, detached))
                })
                .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.detached != detached
                        || this.show_comment != expected
                        || this.preference_revisions.comment != expected_revision
                    {
                        return;
                    }
                    if let Some(show_comment) = preference {
                        this.legacy_comment = show_comment;
                        this.show_comment = this
                            .block_comment(this.backend.read(cx))
                            .unwrap_or(show_comment);
                        cx.notify();
                    }
                });
            });
        })
        .detach();
    }

    /// Load retained Report metadata without blocking panel construction or workspace switching.
    ///
    /// Args:
    ///     expected_revisions: User-edit generations captured before the background read.
    ///     allow_app_visible: Whether no per-context column set outranks the database seed.
    ///     cx: Panel context used to run the blocking read on the background executor.
    ///
    /// Returns:
    ///     Nothing; a released panel silently drops the completed metadata.
    fn load_initial_metadata(
        &mut self,
        expected_revisions: ReportPreferenceRevisions,
        allow_app_visible: bool,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            let metadata = executor
                .spawn(async move { ReportInitialMetadata::load() })
                .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    let ReportInitialMetadata {
                        cores,
                        visible,
                        columns,
                        sort_key,
                        sort_desc,
                        dock_comment,
                        detached_comment,
                    } = metadata;
                    let (apply_visible, apply_sort, apply_comment) = metadata_apply_plan(
                        this.preference_revisions,
                        expected_revisions,
                        allow_app_visible,
                    );
                    // Never promote temporary defaults from an unavailable database to
                    // a dock preference. A newer panel edit still outranks this read.
                    if let Some(keys) = visible {
                        let keys = Self::preset_visible_columns(&keys);
                        this.legacy_visible = keys.iter().cloned().collect();
                        if allow_app_visible
                            && !this.detached
                            && !this.block.writes_block(this.backend.read(cx))
                        {
                            this.backend.update(cx, |b, _| {
                                if b.presets_writable {
                                    b.presets_dirty |=
                                        crate::shell::presets::sections::columns::seed_report(
                                            &mut b.presets,
                                            &keys,
                                        );
                                }
                                if apply_visible
                                    && b.layout
                                        .table_visible_columns
                                        .get(&this.widths_id)
                                        .is_none_or(Vec::is_empty)
                                {
                                    b.layout
                                        .table_visible_columns
                                        .insert(this.widths_id.clone(), keys.clone());
                                    b.layout_dirty = true;
                                }
                            });
                        }
                        if apply_visible
                            && this
                                .block
                                .table(this.backend.read(cx))
                                .and_then(|t| t.columns.as_ref())
                                .is_none_or(|c| c.visible.is_empty())
                        {
                            this.visible = keys.into_iter().collect();
                        }
                    }
                    if apply_sort {
                        this.sort_key = sort_key;
                        this.sort_desc = sort_desc;
                        let sort_key = this.sort_key.clone();
                        let sort_desc = this.sort_desc;
                        this.table_state.update(cx, |state, _| {
                            state.set_sort(sort_key, !sort_desc);
                        });
                    }
                    if apply_comment {
                        this.legacy_comment = if this.detached {
                            detached_comment
                        } else {
                            dock_comment
                        };
                        this.show_comment = this
                            .block_comment(this.backend.read(cx))
                            .unwrap_or(this.legacy_comment);
                    }
                    let publish_cores = this.last_metadata_at.is_none();
                    if publish_cores {
                        this.set_stored_cores(cores);
                    }
                    if this.cols.is_empty() {
                        this.cols = Rc::new(columns);
                        let columns = this.cols.clone();
                        this.table_state.update(cx, |state, cx| {
                            if !state.column_widths.is_empty() {
                                complete_widths(&mut state.column_widths, &columns);
                                cx.notify();
                            }
                        });
                        this.reconcile_column_order(cx);
                    }
                    this.comment_metadata_loaded = true;
                    this.natural_widths.clear();
                    if publish_cores {
                        this.queue_strategy_select_sync(true, cx);
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// Create a regular docked or detachable Report panel with its dock-host filters restored.
    ///
    /// Args:
    ///     backend: Shared application backend.
    ///     group: Group used by report coin search.
    ///     window: Owning GPUI window.
    ///     cx: Construction context.
    ///
    /// Returns:
    ///     A panel with stored or default Report filters and its first query pending for active
    ///     render.
    pub fn new(
        backend: Entity<Backend>,
        group: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_scope(backend, group, None, None, window, cx)
    }

    /// Restore the Report scope before its first query and publish shared dock header drags.
    ///
    /// A strategy scope wins whole and opts out of persistence; otherwise the dock-host toolbar
    /// filters restore synchronously so the first result set cannot describe stale defaults.
    ///
    /// Args:
    ///     backend: Shared application backend.
    ///     group: Group used by report coin search.
    ///     scope: Optional exact strategy filter to seed atomically.
    ///     preview: The scene's read-only block, installed before preference migration.
    ///     window: Owning GPUI window.
    ///     cx: Construction context.
    ///
    /// Returns:
    ///     A scoped, restored, or default Report panel with one query pending for its first active
    ///     render.
    pub(crate) fn new_with_scope(
        backend: Entity<Backend>,
        group: String,
        scope: Option<ReportScope>,
        preview: Option<BlockCx>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let block = if let Some(preview) = preview {
            preview
        } else if scope.is_some() {
            BlockCx::standalone()
        } else {
            BlockCx::first(BlockKind::Report, &group)
        };
        crate::shell::editor::gate::on_begin(
            &block,
            &backend,
            window.window_handle(),
            cx,
            |this, cx| {
                this.close_coin_popup(cx);
                for picker in [&this.from, &this.to] {
                    picker.update(cx, |state, cx| state.set_open(false, cx));
                }
                this.scope_control
                    .update(cx, |control, cx| control.set_menu_open(false, cx));
            },
        );
        let generation = backend
            .read(cx)
            .reports
            .as_ref()
            .map(|h| h.generation.clone());
        let valuation_generation = backend
            .read(cx)
            .valuation
            .as_ref()
            .map(|valuation| valuation.generation.clone());
        let (last_status_rev, valuation_status) = backend
            .read(cx)
            .valuation
            .as_ref()
            .map(|valuation| valuation.seed_status())
            .unwrap_or_default();
        let seeded_valuation_mode = backend.read(cx).valuation_mode();
        let seeded_core_names = backend.read(cx).report_core_names();
        let display_zone =
            moon_core::util::display_time::zone_or_utc(backend.read(cx).header_clock_zone());
        let seeded_axis = backend.read(cx).report_axis_arc(&display_zone);
        let last_axis_rev = backend.read(cx).report_axis_rev(&display_zone);
        // The retained connection, schema, and preferences are loaded after construction so a
        // workspace transition never waits for SQLite open/schema work on the GPUI thread.
        let cores = Vec::new();
        // Strategy discovery can scan a large covering index, so the first background batch owns
        // it. A scoped window still seeds its selected label immediately.
        let mut strategies: Vec<ReportStrategy> = Vec::new();
        if let Some(ReportScopeSubject::Strategy { key, name }) =
            scope.as_ref().map(|scope| &scope.subject)
        {
            upsert_strategy_choice(&mut strategies, *key, name.clone());
        }
        let last_gen = generation
            .as_ref()
            .map(|g| g.load(Ordering::Relaxed))
            .unwrap_or(0)
            .wrapping_add(
                valuation_generation
                    .as_ref()
                    .map(|generation| generation.load(Ordering::Relaxed))
                    .unwrap_or(0),
            );
        // Restore visible column names from `app_meta`, or use the defaults when never saved.
        let default_visible: HashSet<String> =
            Self::preset_visible_columns(&[]).into_iter().collect();
        let init_cols = Vec::new();
        let (sort_key, sort_desc) = ("buydate".to_string(), true);
        let widths_id = block.table_id("report-table-v2", false);
        if !block.is_preview()
            && let Some(base) = crate::persistence::table_persist::base_of(&widths_id)
        {
            backend.update(cx, |b, _| {
                b.layout_dirty |= Self::migrate_ctx_visible(&mut b.layout, base)
            });
        }
        let context_visible = crate::persistence::table_persist::visible(
            backend.read(cx),
            &table_persist::ctx_id("report-table-v2", false),
        )
        .filter(|columns| !columns.is_empty());
        let allow_app_visible = context_visible.is_none();
        let visible = context_visible
            .map(|columns| columns.into_iter().collect())
            .unwrap_or(default_visible);
        let expected_revisions = ReportPreferenceRevisions::default();
        let mut saved_widths =
            crate::persistence::table_persist::saved(backend.read(cx), &widths_id);
        complete_widths(&mut saved_widths, &init_cols);
        // Schema is still empty here. Keep the saved ids verbatim; the metadata load merges them
        // once the real columns exist.
        let saved_order: Vec<SharedString> =
            crate::persistence::table_persist::report_order(&backend.read(cx).layout, &group)
                .into_iter()
                .map(SharedString::from)
                .collect();
        let col_order_cache = saved_order.clone();
        let table_state = cx.new(|_| MoonDataTableState::new());
        table_state.update(cx, |state, _| {
            state.set_sort(sort_key.clone(), !sort_desc);
            state.column_widths = saved_widths;
            state.column_order = saved_order;
        });
        // A column resize or drag mutates table state. Widths and order persist separately:
        // `persist` stays widths-only so Orders and Alerts do not gain a second order store.
        // The cache skips a resize or a click, so another open report on this id keeps its drag.
        table_persist::TableBinding::observe_writes(&block, || {
            cx.observe(&table_state, |this, state, cx| {
                table_persist::persist(&this.backend, &this.widths_id, &state, cx);
                if this.block.save_order(
                    &this.backend,
                    Some(&this.sel_cores),
                    &state,
                    &mut this.col_order_cache,
                    cx,
                ) {
                    return;
                }
                if this.col_order_cache == state.read(cx).column_order {
                    return;
                }
                let order_id = if this.detached {
                    this.widths_id.clone()
                } else {
                    table_persist::report_order_id(&this.group)
                };
                table_persist::persist_order(
                    &this.backend,
                    &order_id,
                    &state,
                    &mut this.col_order_cache,
                    cx,
                );
                if !this.detached && !this.standalone {
                    this.backend.update(cx, |_, app| {
                        app.emit(table_persist::PresetColumns {
                            group: this.group.clone(),
                            orders: Vec::new(),
                            report: true,
                            orders_visibility: false,
                            report_visibility: false,
                        });
                    });
                }
            })
        });

        crate::persistence::table_persist::TableBinding::observe_visibility(
            &backend,
            cx,
            |p| (&p.block, &p.widths_id),
            Self::follow_columns,
        );
        cx.subscribe(
            &backend,
            |this, _, event: &crate::persistence::table_persist::PresetColumns, cx| {
                if this.detached || this.block.is_preview() {
                    return;
                }
                let (order_owned, visible_owned) =
                    this.block.column_ownership(this.backend.read(cx));
                if event.report_visibility && !visible_owned {
                    this.follow_columns(cx);
                    cx.notify();
                }
                if event.report && event.group == this.group && !order_owned {
                    let order = crate::persistence::table_persist::report_order(
                        &this.backend.read(cx).layout,
                        &this.group,
                    );
                    if this
                        .col_order_cache
                        .iter()
                        .map(|key| key.as_ref())
                        .eq(order.iter().map(String::as_str))
                    {
                        return;
                    }
                    this.col_order_cache = order.into_iter().map(SharedString::from).collect();
                    this.table_state.update(cx, |state, _| {
                        state.column_order = this.col_order_cache.clone()
                    });
                    this.reconcile_column_order(cx);
                    cx.notify();
                }
            },
        )
        .until_release(cx);

        let strategy_name_mask = String::new();
        let strategy_name_mask_input =
            cx.new(|cx| MoonInputState::new(window, cx).default_value(strategy_name_mask.clone()));
        // A coin scope opens on its exact ticker; every other panel starts with an empty field.
        let coin_query = scope
            .as_ref()
            .map(ReportScope::coin_field_text)
            .unwrap_or_default();
        let scoped_coin = (!coin_query.is_empty()).then(|| coin_query.clone());
        let exact_coins = scope.as_ref().and_then(ReportScope::exact_coins);
        let coin = cx.new(|cx| MoonInputState::new(window, cx).default_value(coin_query.clone()));
        let from = cx.new(|cx| date_range::bound_picker(Bound::From, window, cx));
        let to = cx.new(|cx| date_range::bound_picker(Bound::To, window, cx));
        let selected_strategies = scope
            .as_ref()
            .and_then(ReportScope::strategy)
            .map(|strategy| HashSet::from([strategy]));
        // Scoped labels are seeded before the first metadata snapshot, so they are display choices
        // but not yet confirmed available choices.
        let available_strategy_keys = HashSet::new();
        let initial_selected_cores = scope
            .as_ref()
            .map(ReportScope::selected_cores)
            .unwrap_or_default();
        let ordered_cores = ordered_strategy_cores(&strategies, &cores, &backend.read(cx).config);
        let groups = strategy_groups(
            &strategies,
            &ordered_cores,
            &t!("report.all_strategies"),
            &t!("analytics.manual_orders"),
        );
        let strategy_select_indices =
            strategy_choice_indices(&groups, selected_strategies.as_ref());
        let strategy_search = ReportStrategyDelegate::search_state();
        let strategy_catalog =
            ReportStrategyDelegate::catalog(groups, available_strategy_keys.clone());
        let strategy_delegate = ReportStrategyDelegate::new(
            strategy_catalog.clone(),
            selected_strategies.as_ref(),
            strategy_search.clone(),
        );
        let strategy_select = cx.new(|cx| {
            MoonComboboxState::new(strategy_delegate, strategy_select_indices, window, cx)
                .multiple(true)
                .searchable(true)
        });
        let scope_owner = cx.entity();
        let scope_control = cx.new(|cx| ReportScopeControl::new(scope_owner.clone(), cx));
        cx.subscribe(
            &strategy_select,
            |panel, _, event: &MoonComboboxEvent<ReportStrategyDelegate>, cx| {
                let MoonComboboxEvent::Change(choices) = event else {
                    return;
                };
                // The widget already owns this selection mutation; only programmatic Report
                // mutations need to synchronize the widget back from panel state.
                panel.set_strategy_choices(choices, cx);
            },
        )
        .detach();
        // Any coin-field change requests a query. Manual input also opens the match popup. An
        // `on_pick` substitution updates `coin_query` first, so either a synchronous or deferred
        // Change event sees the mirror already matched and does not reopen the popup.
        cx.subscribe(&coin, |t, e, ev: &MoonInputEvent, cx| {
            if matches!(ev, MoonInputEvent::Change) {
                let value = e.read(cx).value().to_string();
                if t.coin_query != value {
                    t.coin_query = value;
                    t.exact_coins = None;
                    t.coin_popup_open = !t.coin_query.trim().is_empty();
                    // Defaults whenever the match list comes back up; several paths close it
                    // without passing `close_coin_popup`.
                    t.coin_expanded.clear();
                    // Only a coin-scoped window titles itself by this field.
                    if t.scoped_coin.is_some() {
                        t.sync_standalone_window_title(cx);
                    }
                    t.request_requery(cx);
                }
            }
        })
        .detach();
        // The name mask is independent of the exact strategy selection. It is visible throughout
        // the Auto workspace, but retained here so switching through Classic does not discard it.
        cx.subscribe(
            &strategy_name_mask_input,
            |panel, input, event: &MoonInputEvent, cx| {
                if matches!(event, MoonInputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    if panel.strategy_name_mask != value {
                        // An equivalent query (`a` vs `a,`) keeps the rows: persist the text only.
                        let requery = StrategyQuery::parse(&panel.strategy_name_mask)
                            != StrategyQuery::parse(&value);
                        panel.strategy_name_mask = value;
                        panel.persist_filters(None, cx);
                        if requery {
                            panel.request_requery(cx);
                        }
                    }
                }
            },
        )
        .detach();
        // A non-empty manual date switches to All so a preset cannot silently take precedence.
        cx.subscribe(&from, |t, picker, ev: &MoonDateTimePickerEvent, cx| {
            let MoonDateTimePickerEvent::Change(value) = ev;
            t.apply_bound_change(Bound::From, *value, picker, cx);
        })
        .detach();
        cx.subscribe(&to, |t, picker, ev: &MoonDateTimePickerEvent, cx| {
            let MoonDateTimePickerEvent::Change(value) = ev;
            t.apply_bound_change(Bound::To, *value, picker, cx);
        })
        .detach();
        // A bound composed inside an open popup owes its query on close; the picker repaints then,
        // so the deferred read rides that notify.
        for picker in [&from, &to] {
            cx.observe(picker, |t, picker, cx| {
                if picker.read(cx).is_open() || !t.bounds_pending {
                    return;
                }
                t.bounds_pending = false;
                t.request_requery(cx);
            })
            .detach();
        }
        // The dedicated report-revision channel avoids repainting every shell on each commit.
        let report_revision = backend.read(cx).report_revision.clone();
        cx.observe(&report_revision, |this, _revision, cx| {
            if this.block.preview_covered() {
                return;
            }
            // A concurrent mode flip owns the scope reset and its query below.
            if this.sync_open_positions(cx)
                && this.report_scope(this.backend.read(cx)) == this.last_workspace_scope
            {
                this.request_requery(cx);
            }
            // A core refused a hide/restore of rows picked under a report database it no longer
            // has: those rows may now name other deals, so they leave the selection here and the
            // report is read again — the user is not asked to do either by hand.
            let refused = selection::cores_with_new_rejections(
                &mut this.seen_row_rejections,
                row_rejection_counts(this.backend.read(cx)),
            );
            if !refused.is_empty() {
                this.selection.drop_cores(&refused);
                cx.notify();
            }
            let notice = db::report_recovery::status();
            // By identity, like the edge that published this revision: the notice offering a
            // fresh replica repeats the incomplete-check one word for word, and only its new
            // address says the button is there now.
            let same = match (notice, this.recovery_notice) {
                (Some(now), Some(shown)) => std::ptr::eq(now, shown),
                (now, shown) => now.is_none() && shown.is_none(),
            };
            if !same {
                use db::report_recovery::RecoveryNotice;
                // Reads were closed while a set-aside ran, and no commit follows a failed one: a
                // query refused meanwhile would stay failed over readable history until rows
                // next commit. The coordinator tick may skip the running state of a short move,
                // so its outcomes count as well.
                let set_aside_ended = matches!(
                    this.recovery_notice,
                    Some(RecoveryNotice::FreshReplicaRunning)
                ) || matches!(
                    notice,
                    Some(
                        RecoveryNotice::FreshReplicaFailed
                            | RecoveryNotice::FreshReplicaStarted { .. }
                    )
                );
                this.recovery_notice = notice;
                cx.notify();
                if set_aside_ended {
                    this.request_requery(cx);
                }
            }
            let report_generation = this
                .generation
                .as_ref()
                .map(|generation| generation.load(Ordering::Relaxed))
                .unwrap_or(0);
            let valuation_generation = this
                .valuation_generation
                .as_ref()
                .map(|generation| generation.load(Ordering::Relaxed))
                .unwrap_or(0);
            // "Enabled only" reads the strategies replica, which commits through its own writer
            // and moves no report generation. Folded in only while the switch is on, a checkbox
            // flipped on the core — or a core's replica arriving — refreshes the rows on the next
            // report commit instead of waiting for a filter edit.
            let strategies_generation = if this.enabled_strategies_only {
                moon_core::strat_db::generation()
            } else {
                0
            };
            let current = report_generation
                .wrapping_add(valuation_generation)
                .wrapping_add(strategies_generation);
            // A refusal re-reads through the same gate as a commit: a visible panel reads at its
            // render's query boundary, a hidden one waits for its host to come back.
            if current != this.last_gen || !refused.is_empty() {
                this.last_gen = current;
                this.requery_on_generation(cx);
            }
            // The valuation mode is application-wide and is edited in Settings, so it changes from
            // outside this panel entirely — nothing here can notice the edit as it happens. It
            // moves no generation — a mode switch changes no rows — so it is compared separately,
            // and it requeries rather than merely repainting: the numbers themselves change.
            let mode = this.backend.read(cx).valuation_mode();
            if mode != this.last_valuation_mode {
                this.last_valuation_mode = mode;
                this.request_requery(cx);
            }
            // A renamed core: its rows are read again under the new name, and the strategy list,
            // whose metadata is refreshed on a slower clock, takes the name here.
            let names = this.backend.read(cx).report_core_names();
            if adopt_core_names(&mut this.last_core_names, names, &mut this.cores) {
                this.queue_strategy_select_sync(true, cx);
                this.sync_standalone_window_title(cx);
                this.request_requery(cx);
            }
            // Health is polled beside the data generation but never triggers a query: a stall
            // changes no rows, and re-running the report on each visible health transition would
            // turn a broken provider into needless full-table scans.
            let mut last = this.last_status_rev;
            let refreshed = this
                .backend
                .read(cx)
                .valuation
                .as_ref()
                .and_then(|valuation| valuation.status_if_changed(&mut last));
            if let Some(status) = refreshed {
                this.last_status_rev = last;
                this.valuation_status = status;
                cx.notify();
            }
            // A newly adopted core offset moves every date this panel prints AND the bounds its
            // period filter is built from, so it is compared and repainted here rather than polled
            // by the render path. Compare-then-notify, like every other counter above: the
            // backend wakes far more often than a core adopts an offset.
            let revision = this.backend.read(cx).report_axis_rev(&this.display_zone);
            if revision != this.last_axis_rev {
                this.last_axis_rev = revision;
                let axis = this.backend.read(cx).report_axis_arc(&this.display_zone);
                if axis != this.axis {
                    this.axis = axis;
                    this.request_requery(cx);
                    cx.notify();
                }
            }
        })
        .until_release(cx);

        let workspace_revision = backend.read(cx).workspace_revision();
        cx.observe(&workspace_revision, |this, _revision, cx| {
            if this.standalone {
                return;
            }
            let lifecycle_changed = this.sync_open_positions(cx);
            // Leaving Auto takes the From/To fields off a docked tab while the panel lives on. A
            // typed day must not keep filtering the table from fields nobody can see or clear, so
            // it is dropped here; the fields themselves are emptied on the next render, which
            // holds the window `write_bound` needs.
            let dates_cleared = this.clear_hidden_date_bounds(cx);
            if this.date_bounds_visible(this.backend.read(cx)) != this.dates_rendered {
                cx.notify();
            }
            let scope = this.report_scope(this.backend.read(cx));
            // Dropped bounds change the row set exactly like a new scope does, so they take the
            // same clear-and-requery path below.
            if scope == this.last_workspace_scope && !dates_cleared && !lifecycle_changed {
                return;
            }
            let period_bucket =
                period_bucket_for_scope(this.workspace_scope(this.backend.read(cx)).as_ref());
            if period_bucket != this.last_period_bucket {
                this.last_period_bucket = period_bucket;
                // Only an instance with its own filters can keep typed dates across buckets.
                if (!this.block.owns_display() || !this.uses_typed_period())
                    && let Some(stored) = this
                        .block_filters(this.backend.read(cx), &filters_ctx_id(this.detached))
                        .as_ref()
                {
                    this.period = apply_period_from_prefs(stored, period_bucket, this.period);
                }
            }
            // Never label already-published rows from another core with the new pinned selector.
            this.data = LoadState::default();
            this.selection.clear();
            this.last_strategy_scope = None;
            this.request_requery(cx);
        })
        .until_release(cx);

        let core_filter_revision = backend.read(cx).core_filter_revision();
        cx.observe(&core_filter_revision, |this, _revision, cx| {
            this.adopt_broadcast_core_filter(cx)
        })
        .until_release(cx);

        // Zone identity changes are rare and have their own revision so report commits do not
        // repaint every civil-time consumer. Manual bounds remain absolute instants; only their
        // picker text is rewritten. Presets requery because their civil-day boundaries move.
        let display_time_revision = backend.read(cx).display_time_revision.clone();
        cx.observe(&display_time_revision, |this, _revision, cx| {
            let zone = moon_core::util::display_time::zone_or_utc(
                this.backend.read(cx).header_clock_zone(),
            );
            if zone == this.display_zone {
                return;
            }
            this.display_zone = zone.clone();
            // The axis carries the zone as well as the offsets, so a zone change invalidates the
            // cached copy even though nothing was measured.
            this.axis = this.backend.read(cx).report_axis_arc(&zone);
            this.last_axis_rev = this.backend.read(cx).report_axis_rev(&zone);
            this.display_zone_fields_dirty = true;
            this.natural_widths.clear();
            if this.period == Period::All {
                cx.notify();
            } else {
                // A preset's civil bounds changed. Do not render rows from the old zone under
                // the new preset label while the replacement query is in flight.
                this.data = LoadState::default();
                this.request_requery(cx);
            }
        })
        .until_release(cx);

        // Never touched by the user means on: the pane is what makes a long comment readable.
        // Seeded for the docked host; `mark_table_detached` re-reads the detached one.
        let show_comment = true;
        // Refusals that predate the panel answered a selection it never made: they are the
        // baseline, not news.
        let seen_row_rejections: HashMap<u64, u64> =
            row_rejection_counts(backend.read(cx)).into_iter().collect();
        let mut this = Self {
            block: crate::persistence::table_persist::TableBinding::new(block, backend.read(cx)),
            backend,
            display_zone,
            // Seeded from the backend rather than left as the identity: a panel opened on a fleet
            // whose offsets were measured in an earlier session must render corrected times on its
            // FIRST paint, not on the first backend wake after it.
            axis: seeded_axis,
            last_axis_rev,
            display_zone_fields_dirty: false,
            group,
            generation,
            valuation_generation,
            valuation_status,
            recovery_notice: db::report_recovery::status(),
            last_gen,
            last_status_rev,
            last_valuation_mode: seeded_valuation_mode,
            last_core_names: seeded_core_names,
            cores,
            strategies,
            available_strategy_keys,
            cols: Rc::new(init_cols),
            data: LoadState::default(),
            sort_key,
            sort_desc,
            sel_cores: initial_selected_cores,
            overview_cores: HashSet::new(),
            selected_strategies,
            strategy_select,
            strategy_catalog,
            strategy_search,
            strategy_select_items_dirty: false,
            strategy_select_locale: rust_i18n::locale().to_string(),
            strategy_select_selection_dirty: false,
            strategy_name_mask,
            strategy_name_mask_input,
            coin,
            coin_query,
            coin_popup_open: false,
            scoped_coin,
            exact_coins,
            coin_expanded: HashSet::new(),
            from,
            from_query: None,
            to,
            to_query: None,
            bounds_pending: false,
            side: scope
                .as_ref()
                .map(|scope| scope.side)
                .unwrap_or(SideFilter::All),
            period: if scope.is_some() {
                Period::All
            } else {
                Period::Today
            },
            last_period_bucket: ReportPeriodBucket::Single,
            last_workspace_scope: None,
            kind: scope
                .as_ref()
                .map(|scope| ReportKind::from_filter(scope.emulator))
                .unwrap_or(ReportKind::Real),
            deleted_only: false,
            // Off by default (#1628): an absent stored value shows every trade, as before.
            enabled_strategies_only: false,
            // On unconditionally, including for a scoped panel where `scoped` below makes the
            // value dormant: one default everywhere beats a field whose seed depends on a host
            // class it does not describe.
            show_open: true,
            autopilot: false,
            // Close date, what the period has always filtered on; dormant in a scoped panel for
            // the same reason as `show_open` above.
            period_basis: db::PeriodBasis::CloseDate,
            scoped: scope.is_some(),
            legacy_comment: show_comment,
            show_comment,
            comment_metadata_loaded: false,
            preference_revisions: expected_revisions,
            scope_control,
            wrap_fit: crate::controls::wrap_fit::WrapFit::default(),
            dates_rendered: false,
            selection: ReportSelection::default(),
            seen_row_rejections,
            double_click: double_click::RowDoubleClick::default(),
            needs_query: true,
            query_inflight: false,
            query_seq: 0,
            last_query_start: None,
            generation_refresh: query::GenerationRefreshGate::default(),
            preview_timer: None,
            last_metadata_at: None,
            last_strategy_scope: None,
            legacy_visible: visible.clone(),
            visible,
            table_state,
            col_order_cache,
            widths_id,
            natural_widths: NaturalWidthsCache::default(),
            detached: false,
            standalone: false,
            standalone_window: None,
            dock: None,
            filter_focus: cx.focus_handle(),
            focus: cx.focus_handle(),
        };
        // A group Report created while a filter is on air joins it, before its first query rather
        // than after. A scoped one is the strategy- or coin-scoped standalone window in the making —
        // its core and subject are already chosen, and `mark_standalone` has not run yet to say so.
        if let Some(scope) = scope {
            this.set_scope_bounds(&scope, window, cx);
        } else {
            this.adopt_broadcast_core_filter(cx);
        }
        // Before the first render, so the query that render issues is already the restored one.
        // The panel is built docked here; a window re-reads under its own context in
        // `mark_table_detached`.
        if !this.scoped {
            this.observe_block(cx);
            if this.block.entry(this.backend.read(cx)).is_some() {
                this.apply_ctx_columns(cx);
                this.load_block_order(cx);
                this.show_comment = this
                    .block_comment(this.backend.read(cx))
                    .unwrap_or(this.show_comment);
            }
        }
        this.restore_persisted_filters(cx);
        this.sync_open_positions(cx);
        this.last_workspace_scope = this.report_scope(this.backend.read(cx));
        this.load_initial_metadata(expected_revisions, allow_app_visible, cx);
        this
    }

    /// Replace the standalone window's exact strategy or coin and inherited Analytics filters.
    ///
    /// Args:
    ///     scope: Replacement exact strategy or coin, date, side, and emulator filters.
    ///     window: Existing standalone Report window.
    ///     cx: Panel context used to update inputs and request one query.
    ///
    /// Returns:
    ///     Nothing; row selection is cleared and the coin field takes the scope's own text (empty
    ///     for a strategy), while Analytics ownership keeps durable host filters bypassed.
    pub(crate) fn apply_scope(
        &mut self,
        scope: ReportScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_scope_bounds(&scope, window, cx);
        let core_uid = scope.core_uid();
        let coin_text = scope.coin_field_text();
        self.sel_cores = scope.selected_cores();
        self.exact_coins = scope.exact_coins();
        self.selected_strategies = scope.strategy().map(|strategy| HashSet::from([strategy]));
        if let ReportScopeSubject::Strategy { key, name } = scope.subject {
            upsert_strategy_choice(&mut self.strategies, key, name);
        }
        self.group = report_group_for_core(&self.backend, core_uid, cx);
        self.queue_strategy_select_sync(true, cx);
        self.side = scope.side;
        self.kind = ReportKind::from_filter(scope.emulator);
        self.period = Period::All;
        self.deleted_only = false;
        // The scope names one strategy to read; a leftover "enabled only" would empty the window
        // whenever that strategy is unchecked or deleted today.
        self.enabled_strategies_only = false;
        self.scoped = true;
        // `show_open` is deliberately NOT written here: `scoped` already forces
        // `RowScope::Closed` for this window at the one composition point, so writing it too would
        // be a second enforcement of one rule — and the user's dormant toolbar value must survive
        // the scope handover, since this window is a singleton reused across scopes.
        self.selection.clear();
        // Mirror first, so the Change event `set_value` emits below finds it already matching.
        self.coin_query = coin_text.clone();
        self.scoped_coin = (!coin_text.is_empty()).then(|| coin_text.clone());
        self.coin_popup_open = false;
        self.coin.update(cx, |input, input_cx| {
            input.set_value(coin_text, window, input_cx)
        });
        self.request_requery(cx);
    }

    /// Show both inclusive bounds in the minutes used to query this scope.
    fn set_scope_bounds(
        &mut self,
        scope: &ReportScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let minute = |secs: i64| secs.div_euclid(date_range::MINUTE) * date_range::MINUTE;
        self.from_query = scope.date_from.map(minute);
        self.to_query = scope.date_to.map(minute);
        self.display_zone_fields_dirty = true;
        self.sync_display_zone_fields(window, cx);
    }

    /// Write one bound into its field, restoring that edge's default clock time when cleared.
    ///
    /// Args:
    ///     bound: Which edge is being written.
    ///     value: New bound, or `None` to empty the field.
    ///     window: Window forwarded to the picker's calendar.
    ///     cx: Panel context.
    ///
    /// Returns:
    ///     Nothing; the `Change` this emits is absorbed by `apply_bound_change`, which sees the
    ///     mirror already matching and requests no extra query.
    pub(super) fn write_bound(
        &mut self,
        bound: Bound,
        value: Option<jiff::civil::DateTime>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picker = match bound {
            Bound::From => self.from.clone(),
            Bound::To => self.to.clone(),
        };
        picker.update(cx, |state, state_cx| {
            state.set_value(value, window, state_cx);
            if value.is_none() {
                state.set_time(bound.default_time(), state_cx);
            }
        });
    }

    /// Mirror a bound field's new value into the filter and requery.
    ///
    /// Args:
    ///     bound: Which edge changed.
    ///     value: The field's new value, or `None` while it is empty.
    ///     picker: The field itself, used to restore its default clock time after a clear.
    ///     cx: Panel context.
    ///
    /// Returns:
    ///     Nothing; an unchanged value requests no query, which is what keeps a programmatic
    ///     write from queueing a second read of the same filter.
    pub(super) fn apply_bound_change(
        &mut self,
        bound: Bound,
        value: Option<jiff::civil::DateTime>,
        picker: Entity<MoonDateTimePickerState>,
        cx: &mut Context<Self>,
    ) {
        let zone = self.bound_zone();
        let slot = match bound {
            Bound::From => &mut self.from_query,
            Bound::To => &mut self.to_query,
        };
        // A queued Change from set_value must keep the same occurrence of a repeated hour.
        if value.is_some() && slot.and_then(|s| date_range::dt_of_secs(s, &zone)) == value {
            return;
        }
        let secs = value.and_then(|dt| date_range::secs_of_dt(dt, &zone, bound));
        if *slot != secs {
            *slot = secs;
            if secs.is_some() {
                // Assigned, never persisted. This "all" is a consequence of the typed date, not a
                // preset the user picked, and the dates themselves are not stored — persisting it
                // would silently replace the last real menu choice with one nobody made.
                self.period = Period::All;
            }
            // While the popup is open the user is still composing the bound; the query waits for
            // the close so a spun drum cannot issue one read per step.
            if picker.read(cx).is_open() {
                self.bounds_pending = true;
                cx.notify();
            } else {
                self.request_requery(cx);
            }
        }
        // Clearing resets the picker's clock to midnight; the "to" field must go back to the END
        // of a day, or the next day picked there would select only its first minute. Guarded on
        // the current time so the `Change` this emits cannot re-enter forever.
        let default = bound.default_time();
        if value.is_none() && picker.read(cx).time() != default {
            picker.update(cx, |state, state_cx| state.set_time(default, state_cx));
        }
    }

    /// Rewrite picker civil values after a selected-zone change without moving their instants.
    ///
    /// Args:
    ///     window: Window required by the retained picker states.
    ///     cx: Panel context used to update picker entities.
    ///
    /// Returns:
    ///     Nothing; absolute query bounds remain unchanged.
    pub(super) fn sync_display_zone_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.display_zone_fields_dirty {
            return;
        }
        self.display_zone_fields_dirty = false;
        let from = self
            .from_query
            .and_then(|secs| date_range::dt_of_secs(secs, &self.bound_zone()));
        let to = self
            .to_query
            .and_then(|secs| date_range::dt_of_secs(secs, &self.bound_zone()));
        self.write_bound(Bound::From, from, window, cx);
        self.write_bound(Bound::To, to, window, cx);
    }

    /// Drop typed From/To bounds that this host no longer draws.
    ///
    /// Only an Auto dock tab can lose its date fields while the panel lives on: the same instance
    /// stays docked when the group switches back to Classic. The bounds are never persisted, so
    /// clearing them loses nothing a restart would have kept. The `All` a typed bound forced on the
    /// period menu goes with them: the menu returns to the stored preset, the user's last real
    /// choice, as a restart would. An open calendar is closed, since its field is no longer drawn.
    /// The pickers are emptied through `sync_display_zone_fields` on the next render, because
    /// writing a picker's value needs a window.
    ///
    /// Args:
    ///     cx: Panel context used to read the group's workspace mode and stored filters.
    ///
    /// Returns:
    ///     `true` when a bound was dropped and the caller must requery.
    pub(super) fn clear_hidden_date_bounds(&mut self, cx: &mut Context<Self>) -> bool {
        if self.date_bounds_visible(self.backend.read(cx))
            || (self.from_query.is_none() && self.to_query.is_none())
        {
            return false;
        }
        self.from_query = None;
        self.to_query = None;
        if let Some(stored) = self
            .block_filters(self.backend.read(cx), &filters_ctx_id(self.detached))
            .as_ref()
        {
            self.period = apply_period_from_prefs(stored, self.last_period_bucket, self.period);
        }
        self.bounds_pending = false;
        for picker in [self.from.clone(), self.to.clone()] {
            picker.update(cx, |state, state_cx| state.set_open(false, state_cx));
        }
        self.display_zone_fields_dirty = true;
        true
    }

    /// Schedule synchronization of the retained strategy combobox on its next render.
    ///
    /// Args:
    ///     refresh_items: Whether core/strategy metadata changed and groups must be rebuilt.
    ///     cx: Panel context used to request a render with a live window handle.
    ///
    /// Returns:
    ///     Nothing; repeated requests coalesce before element construction.
    pub(super) fn queue_strategy_select_sync(
        &mut self,
        refresh_items: bool,
        cx: &mut Context<Self>,
    ) {
        self.strategy_select_items_dirty |= refresh_items;
        self.strategy_select_selection_dirty = true;
        cx.notify();
    }

    /// Apply queued strategy metadata and selection changes with the owning window available.
    ///
    /// Args:
    ///     window: Owning window required by the MoonUI combobox replacement API.
    ///     cx: Panel render context used to update the retained entity.
    ///
    /// Returns:
    ///     Nothing; selected values outside the retained query remain selected by exact identity.
    pub(super) fn flush_strategy_select_sync(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The selector keeps its rows as text, so a language switch rebuilds the two fixed ones.
        self.strategy_select_items_dirty |= locale_moved(&mut self.strategy_select_locale);
        if !self.strategy_select_items_dirty && !self.strategy_select_selection_dirty {
            return;
        }
        if self.strategy_select_items_dirty {
            let ordered_cores = ordered_strategy_cores(
                &self.strategies,
                &self.cores,
                &self.backend.read(cx).config,
            );
            let groups = strategy_groups(
                &self.strategies,
                &ordered_cores,
                &t!("report.all_strategies"),
                &t!("analytics.manual_orders"),
            );
            self.strategy_catalog =
                ReportStrategyDelegate::catalog(groups, self.available_strategy_keys.clone());
        }
        let selected = self
            .strategy_catalog
            .selected_indices(self.selected_strategies.as_ref());
        let unfiltered = ReportStrategyDelegate::unfiltered(
            self.strategy_catalog.clone(),
            self.selected_strategies.as_ref(),
            self.strategy_search.clone(),
        );
        let filtered = ReportStrategyDelegate::new(
            self.strategy_catalog.clone(),
            self.selected_strategies.as_ref(),
            self.strategy_search.clone(),
        );
        self.strategy_select.update(cx, |select, select_cx| {
            // Synchronize against a full delegate, then restore the retained filtered view. The
            // selection snapshot keeps item values even when their rows are outside the query.
            select.set_items(unfiltered, window, select_cx);
            select.set_selected_indices(selected, window, select_cx);
            select.set_items(filtered, window, select_cx);
        });
        self.strategy_select_items_dirty = false;
        self.strategy_select_selection_dirty = false;
    }

    /// Return retained table state for the detached window's automatic-width reset button.
    pub(crate) fn table_state(&self) -> Entity<MoonDataTableState> {
        self.table_state.clone()
    }

    /// Apply this host context's stored toolbar filters over the current ones.
    ///
    /// Synchronous: the layout is already in memory, so restoration needs no background read and
    /// therefore cannot land after a query has already gone out under the defaults. In the
    /// constructor that is what keeps the toolbar and the first result set describing the same
    /// filter — the first query is issued from the panel's first active render, well after this.
    ///
    /// A strategy- or coin-scoped panel is skipped whole: its filters belong to the strategy or
    /// coin it was opened for. A missing field, and a missing entry, leave the current value standing rather than
    /// resetting it — so a panel that changes host context and finds nothing stored there keeps
    /// what it was showing. That is deliberately UNLIKE its neighbours in the same key space: an
    /// unwritten `:win` context resets widths and columns to their defaults, but resetting a
    /// FILTER would silently change which trades a window shows the moment it is detached, so the
    /// first detach inherits and only an edit made in the window writes a `:win` entry of its own.
    ///
    /// Args:
    ///     cx: Mutable panel context used to read storage and synchronize the retained mask input.
    ///
    /// Returns:
    ///     Whether any filter actually changed, so the caller can decide about a requery.
    pub(super) fn restore_persisted_filters(&mut self, cx: &mut Context<Self>) -> bool {
        if self.scoped {
            return false;
        }
        let period_bucket =
            period_bucket_for_scope(self.workspace_scope(self.backend.read(cx)).as_ref());
        self.last_period_bucket = period_bucket;
        let Some(stored) =
            self.block_filters(self.backend.read(cx), &filters_ctx_id(self.detached))
        else {
            return false;
        };
        let current = ReportFilterSet {
            side: self.side,
            kind: self.kind,
            deleted_only: self.deleted_only,
            show_open: self.show_open,
            period_basis: self.period_basis,
            period: self.period,
            strategy_name_mask: self.strategy_name_mask.clone(),
            enabled_strategies_only: self.enabled_strategies_only,
        };
        let mut applied = applied_filters(&stored, period_bucket, current.clone());
        if self.uses_typed_period() {
            applied.period = Period::All;
        }
        // Restored verbatim; a set that no longer intersects the Overview scope falls back to the
        // whole scope at every read, so it can never empty the Report.
        let overview_cores: HashSet<u64> = stored
            .overview_cores
            .as_deref()
            .map(|cores| cores.iter().copied().collect())
            .unwrap_or_else(|| self.overview_cores.clone());
        let narrowing_changed = overview_cores != self.overview_cores;
        self.overview_cores = overview_cores;
        // One whole-struct compare rather than six clauses, so another filter added to the set
        // cannot be forgotten here and silently suppress the host-change requery.
        let changed = applied != current;
        let changed = changed || narrowing_changed;
        self.side = applied.side;
        self.kind = applied.kind;
        self.deleted_only = applied.deleted_only;
        self.show_open = applied.show_open;
        self.period_basis = applied.period_basis;
        self.period = applied.period;
        self.strategy_name_mask = applied.strategy_name_mask;
        self.enabled_strategies_only = applied.enabled_strategies_only;
        let mask = self.strategy_name_mask.clone();
        self.strategy_name_mask_input
            .update(cx, |input, input_cx| input.sync_value(mask, input_cx));
        changed
    }

    /// Switch a newly created detached panel to its `:win` persistence context.
    ///
    /// Reload widths, visible columns, and the comment preference for detached mode, and enable the
    /// manual date controls (which an Auto dock tab draws too, see `date_bounds_visible`).
    ///
    /// Toolbar filters use the same separate key but a different missing-entry rule: the first
    /// detach inherits the docked panel's current filters rather than resetting them. Once a
    /// `:win` entry exists, it wins and may legitimately change which trades the window shows, so
    /// applying a different stored set requests fresh rows.
    pub(crate) fn mark_table_detached(&mut self, cx: &mut Context<Self>) {
        self.detached = true;
        self.autopilot = false;
        self.widths_id = self.block.table_id("report-table-v2", true);
        let mut saved =
            crate::persistence::table_persist::saved(self.backend.read(cx), &self.widths_id);
        complete_widths(&mut saved, &self.cols);
        let order_id = self.widths_id.clone();
        let order_backend = self.backend.clone();
        let live: Vec<String> = self.cols.iter().cloned().collect();
        self.table_state.update(cx, |s, c| {
            s.column_widths = saved;
            let live_refs: Vec<&str> = live.iter().map(String::as_str).collect();
            s.column_order = crate::persistence::table_persist::restored_order(
                order_backend.read(c),
                &order_id,
                &live_refs,
            );
            c.notify();
        });
        self.apply_ctx_columns(cx);
        // Unlike the widths and the comment pane, these are FILTERS: adopting the window context's
        // set changes which trades the panel shows, so the result must be re-read rather than
        // relabelled.
        if self.block.writes_block(self.backend.read(cx)) {
            self.load_block_order(cx);
        }
        if self.restore_persisted_filters(cx) {
            self.request_requery(cx);
        }
        if self.comment_metadata_loaded {
            self.reload_comment_preference(
                true,
                self.show_comment,
                self.preference_revisions.comment,
                cx,
            );
        }
        cx.notify();
    }

    /// Enable the dedicated Report title bar while retaining detached table controls.
    ///
    /// Args:
    ///     window: Standalone Report window.
    ///     persist_bounds: Whether this is the singleton that owns saved Report geometry.
    ///     cx: Panel context used to restore detached widths and repaint.
    ///
    /// Returns:
    ///     Nothing.
    pub(crate) fn mark_standalone(
        &mut self,
        window: &mut Window,
        persist_bounds: bool,
        cx: &mut Context<Self>,
    ) {
        self.mark_table_detached(cx);
        self.standalone = true;
        self.standalone_window = Some(window.window_handle());
        if persist_bounds {
            cx.observe_window_bounds(window, |this, window, cx| {
                let geom = crate::window::windowing::window_geom_rect(window, cx);
                this.backend.update(cx, |backend, _| {
                    let geom = geom.keeping_display_of(backend.layout.report_window);
                    if backend.layout.report_window != Some(geom) {
                        backend.layout.report_window = Some(geom);
                        backend.layout_dirty = true;
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Restore new columns to all per-context sets before either migration capture or
    /// panel construction. The layout stores both the sets and their completion marker.
    pub(crate) fn migrate_ctx_visible(
        layout: &mut moon_core::config::WindowLayout,
        base: &str,
    ) -> bool {
        if layout.report_columns_migration.unwrap_or(0) >= REPORT_COLUMNS_MIGRATION {
            return false;
        }
        migrate_visible_sets(&mut layout.table_visible_columns, &format!("{base}:"));
        layout.report_columns_migration = Some(REPORT_COLUMNS_MIGRATION);
        true
    }

    /// Only All delegates the period to typed bounds. A menu pick can leave dormant dates.
    pub(super) fn uses_typed_period(&self) -> bool {
        self.period == Period::All && (self.from_query.is_some() || self.to_query.is_some())
    }

    /// Invalidate outstanding preference loads when the dock changes its visible set.
    fn follow_columns(&mut self, cx: &mut Context<Self>) {
        self.preference_revisions.visible = self.preference_revisions.visible.wrapping_add(1);
        self.apply_ctx_columns(cx);
    }

    /// Apply a saved per-context visible-column set for `widths_id`, when non-empty.
    ///
    /// Docked `:dock` and detached `:win` modes have distinct shared-storage entries. An empty set
    /// leaves the current selection intact rather than producing an empty table.
    pub(super) fn apply_ctx_columns(&mut self, cx: &App) {
        if let Some(keys) = self.block.visible(self.backend.read(cx), &self.widths_id) {
            let set: HashSet<String> = keys.into_iter().collect();
            if !set.is_empty() {
                self.visible = set;
            }
        }
    }

    /// Save visible columns in runtime table order to per-context storage under `widths_id`.
    ///
    /// Called through [`Self::persist_visible`] after column-menu changes. An empty set is not
    /// written, so an older non-empty per-context entry remains available and can override the empty
    /// `app_meta` set when the panel is recreated.
    pub(super) fn save_ctx_columns(&self, cx: &mut App) {
        let keys: Vec<String> = self
            .cols
            .iter()
            .filter(|c| self.visible.contains(c.as_str()))
            .map(|c| c.to_string())
            .collect();
        if !keys.is_empty() {
            self.block.set_visible(
                &self.backend,
                Some(&self.sel_cores),
                &self.widths_id,
                keys,
                cx,
            );
        }
    }

    /// Drop removed column ids from the in-memory drag order and append columns the schema gained.
    ///
    /// Uses the order already on the table, not a fresh read of the layout: a drag since the last
    /// flush is the order to keep. An empty order stays empty, so a report the user never dragged
    /// still follows `DISPLAY_COLUMNS`. Notifies only when the list changes, which is what arms
    /// [`crate::persistence::table_persist::persist_order`].
    ///
    /// Args:
    ///     cx: Panel context used to update the table state.
    ///
    /// Returns:
    ///     Nothing.
    pub(super) fn reconcile_column_order(&mut self, cx: &mut Context<Self>) {
        if self.cols.is_empty() {
            return;
        }
        let live: Vec<&str> = self.cols.iter().map(String::as_str).collect();
        self.table_state.update(cx, |state, cx| {
            let stored: Vec<String> = state
                .column_order
                .iter()
                .map(|key| key.to_string())
                .collect();
            let next: Vec<SharedString> =
                crate::persistence::table_persist::merge_column_order(&stored, &live)
                    .into_iter()
                    .map(SharedString::from)
                    .collect();
            if state.column_order != next {
                state.column_order = next;
                if self.block.writes_block(self.backend.read(cx)) {
                    self.col_order_cache.clone_from(&state.column_order);
                }
                cx.notify();
            }
        });
    }

    /// Return visible columns in runtime-schema order for stable rendering and persistence.
    pub(super) fn visible_cols(&self) -> Vec<&str> {
        self.cols
            .iter()
            .filter(|c| self.visible.contains(c.as_str()))
            .map(|c| c.as_str())
            .collect()
    }

    /// Persist visible columns to `app_meta` and, when non-empty, the dock/window table descriptor.
    ///
    /// `app_meta` records an empty set, but [`Self::save_ctx_columns`] deliberately leaves any older
    /// per-context descriptor unchanged in that case.
    pub(super) fn persist_visible(&mut self, cx: &mut App) {
        self.preference_revisions.visible = self.preference_revisions.visible.wrapping_add(1);
        let visible = self
            .visible_cols()
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        if !self.block.writes_block(self.backend.read(cx)) {
            schedule_report_preference(cx, ReportPreferenceWrite::Visible(visible));
        }
        self.save_ctx_columns(cx);
    }
}

#[cfg(test)]
mod tests;
