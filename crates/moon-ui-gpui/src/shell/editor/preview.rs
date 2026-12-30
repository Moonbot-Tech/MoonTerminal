//! The scene owns only replacements. Borrowed dock panels keep their live state and lifecycle.

mod entries;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{AnyView, AnyWeakView, App, Context, Entity, EntityId, WeakEntity, Window, WindowId};
use moon_core::config::presets::{
    DockId, PresetNode,
    edit::{BlockState, Draft},
    ids::{BlockKind, kind_of},
    library::OwnBlock,
    sections::blocks::BlockEntry,
};

use super::Editor;
use crate::{
    Backend,
    chart_tabs::ChartTabs,
    panels::{
        ExchangeBooksPanel,
        instance::{BlockCx, Snapshot, live},
        registry::{self, CopyPanel},
    },
    shell::Shell,
};

/// The draft owns settings only while its editor and the same block generation exist.
struct Replacement {
    generation: BlockState,
    entry: Rc<BlockEntry>,
    own: Option<Rc<OwnBlock>>,
    panel: CopyPanel,
    visible: Rc<Cell<bool>>,
}

/// A borrowed view never receives the scene's visibility or settings changes.
enum Mount {
    Live(AnyWeakView),
    Draft(Replacement),
}

/// A live borrow already has the desired settings. Only a replacement needs an entry.
enum Source {
    Live(AnyView),
    Draft(BlockState, Rc<BlockEntry>, Option<Rc<OwnBlock>>),
}

/// Reconcile outside the editor read so callbacks can borrow other entities normally.
struct Wanted {
    name: String,
    kind: BlockKind,
    visible: bool,
    source: Source,
}

/// One editor's views, indexed by the exact dock key, including any copy suffix.
pub(crate) struct Previews {
    dock: EntityId,
    group: String,
    backend: Entity<Backend>,
    editor: Option<EntityId>,
    mounted: HashMap<String, Mount>,
    /// Only the open child is part of the preview scene. Its charts never drive a main book.
    pub(super) opened: Option<uuid::Uuid>,
    child: HashSet<String>,
    child_charts: Vec<WeakEntity<ChartTabs>>,
    /// Ordered visible neighbours for a book carried over this scene.
    pub(super) charts: Vec<WeakEntity<ChartTabs>>,
}

impl Previews {
    /// Keep only the dock's identity. Reading the dock never requires taking a panel out.
    pub fn new(shell: &Shell, _cx: &mut Context<Shell>) -> Self {
        Self {
            dock: shell.dock.entity_id(),
            group: shell.group.clone(),
            backend: shell.backend.clone(),
            editor: None,
            mounted: HashMap::new(),
            opened: None,
            child: HashSet::new(),
            child_charts: Vec::new(),
            charts: Vec::new(),
        }
    }

    /// Reconcile on entry and after an edit, never on a market tick or a scene repaint.
    pub fn sync(&mut self, editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<Shell>) {
        self.sync_editor(editor, None, Vec::new(), window, cx);
        // A dragged card has a separate preview. Only this complete scene may set
        // the editor's target, and only a borrowed visible host can retain a live mark.
        let owner = window.window_handle();
        let market = self.button_market(owner.window_id(), cx);
        self.backend.update(cx, |b, c| {
            super::gate::set_scene_market(b, owner, super::gate::SceneMarket(market), c);
        });
    }

    /// One draft chart can supply a market without publishing a host or changing
    /// the real pointer mark. Only a mark in the editor's own window can name a borrowed chart.
    fn button_market(
        &self,
        owner: WindowId,
        cx: &App,
    ) -> Option<(moon_core::session::CoreId, String)> {
        if let Some(hosts) = self.backend.read(cx).preset_charts.get(&self.group)
            && let Some(chart) = hosts.active_in(Some(owner))
            && let Some(host) = hosts.named(&chart.host)
            && self
                .charts
                .iter()
                .any(|view| view.entity_id() == host.entity_id())
        {
            return Some(chart.market.clone());
        }
        let [chart] = self.charts.as_slice() else {
            return None;
        };
        chart.upgrade()?.read(cx).scene_market(cx)
    }

    /// Plan only the carried card. A book borrows its neighbours from the painted scene.
    pub fn sync_one(
        &mut self,
        editor: &Entity<Editor>,
        name: &str,
        charts: Vec<WeakEntity<ChartTabs>>,
        window: &mut Window,
        cx: &mut Context<Shell>,
    ) {
        self.sync_editor(editor, Some(name), charts, window, cx);
    }

    /// Identical block keys in a later editing session still belong to a different owner.
    fn sync_editor(
        &mut self,
        editor: &Entity<Editor>,
        single: Option<&str>,
        charts: Vec<WeakEntity<ChartTabs>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.editor != Some(editor.entity_id()) {
            self.mounted.clear();
            self.editor = Some(editor.entity_id());
        }
        let draft = &editor.read(cx).record.draft;
        self.child = self
            .opened
            .and_then(|id| draft.view().dock_for(DockId::Window(id)))
            .map(|dock| dock.panel_names().into_iter().collect())
            .unwrap_or_default();
        let plan = self.plan(draft, single, cx);
        self.reconcile(plan, charts, window, cx);
    }

    /// A carried book starts with the visible charts of its destination only.
    pub(super) fn neighbors(&self, target: DockId) -> Vec<WeakEntity<ChartTabs>> {
        match target {
            DockId::Main => self.charts.clone(),
            DockId::Window(_) => self.child_charts.clone(),
        }
    }

    /// A dock panel can disappear between planning and painting.
    pub fn view(&self, name: &str) -> Option<AnyView> {
        match self.mounted.get(name)? {
            Mount::Live(view) => view.upgrade(),
            Mount::Draft(copy) => Some(copy.panel.content.view.clone()),
        }
    }

    /// Only these two panels have dock counters. Use the same scoped entity as the scene.
    pub(super) fn counter_views(&self) -> Vec<(String, AnyView)> {
        self.mounted
            .keys()
            .filter(|name| matches!(kind_of(name), Some(BlockKind::News | BlockKind::CoreStatus)))
            .filter_map(|name| Some((name.clone(), self.view(name)?)))
            .collect()
    }

    /// Preserve the immutable settings allocation across movement, resize and unrelated edits.
    fn plan(&self, draft: &Draft, single: Option<&str>, cx: &App) -> Vec<Wanted> {
        let mut wanted = Vec::new();
        let tables = super::preferences::Tables {
            draft,
            b: self.backend.read(cx),
            group: &self.group,
            dock: self.dock,
            cx,
        };
        let columns = std::cell::OnceCell::new();
        let mut include = |name: &str, visible| {
            let (Some(kind), Some(state)) = (kind_of(name), draft.block_state(name)) else {
                return;
            };
            // A book's market and a panel's buttons can change outside their own block entry.
            let source = if !self.child.contains(name)
                && !matches!(kind, BlockKind::Books | BlockKind::Buttons)
                && !kind.is_own()
                && state == BlockState::Unchanged
                && let Some(view) = live::active_view(self.dock, name, cx)
            {
                Source::Live(view)
            } else {
                let next = entries::resolve(&tables, &columns, name, kind);
                // Linked places share their draft value even when their placement did not change.
                let own = next
                    .library_id()
                    .and_then(|id| draft.own(&tables.b.presets.library, id))
                    .and_then(|value| match self.mounted.get(name) {
                        Some(Mount::Draft(old)) if old.own.as_deref() == Some(value) => {
                            old.own.clone()
                        }
                        _ => Some(Rc::new(value.clone())),
                    });
                Source::Draft(
                    state,
                    match self.mounted.get(name) {
                        Some(Mount::Draft(old)) if old.entry.as_ref() == next.as_ref() => {
                            old.entry.clone()
                        }
                        _ => Rc::new(next.into_owned()),
                    },
                    own,
                )
            };
            wanted.push(Wanted {
                name: name.into(),
                kind,
                visible,
                source,
            });
        };
        if let Some(name) = single {
            include(name, true);
        } else {
            visit(&draft.view().dock.center, &mut include);
            if let Some(id) = self.opened
                && let Some(dock) = draft.view().dock_for(DockId::Window(id))
            {
                visit(&dock.center, &mut include);
            }
        }
        wanted
    }

    /// Retire removed generations before building new ones. Only scene copies change activity.
    fn reconcile(
        &mut self,
        wanted: Vec<Wanted>,
        mut charts: Vec<WeakEntity<ChartTabs>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let names: HashSet<_> = wanted.iter().map(|w| w.name.as_str()).collect();
        self.mounted.retain(|name, _| names.contains(name.as_str()));
        let mut books = Vec::new();
        let mut children = Vec::new();
        let mut child_charts = Vec::new();
        for item in wanted {
            let child = self.child.contains(&item.name);
            let kind = item.kind;
            let visible = item.visible;
            let view = self.mount(item, window, cx);
            if visible {
                match kind {
                    BlockKind::Chart => {
                        if let Ok(chart) = view.downcast::<ChartTabs>() {
                            if child {
                                child_charts.push(chart.downgrade());
                            } else {
                                charts.push(chart.downgrade());
                            }
                        }
                    }
                    BlockKind::Books => {
                        if let Ok(book) = view.downcast::<ExchangeBooksPanel>() {
                            if child {
                                children.push(book);
                            } else {
                                books.push(book);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        ExchangeBooksPanel::set_scene_charts(books, &charts, cx);
        ExchangeBooksPanel::set_scene_charts(children, &child_charts, cx);
        self.charts = charts;
        self.child_charts = child_charts;
    }

    /// Keep a generation alive through presentation edits and moves between tabs.
    fn mount(&mut self, item: Wanted, window: &mut Window, cx: &mut App) -> AnyView {
        let Wanted {
            name,
            kind,
            visible,
            source,
        } = item;
        let (state, entry, own) = match source {
            Source::Live(view) => {
                self.mounted.insert(name, Mount::Live(view.downgrade()));
                return view;
            }
            Source::Draft(state, entry, own) => (state, entry, own),
        };
        // A covered News tab still shows its counts. Its preview can never mark a feed as read.
        let visible = visible || kind == BlockKind::News;
        let block = |visible: &Rc<Cell<bool>>| BlockCx {
            name: name.clone(),
            group: self.group.clone(),
            preview: Some(Snapshot {
                entry: entry.clone(),
                own: own.clone(),
                visible: visible.clone(),
            }),
        };
        if let Some(Mount::Draft(old)) = self.mounted.get_mut(&name)
            && old.generation == state
        {
            let changed = old.visible.replace(visible) != visible;
            if !Rc::ptr_eq(&old.entry, &entry) || old.own != own {
                old.panel.rebind(block(&old.visible), cx);
                old.entry = entry;
                old.own = own;
            }
            if changed {
                old.panel.panel.set_active(visible, window, cx);
            }
            return old.panel.content.view.clone();
        }
        self.mounted.remove(&name);
        let visible = Rc::new(Cell::new(visible));
        #[cfg(test)]
        tests::regression::record_build();
        let panel = registry::build_preview(kind, &self.backend, &block(&visible), window, cx);
        if !visible.get() {
            panel.panel.set_active(false, window, cx);
        }
        let view = panel.content.view.clone();
        self.mounted.insert(
            name,
            Mount::Draft(Replacement {
                generation: state,
                entry,
                own,
                panel,
                visible,
            }),
        );
        view
    }
}

/// A folded side or detached slot is absent from the draft center. A covered tab is still alive.
fn visit(node: &PresetNode, add: &mut impl FnMut(&str, bool)) {
    match node {
        PresetNode::Empty => {}
        PresetNode::Panel { name, .. } => add(name, true),
        PresetNode::Tabs { panels, active } => {
            let shown = active
                .as_ref()
                .filter(|name| panels.contains(name))
                .or_else(|| panels.first());
            for name in panels {
                add(name, Some(name) == shown);
            }
        }
        PresetNode::Split { children, .. } => {
            for (child, _) in children {
                visit(child, add);
            }
        }
    }
}

#[cfg(test)]
mod tests;
