//! MoonTree node helpers.

use super::*;

/// Data for one tree row, looked up by node ID from `render_row` and decorators.
pub(crate) enum NodeData {
    /// Always-expanded, non-interactive heading for one canonical exchange section.
    Exchange {
        label: String,
        logo: Option<Arc<RenderImage>>,
    },
    /// Collapsible heading gathering the cores whose engine reported stopped, above every venue.
    StoppedSection {
        /// How many cores the section lists.
        count: usize,
    },
    Core {
        core: CoreId,
        label: String,
        active: Option<usize>,
        total: usize,
        open_orders: usize,
        selected: bool,
        /// Summary of covered strategies' displayed checkboxes, not of `active`/`total`.
        checked: bool,
        /// The core's global strategy engine: Some(true) running, Some(false) stopped, None when the core has not confirmed either.
        engine: Option<bool>,
        /// Whether the core runs in extreme RAM savings mode (a "Compact" core). Not named
        /// `compact`: in this tree that word already means the narrow-pane layout.
        ram_saver: bool,
        /// Trigger-key counts, drawn instead of the on/total counters while the Triggers tab is
        /// open; `None` on every other tab.
        keys: Option<moon_core::feed::trigger_keys::CoreSummary>,
    },
    Folder {
        /// What the folder holds, which decides whether its caret and checkbox are drawn at all.
        fill: FolderFill,
        core: CoreId,
        path: Vec<String>,
        label: String,
        active: Option<usize>,
        /// Strategies under this folder after applying the count filter.
        total: usize,
        /// Whether a click selected the folder for highlighting and Ctrl+C folder copying.
        selected: bool,
        /// Summary of covered strategies' displayed checkboxes, not of `active`/`total`.
        checked: bool,
        /// The core's global strategy engine: Some(true) running, Some(false) stopped, None when the core has not confirmed either.
        engine: Option<bool>,
    },
    Strategy {
        core: CoreId,
        id: u64,
        name: String,
        kind: String,
        open_orders: usize,
        server_checked: bool,
        staged: Option<bool>,
        active: Option<bool>,
        highlighted: bool,
        is_short: bool,
        /// Marked by Cut and waiting for the paste that moves it, so the row draws dimmed.
        cut: bool,
        /// The whole selection of this core when the row belongs to it, else `None` — a row
        /// outside the selection drags only its own `id`.
        ///
        /// Sharing one list across selected rows keeps large multi-selections linear, while the
        /// `None` case keeps ordinary unselected rows allocation-free.
        drag_ids: Option<Rc<[u64]>>,
        /// Key chips and marks while the Triggers tab is open and the strategy touches a key.
        keys: Option<Rc<crate::strategies::triggers::chips::StrategyChips>>,
    },
    /// Core's Deleted folder: strategies absent from the server and retained only in the local DB.
    /// The DB retains their folder paths for restoration, while the UI lists them flat here.
    DeletedFolder { core: CoreId, count: usize },
    DeletedStrategy {
        core: CoreId,
        id: u64,
        name: String,
        kind: String,
        is_short: bool,
        highlighted: bool,
    },
}

/// Adapter result containing tree items, the side map, expanded IDs, and visible flat order.
pub(crate) struct MoonTreeBuild {
    pub(crate) items: Vec<MoonTreeItem>,
    pub(crate) node_data: HashMap<SharedString, NodeData>,
    pub(crate) expanded_ids: Vec<SharedString>,
    pub(crate) flat: Vec<Key>,
    /// Every drawn row in draw order, cores and folders included, for keyboard navigation.
    pub(crate) nav: Vec<ops::NavNode>,
    pub(crate) searching: bool,
}

/// The retained row map and the geometry every heading in it shares.
pub(crate) struct TreeRows {
    pub(crate) nodes: HashMap<SharedString, NodeData>,
    pub(super) headings: HeadingColumns,
    /// Same snapshot and expansion sets as the row cache. Resolving these on
    /// every hover would decode every folder path in a fully expanded tree.
    pub(in crate::strategies::tree) all_expanded: bool,
    pub(in crate::strategies::tree) collapsed: bool,
}

impl TreeRows {
    /// Measure headings from core roots because a folder's filtered counts are subsets of its
    /// core's. Include Deleted counts even when the builder omits their folders under collapsed cores.
    pub(in crate::strategies) fn new(
        nodes: HashMap<SharedString, NodeData>,
        view: &StrategiesView,
        cores: &[(CoreId, String)],
        window: &Window,
        app: &App,
    ) -> Self {
        let core_counts = nodes.values().filter_map(|row| match row {
            NodeData::Core {
                active,
                total,
                open_orders,
                ..
            } => Some((*active, *total, *open_orders)),
            _ => None,
        });
        let single_counts =
            view.deleted
                .values()
                .map(Vec::len)
                .chain(nodes.get(&id_stopped_section()).and_then(|row| match row {
                    NodeData::StoppedSection { count } => Some(*count),
                    _ => None,
                }));
        let headings = HeadingColumns::measure(
            core_counts,
            single_counts,
            view.prefs.tree_text_step,
            window,
            app,
        );
        let collapsed = super::super::visible_tree_collapsed(
            &view.expanded_cores,
            &view.expanded_folders,
            cores,
        );
        let all_expanded = super::super::visible_tree_expanded(
            &view.expanded_cores,
            &view.expanded_folders,
            cores,
            view.backend.read(app).session.store(),
        );
        Self {
            nodes,
            headings,
            all_expanded,
            collapsed,
        }
    }
}
