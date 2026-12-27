//! Strategies window for inspecting and editing each connected core's strategies.
//! The separate OS window contains tree, versions, schema-section, and parameter panels. Its
//! core/folder/strategy tree optionally groups cores by venue and supports search, an active-only
//! display preference, staged checkboxes, and start/stop Apply; schema sections dim inactive
//! entries, while parameter rows support read-only, YES/NO, and long values in a selected section
//! or a persisted, virtualized full-mode list. Field and section dependencies load from
//! `assets/param_deps.toml` through [`rules`] and hot-reload only when `MOON_STRATEGY_RULES_HOT_RELOAD`
//! is set.
//! The view reads the live per-core Backend store, and Apply sends checkbox changes plus start/stop
//! through `session.apply_strategies`.

mod actions;
mod adjusted;
mod distribution;
mod fields;
mod filter;
mod forget;
mod full_params;
pub(crate) mod logic;
mod overview;
mod param_entries;
mod params;
pub(crate) mod right_tab;
mod rules;
mod section_clip;
pub(crate) mod sections;
mod selection;
mod session;
pub(crate) mod settings;
mod split;
mod state;
// The Analytics tuner shares the tree's core-local edit-date formatting.
pub(crate) mod tree;
pub(crate) mod triggers;
mod version_facts;
mod versions;
mod window;

use sections::section_display_title;
use split::{PanelResizeDrag, PanelSplit};
use tree::pane_cache::{LeftPaneFrame, PaneCache};
pub(crate) use window::StrategyRevealRequest;
pub(crate) use window::{RevealField, open_goto_field, open_goto_named_field};
pub use window::{RevealTarget, open, open_goto, open_goto_version, reveal_name};
use window::{STRATEGIES_HEADER_H, strategies_header};

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonAlert, MoonBackgroundPolicy, MoonBadge, MoonBadgeVariant, MoonButton, MoonButtonSize,
    MoonButtonVariant, MoonCheckbox, MoonColorPicker, MoonColorPickerEvent, MoonColorPickerState,
    MoonDropdown, MoonInput, MoonInputEvent, MoonInputState, MoonMenuItem, MoonPalette,
    MoonScrollbarVisibility, MoonSegmentItem, MoonSegmentedControl, MoonTextArea,
    MoonTextAreaEvent, MoonTextAreaState, MoonTone, MoonTreeEvent, MoonTreeItem, MoonTreeState,
    MoonVirtualList, MoonVirtualListScrollHandle, MoonWindowExt as _, MoonWindowFrame, Root,
    h_flex, v_flex,
};

use crate::design::{moon, moon_alpha};
use crate::{Backend, design};
use moon_core::feed::{
    SchemaField, SchemaFieldUi, SchemaSection, StrategyEditNote, StrategyEditPhase,
    StrategyEditResult, StrategyEditRow, StrategyFieldChange, StrategyRow,
};
use moon_core::session::{CoreId, CoreStore};
use moon_core::strategy_query::StrategyQuery;
use rust_i18n::t;

use filter::StrategyFilter;
use logic::*;
use rules::{Rules, Values};
use settings::StrategiesPrefs;

pub(crate) use adjusted::adjusted_diff_suffix;
pub(crate) use session::StrategiesSessionState;

pub type Key = (CoreId, u64);
type FieldEditKey = (CoreId, u64, String);

/// State and renderer for the four-panel Strategies window.
pub struct StrategiesView {
    backend: Entity<Backend>,
    /// IANA zone selected by the shared header clock for user-facing version dates.
    display_zone: jiff::tz::TimeZone,
    /// Search input whose value is synchronized into the filter.
    search: Entity<MoonInputState>,
    /// Tree filters for kind, direction, and search text synchronized from the input.
    filter: StrategyFilter,
    /// Resolved persisted display preferences for grouping, active-row visibility, and parameter mode.
    prefs: StrategiesPrefs,
    /// UI-thread edge proving exchange logos were prewarmed off the tree render path.
    exchange_logos_ready: bool,
    /// Whether the settings popover is open in this process.
    settings_open: bool,
    /// Cores this window may show, from whichever authority scoped it — the singleton Auto
    /// owner's effective scope, or the Classic viewing preset's membership. `None` leaves the
    /// all-core tree authoritative. Also confines write actions, by consequence: a core the tree
    /// never rendered cannot be selected, staged or dragged.
    workspace_cores: Option<Vec<CoreId>>,
    /// Scope marker over the tree's live-session universe, refreshed alongside `workspace_cores`.
    /// It intentionally excludes disconnected configured cores that `workspace_cores` retains.
    /// `None` whenever nothing is scope-bound; feeds the tree's `HiddenByPreset` empty state.
    scope_marker: Option<crate::workspace::scope_marker::ScopeMarker>,
    /// Order-sensitive fold of the live session ids the marker above was last counted over.
    ///
    /// The marker's universe is live sessions, which move on connect and disconnect — neither of
    /// which raises a workspace revision, and neither of which shows up in `strategies_sig` when
    /// the core in question is one the preset HIDES. This is the cheap signal that says the
    /// expensive recount is worth paying for; the recount itself walks the group.
    session_roster_sig: u64,
    /// Primary strategy key supplying the schema and sections.
    selected: Option<Key>,
    /// Multi-selection used for highlighting and merged parameter display.
    sel: HashSet<Key>,
    /// Versions-panel state for history and an optional persisted read-only snapshot selection.
    /// No selected snapshot means the panels display the live strategy.
    versions: versions::VersionsState,
    /// Strategies deleted from cores but retained in the local database, keyed by core.
    /// They appear flat in the tree's Deleted folder because their core paths no longer exist.
    deleted: HashMap<CoreId, Vec<moon_core::strat_db::stats::HeadRow>>,
    deleted_gen: u64,
    /// Advances whenever `deleted` actually changes.
    ///
    /// Separate from `deleted_gen`, which moves when a load STARTS: the load is asynchronous, so its
    /// result lands on a later frame, and a signature keyed on the generation would already have
    /// cached the tree built without it. See [`tree::cache::data_sig`].
    deleted_rev: u64,
    deleted_inflight: bool,
    /// Whether the Deleted branch has been read from the database at least once.
    ///
    /// A reveal that finds no live row must not answer "missing" against a branch that was never
    /// read; `deleted_inflight` alone cannot say so before the first load has even been started.
    deleted_loaded: bool,
    /// Cores whose Deleted folder is expanded.
    expanded_deleted: HashSet<CoreId>,
    /// Resizable tree, versions, and sections widths persisted in `layout.strategies_panels`.
    panels: moon_core::config::layout::StrategiesPanels,
    /// Presentation for this viewport only, separate from the saved splitter.
    tree_layout: split::TreeLayout,
    /// Anchor for Shift range selection.
    anchor: Option<Key>,
    /// Previous frame's flat visible-strategy order used for Shift ranges.
    flat_order: Vec<Key>,
    /// MoonTree state for flattening, virtualization, expansion, and drag-and-drop hitboxes.
    /// Selection and staging remain above; `MoonTreeState` only renders and exposes decorator hitboxes.
    tree_state: Entity<MoonTreeState>,
    /// Selected section index within the strategy kind's schema.
    /// Preserved across strategy changes and reset only when it falls outside the new range.
    selected_section: usize,
    /// Staged checkbox values keyed by core and strategy id.
    /// Sent with Start/Stop Checked and cleared after successful application.
    staged: HashMap<Key, bool>,
    /// Per-core strategy-list indices and shared selected rows, rebuilt on `strategies_rev`.
    row_cache: std::cell::RefCell<HashMap<CoreId, StrategyRowCache>>,
    /// Draft field edits mapping core, strategy id, and field name to the new UI string.
    field_edits: HashMap<FieldEditKey, String>,
    /// Highest `StrategyEditNote::seq` acknowledged in the Adjusted/Superseded banner, per
    /// core: the sequence is generated PER `CoreData`, so a single scalar cursor shared across
    /// cores would suppress another core's lower-sequence notes.
    last_edit_note_seq: HashMap<CoreId, u64>,
    /// Retained single-line editor states for visible or previously visited fields.
    field_inputs: HashMap<String, Entity<MoonInputState>>,
    /// Retained memo/formula editor states for visible or previously visited fields.
    field_memos: HashMap<String, Entity<MoonTextAreaState>>,
    /// Color-field pickers keyed by row id, storing the RGB used to create each state.
    /// External RGB changes recreate the state because it has no silent synchronization; changing
    /// only the hexadecimal alpha prefix does not invalidate this RGB-based cache.
    field_colors: HashMap<String, ([u8; 3], Entity<MoonColorPickerState>)>,
    /// Field whose contextual helper or autocomplete is open.
    focused_field: Option<String>,
    /// Cores the user expanded by hand in the strategy tree — the only expansion that persists.
    expanded_cores: HashSet<CoreId>,
    /// Core opened because the Auto rail selected it, or `None` under Classic and Auto Overview.
    ///
    /// An OVERLAY over [`Self::expanded_cores`], never a member of it: the union is what renders and
    /// what the Expand/Collapse-all caret reads, but only `expanded_cores` reaches
    /// `StrategiesSessionState`, so a rail seed is never inherited by a later window or another scope.
    /// `Option` rather than a set is deliberate — the rail names at most one core, and the type is what
    /// makes a rail move REPLACE the previous seed instead of accumulating it.
    rail_expanded_core: Option<CoreId>,
    /// Auto rail selection last resolved for this view.
    ///
    /// Distinct from the overlay because the overlay is the USER'S to clear: collapsing the seeded
    /// core's caret empties the overlay and deliberately leaves this field alone, so a later
    /// workspace revision that resolves the SAME rail selection recognises it as unchanged and does
    /// not reopen the row. Only a rail selection that actually MOVED — including moving to `None`
    /// under Auto Overview — re-seeds.
    rail_seen_core: Option<CoreId>,
    /// Expanded tree folders keyed by core and path.
    expanded_folders: HashSet<(CoreId, String)>,
    /// Field-dependency rules from `param_deps.toml`, hot-reloaded only with the opt-in environment flag.
    rules: Rules,
    /// Copied strategy or folder source data, retained for cross-core pasting.
    clipboard: Option<tree::ops::Clipboard>,
    /// Names submitted for creation but not yet echoed by the core, keyed by core and name.
    /// Reserving them prevents rapid pastes from reading one store snapshot and generating the same
    /// name repeatedly. An echo or the end of the confirmation window frees a reservation.
    pending_names: HashMap<(CoreId, String), std::time::Instant>,
    /// Click-selected folders and core roots, for highlighting and every set action: copy, cut,
    /// delete, move-to-folder, and paste-into-each. An empty path identifies a core root.
    ///
    /// A strategy selection empties this set; a plain non-root folder click retires strategy
    /// selection. Modified and core-root clicks preserve it, with folders taking paste precedence.
    folder_sel: HashSet<(CoreId, String)>,
    /// The folder node last clicked or keyed to: the Shift anchor for `folder_sel`, and the
    /// keyboard cursor while it is `Some`.
    folder_anchor: Option<(CoreId, String)>,
    /// Pending selection prune for the search text, replaced on every keystroke.
    ///
    /// Pruning is irreversible, so a half-typed query must not drop rows keystroke by keystroke;
    /// dropping the task cancels it.
    search_prune_debounce: Option<Task<()>>,
    /// Search text the last search prune ran against; every prune uses it while a debounce is
    /// pending, so a half-typed query never drops rows through another filter's change.
    settled_search: String,
    /// Search query the selection was last pruned against, so an equivalent edit skips the prune.
    last_pruned_query: Option<StrategyQuery>,
    /// Rows marked by Cut and awaiting the paste that moves them, or `None`.
    ///
    /// Not carried in the session snapshot: a pending cut is a gesture in progress, and one
    /// surviving a window close would let a paste days later move rows the operator forgot about.
    cut: Option<tree::ops::CutOrigin>,
    /// Previous frame's drawn row order, for keyboard navigation over cores and folders.
    ///
    /// Distinct from `flat_order`, which holds strategies alone because Shift ranges over
    /// strategies are what it was built for. Same writer discipline: render owns it.
    nav_order: Vec<tree::ops::NavNode>,
    /// Cross-core cuts whose destination has not confirmed the copies yet.
    ///
    /// The source is retired only once every name comes back, so this is the queue that keeps a
    /// move from becoming a deletion against an echo that never arrived.
    cut_followups: Vec<tree::ui::CutFollowUp>,
    /// Notices raised away from a `Window`, drained by the next render.
    ///
    /// A background echo or a task completion has no `Window` to push a notification through, and
    /// dropping the notice there is exactly the silence this window is being taught not to answer
    /// with.
    pending_notes: Vec<tree::ui::TreeNote>,
    /// Empty UI folders before their first strategy is added, keyed by core and slash-separated path.
    ui_folders: HashSet<(CoreId, String)>,
    /// Strategy orders sent to a core and not yet echoed back by it, keyed by core.
    ///
    /// The tree draws these instead of the core's own sequence until it answers — see
    /// [`tree::reorder`] for why the answer cannot simply be waited for.
    pending_order: HashMap<CoreId, tree::reorder::PendingOrder>,
    /// Active create, rename, or confirmation modal for a tree operation.
    op: Option<tree::ui::TreeOp>,
    /// Create/rename modal input, recreated on each opening to use the current initial value.
    op_input: Option<Entity<MoonInputState>>,
    /// Initial value used when rendering the next `op_input` instance.
    op_input_init: String,
    /// Strategy expected from a core echo after create/paste, keyed by core and name.
    /// Selected in the tree when it arrives, then cleared.
    pending_select: Option<StrategyRevealRequest>,
    /// An id reveal that found no live row while the Deleted branch was still loading.
    ///
    /// The deleted map arrives from a background read, so a request landing before it cannot tell
    /// "deleted" from "never existed". It waits here for the load to finish; the next render
    /// drains it again, and only then is it answered — found in the branch, or reported missing.
    deferred_goto: Option<StrategyRevealRequest>,
    /// Signature of strategy and schema data that materially changes the window.
    last_sig: u64,
    /// Signature of the tree shape last pushed into [`MoonTreeState`]: node ids, labels, folder
    /// flags, expansion, and whether a search is active.
    ///
    /// Re-pushing identical items incurs two deep clones of the item forest inside MoonTree because
    /// `set_items` and `set_expanded` each rebuild its flattened entries. `None` forces the next
    /// frame to push unconditionally.
    ///
    /// Only the SHAPE is cached. Row contents (`NodeData`: selection, staging, checkboxes, order
    /// counts, drag payloads) are rebuilt every frame regardless, so nothing here can render stale.
    last_tree_shape: Option<u64>,
    /// Previous frame's tree adapter, reused while its input signature is unchanged.
    /// See [`tree::cache`] for why a per-frame rebuild is the wrong cost and what keeps it honest.
    tree_cache: Option<tree::cache::TreeCache>,
    /// Previous frame's left-pane derivations: the kinds list, the Start/Stop plan and the footer
    /// label width. Same argument as `tree_cache`, for the rest of the pane — see [`pane_cache`].
    pane_cache: PaneCache,
    /// A key `sync_pending_select` resolved off-frame, waiting for render to scroll to it.
    ///
    /// Selection alone does not bring a row on screen: only `MoonTreeState::scroll_to_item`
    /// does, and it needs the tree's item index, which exists only inside render.
    pending_scroll: Option<Key>,
    /// Whether the operator folded the «Stopped» section at the top of the tree.
    stopped_collapsed: bool,
    /// A core the overview asked to bring on screen, scrolled to by the next render.
    pending_core_scroll: Option<CoreId>,
    /// The group overview, retained while the tree's store signature is unchanged.
    overview_cache: Option<overview::OverviewCache>,
    /// Live `strat-tree-scroll` rectangle shared with an in-flight drag preview.
    ///
    /// Recreating this cell each frame would leave a mid-drag `DragChip` holding an empty
    /// snapshot, hiding the chip forever after the first rebuild. One `Rc` is created in
    /// [`StrategiesView::new`] and written from the tree wrapper's prepaint.
    tree_field_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Retained scroll position of the full-mode parameter list, so a repaint or a mode round-trip
    /// does not jump the reader back to the top.
    params_scroll: MoonVirtualListScrollHandle,
    /// Section the sections panel asked the full-mode list to scroll to, consumed by the next render.
    ///
    /// A one-shot request rather than a comparison against `selected_section`: clicking the section
    /// already on screen must scroll to it again.
    pending_param_scroll: Option<full_params::ParamScroll>,
    /// Field reveal waiting for the selected strategy, including the strategy it named.
    ///
    /// `None` after a reveal that named no field, which also clears a field left by an earlier
    /// one. The params pane consumes it once the schema can name the field.
    pending_field_reveal: Option<full_params::PendingFieldReveal>,
    /// Coins-blacklist reveal currently drawn on the field row.
    field_flash: Option<full_params::FieldFlash>,
    /// Field name the per-section list should scroll to on the next render of that section.
    pending_section_scroll: Option<String>,
    /// Scroll position of the per-section parameter list. Full mode uses [`Self::params_scroll`].
    params_section_scroll: ScrollHandle,
    /// Which of the right side's views is open.
    right_tab: right_tab::RightTab,
    /// The "Triggers" tab: the per-core trigger-key maps and the tab's own state.
    triggers: triggers::TriggersState,
    /// The "WL distribution" tab's cached model.
    dist: distribution::view::DistState,
    focus: FocusHandle,
}

impl Render for StrategiesView {
    /// Render the window with responsive first-run panels and cached structural tree state.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _stall = crate::diag::stall::span(crate::diag::stall::StallKind::Render, "strategies")
            .with_window(|| window.window_handle().window_id().as_u64());
        crate::diag::bump(&crate::diag::STRAT_RENDER);
        crate::hotkeys::restore_root_focus(&self.focus, window, cx);
        // A cross-core cut is settled HERE as well as from the store observer, so a destination
        // core that goes quiet still lets the give-up window expire instead of leaving the source
        // waiting forever.
        self.reconcile_cut_followups(cx);
        // Notices raised without a `Window` — a background echo, a finished purge — are delivered
        // here. OUTSIDE the tree's shape guard on purpose: a notice must not depend on whether the
        // forest happened to change this frame.
        for note in std::mem::take(&mut self.pending_notes) {
            window.push_notification(note.notification(), cx);
        }
        // Drain navigation from an order-line context menu or Orders Strat click before building
        // the tree so filter, expansion, and selection changes appear in this frame.
        // A reveal may precede the echo that publishes the new row. Both immediate and
        // echo-resolved targets feed the same scroll path so selection and visibility stay coupled.
        let direct = self.drain_goto(window, cx);
        // Take the queued target even when a direct request wins; otherwise a later repaint could
        // consume it and move the selection away from the direct request.
        let queued = self.pending_scroll.take();
        let goto = direct.or(queued);

        // The grouped and flat tree modes consume the same connected cores in canonical order.
        let cores = {
            let b = self.backend.read(cx);
            visible_strategy_cores(self, b)
        };

        // Build the owned MoonTree adapter without leaking a store borrow, then synchronize state.
        //
        // Only when the data behind it moved: a hover highlight repaints this window at monitor
        // rate, and rebuilding the whole adapter for it measured 1.0-1.3 ms per frame on a live
        // account. `tree::cache` owns the signature and the argument for why it is complete.
        let tree_timer = crate::diag::timer();
        // Before the signature, because the signature covers the overlay this may drop, and a frame
        // that hashed an overlay it then stopped drawing would cache the wrong tree under it.
        //
        // Here as well as in the backend observer: an unconfirmed order's deadline has to elapse for
        // a core that has gone quiet, and a quiet core is exactly the one that raises no notify.
        if !self.pending_order.is_empty() {
            let backend = self.backend.clone();
            self.reconcile_pending_order(backend.read(cx).session.store());
        }
        // The trigger-key maps, before the tree signature that folds in their revision. Kept only
        // while their tab is open; each core's map is rebuilt only when its strategies or schema
        // revision moved, so a repaint compares two numbers per core.
        if self.right_tab == right_tab::RightTab::Triggers {
            let backend = self.backend.clone();
            let store = backend.read(cx).session.store();
            self.triggers
                .refresh(store, cores.iter().map(|(core, _)| *core));
        }
        let sig = {
            let backend = self.backend.read(cx);
            let store = backend.session.store();
            let venues = backend.session.core_venues();
            tree::cache::data_sig(self, store, &cores, venues, cx)
        };
        let cached = self.tree_cache.as_ref().and_then(|c| c.get(sig));
        let tree_rows = match cached {
            // `flat_order` is not restored: this frame is the only writer, so it already holds the
            // order that belongs to these rows.
            Some(rows) => rows,
            None => {
                crate::diag::bump(&crate::diag::STRAT_TREE_BUILD);
                // Attribute the miss before the entry is replaced: on a busy account this is the
                // difference between "the cores moved" and "the signature churns".
                if let Some((store_moved, view_moved)) =
                    self.tree_cache.as_ref().map(|c| c.moved(sig))
                {
                    if store_moved {
                        crate::diag::bump(&crate::diag::STRAT_SIG_STORE);
                    }
                    if view_moved {
                        crate::diag::bump(&crate::diag::STRAT_SIG_VIEW);
                    }
                }
                let build = {
                    let backend = self.backend.read(cx);
                    let store = backend.session.store();
                    let venues = backend.session.core_venues();
                    tree::moon::build(self, store, &cores, venues)
                };
                crate::diag::bump_by(&crate::diag::STRAT_TREE_NODES, build.node_data.len() as u64);
                let searching = build.searching;
                self.flat_order = build.flat;
                self.nav_order = build.nav;
                // Push the forest into MoonTree only when its shape actually changed. A miss does
                // not imply a new shape: staging a checkbox or selecting a row changes row CONTENT,
                // which the signature must see and the forest must not be rebuilt for.
                let shape = tree::moon::shape_sig(&build.items, &build.expanded_ids, searching);
                if self.last_tree_shape != Some(shape) {
                    self.last_tree_shape = Some(shape);
                    crate::diag::bump(&crate::diag::STRAT_TREE_PUSH);
                    self.tree_state.update(cx, |st, c| {
                        st.set_items(build.items, c);
                        st.set_force_expanded(searching, c);
                        st.set_expanded(build.expanded_ids, c);
                    });
                }
                let rows = std::rc::Rc::new(tree::moon::TreeRows::new(
                    build.node_data,
                    self,
                    &cores,
                    window,
                    cx,
                ));
                self.tree_cache = Some(tree::cache::TreeCache::store(sig, rows.clone()));
                rows
            }
        };
        crate::diag::record_us(&crate::diag::STRAT_TREE_US, tree_timer);
        // The rest of the left pane, on the same terms as the adapter above. Timed into the pane's
        // counter together with its element tree below — see `strat_pane_build` in `diag.rs` for
        // how the two are told apart.
        let pane_timer = crate::diag::timer();
        let pane = self.left_pane_frame(sig, &cores, cx);
        crate::diag::record_us(&crate::diag::STRAT_TREEPANE_US, pane_timer);
        // Navigate by temporarily selecting the MoonTree item to obtain its index and scroll to
        // it, then clear that selection because `sel` renders the highlight. Independent of the
        // push above: an unchanged shape means MoonTree already holds the forest to resolve
        // against, and the reveal path expanded the target's core and folder chain before this.
        if let Some((core, id)) = goto {
            // A strategy the core no longer lists is drawn in the Deleted branch under its own
            // item id; the live id would resolve to nothing and the reveal would not scroll.
            let live = {
                let store = self.backend.read(cx).session.store();
                store
                    .core(core)
                    .is_some_and(|cd| cd.strategies.iter().any(|r| r.id == id))
            };
            let item_id = match live {
                true => tree::moon::id_strat(core, id),
                false => tree::moon::id_del_strat(core, id),
            };
            self.tree_state.update(cx, |st, c| {
                let item = MoonTreeItem::new(item_id, "");
                st.set_selected_item(Some(&item), c);
                if let Some(ix) = st.selected_index() {
                    st.scroll_to_item(ix, ScrollStrategy::Center);
                }
                st.set_selected_item(None, c);
            });
        }
        // A core the overview selected: same index trick, on the core's own row.
        if let Some(core) = self.pending_core_scroll.take() {
            self.tree_state.update(cx, |st, c| {
                let item = MoonTreeItem::new(tree::moon::id_core(core), "");
                st.set_selected_item(Some(&item), c);
                if let Some(ix) = st.selected_index() {
                    st.scroll_to_item(ix, ScrollStrategy::Center);
                }
                st.set_selected_item(None, c);
            });
        }

        let chrome_width = crate::window::windowing::responsive_width(window);
        if !self.panels.widths_user_set {
            let longest_section_label_width = {
                let store = self.backend.read(cx).session.store();
                self.longest_visible_section_label_width(store, cx)
            };
            let (tree_w, sections_w) =
                split::default_panel_widths(chrome_width, longest_section_label_width);
            self.panels.tree_w = tree_w;
            self.panels.sections_w = sections_w;
        }
        let min_pane = design::ui_value(cx, triggers::MIN_PANE_W);
        self.tree_layout = split::TreeLayout::fit(self.right_tab, chrome_width, min_pane);
        let right_w = self
            .tree_layout
            .right_width(chrome_width, self.panels.tree_w);
        if !self.tree_layout.paged() {
            self.triggers.tree_page = false;
        }

        // Prepare the Versions panel and deleted-strategy cache before borrowing the store because
        // they can spawn background loads.
        //
        // Each pane is timed on its own: a mouse-over repaints this whole window, so the question
        // "which pane does that cost" has to be answerable without a second measuring run.
        //
        // The versions pane belongs to the Parameters tab and is built only while that tab is
        // open; the deleted-strategy cache feeds the tree and is kept current either way.
        let t = crate::diag::timer();
        self.ensure_deleted(cx);
        let versions =
            (self.right_tab == right_tab::RightTab::Params).then(|| self.versions_panel(cx));
        crate::diag::record_us(&crate::diag::STRAT_VERSIONS_US, t);
        let mut tree = (!self.tree_layout.paged() || self.triggers.tree_page).then(|| {
            let store = self.backend.read(cx).session.store();
            let t = crate::diag::timer();
            let tree = self.tree_panel(store, &cores, tree_rows, &pane, cx);
            crate::diag::record_us(&crate::diag::STRAT_TREEPANE_US, t);
            tree
        });
        let split_tree =
            (!self.tree_layout.paged()).then(|| self.panel_splitter(PanelSplit::Tree, cx));
        // The right side is one of three tabs, and only the open one is built: the parameter panes
        // cost their model and element trees on every hover repaint, and the other tabs their own.
        let right = if let Some(versions) = versions {
            let section_changed = {
                let store = self.backend.read(cx).session.store();
                self.prepare_field_reveal(store)
            };
            if section_changed {
                self.persist_session(cx);
            }
            let (sections, params_model) = {
                let store = self.backend.read(cx).session.store();
                // Both panels read the same dependency values; build them once. The computed
                // halves are timed apart from the element trees because only they could be cached
                // the way the tree adapter is — see `strat_model_us`.
                let t = crate::diag::timer();
                let values = selected_values(self, store);
                crate::diag::record_us(&crate::diag::STRAT_MODEL_US, t);
                let t = crate::diag::timer();
                let sections = self.sections_panel(store, &values, cx);
                crate::diag::record_us(&crate::diag::STRAT_SECTIONS_US, t);
                let t = crate::diag::timer();
                let params_model = self.params_model(store, values);
                crate::diag::record_us(&crate::diag::STRAT_MODEL_US, t);
                (sections, params_model)
            };
            let t = crate::diag::timer();
            let params = self.params_panel(params_model, window, cx);
            crate::diag::record_us(&crate::diag::STRAT_PARAMS_US, t);
            let split_versions =
                (!self.versions.collapsed).then(|| self.panel_splitter(PanelSplit::Versions, cx));
            let split_sections = self.panel_splitter(PanelSplit::Sections, cx);
            h_flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(versions)
                .children(split_versions)
                .child(sections)
                .child(split_sections)
                .child(params)
                .into_any_element()
        } else if self.right_tab == right_tab::RightTab::Triggers {
            let t = crate::diag::timer();
            let pane = if let Some(tree) = tree.take_if(|_| self.tree_layout.paged()) {
                self.triggers_tree_page(tree, cx)
            } else {
                self.triggers_pane(&cores, right_w, window, cx)
            };
            crate::diag::record_us(&crate::diag::STRAT_TRIGGERS_US, t);
            pane
        } else {
            let t = crate::diag::timer();
            let pane = self.distribution_pane(&cores, cx);
            crate::diag::record_us(&crate::diag::STRAT_DIST_US, t);
            pane
        };
        let above = self
            .tree_layout
            .switch_above_tree(chrome_width, self.panels.tree_w, min_pane);
        let trigger_pages =
            split::TreeLayout::fit(right_tab::RightTab::Triggers, chrome_width, min_pane).paged();
        let mut switch = Some(self.right_tab_switch(
            if above { chrome_width } else { right_w },
            trigger_pages,
            cx,
        ));
        // `h_full`: the row this sits in centres its children vertically, and the panes it replaced
        // each stretched themselves the same way.
        let right = v_flex()
            .flex_1()
            .h_full()
            .min_w_0()
            .min_h_0()
            .children(switch.take_if(|_| !above))
            .child(right);

        let p = MoonPalette::active(cx);
        // Under the Facet skin `MoonRoot` paints the window backdrop behind this view, and an
        // opaque fill on the window root would cover it.
        let facet = design::is_facet(cx);
        let mut root = v_flex()
            .size_full()
            .relative()
            .when(!facet, |this| this.bg(moon(p.shell)))
            .text_color(moon(p.text))
            .font_family(design::mono())
            .text_size(design::t_body(cx))
            .line_height(design::line_px(cx, 14.0))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                // A hidden tree must never receive paste, delete or reorder shortcuts.
                if !this.tree_layout.paged()
                    || this.triggers.tree_page
                    || ev.keystroke.key == "escape"
                {
                    this.handle_tree_key(ev, window, cx);
                }
            }))
            // Resize panel splitters; resulting widths are persisted in layout.
            .on_drag_move(
                cx.listener(|this, e: &DragMoveEvent<PanelResizeDrag>, _window, cx| {
                    let which = e.drag(cx).which;
                    let x = f32::from(e.event.position.x);
                    this.on_panel_split_drag(x, which, cx);
                }),
            )
            .child(strategies_header(p, cx))
            .children(switch)
            .child(
                h_flex()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .children(tree)
                    .children(split_tree)
                    .child(right),
            );
        root = root.child(
            MoonWindowFrame::tool("strategies-window-frame-hit", chrome_width)
                .controls(moon_ui::MoonWindowFrameControls::MinimizeMaximizeClose)
                .header_height(STRATEGIES_HEADER_H)
                .leading_inset(design::titlebar_leading_inset())
                .show_controls(design::show_custom_window_controls())
                .hit_overlay(),
        );
        root
    }
}
