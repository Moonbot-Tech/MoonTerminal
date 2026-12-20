//! The "Triggers" tab of the Strategies window: the trigger-key map of the cores and strategies
//! the tree selects.
//!
//! Everything it shows reads one [`CoreKeys`] per core, built by `moon_core::feed::trigger_keys`
//! from the core's confirmed strategies and its schema. The maps are rebuilt only when a core's
//! `strategies_rev` or `schema_rev` moves, and only while the tab is open. What the pane derives
//! from them — the scope, the key rows, the totals, the free runs — is kept in a [`PaneModel`]
//! rebuilt only when the maps or the tree's selection move; a hover repaint only builds the
//! visible elements from it. The tree's key chips, the matrix and the key popup are views of the
//! same maps.
//!
//! The tree is the only navigation: what the tab covers is the tree's selection (a strategy, a
//! folder, a core root), else every visible core that uses a key.

pub(crate) mod chips;
mod layout;
mod matrix;
mod popup;
mod scheme;

pub(super) use scheme::MIN_PANE_W;

#[cfg(test)]
mod tests;

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::feed::StrategyRow;
use moon_core::feed::strategy_path;
use moon_core::feed::trigger_keys::CoreKeys;
use moon_core::session::{CoreId, CoreStore};

use super::right_tab::RightTab;
use super::{Key, StrategiesView};

/// Which view of the tab is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(in crate::strategies) enum TriggerView {
    /// Plaques joined by their links.
    #[default]
    Scheme,
    /// Key × core table with the free numbers.
    Matrix,
}

/// Which trigger opened a key popup: `None` for a matrix cell, `Some((strategy, port))` for a key
/// number on that strategy's plaque. Two plaques — or two ports of one plaque, a self-blocker's
/// set and blacklist of one key — show the same key, and only the clicked one opens.
pub(super) type Anchor = Option<(u64, u16)>;

/// The arm / clear box of the open key popup: the coins typed, the explicit «every coin» choice
/// and the confirmation step. Built when a popup opens, dropped when it closes, so a later popup
/// never inherits another key's coins or a half-confirmed arm.
pub(super) struct ArmState {
    /// The popup this box belongs to.
    pub(super) cell: (CoreId, u16, Anchor),
    pub(super) input: Entity<moon_ui::MoonInputState>,
    _changes: Subscription,
    /// «Every coin of the core», chosen explicitly; an empty coin field never means it.
    pub(super) all: bool,
    /// Waiting for the operator to confirm: arm (`true`) or clear, and the coins as they will be
    /// sent — the catalog's market names, resolved before the confirmation shows them.
    pub(super) confirm: Option<(bool, moon_core::feed::TriggerCoins)>,
    /// Why the last attempt was not sent.
    pub(super) error: Option<String>,
}

/// Default for "consecutive numbers needed" in the free-number strip.
const DEFAULT_NEED: u16 = 3;

/// One core's map and the revisions it was built from.
struct MapEntry {
    strategies_rev: u64,
    schema_rev: u64,
    map: Rc<CoreKeys>,
}

/// Keep navigation separate from geometry and data revisions. Only a new
/// selection should reset scrolling to the beginning of a folder or core.
struct CachedScheme {
    sig: u64,
    selection: u64,
    model: Rc<scheme::SchemeModel>,
}

/// The tab's state on the Strategies view.
pub(in crate::strategies) struct TriggersState {
    maps: HashMap<CoreId, MapEntry>,
    /// Advances whenever a map is built, rebuilt or dropped: the tree signature folds it in.
    rev: u64,
    /// The pane's derived model and the signature of the inputs it was built from.
    pane: Option<(u64, Rc<PaneModel>)>,
    /// The scheme's derived model and its signature.
    scheme: Option<CachedScheme>,
    /// Full-size scrolling surface, even though only visible plaques are mounted.
    scheme_scroll: ScrollHandle,
    /// Scheme or matrix.
    view: TriggerView,
    /// Only used when there is too little space for a permanent left pane.
    pub(super) tree_page: bool,
    /// "Consecutive numbers needed" in the free-number strip.
    need: u16,
    /// The key popup that is open: `(core, key, anchor)`.
    open_cell: Option<(CoreId, u16, Anchor)>,
    /// Column widths and scroll of the matrix.
    table: Option<Entity<moon_ui::MoonDataTableState>>,
    /// The open popup's arm / clear box.
    arm: Option<ArmState>,
}

impl Default for TriggersState {
    /// Keep a private scroll handle for the scheme, independent of the matrix.
    fn default() -> Self {
        Self {
            maps: HashMap::new(),
            rev: 0,
            pane: None,
            scheme: None,
            scheme_scroll: ScrollHandle::new(),
            view: TriggerView::default(),
            tree_page: false,
            need: DEFAULT_NEED,
            open_cell: None,
            table: None,
            arm: None,
        }
    }
}

impl TriggersState {
    /// Bring every listed core's map up to its core's revisions and drop the maps of cores no
    /// longer listed.
    ///
    /// Returns:
    ///     Whether any map changed.
    pub(in crate::strategies) fn refresh(
        &mut self,
        store: &CoreStore,
        cores: impl Iterator<Item = CoreId>,
    ) -> bool {
        let mut changed = false;
        let mut seen = HashSet::new();
        for core in cores {
            seen.insert(core);
            let Some(cd) = store.core(core) else {
                continue;
            };
            let fresh = self.maps.get(&core).is_some_and(|e| {
                e.strategies_rev == cd.strategies_rev && e.schema_rev == cd.schema_rev
            });
            if fresh {
                continue;
            }
            crate::diag::bump(&crate::diag::STRAT_TRIGGER_MAP_BUILD);
            self.maps.insert(
                core,
                MapEntry {
                    strategies_rev: cd.strategies_rev,
                    schema_rev: cd.schema_rev,
                    map: Rc::new(CoreKeys::build(&cd.strategies, cd.schema.as_ref())),
                },
            );
            changed = true;
        }
        let before = self.maps.len();
        self.maps.retain(|core, _| seen.contains(core));
        changed |= self.maps.len() != before;
        if changed {
            self.rev = self.rev.wrapping_add(1);
        }
        changed
    }

    /// Revision of the whole set of maps.
    pub(in crate::strategies) fn rev(&self) -> u64 {
        self.rev
    }

    /// The core's map, if it has been built.
    pub(in crate::strategies) fn map(&self, core: CoreId) -> Option<&Rc<CoreKeys>> {
        self.maps.get(&core).map(|e| &e.map)
    }

    /// The core's map for the tree, which draws key chips only while this tab is open.
    pub(in crate::strategies) fn tree_map(
        &self,
        tab: RightTab,
        core: CoreId,
    ) -> Option<Rc<CoreKeys>> {
        (tab == RightTab::Triggers)
            .then(|| self.map(core).cloned())
            .flatten()
    }

    /// Close the key popup: the tab is left, or its cell is gone.
    pub(in crate::strategies) fn close_popup(&mut self) {
        self.open_cell = None;
        self.arm = None;
    }
}

/// How the tree's selection narrows one core: the keys to show and the strategies it covers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Narrow {
    pub(super) keys: BTreeSet<u16>,
    pub(super) ids: HashSet<u64>,
}

/// What the tab covers: cores in tree order, each whole (`None`) or narrowed by the selection.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Scope {
    pub(super) cores: Vec<(CoreId, Option<Narrow>)>,
    /// Whether the tree's selection narrowed it.
    pub(super) narrowed: bool,
}

/// Resolve the tab's scope from the tree's selection.
///
/// Folder and core-root selections win over strategy selections: on this tab a folder or core
/// click retires the strategy selection, so both meet only after a modified click.
///
/// Args:
///     cores: Cores the tree shows, in order.
///     sel: Selected strategies.
///     folder_sel: Selected folders; an empty path is a core root.
///     rows: A core's strategy rows.
///     map: A core's built map.
pub(super) fn scope<'a>(
    cores: &[CoreId],
    sel: &HashSet<Key>,
    folder_sel: &HashSet<(CoreId, String)>,
    rows: impl Fn(CoreId) -> Option<&'a [StrategyRow]>,
    map: impl Fn(CoreId) -> Option<&'a CoreKeys>,
) -> Scope {
    let narrow = |map: &CoreKeys, ids: HashSet<u64>| Narrow {
        keys: ids
            .iter()
            .filter_map(|id| map.strategies.get(id))
            .flat_map(|s| s.keys())
            .collect(),
        ids,
    };
    let mut out = Scope::default();
    if !folder_sel.is_empty() {
        out.narrowed = true;
        for core in cores {
            let picked: Vec<&String> = folder_sel
                .iter()
                .filter(|(c, _)| c == core)
                .map(|(_, p)| p)
                .collect();
            if picked.is_empty() {
                continue;
            }
            if picked.iter().any(|p| p.is_empty()) {
                out.cores.push((*core, None));
                continue;
            }
            let (Some(rows), Some(map)) = (rows(*core), map(*core)) else {
                continue;
            };
            let ids = rows
                .iter()
                .filter(|r| picked.iter().any(|p| in_folder(&r.folder_path, p)))
                .map(|r| r.id)
                .collect();
            out.cores.push((*core, Some(narrow(map, ids))));
        }
        return out;
    }
    if !sel.is_empty() {
        out.narrowed = true;
        for core in cores {
            let ids: HashSet<u64> = sel
                .iter()
                .filter(|(c, _)| c == core)
                .map(|(_, id)| *id)
                .collect();
            if ids.is_empty() {
                continue;
            }
            let Some(map) = map(*core) else {
                continue;
            };
            out.cores.push((*core, Some(narrow(map, ids))));
        }
        return out;
    }
    out.cores = cores
        .iter()
        .filter(|core| map(**core).is_some_and(|m| !m.keys.is_empty()))
        .map(|core| (*core, None))
        .collect();
    out
}

/// Whether a strategy's folder path lies at or under `folder`, an encoded folder key.
fn in_folder(folder_path: &str, folder: &str) -> bool {
    // Folder keys are encoded paths (`strategy_path::join_path`), so compare against the encoded
    // prefixes: a folder named `B/C` must not match `B` holding `C`.
    strategy_path::path_prefixes(folder_path)
        .iter()
        .any(|prefix| prefix == folder)
}

/// One core in the pane: its id, its map and how the selection narrows it.
pub(super) type ScopedCore = (CoreId, Rc<CoreKeys>, Option<Narrow>);

/// What the pane draws, derived once per change of the maps or the selection.
pub(super) struct PaneModel {
    pub(super) narrowed: bool,
    pub(super) cores: Vec<ScopedCore>,
    /// Key rows: every key used in scope, ascending.
    pub(super) keys: Rc<Vec<u16>>,
    /// Strategies in scope the views report on (`CoreKeys::tracked`), and how many are on.
    pub(super) strategies: usize,
    pub(super) on: usize,
    /// Remarks in scope.
    pub(super) issues: usize,
    /// Free runs per core, in `cores` order.
    pub(super) free_runs: Vec<Vec<(u16, u16)>>,
}

impl PaneModel {
    /// Derive the pane from a scope over the built maps.
    pub(super) fn build(scope: Scope, map: impl Fn(CoreId) -> Option<Rc<CoreKeys>>) -> Self {
        let cores: Vec<ScopedCore> = scope
            .cores
            .into_iter()
            .filter_map(|(core, narrow)| Some((core, map(core)?, narrow)))
            .collect();
        let keys: BTreeSet<u16> = cores
            .iter()
            .flat_map(|(_, map, narrow)| {
                map.keys
                    .keys()
                    .copied()
                    .filter(move |k| narrow.as_ref().is_none_or(|n| n.keys.contains(k)))
            })
            .collect();
        let (mut strategies, mut on, mut issues) = (0, 0, 0);
        for (_, map, narrow) in &cores {
            let covered = |id: u64| narrow.as_ref().is_none_or(|n| n.ids.contains(&id));
            for s in map.tracked().filter(|s| covered(s.id)) {
                strategies += 1;
                on += usize::from(s.on);
            }
            issues += map
                .issues
                .iter()
                .filter(|i| match (i.strategy, narrow) {
                    (_, None) => true,
                    (Some(id), Some(n)) => n.ids.contains(&id),
                    (None, Some(n)) => i.key.is_some_and(|k| n.keys.contains(&k)),
                })
                .count();
        }
        let free_runs = cores.iter().map(|(_, map, _)| map.free_runs()).collect();
        Self {
            narrowed: scope.narrowed,
            cores,
            keys: Rc::new(keys.into_iter().collect()),
            strategies,
            on,
            issues,
            free_runs,
        }
    }

    /// Whether the matrix draws a clickable cell for `key` on `core`: a key row in scope on a
    /// core in scope — used there or free, since a free cell opens the popup too. A core the
    /// selection narrowed to other keys draws nothing on this row.
    pub(super) fn has_cell(&self, core: CoreId, key: u16) -> bool {
        self.keys.contains(&key)
            && self.cores.iter().any(|(c, _, narrow)| {
                *c == core && narrow.as_ref().is_none_or(|n| n.keys.contains(&key))
            })
    }

    /// Whether `key` is used on most cores in scope (three or more of them), so a core where it
    /// is free stands out: the drift the matrix exists to catch.
    pub(super) fn is_gap(&self, key: u16) -> bool {
        let used = self
            .cores
            .iter()
            .filter(|(_, map, _)| map.keys.contains_key(&key))
            .count();
        self.cores.len() > 2 && used * 10 >= self.cores.len() * 6
    }
}

/// Signature of everything [`PaneModel::build`] reads: the maps' revision, the cores shown and
/// the tree's selection.
fn pane_sig(
    rev: u64,
    shown: &[CoreId],
    sel: &HashSet<Key>,
    folder_sel: &HashSet<(CoreId, String)>,
) -> u64 {
    let mut h = DefaultHasher::new();
    rev.hash(&mut h);
    shown.hash(&mut h);
    let mut sel: Vec<&Key> = sel.iter().collect();
    sel.sort_unstable();
    sel.hash(&mut h);
    let mut folders: Vec<&(CoreId, String)> = folder_sel.iter().collect();
    folders.sort_unstable();
    folders.hash(&mut h);
    h.finish()
}

impl StrategiesView {
    /// The tab's pane, filling the space the parameter panes otherwise take.
    ///
    /// Args:
    ///     cores: Cores the tree shows, in order.
    ///     width: Width of the right side, for the narrow layout.
    pub(in crate::strategies) fn triggers_pane(
        &mut self,
        cores: &moon_core::session::core_order::OrderedCores,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shown: Vec<CoreId> = {
            let backend = self.backend.read(cx);
            let venues = backend.session.core_venues();
            cores
                .iter()
                .map(|(core, _)| *core)
                .filter(|core| self.filter.core_matches(venues.get(core)))
                .collect()
        };
        self.sync_arm(window, cx);
        let (pane_sig, model) = self.pane_model(&shown, cx);
        let names: HashMap<CoreId, String> = cores
            .iter()
            .map(|(core, name)| (*core, name.clone()))
            .collect();
        let short = f32::from(window.viewport_size().height) < crate::design::ui_value(cx, 480.0);
        let pane = self.pane_head(&model, short || self.tree_layout.paged(), cx);
        match self.triggers.view {
            TriggerView::Matrix => self.matrix_pane(pane, &model, &names, width, window, cx),
            TriggerView::Scheme => {
                let scheme = self.scheme_model(pane_sig, &model, &names, width, cx);
                pane.child(self.scheme_body(&scheme, window, cx))
                    .into_any_element()
            }
        }
    }

    /// The pane with the top both views share — the view switch, then the totals — so switching
    /// between the scheme and the matrix moves nothing above the view itself.
    fn pane_head(&self, model: &PaneModel, compact: bool, cx: &Context<Self>) -> Stateful<Div> {
        let p = moon_ui::MoonPalette::active(cx);
        moon_ui::v_flex()
            .id("strat-trig-pane")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(!crate::design::is_facet(cx), |this| {
                this.bg(crate::design::moon(p.panel))
            })
            .child(self.view_switch(cx))
            .child(Self::stat_tiles(model, compact, cx))
    }

    /// Keep the arm / clear box in step with the open popup: a fresh one for a newly opened
    /// popup, none when no popup is open.
    fn sync_arm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cell) = self.triggers.open_cell else {
            self.triggers.arm = None;
            return;
        };
        if self.triggers.arm.as_ref().is_some_and(|a| a.cell == cell) {
            return;
        }
        // The hint is drawn by the `MoonInput` (popup.rs), so a locale switch reaches it.
        let input = cx.new(|cx| moon_ui::MoonInputState::new(window, cx));
        // The buttons read the typed coins, so a keystroke repaints the popup that shows them.
        // The buttons read the typed coins, so a keystroke repaints the popup; and a confirmation
        // names the coins it resolved, so a keystroke also withdraws it.
        let changes = cx.subscribe(&input, |this, _, ev: &moon_ui::MoonInputEvent, cx| {
            if matches!(ev, moon_ui::MoonInputEvent::Change) {
                if let Some(arm) = this.triggers.arm.as_mut() {
                    arm.confirm = None;
                }
                cx.notify();
            }
        });
        self.triggers.arm = Some(ArmState {
            cell,
            input,
            _changes: changes,
            all: false,
            confirm: None,
            error: None,
        });
    }

    /// The core's display name.
    fn core_display_name(&self, core: CoreId, cx: &App) -> String {
        self.backend
            .read(cx)
            .config
            .servers
            .iter()
            .find(|s| s.id == core)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| core.to_string())
    }

    /// The coins of the open arm box, as the core's catalog names them: every coin when chosen
    /// explicitly, else each typed coin resolved to its market. An unknown coin, or none at all,
    /// is an error and nothing is sent.
    fn resolve_coins(
        &self,
        core: CoreId,
        cx: &App,
    ) -> Result<moon_core::feed::TriggerCoins, String> {
        let Some(state) = self.triggers.arm.as_ref() else {
            return Err(rust_i18n::t!("strat.trig_arm_no_coins").to_string());
        };
        if state.all {
            return Ok(moon_core::feed::TriggerCoins::All);
        }
        let typed = state.input.read(cx).value().to_string();
        let b = self.backend.read(cx);
        let quote = b
            .config
            .servers
            .iter()
            .find(|s| s.id == core)
            .map(|s| s.market.clone())
            .unwrap_or_default();
        let source = b.session.market_source();
        let mut known = Vec::new();
        let mut unknown = Vec::new();
        for coin in typed.split(|c: char| c.is_whitespace() || c == ',' || c == ';') {
            let coin = coin.trim();
            if coin.is_empty() {
                continue;
            }
            match source.resolve_market(core, &quote, coin) {
                Some(market) if !known.contains(&market) => known.push(market),
                Some(_) => {}
                None => unknown.push(coin.to_string()),
            }
        }
        match (unknown.is_empty(), known.is_empty()) {
            (false, _) => {
                Err(rust_i18n::t!("strat.trig_arm_unknown", names = unknown.join(" ")).to_string())
            }
            (true, true) => Err(rust_i18n::t!("strat.trig_arm_no_coins").to_string()),
            (true, false) => Ok(moon_core::feed::TriggerCoins::Named(known)),
        }
    }

    /// The coins as the confirmation and the notice name them.
    pub(super) fn coins_text(
        &self,
        core: CoreId,
        coins: &moon_core::feed::TriggerCoins,
        cx: &App,
    ) -> String {
        match coins {
            moon_core::feed::TriggerCoins::All => rust_i18n::t!(
                "strat.trig_all_coins",
                core = self.core_display_name(core, cx)
            )
            .to_string(),
            moon_core::feed::TriggerCoins::Named(names) => names.join(" "),
        }
    }

    /// Arm (`arm`) or Clear was pressed: resolve the coins and ask for confirmation, or say why
    /// nothing can be sent.
    pub(in crate::strategies) fn triggers_ask(
        &mut self,
        core: CoreId,
        arm: bool,
        cx: &mut Context<Self>,
    ) {
        let resolved = self.resolve_coins(core, cx);
        if let Some(state) = self.triggers.arm.as_mut() {
            match resolved {
                Ok(coins) => {
                    state.confirm = Some((arm, coins));
                    state.error = None;
                }
                Err(error) => {
                    state.confirm = None;
                    state.error = Some(error);
                }
            }
        }
        cx.notify();
    }

    /// The popup's ✕ was pressed: ask to clear its key on every coin of the core, whatever the
    /// coin field holds.
    pub(in crate::strategies) fn triggers_ask_clear_everywhere(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = self.triggers.arm.as_mut() {
            state.confirm = Some((false, moon_core::feed::TriggerCoins::All));
            state.error = None;
        }
        cx.notify();
    }

    /// Queue an arm / clear of `keys` on `core`: a trading command, gated as Start/Stop is — the
    /// core must be one this window may act on, and connected.
    ///
    /// Returns:
    ///     `Ok` once queued, else the refusal in the user's language.
    fn send_triggers(
        &self,
        core: CoreId,
        arm: bool,
        keys: &[u16],
        coins: moon_core::feed::TriggerCoins,
        cx: &App,
    ) -> Result<(), String> {
        let session = &self.backend.read(cx).session;
        // Checked here as well as in `manage_triggers`, so the refusal can be said in the user's
        // language; the session's own is English, for the log.
        if !super::logic::strategy_core_is_visible(self.workspace_cores.as_deref(), core) {
            return Err(rust_i18n::t!("strat.trig_arm_out_of_scope").to_string());
        }
        if !session.core_run_state(core).online {
            return Err(rust_i18n::t!("strat.trig_core_offline").to_string());
        }
        session
            .manage_triggers(core, arm, keys, coins)
            .map_err(|e| {
                log::warn!("trigger keys not sent: {e:#}");
                rust_i18n::t!("strat.trig_not_sent").to_string()
            })
    }

    /// Send the confirmed arm / clear of `key` on `core` with the coins the confirmation showed.
    pub(in crate::strategies) fn triggers_send(
        &mut self,
        core: CoreId,
        key: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use moon_ui::MoonWindowExt as _;
        let Some((arm, coins)) = self.triggers.arm.as_ref().and_then(|s| s.confirm.clone()) else {
            return;
        };
        let what = self.coins_text(core, &coins, cx);
        match self.send_triggers(core, arm, &[key], coins, cx) {
            Ok(()) => {
                let name = self.core_display_name(core, cx);
                let text = match arm {
                    true => {
                        rust_i18n::t!("strat.trig_arm_sent", key = key, core = name, coins = what)
                    }
                    false => rust_i18n::t!(
                        "strat.trig_clear_sent",
                        key = key,
                        core = name,
                        coins = what
                    ),
                };
                window.push_notification(moon_ui::MoonNotification::info(text.to_string()), cx);
                self.triggers.close_popup();
            }
            Err(error) => {
                if let Some(state) = self.triggers.arm.as_mut() {
                    state.confirm = None;
                    state.error = Some(error);
                }
            }
        }
        cx.notify();
    }

    /// Show the same live tree with its own scrolling and actions on narrow displays.
    pub(super) fn triggers_tree_page(&self, tree: AnyElement, cx: &Context<Self>) -> AnyElement {
        moon_ui::v_flex()
            .flex_1()
            .min_h_0()
            .child(self.view_switch(cx))
            .child(div().flex_1().min_h_0().child(tree))
            .into_any_element()
    }

    /// In a single pane, the same switch also brings back the strategy tree.
    fn view_switch(&self, cx: &Context<Self>) -> AnyElement {
        let view = cx.entity();
        let open = (!self.triggers.tree_page).then_some(self.triggers.view);
        let all: &'static [_] = if self.tree_layout.paged() {
            &[None, Some(TriggerView::Scheme), Some(TriggerView::Matrix)]
        } else {
            &[Some(TriggerView::Scheme), Some(TriggerView::Matrix)]
        };
        let max = match self.tree_layout {
            super::split::TreeLayout::Page(width) => super::split::segment_limit(width, 200.0, cx),
            _ => 200.0,
        };
        let items = all.iter().copied().map(|v| {
            let label = match v {
                None => rust_i18n::t!("toolbar.strategies"),
                Some(TriggerView::Scheme) => rust_i18n::t!("strat.trig_view_scheme"),
                Some(TriggerView::Matrix) => rust_i18n::t!("strat.trig_view_matrix"),
            };
            moon_ui::MoonSegmentItem::new("", label.to_string())
                .tooltip(label.to_string())
                .fit_width(cx, 64.0, max)
                .selected(v == open)
        });
        moon_ui::h_flex()
            .flex_none()
            .px(crate::design::ui_px(cx, 12.0))
            .pb(crate::design::ui_px(cx, 6.0))
            .child(
                moon_ui::MoonSegmentedControl::new("strat-trig-view")
                    .items(items)
                    .on_click(move |ix, _, _window, app| {
                        let Some(v) = all.get(ix).copied() else {
                            return;
                        };
                        view.update(app, |this, cx| {
                            if open != v {
                                this.triggers.tree_page = v.is_none();
                                if let Some(v) = v {
                                    this.triggers.view = v;
                                }
                                this.triggers.close_popup();
                                cx.notify();
                            }
                        });
                    })
                    .render(),
            )
            .into_any_element()
    }

    /// The scheme model for the cores shown, rebuilt only when the maps, the selection, the open
    /// plaque, the width or a core's display name move; a rebuild closes a plaque popup whose
    /// port it no longer draws with that key.
    fn scheme_model(
        &mut self,
        pane_revision: u64,
        pane: &PaneModel,
        names: &HashMap<CoreId, String>,
        width: f32,
        cx: &App,
    ) -> Rc<scheme::SchemeModel> {
        let scale = crate::design::ui_value(cx, 1.0);
        let row_h = super::full_params::full_row_h_value(cx, false) / scale;
        // Use the lower edge for both the cache key and layout. Reusing the first
        // wider width in a bucket used to crop the rightmost port while dragging.
        let width = scheme::layout_width(width / scale);
        let open = self.selected.filter(|k| self.sel.contains(k));
        let names_sig = {
            let mut h = DefaultHasher::new();
            for (core, _, _) in &pane.cores {
                names.get(core).hash(&mut h);
            }
            h.finish()
        };
        let sig = scheme::scheme_sig(pane_revision ^ names_sig, open, width, row_h);
        if let Some(cached) = &self.triggers.scheme
            && cached.sig == sig
        {
            return cached.model.clone();
        }
        let store = self.backend.read(cx).session.store();
        let core_name = |core: CoreId| {
            names
                .get(&core)
                .cloned()
                .unwrap_or_else(|| core.to_string())
        };
        let rows: HashMap<_, _> = pane
            .cores
            .iter()
            .filter_map(|(core, _, _)| Some((*core, store.core(*core)?)))
            .flat_map(|(core, cd)| cd.strategies.iter().map(move |row| ((core, row.id), row)))
            .collect();
        let row = |core: CoreId, id: u64| {
            rows.get(&(core, id)).map(|r| {
                (
                    crate::display_text::flatten_lines(&r.name),
                    crate::display_text::flatten_lines(&r.kind),
                    r.is_short,
                )
            })
        };
        let fields = |core: CoreId, id: u64| scheme::trigger_fields(store, core, id);
        let model = Rc::new(scheme::build(scheme::SchemeInputs {
            cores: &pane.cores,
            keyless: !self.sel.is_empty() && self.folder_sel.is_empty(),
            open,
            width,
            row_h,
            core_name: &core_name,
            row: &row,
            fields: &fields,
        }));
        if let Some((core, key, Some((id, slot)))) = self.triggers.open_cell
            && !model.has_port(core, id, slot, key)
        {
            self.triggers.close_popup();
        }
        let previous = self.triggers.scheme.as_ref();
        let selection = pane_sig(0, &[], &self.sel, &self.folder_sel);
        let scroll = &self.triggers.scheme_scroll;
        if let Some(y) = model.scroll_after(
            previous.map(|cached| cached.model.as_ref()),
            previous.is_some_and(|cached| cached.selection != selection),
            pane.narrowed,
            -f32::from(scroll.offset().y) / scale,
            f32::from(scroll.bounds().size.height) / scale,
        ) {
            scroll.set_offset(point(px(0.0), px(-y * scale)));
        }
        self.triggers.scheme = Some(CachedScheme {
            sig,
            selection,
            model: model.clone(),
        });
        model
    }

    /// A plaque's header was clicked: select its strategy in the tree, or clear the selection when
    /// it is the only one selected.
    pub(in crate::strategies) fn triggers_pick(
        &mut self,
        key: Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.triggers_toggle_off(Some(key), None, false) {
            self.persist_session(cx);
            cx.notify();
            return;
        }
        self.triggers_reveal(key, window, cx);
    }

    /// The pane model for the cores shown, rebuilt only when its signature moves; a rebuild closes
    /// a popup whose cell it no longer draws.
    fn pane_model(&mut self, shown: &[CoreId], cx: &App) -> (u64, Rc<PaneModel>) {
        let sig = pane_sig(self.triggers.rev(), shown, &self.sel, &self.folder_sel);
        if let Some((cached, model)) = &self.triggers.pane
            && *cached == sig
        {
            return (sig, model.clone());
        }
        let scope = {
            let store = self.backend.read(cx).session.store();
            scope(
                shown,
                &self.sel,
                &self.folder_sel,
                |core| store.core(core).map(|cd| cd.strategies.as_slice()),
                |core| self.triggers.map(core).map(Rc::as_ref),
            )
        };
        let model = Rc::new(PaneModel::build(scope, |core| {
            self.triggers.map(core).cloned()
        }));
        if let Some((core, key, None)) = self.triggers.open_cell
            && !model.has_cell(core, key)
        {
            self.triggers.close_popup();
        }
        self.triggers.pane = Some((sig, model.clone()));
        (sig, model)
    }

    /// On this tab a plain click on the only selected strategy, folder or core root clears the
    /// selection instead of re-selecting it.
    ///
    /// Returns:
    ///     Whether the click was consumed.
    pub(in crate::strategies) fn triggers_toggle_off(
        &mut self,
        strategy: Option<Key>,
        folder: Option<&(CoreId, String)>,
        modified: bool,
    ) -> bool {
        if self.right_tab != RightTab::Triggers || modified {
            return false;
        }
        let only_strategy = strategy.is_some_and(|k| {
            self.folder_sel.is_empty() && self.sel.len() == 1 && self.sel.contains(&k)
        });
        let only_folder = folder.is_some_and(|f| {
            self.sel.is_empty() && self.folder_sel.len() == 1 && self.folder_sel.contains(f)
        });
        if !(only_strategy || only_folder) {
            return false;
        }
        self.sel.clear();
        self.selected = None;
        self.anchor = None;
        self.clear_folder_selection();
        true
    }

    /// On this tab a plain core-root click covers that core alone, so it retires the strategy
    /// selection the way a folder click already does.
    pub(in crate::strategies) fn triggers_core_click(&mut self, modified: bool) {
        if self.right_tab == RightTab::Triggers && !modified {
            self.sel.clear();
            self.selected = None;
            self.anchor = None;
        }
    }

    /// Select `key` in the tree and bring its row on screen, from a name in the key popup.
    pub(in crate::strategies) fn triggers_reveal(
        &mut self,
        key: Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = {
            let store = self.backend.read(cx).session.store();
            store
                .core(key.0)
                .and_then(|cd| cd.strategies.iter().find(|r| r.id == key.1).cloned())
        };
        let Some(row) = row else {
            return;
        };
        if !self.filter.matches(&row) || self.core_hidden_by_filters(key.0, cx) {
            self.clear_filters_for_reveal(window, cx);
        }
        self.expanded_cores.insert(key.0);
        self.expand_path(key.0, &strategy_path::split_path(&row.folder_path));
        self.focus_strategy(key);
        self.pending_scroll = Some(key);
        self.triggers.close_popup();
        self.clamp_selected_section(cx);
        self.persist_session(cx);
        cx.notify();
    }
}
