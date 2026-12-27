//! Clipboard and drag-and-drop operations for the strategy tree. Dropping within one core moves
//! strategies through `move_strategies`; dropping across cores copies them through
//! `create_strategies`. [`super::ops`] owns the pure path and collection logic.

use super::super::creation::connection;
use super::super::*;
use super::ops;
use super::ui::{CutFollowUp, FolderDrag, StratDrag, TreeNote};
use moon_core::feed::{CreatedStrategy, strategy_path};
use moon_strategy_ops::plan::{copy_rows, move_folder, move_to, paste_plan};

#[cfg(test)]
mod tests;

/// Only newly assigned IDs with all fields confirmed may receive the saved folder selection.
fn confirmed_checks(indices: &[usize], rows: &[CreatedStrategy]) -> Vec<(u64, bool)> {
    indices
        .iter()
        .filter_map(|&index| match rows.get(index)? {
            CreatedStrategy::Confirmed(id) => Some((*id, true)),
            CreatedStrategy::Unverified(_) => None,
        })
        .collect()
}

/// A text editor can put the very same export back without owning the tree operation.
pub(super) fn strategy_clipboard(
    local: Option<&ops::Clipboard>,
    item: Option<ClipboardItem>,
) -> (Option<&ops::Clipboard>, Option<String>) {
    let Some(item) = item else {
        return (local, None);
    };
    (
        local.filter(|clip| item.metadata() == Some(&clip.marker)),
        item.text(),
    )
}

impl StrategiesView {
    /// A copy made outside the tree cancels its pending cut before targets or result wording resolve.
    pub(super) fn retire_replaced_cut(&mut self, cx: &mut Context<Self>) {
        if self.cut.is_some() {
            let (local, text) =
                strategy_clipboard(self.clipboard.as_ref(), cx.read_from_clipboard());
            if !ops::clipboard_matches_internal(local, text.as_deref()) {
                self.cut = None;
                cx.notify();
            }
        }
    }

    /// Read the current clipboard against the destination core's authoritative strategy kinds.
    pub(super) fn clipboard_for_core(&self, core: CoreId, cx: &App) -> Option<Vec<ops::ClipItem>> {
        let (local, text) = strategy_clipboard(self.clipboard.as_ref(), cx.read_from_clipboard());
        let kinds = self
            .backend
            .read(cx)
            .session
            .store()
            .core(core)
            .and_then(|data| data.schema.as_ref())
            .map(|schema| schema.kinds.as_slice())
            .unwrap_or_default();
        ops::resolve_clipboard(local, text.as_deref(), kinds)
    }

    // ── Clipboard: copy and paste ────────────────────────────────────────────

    /// Copy the selected strategies and retain each row's core-qualified placement anchor.
    pub(super) fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let store = self.backend.read(cx).session.store();
        let rows = self.selection_rows(store);
        if rows.is_empty() {
            return;
        }
        // Each row keeps its own `(core, id)` so a paste back onto that core lands beside it.
        let refs: Vec<(CoreId, &StrategyRow)> = rows.iter().map(|(c, r)| (*c, r)).collect();
        let clip = copy_rows(&refs)
            .into_iter()
            .zip(refs.iter().map(|(core, _)| *core))
            .map(|(item, core)| (core, item))
            .collect();
        self.set_clipboard(clip, cx);
        cx.notify();
    }

    /// Copy one folder only while its captured core remains workspace-visible.
    ///
    /// Args:
    ///     core: Source core captured by the tree action.
    ///     path: Canonical source folder segments.
    ///     cx: View context used to read strategies and update clipboards.
    ///
    /// Returns:
    ///     Nothing; a target outside the current scope leaves the retained clipboard untouched.
    pub(super) fn copy_folder(&mut self, core: CoreId, path: Vec<String>, cx: &mut Context<Self>) {
        if !action_cores_visible(self.workspace_cores.as_deref(), [core]) {
            return;
        }
        let clip = {
            let store = self.backend.read(cx).session.store();
            let Some(cd) = store.core(core) else { return };
            ops::folder_clip(core, &cd.strategies, &path, &self.staged)
                .into_iter()
                .map(|item| (core, item))
                .collect()
        };
        self.set_clipboard(clip, cx);
        cx.notify();
    }

    /// Copy every selected folder and core root, each relative to its own parent.
    ///
    /// So pasting two selected folders recreates BOTH by name. A folder nested inside another
    /// selected one contributes nothing of its own; `ops::copy_folders` owns that rule.
    ///
    /// Args:
    ///     folders: Selected folders and core roots, ordered as the tree draws them.
    ///     cx: View context used to read the visible cores and replace the clipboard.
    ///
    /// Returns:
    ///     Nothing; an empty selection or one outside the active workspace leaves the clipboard unchanged.
    pub(super) fn copy_folders(&mut self, folders: &[(CoreId, String)], cx: &mut Context<Self>) {
        let cores: Vec<CoreId> = folders.iter().map(|(core, _)| *core).collect();
        if !action_cores_visible(self.workspace_cores.as_deref(), cores) {
            return;
        }
        let clip = {
            let store = self.backend.read(cx).session.store();
            let borrowed: Vec<_> = folders
                .iter()
                .map(|(core, _)| *core)
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .filter_map(|core| store.core(core).map(|cd| (core, cd.strategies.as_slice())))
                .collect();
            let paths: Vec<(CoreId, Vec<String>)> = folders
                .iter()
                .map(|(core, path)| (*core, strategy_path::split_path(path)))
                .collect();
            ops::copy_folders(&self.staged, &borrowed, &paths)
        };
        if clip.is_empty() {
            // Every selected folder is empty. Returning quietly would leave whatever was copied
            // BEFORE still armed, so the next Ctrl+V would paste unrelated strategies the operator
            // never selected — a wrong-data paste dressed as a working one.
            self.clipboard = None;
            self.cut = None;
            self.pending_notes.push(TreeNote::NothingToCopy);
            cx.notify();
            return;
        }
        self.set_clipboard(clip, cx);
        cx.notify();
    }

    /// Mark the selected strategies for a move.
    ///
    /// The clipboard is written exactly as a copy writes it - a cut that is never pasted has to
    /// behave like a copy, and the marks are what turn the next paste into a move.
    ///
    /// Args:
    ///     cx: View context used to read the selected rows and update the clipboard.
    ///
    /// Returns:
    ///     The notice naming the pending cut, or `None` when no strategy is selected.
    pub(super) fn cut_selection(&mut self, cx: &mut Context<Self>) -> Option<tree::ui::TreeNote> {
        let rows = {
            let store = self.backend.read(cx).session.store();
            self.selection_rows(store)
        };
        if rows.is_empty() {
            return None;
        }
        let marks: Vec<(CoreId, u64)> = rows.iter().map(|(core, r)| (*core, r.id)).collect();
        self.copy_selection(cx);
        let marked = marks.len();
        self.cut = Some(ops::CutOrigin {
            group: self
                .backend
                .read(cx)
                .singleton_workspace()
                .map(|workspace| workspace.group),
            rows: marks,
            folders: Vec::new(),
        });
        cx.notify();
        Some(TreeNote::Cut { marked })
    }

    /// Mark the selected folders for a move.
    ///
    /// Args:
    ///     folders: Selected folders and core roots addressed by the tree.
    ///     cx: View context used to copy their contents and store the cut marks.
    ///
    /// Returns:
    ///     The notice naming the pending cut, or `None` when no movable folder is selected.
    pub(super) fn cut_folders(
        &mut self,
        folders: &[(CoreId, String)],
        cx: &mut Context<Self>,
    ) -> Option<tree::ui::TreeNote> {
        // A core root has no parent to move into, so cutting one means nothing. Refused with a
        // reason rather than silently dropped from the set.
        if folders.iter().any(|(_, path)| path.is_empty()) {
            return Some(TreeNote::CoreNotCut);
        }
        self.copy_folders(folders, cx);
        // A subsequent paste-to-all consumes this clipboard as copies, even after a cut.
        for item in &mut self.clipboard.as_mut()?.items {
            item.checked = false;
        }
        let marks: Vec<(CoreId, Vec<String>)> = folders
            .iter()
            .map(|(core, path)| (*core, strategy_path::split_path(path)))
            .collect();
        let marked = marks.len();
        self.cut = Some(ops::CutOrigin {
            group: self
                .backend
                .read(cx)
                .singleton_workspace()
                .map(|workspace| workspace.group),
            rows: Vec::new(),
            folders: marks,
        });
        cx.notify();
        Some(TreeNote::Cut { marked })
    }

    /// Stores an internal clipboard and a textual copy in the system clipboard.
    ///
    /// The text is MoonBot's own strategy export, so a strategy or folder pastes into MoonBot's
    /// strategy window, into a text editor or a message, and back into a terminal by `paste_into`.
    ///
    /// Args:
    ///     clip: Each copied strategy with the core it was copied from; that core's schema fills
    ///         the fields MoonBot's export always writes.
    ///     cx: View context used to read the schemas and write the clipboard.
    fn set_clipboard(&mut self, clip: Vec<(CoreId, ops::ClipItem)>, cx: &mut Context<Self>) {
        let clipboard = {
            let store = self.backend.read(cx).session.store();
            let entries = clip
                .into_iter()
                .map(|(core, item)| {
                    let kind = store
                        .core(core)
                        .and_then(|data| data.schema.as_ref())
                        .and_then(|schema| {
                            schema
                                .kinds
                                .iter()
                                .find(|kind| kind.ordinal == item.kind_ordinal)
                        });
                    (item, kind)
                })
                .collect();
            ops::make_clipboard(entries)
        };
        cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(
            clipboard.text.clone(),
            clipboard.marker.clone(),
        ));
        self.clipboard = Some(clipboard);
        // A COPY retires any pending cut, here rather than at each caller: the clipboard is what a
        // paste reads, so a cut left standing beside a newer copy would move rows the operator has
        // stopped pointing at.
        self.cut = None;
    }

    /// Clipboard, cut and drag share per-core reservations, including a previous rapid click.
    fn send_copies(
        &mut self,
        core: CoreId,
        clip: &[ops::ClipItem],
        target: &[String],
        select: bool,
        cut: Option<CutFollowUp>,
        cx: &Context<Self>,
    ) -> usize {
        let backend = self.backend.read(cx);
        let Some(data) = backend.session.store().core(core) else {
            return 0;
        };
        let taken = data
            .strategies
            .iter()
            .map(|row| row.name.clone())
            .chain(backend.pending_strategy_names(core))
            .collect();
        let specs = paste_plan(clip, target, &taken);
        if specs.is_empty() {
            return 0;
        }
        let checks = clip
            .iter()
            .enumerate()
            .filter_map(|(i, item)| item.checked.then_some(i))
            .collect();
        match backend.submit_creations(cx.entity_id(), core, specs, select, cut, checks) {
            Ok(n) => n,
            Err(error) => {
                log::warn!("copy strategies failed: {error}");
                0
            }
        }
    }

    /// Paste into a target only while its captured core remains workspace-visible.
    ///
    /// Args:
    ///     core: Destination core resolved from the effective tree selection.
    ///     target: Canonical destination folder path, or empty for the core root.
    ///     cx: View context used to read the clipboard and dispatch creation.
    ///
    /// Returns:
    ///     How many strategies were dispatched to the core; 0 when nothing was pasted, which a
    ///     target outside the current scope and an empty clipboard both produce. The COUNT is what
    ///     lets a fan-out over several cores report one honest figure instead of guessing.
    pub(super) fn paste_into(
        &mut self,
        core: CoreId,
        target: String,
        cx: &mut Context<Self>,
    ) -> usize {
        if !action_cores_visible(self.workspace_cores.as_deref(), [core]) {
            return 0;
        }
        // A pending CUT is a move, not a create, and it takes precedence over the clipboard the
        // cut itself wrote.
        if self.cut.is_some() {
            return self.paste_cut(core, &target, cx);
        }
        let clip = self.clipboard_for_core(core, cx);
        let Some(clip) = clip else {
            return 0;
        };
        let landed = self.send_copies(
            core,
            &clip,
            &strategy_path::split_path(&target),
            true,
            None,
            cx,
        );
        if landed == 0 {
            return 0;
        }
        self.expanded_cores.insert(core);
        self.persist_session(cx);
        cx.notify();
        landed
    }

    /// Consume a pending cut into `target`: a move within the core, a create-then-retire across.
    ///
    /// Within one core the rows keep their ids, which is the whole difference between a cut and a
    /// copy - versions and order profit are joined to a strategy through its id, so a "move" that
    /// created new rows would silently detach both.
    ///
    /// Across cores nothing can move, because ids are per core. The copies go out first and the
    /// source is retired only once the destination confirms the submitted IDs
    /// (`reconcile_creates`); until then the rows exist in both places, which is the only
    /// failure direction that loses nothing.
    ///
    /// Returns:
    ///     How many strategies were dispatched, for the caller's notice.
    fn paste_cut(&mut self, core: CoreId, target: &str, cx: &mut Context<Self>) -> usize {
        let Some(cut) = self.cut.clone() else {
            return 0;
        };
        let segments = strategy_path::split_path(target);
        let backend = self.backend.read(cx);
        let sources = cut.cores();
        if backend.singleton_workspace().map(|w| w.group) != cut.group
            || !sources.iter().all(|src| match cut.group.as_deref() {
                Some(group) => backend.strategy_group_allows(group, *src),
                None => action_cores_visible(self.workspace_cores.as_deref(), [*src]),
            })
        {
            self.pending_notes.push(TreeNote::CutScopeMoved);
            return 0;
        }

        // Planned inside one store borrow, dispatched outside it.
        let (moves, carries) = {
            let store = backend.session.store();
            let here = store
                .core(core)
                .map(|cd| ops::cut_move_plan(&cd.strategies, &cut, core, &segments))
                .unwrap_or_default();
            if sources
                .iter()
                .any(|&src| store.core(src).is_none_or(|cd| !cd.strategy_rows_current))
            {
                self.pending_notes.push(TreeNote::CutSourceGone);
                return 0;
            }
            let borrowed: Vec<_> = sources
                .into_iter()
                .filter_map(|c| store.core(c).map(|cd| (c, cd.strategies.as_slice())))
                .collect();
            (here, ops::cut_carry_plan(&borrowed, &cut, core))
        };

        let mut moved = 0usize;
        for intent in moves {
            let count = intent.moves.len();
            match backend
                .session
                .move_strategies(core, intent.moves, intent.rebase)
            {
                Ok(()) => moved += count,
                Err(error) => log::warn!("cut move failed: {error}"),
            }
        }

        let mut carried = 0usize;
        for carry in carries {
            let Some(connection) = connection(self.backend.read(cx).session.store(), carry.src)
            else {
                self.pending_notes.push(TreeNote::CutSourceGone);
                continue;
            };
            let follow = CutFollowUp {
                src: carry.src,
                rows: carry.rows,
                folders: carry.folders,
                connection,
            };
            carried += self.send_copies(core, &carry.clip, &segments, false, Some(follow), cx);
        }
        if carried + moved == 0 {
            return 0;
        }

        self.cut = None;
        self.expanded_cores.insert(core);
        self.persist_session(cx);
        cx.notify();
        moved + carried
    }

    /// The backend observer also runs when a destination is quiet or no longer selected.
    pub(in crate::strategies) fn reconcile_creates(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut notes = Vec::new();
        let mut plans = Vec::new();
        let mut reveal = None;
        let backend = self.backend.read(cx);
        let store = backend.session.store();
        let ready = backend.take_creations(cx.entity_id(), &mut notes);
        let settled = !notes.is_empty() || !ready.is_empty();
        for (pending, echoes) in ready {
            let allowed = |core| match pending.group.as_deref() {
                Some(group) => backend.strategy_group_allows(group, core),
                None => strategy_core_is_visible(self.workspace_cores.as_deref(), core),
            };
            if !pending.checks.is_empty() {
                let checks = confirmed_checks(&pending.checks, &echoes);
                if !checks.is_empty()
                    && (!allowed(pending.dst)
                        || backend
                            .session
                            .apply_strategies(pending.dst, checks, None)
                            .is_err())
                {
                    notes.push(TreeNote::CopyChecksFailed);
                }
            }
            let Some(cut) = pending.cut else {
                if pending.select
                    && let Some(CreatedStrategy::Confirmed(id)) = echoes.first()
                {
                    reveal = Some((pending.dst, *id, pending.group));
                }
                continue;
            };
            if !allowed(pending.dst) || !allowed(cut.src) {
                notes.push(TreeNote::CutScopeMoved);
                continue;
            }
            let Some(src) = store.core(cut.src).filter(|cd| {
                cd.strategy_rows_current && connection(store, cut.src) == Some(cut.connection)
            }) else {
                notes.push(TreeNote::CutSourceGone);
                continue;
            };
            let mut carried = Vec::new();
            let mut editing = 0;
            for (row, echo) in cut.rows.into_iter().zip(echoes) {
                if matches!(echo, CreatedStrategy::Confirmed(_)) {
                    if src.strategy_edit(row.id).is_some()
                        || self.staged.contains_key(&(cut.src, row.id))
                        || self
                            .field_edits
                            .keys()
                            .any(|&(core, id, _)| core == cut.src && id == row.id)
                    {
                        editing += 1;
                    } else {
                        carried.push(row);
                    }
                }
            }
            if !carried.is_empty() || editing > 0 {
                let mut plan = ops::cut_retire_plan(&src.strategies, &carried, &cut.folders);
                plan.kept_changed += editing;
                plans.push((cut.src, plan));
            }
        }
        if let Some((core, id, group)) = reveal
            && backend.strategies_goto.is_none()
            && backend.singleton_workspace().map(|w| w.group) == group
        {
            self.pending_select = Some(StrategyRevealRequest::new(
                core,
                RevealTarget::Id(id),
                group,
            ));
            self.sync_pending_select(window, cx);
        }
        for (src, plan) in plans {
            let mut moved = 0usize;
            let mut failed = 0usize;
            let session = &self.backend.read(cx).session;
            for row in plan.delete_rows {
                let root = plan
                    .empty_folders
                    .iter()
                    .find(|path| strategy_path::path_starts_with(&row.folder_path, path))
                    .map(|path| strategy_path::join_path(path))
                    .unwrap_or_default();
                match session.delete_strategy(src, row, root, true) {
                    Ok(()) => moved += 1,
                    Err(error) => {
                        failed += 1;
                        log::warn!("cut source delete failed: {error}");
                    }
                }
            }
            if failed == 0 {
                for folder in &plan.empty_folders {
                    self.remove_ui_folder(src, folder);
                }
            }
            notes.push(match failed {
                0 => TreeNote::CutDone {
                    moved,
                    kept_enabled: plan.kept_enabled,
                    kept_changed: plan.kept_changed,
                },
                // Partly retired. Reported as its own outcome rather than as a success with a
                // small number, because the rows that stayed are now duplicated across two cores
                // and only the operator can decide what to do about it.
                failed => TreeNote::CutRetireFailed { moved, failed },
            });
        }
        self.pending_notes.extend(notes);
        settled
    }

    /// Paste the clipboard into the root of EVERY core the tree currently shows.
    ///
    /// One `create_strategies` per core, each planned against that core's OWN taken-name set, so
    /// two cores already holding a "Grid" each end up with their own "(2) Grid" rather than one
    /// name uniquified against the other's list.
    ///
    /// Args:
    ///     window: Window used to report what happened, in one notice for the whole fan-out.
    ///     cx: View context used to resolve the visible cores and dispatch each paste.
    ///
    /// Returns:
    ///     Nothing; the final notice reports whether any visible core accepted a paste.
    pub(super) fn paste_into_all_visible(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cores = visible_strategy_cores(self, self.backend.read(cx))
            .into_iter()
            .map(|(core, _)| (core, String::new()))
            .collect::<Vec<_>>();
        // Even with one visible core, the explicit fan-out action creates copies only.
        self.cut = None;
        self.paste_all(cores, window, cx);
    }

    /// All paste gestures report dispatch once. A cross-core move settles asynchronously.
    pub(super) fn paste_all(
        &mut self,
        targets: impl IntoIterator<Item = (CoreId, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let moving = self.cut.is_some();
        let before = self.backend.read(cx).pending_creates.borrow().len();
        let mut strategies = 0;
        let mut cores = 0;
        for (core, path) in targets {
            let n = self.paste_into(core, path, cx);
            if n > 0 {
                strategies += n;
                cores += 1;
            }
        }
        let note = match (strategies, moving) {
            (0, _) => TreeNote::nothing_pasted(cx),
            (_, true) if self.backend.read(cx).pending_creates.borrow().len() > before => {
                TreeNote::CutWaiting
            }
            (_, true) => TreeNote::Moved { strategies },
            (_, false) => TreeNote::Pasted { strategies, cores },
        };
        note.say(window, cx);
    }

    // ── Drag & Drop ───────────────────────────────────────────────────────────

    /// Drops dragged strategies into a target folder; an empty `target` means the core root.
    /// Moves within one core through `move_strategies` and copies across cores, warning once
    /// about destination folder names the core will split.
    pub(super) fn drop_strategies(
        &mut self,
        target_core: CoreId,
        target: Vec<String>,
        drag: &StratDrag,
        cx: &mut Context<Self>,
    ) {
        if !action_cores_visible(self.workspace_cores.as_deref(), [drag.core, target_core]) {
            return;
        }
        let ids = drag.ids.clone();
        if ids.is_empty() {
            return;
        }
        if drag.core == target_core {
            let moves = {
                let store = self.backend.read(cx).session.store();
                let rows: Vec<&StrategyRow> = store
                    .core(target_core)
                    .map(|c| {
                        c.strategies
                            .iter()
                            .filter(|r| ids.contains(&r.id))
                            .collect()
                    })
                    .unwrap_or_default();
                move_to(&rows, &target)
            };
            // No folder tree: dragging strategies OUT of a folder must not delete that folder. The
            // core keeps an emptied folder now, which is the behaviour to preserve — a tree omitting
            // it would take it away as a side effect of moving rows.
            if let Err(error) =
                self.backend
                    .read(cx)
                    .session
                    .move_strategies(target_core, moves, None)
            {
                log::warn!("move strategies failed: {error}");
                return;
            }
        } else {
            let clip = {
                let store = self.backend.read(cx).session.store();
                let rows: Vec<(CoreId, &StrategyRow)> = store
                    .core(drag.core)
                    .map(|c| {
                        c.strategies
                            .iter()
                            .filter(|r| ids.contains(&r.id))
                            .map(|r| (drag.core, r))
                            .collect()
                    })
                    .unwrap_or_default();
                copy_rows(&rows)
            };
            self.send_copies(target_core, &clip, &target, false, None, cx);
        }
        self.expanded_cores.insert(target_core);
        self.persist_session(cx);
        cx.notify();
    }

    /// Drops a dragged folder under a target parent; an empty `target` means the core root.
    /// Moves the subtree within one core and copies it across cores, warning once about
    /// destination folder names the core will split.
    pub(super) fn drop_folder(
        &mut self,
        target_core: CoreId,
        target: Vec<String>,
        drag: &FolderDrag,
        cx: &mut Context<Self>,
    ) {
        if !action_cores_visible(self.workspace_cores.as_deref(), [drag.core, target_core]) {
            return;
        }
        let path = drag.path.clone();
        if drag.core == target_core {
            let mut moved_to = target.clone();
            moved_to.extend(path.last().cloned());
            let moves = {
                let store = self.backend.read(cx).session.store();
                let Some(cd) = store.core(target_core) else {
                    return;
                };
                move_folder(&cd.strategies, &path, &target)
            };
            // Rejects a drop onto the folder itself or into its own subtree, where source and
            // destination are the same place. An EMPTY folder is no longer rejected here: it has no
            // rows to move, and its relocation travels as the subtree intent alone.
            if moves.is_empty() && (moved_to == path || target.starts_with(&path)) {
                return;
            }
            // Same pairing as a rename: without the subtree the folder's old path survives on the
            // core as an empty folder, now that empty folders are something it can hold.
            if let Err(error) = self.backend.read(cx).session.move_strategies(
                target_core,
                moves,
                Some((
                    strategy_path::join_path(&path),
                    strategy_path::join_path(&moved_to),
                )),
            ) {
                log::warn!("move strategy folder failed: {error}");
                return;
            }
        } else {
            let clip = self
                .backend
                .read(cx)
                .session
                .store()
                .core(drag.core)
                .map(|c| ops::folder_clip(drag.core, &c.strategies, &path, &self.staged))
                .unwrap_or_default();
            self.send_copies(target_core, &clip, &target, false, None, cx);
        }
        self.expanded_cores.insert(target_core);
        self.persist_session(cx);
        cx.notify();
    }

    /// Returns the ids of every selected strategy in one core, the payload its selected rows drag.
    ///
    /// Building this shared payload once per core keeps large multi-selections linear in the
    /// number of selected strategies.
    pub(super) fn drag_ids_for_core(&self, core: CoreId) -> std::rc::Rc<[u64]> {
        self.sel
            .iter()
            .filter(|(c, _)| *c == core)
            .map(|(_, i)| *i)
            .collect()
    }
}

/// Validate every source and target core immediately before a clipboard or drag action.
///
/// Args:
///     workspace: Concrete scoped ids from Auto or Classic membership, or `None` when unscoped.
///     cores: Source and target cores used by the pending action.
///
/// Returns:
///     `true` only when every action core remains visible at dispatch time.
fn action_cores_visible(
    workspace: Option<&[CoreId]>,
    cores: impl IntoIterator<Item = CoreId>,
) -> bool {
    cores
        .into_iter()
        .all(|core| strategy_core_is_visible(workspace, core))
}
