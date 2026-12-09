//! Pure strategy-tree operation logic for create, rename, copy, paste, move, and delete workflows.
//! It has no UI or `cx`, only calculations over `StrategyRow` and kind schemas (`SchemaKind`).
//! Results are intents (`NewStrategySpec` or `(id, new path)` lists) that the dispatch layer converts
//! into `moon-core` commands.
//!
//! Most folder operations edit the `folder_path` prefix of a row set; cores and the window can also
//! hold explicitly empty folders, which bulk cleanup deletes without touching any row. That prefix
//! arrives as ONE flat, unescaped string, so where its segment boundaries fall is decided in exactly
//! one place — [`path_segments`] in `moon_core::feed::strategy_path`. Nothing else in the window may
//! split a `folder_path` by hand.

use std::collections::HashSet;

use moon_core::feed::strategy_path::{join_path, path_segments, split_path, starts_with};
use moon_core::feed::{NewStrategySpec, SchemaKind, StrategyRow};
use moon_core::session::CoreId;
pub use moon_strategy_ops::names::STRATEGY_NAME_FIELD;
use moon_strategy_ops::names::set_field;
pub use moon_strategy_ops::path::path_starts_with;
use moon_strategy_ops::plan::copy_item_is_hidden as clip_item_is_hidden;
pub use moon_strategy_ops::plan::{
    CopyItem as ClipItem, copy_folder, copy_rows, move_folder, move_to, paste_plan, rename_folder,
    reorder_folder_step, reorder_step, rows_under,
};

pub(in crate::strategies) mod moonbot_text;

/// Why the clipboard cannot be pasted as strategies.
///
/// "Clipboard empty" is said only when it is: a section copied in MoonBot or in the section list
/// is pasted onto strategies, not as one, and any other text is simply not a strategy — causes
/// the operator fixes differently, so none may borrow another's wording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteBlock {
    /// No text at all.
    Empty,
    /// A section (MoonBot's chapter text): it pastes onto strategies, not as one.
    Section,
    /// A strategy or folder export the destination cannot place: its schema has not arrived, or
    /// it has no such kind.
    NotForCore,
    /// Text that is neither a strategy, a folder nor a section.
    Unrecognized,
}

impl PasteBlock {
    /// Judge the system clipboard's text, `None` when it holds none.
    ///
    /// Called only once a paste found nothing it could place, so text shaped like an export means
    /// the destination refused it, not that it is something else.
    pub fn of(text: Option<&str>) -> Self {
        match text.map(str::trim) {
            None | Some("") => Self::Empty,
            Some(text) if moonbot_text::parse_partial(text).is_some() => Self::Section,
            Some(text)
                if moonbot_text::looks_like_export(text) || clip_from_text(text).is_some() =>
            {
                Self::NotForCore
            }
            Some(_) => Self::Unrecognized,
        }
    }

    /// Locale key of the short reason shown beside a disabled paste row.
    pub fn reason_key(self) -> &'static str {
        match self {
            Self::Empty => "strat.reason_nothing_to_paste",
            Self::Section => "strat.reason_clip_is_section",
            Self::NotForCore => "strat.reason_clip_not_for_core",
            Self::Unrecognized => "strat.reason_clip_unrecognized",
        }
    }
}

/// What a copy in this window put on the clipboard: the strategies, and the exact text written
/// to the system clipboard for them.
///
/// The text is kept rather than re-derived because writing it needs the source core's schema,
/// which a later paste on another core does not have.
#[derive(Debug, Clone, PartialEq)]
pub struct Clipboard {
    pub items: Vec<ClipItem>,
    pub text: String,
}

/// Build the clipboard for copied strategies, writing them as MoonBot's own export.
///
/// Args:
///     entries: Each copied strategy with the schema kind of the core it came from, if known.
pub fn make_clipboard(entries: Vec<(ClipItem, Option<&SchemaKind>)>) -> Clipboard {
    let refs: Vec<(&ClipItem, Option<&SchemaKind>)> =
        entries.iter().map(|(item, kind)| (item, *kind)).collect();
    let text = moonbot_text::write(&refs);
    Clipboard {
        items: entries.into_iter().map(|(item, _)| item).collect(),
        text,
    }
}

/// Retain local copy/cut identity only while its serialized text remains on the system clipboard.
/// A temporarily unavailable clipboard keeps the local operation usable.
pub fn clipboard_matches_internal(internal: Option<&Clipboard>, text: Option<&str>) -> bool {
    internal.is_some_and(|clip| {
        !clip.items.is_empty()
            && text.is_none_or(|text| text.replace("\r\n", "\n") == clip.text.replace("\r\n", "\n"))
    })
}

/// Resolve current clipboard text, retaining placement anchors only for an unchanged local copy.
/// MoonBot exports need the destination schema to resolve their textual SignalType. Internal-only
/// kinds never resolve into a create request, including from an existing in-app copy.
pub fn resolve_clipboard(
    internal: Option<&Clipboard>,
    text: Option<&str>,
    kinds: &[SchemaKind],
) -> Option<Vec<ClipItem>> {
    let items = match text {
        None => internal
            .filter(|clip| !clip.items.is_empty())
            .map(|clip| clip.items.clone()),
        Some(text) if clipboard_matches_internal(internal, Some(text)) => {
            internal.map(|clip| clip.items.clone())
        }
        Some(text) => clip_from_text(text).or_else(|| moonbot_text::parse(text, kinds)),
    };
    items.filter(|items| items.iter().all(|item| !clip_item_is_hidden(item)))
}

/// Field name of the read-only «Дата последней правки» string, `yyyy-mm-dd hh:nn`.
pub const LAST_EDIT_DATE_FIELD: &str = "LastEditDate";

/// The `LastEditDate` a strategy created right now carries on a core.
///
/// A create that copies another strategy's fields would otherwise keep the source's date: a
/// copied `LastEditDate` survives the create, and leaving the field out does not help either,
/// because the core then stores its empty default (#1256). So the creator writes the current
/// minute itself, on the core's own wall clock — the clock that core writes every other date of
/// its strategies on, so the «Изменена» column compares like with like. With no measured offset
/// for the core yet, this PC's zone is the remaining guess.
///
/// Args:
///     now_ms: Current UTC Unix time in milliseconds.
///     core_offset_secs: The core's measured offset east of UTC, if one was ever adopted.
///
/// Returns:
///     The minute as `yyyy-mm-dd hh:nn`, the form MoonBot stores; empty for an unrepresentable time.
pub fn edit_date_now(now_ms: i64, core_offset_secs: Option<i32>) -> String {
    let offset_ms = core_offset_secs.map_or_else(moon_core::util::time::local_utc_offset_ms, |s| {
        i64::from(s) * 1000
    });
    let wall_secs = now_ms.saturating_add(offset_ms).div_euclid(1000);
    moon_core::util::display_time::format_minute(wall_secs, chrono_tz::Tz::UTC)
}

/// Return distinct folder names the core will split, in first-seen order.
/// Paths are planned destinations; only separators retained INSIDE a `path_segments` segment
/// warn, so ordinary nested paths stay silent. No path is rewritten.
pub fn split_folder_names<'a>(paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen = HashSet::new();
    paths
        .into_iter()
        .flat_map(path_segments)
        .filter(|name| name.contains(['/', '\\']) && seen.insert(*name))
        .map(str::to_string)
        .collect()
}

/// Returns whether any strategy row is at or below a path prefix without allocating a row list.
pub fn has_row_under(rows: &[StrategyRow], prefix: &[String]) -> bool {
    rows.iter()
        .any(|row| path_starts_with(&row.folder_path, prefix))
}

/// One strictly empty folder and the complete core placement snapshot guarding its deletion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmptyFolderTarget {
    pub core: CoreId,
    pub path: String,
    pub expected_placements: Vec<(u64, String)>,
}

/// Bulk folder deletion plan. Occupied folders are counted, never converted into strategy deletes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmptyFolderDeletePlan {
    pub targets: Vec<EmptyFolderTarget>,
    pub skipped_non_empty: usize,
}

/// Plan deletion only for folders with no strategy at any depth, regardless of enabled state.
///
/// Every target carries its core's full placement snapshot so the feed can refuse the folder command
/// if a create, move, or delete races this plan. Missing cores and root paths produce no target.
pub fn empty_folder_delete_plan(
    rows_by_core: &[(CoreId, &[StrategyRow])],
    folders: &[(CoreId, String)],
) -> EmptyFolderDeletePlan {
    let mut plan = EmptyFolderDeletePlan::default();
    let mut seen = HashSet::new();
    for (core, candidate) in folders {
        let path = join_path(&split_path(candidate));
        if path.is_empty() || !seen.insert((*core, path.clone())) {
            continue;
        }
        let Some((_, rows)) = rows_by_core.iter().find(|(id, _)| id == core) else {
            continue;
        };
        if has_row_under(rows, &split_path(&path)) {
            plan.skipped_non_empty += 1;
            continue;
        }
        plan.targets.push(EmptyFolderTarget {
            core: *core,
            path,
            expected_placements: rows
                .iter()
                .map(|row| (row.id, row.folder_path.clone()))
                .collect(),
        });
    }
    plan
}

/// Why a delete cannot go ahead: how many of the targeted rows the core still runs.
///
/// A COUNT rather than a bare refusal, because the refusal has to be shown to the operator and
/// "some are enabled" is not an answer they can act on — the menu's right label and the Delete
/// key's notice both name the figure, which is the whole point of the guard being visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeleteBlock {
    /// Targeted rows the core reports as `checked`.
    pub enabled: usize,
    /// Every targeted row, enabled or not.
    pub total: usize,
}

/// Returns why a delete is blocked, or `None` when every affected strategy is disabled.
pub fn delete_block(rows: &[&StrategyRow]) -> Option<DeleteBlock> {
    let enabled = rows.iter().filter(|r| r.blocks_deletion()).count();
    (enabled > 0).then_some(DeleteBlock {
        enabled,
        total: rows.len(),
    })
}

// --- Creation -------------------------------------------------------------

/// Returns schema defaults for every field in a kind, using an empty string when absent.
pub fn default_fields(kind: &SchemaKind) -> Vec<(String, String)> {
    kind.sections
        .iter()
        .flat_map(|s| &s.fields)
        .map(|f| (f.name.clone(), f.default.clone().unwrap_or_default()))
        .collect()
}

/// Builds a named strategy of the requested kind from its schema defaults.
pub fn new_strategy(kind: &SchemaKind, name: &str, folder_path: &str) -> NewStrategySpec {
    let mut fields = default_fields(kind);
    set_field(&mut fields, STRATEGY_NAME_FIELD, name);
    // Moonbot represents the strategy kind in `SignalType`; during sync the server reconstructs
    // the snapshot kind byte from it. See `feed/live/commands.rs`. Without this explicit value, a
    // newly created Volumes strategy returned with the schema's default SignalType, Drops, ignoring
    // the kind selected in the dialog.
    set_field(&mut fields, "SignalType", &kind.name);
    NewStrategySpec {
        kind_ordinal: kind.ordinal,
        folder_path: folder_path.to_string(),
        fields,
        // A brand-new strategy has no source to sit beside.
        insert_after: None,
    }
}

// --- The terminal's former text clipboard, still accepted on paste ----------

/// Reverses the escaping of the former `[Strategy]` format: `\\` is a backslash, `\n` a newline.
fn unescape_value(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(ch) = it.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Parses the `[Strategy]` blocks terminals copied until #884 — one block per strategy with
/// `Kind`, `KindOrdinal`, `Path`, `Name`, then the fields — so a copy already shared that way
/// still pastes. Copy now writes MoonBot's own format instead. `None` for another format or
/// malformed blocks.
pub fn clip_from_text(text: &str) -> Option<Vec<ClipItem>> {
    let mut out: Vec<ClipItem> = Vec::new();
    let mut cur: Option<ClipItem> = None;
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim() == "[Strategy]" {
            if let Some(item) = cur.take() {
                out.push(item);
            }
            cur = Some(ClipItem {
                kind_ordinal: 0,
                kind: String::new(),
                name: String::new(),
                rel_path: Vec::new(),
                fields: Vec::new(),
                // Text arrives from another terminal, where a strategy id names something else.
                src: None,
            });
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        let item = cur.as_mut()?; // Content before the first block is not our format.
        let (key, value) = line.split_once('=')?;
        let value = unescape_value(value);
        match key {
            "Kind" => item.kind = value,
            "KindOrdinal" => item.kind_ordinal = value.parse().ok()?,
            "Path" => item.rel_path = split_path(&value),
            "Name" => item.name = value,
            _ => item.fields.push((key.to_string(), value)),
        }
    }
    if let Some(item) = cur.take() {
        out.push(item);
    }
    (!out.is_empty() && out.iter().all(|i| !i.name.is_empty())).then_some(out)
}

// --- Keyboard navigation over the drawn rows ------------------------------

/// One row the tree currently DRAWS, in draw order.
///
/// Distinct from `flat_order`, which the window keeps for Shift ranges and which holds strategies
/// alone: keyboard navigation moves over cores and folders too, so it needs the node-level
/// sequence. Both come from the same build walk, so they cannot describe different trees.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NavNode {
    Core(CoreId),
    Folder(CoreId, String),
    Strategy(CoreId, u64),
    /// A core's Deleted heading. Present so the order matches what is drawn, and skipped by
    /// [`nav_step`] — it is neither a folder nor a strategy, and the window has no third
    /// selection concept to land on it with.
    DeletedFolder(CoreId),
    DeletedStrategy(CoreId, u64),
}

impl NavNode {
    /// The `(core, folder path)` this node addresses, or `None` for the rows that address none.
    fn folder_key(&self) -> Option<(CoreId, String)> {
        match self {
            Self::Core(core) => Some((*core, String::new())),
            Self::Folder(core, path) => Some((*core, path.clone())),
            Self::Strategy(..) | Self::DeletedFolder(_) | Self::DeletedStrategy(..) => None,
        }
    }

    /// Whether the keyboard cursor may rest here.
    fn is_landable(&self) -> bool {
        !matches!(self, Self::DeletedFolder(_))
    }
}

/// Which way one navigation step moves the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavStep {
    Up,
    Down,
}

/// The next landable row in draw order, or `None` at the edge.
///
/// Deliberately does NOT wrap. A list that jumps from its last row back to its first turns a held
/// arrow into an endless loop over the whole tree, and the operator loses their place; stopping is
/// what every file manager does.
///
/// Args:
///     order: Rows in the order the tree draws them.
///     cursor: Row the selection rests on, or `None` when nothing is selected.
///     step: Direction to move.
///
/// Returns:
///     The row to select next; `None` at the edge, on an empty order, or when the cursor is not
///     drawn at all (a selection the current filter hides).
pub fn nav_step(order: &[NavNode], cursor: Option<&NavNode>, step: NavStep) -> Option<NavNode> {
    let landable = |node: &NavNode| node.is_landable();
    let Some(cursor) = cursor else {
        // Nothing selected: enter the list from the end the arrow points away from.
        return match step {
            NavStep::Down => order.iter().find(|n| landable(n)).cloned(),
            NavStep::Up => order.iter().rev().find(|n| landable(n)).cloned(),
        };
    };
    let at = order.iter().position(|n| n == cursor)?;
    match step {
        NavStep::Down => order.get(at + 1..)?.iter().find(|n| landable(n)).cloned(),
        NavStep::Up => order.get(..at)?.iter().rev().find(|n| landable(n)).cloned(),
    }
}

/// The row Left moves to when the cursor is a leaf or already collapsed.
///
/// Args:
///     cursor: Row the selection rests on.
///     strategy_folder: The cursor strategy's own `folder_path`, when it is a strategy.
///
/// Returns:
///     The containing folder, or the core when the row sits at its root; `None` for a row with no
///     navigable parent.
pub fn nav_parent(cursor: &NavNode, strategy_folder: Option<&str>) -> Option<NavNode> {
    match cursor {
        NavNode::Core(_) | NavNode::DeletedFolder(_) | NavNode::DeletedStrategy(..) => None,
        NavNode::Folder(core, path) => {
            let mut parts = split_path(path);
            parts.pop();
            Some(match parts.is_empty() {
                true => NavNode::Core(*core),
                false => NavNode::Folder(*core, join_path(&parts)),
            })
        }
        NavNode::Strategy(core, _) => {
            let parts = split_path(strategy_folder.unwrap_or_default());
            Some(match parts.is_empty() {
                true => NavNode::Core(*core),
                false => NavNode::Folder(*core, join_path(&parts)),
            })
        }
    }
}

/// Folder and core keys between two folder nodes inclusive, in draw order.
///
/// The folder-set counterpart of the Shift range `apply_click` runs over `flat_order`: strategies
/// between the two ends are stepped over rather than selected, because a folder selection and a
/// strategy selection are different sets and a Shift drag across a folder must not silently start
/// filling the other one.
///
/// Returns an empty vec when either end is not currently drawn.
pub fn folder_range(
    order: &[NavNode],
    anchor: &(CoreId, String),
    target: &(CoreId, String),
) -> Vec<(CoreId, String)> {
    let at = |key: &(CoreId, String)| {
        order
            .iter()
            .position(|n| n.folder_key().as_ref() == Some(key))
    };
    let (Some(ia), Some(ib)) = (at(anchor), at(target)) else {
        return Vec::new();
    };
    let (lo, hi) = if ia <= ib { (ia, ib) } else { (ib, ia) };
    order[lo..=hi]
        .iter()
        .filter_map(NavNode::folder_key)
        .collect()
}

// --- Cut, and the moves a cut paste becomes -------------------------------

/// What a pending Cut is holding, as the rows and folders the operator marked.
///
/// Folders travel WHOLE rather than as their expanded row lists, because a cut folder pasted into
/// the same core is one `move_folder` plus a rebase — its rows keep their ids — while the same
/// folder expanded into individual rows would arrive flat and lose the subtree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct CutOrigin {
    /// Strategies cut one by one.
    pub rows: Vec<(CoreId, u64)>,
    /// Folders cut whole. An empty path never appears: a core root is not something to cut.
    pub folders: Vec<(CoreId, Vec<String>)>,
}

impl CutOrigin {
    /// Whether a drawn strategy row renders dimmed: cut directly, or sitting under a cut folder.
    pub fn dims(&self, key: (CoreId, u64), folder_path: &str) -> bool {
        self.rows.contains(&key)
            || self
                .folders
                .iter()
                .any(|(core, path)| *core == key.0 && path_starts_with(folder_path, path))
    }

    /// The cut folders belonging to one core, with a selected PARENT subsuming its selected
    /// descendants.
    ///
    /// A Shift range over the tree selects every node between its ends, so a parent and a child
    /// of it routinely arrive together. Planning both would move the same rows twice — two
    /// overlapping rebases on the same core, or, across cores, the descendant's rows created a
    /// second time before anything is retired. The parent already carries its whole subtree, so
    /// the descendant is dropped here, once, rather than at each of the two call sites.
    fn folders_of(&self, core: CoreId) -> Vec<Vec<String>> {
        let mine: Vec<Vec<String>> = self
            .folders
            .iter()
            .filter(|(c, _)| *c == core)
            .map(|(_, path)| path.clone())
            .collect();
        mine.iter()
            .filter(|path| {
                !mine
                    .iter()
                    .any(|other| other != *path && starts_with(path, other))
            })
            .cloned()
            .collect()
    }

    /// The loosely cut rows of one core that no cut FOLDER of that core already carries.
    ///
    /// Same subsumption, one level down: a strategy inside a cut folder travels with that folder,
    /// so planning it individually as well would move it twice.
    fn loose_rows_of(&self, core: CoreId, rows: &[StrategyRow]) -> Vec<u64> {
        let folders = self.folders_of(core);
        self.rows
            .iter()
            .filter(|(c, _)| *c == core)
            .map(|(_, id)| *id)
            .filter(|id| {
                let Some(row) = rows.iter().find(|r| r.id == *id) else {
                    return true;
                };
                !folders
                    .iter()
                    .any(|folder| path_starts_with(&row.folder_path, folder))
            })
            .collect()
    }

    /// Every core this cut touches, in first-marked order.
    pub fn cores(&self) -> Vec<CoreId> {
        let mut out: Vec<CoreId> = Vec::new();
        for core in self
            .rows
            .iter()
            .map(|(c, _)| *c)
            .chain(self.folders.iter().map(|(c, _)| *c))
        {
            if !out.contains(&core) {
                out.push(core);
            }
        }
        out
    }
}

/// One `session::move_strategies` call: the row moves, plus the folder rebase that travels with a
/// relocated subtree so the core does not keep the emptied original path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveIntent {
    pub moves: Vec<(u64, String)>,
    pub rebase: Option<(String, String)>,
}

/// Plans the SAME-CORE half of pasting a cut: the intents that move the marked rows and folders
/// into `target`, keeping their original ids.
///
/// Keeping the ids is the whole difference between a cut and a copy — versions and order profit
/// are joined to a strategy through its id, so a "move" that created new rows would silently
/// detach both. Nothing here ever produces a [`NewStrategySpec`].
///
/// Args:
///     rows: The destination core's complete live strategy list.
///     cut: The pending cut.
///     core: The core being pasted INTO; only its own cut marks are handled here.
///     target: Destination folder segments; empty means the core root.
///
/// Returns:
///     One intent per folder plus at most one for the loose rows; empty when the paste would be a
///     no-op (nothing cut on this core, rows already in `target`, or a folder pasted into itself
///     or its own descendant).
pub fn cut_move_plan(
    rows: &[StrategyRow],
    cut: &CutOrigin,
    core: CoreId,
    target: &[String],
) -> Vec<MoveIntent> {
    let mut out = Vec::new();
    let target_path = join_path(target);

    for folder in cut.folders_of(core) {
        // `move_folder` already refuses a cycle; the equality check catches the other no-op, a
        // paste back into the folder's current parent.
        let mut moved_to = target.to_vec();
        moved_to.extend(folder.last().cloned());
        if moved_to == folder {
            continue;
        }
        let moves = move_folder(rows, &folder, target);
        if moves.is_empty() && starts_with(target, &folder) {
            continue;
        }
        out.push(MoveIntent {
            moves,
            rebase: Some((join_path(&folder), join_path(&moved_to))),
        });
    }

    let ids: HashSet<u64> = cut.loose_rows_of(core, rows).into_iter().collect();
    if !ids.is_empty() {
        // A row already sitting in the target is dropped rather than sent: the core would accept
        // the no-op move, but the whole list travels with it and a paste that changes nothing
        // should cost the core nothing.
        //
        // Compared through the tree's OWN path identity, never against the raw wire string: the
        // same folder can arrive spelled `a\b` and be drawn as `a/b`, so a raw `!=` would call a
        // row "elsewhere" and send a move that relocates it to where it already is.
        // `reorder_step` normalizes for the same reason.
        let loose: Vec<&StrategyRow> = rows
            .iter()
            .filter(|r| {
                ids.contains(&r.id) && join_path(&split_path(&r.folder_path)) != target_path
            })
            .collect();
        if !loose.is_empty() {
            out.push(MoveIntent {
                moves: move_to(&loose, target),
                rebase: None,
            });
        }
    }
    out
}

/// One row exactly as it stood when it was COPIED to the destination.
///
/// The identity travels, not just the id, because retirement happens a round trip later and the
/// operator can edit or move the source row in between. Deleting by id alone would then destroy an
/// edit the destination never received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CarriedRow {
    pub id: u64,
    pub name: String,
    pub folder_path: String,
}

/// What one SOURCE core contributes to a cross-core cut paste, and what must be retired there
/// once the destination confirms it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CutCarry {
    pub src: CoreId,
    /// The clipboard to create at the destination.
    pub clip: Vec<ClipItem>,
    /// EVERY row this carry copied, folder contents included, as it stood at copy time.
    pub rows: Vec<CarriedRow>,
    /// Folders marked whole on this core, for emptied-folder cleanup after the rows go.
    pub folders: Vec<Vec<String>>,
}

/// Plans the CROSS-CORE half of pasting a cut: what to create at `dst`, per source core.
///
/// Ids are per-core, so a strategy cannot be moved between cores at all — it is created at the
/// destination and retired at the source, and the retirement waits for the destination's echo
/// ([`cut_retire_plan`]). This function only prepares the create half; nothing here deletes.
///
/// Args:
///     by_core: Each core's complete live strategy list.
///     cut: The pending cut.
///     dst: The core being pasted INTO; its own marks belong to [`cut_move_plan`] instead.
///
/// Returns:
///     One carry per source core that contributed anything.
pub fn cut_carry_plan(
    by_core: &[(CoreId, &[StrategyRow])],
    cut: &CutOrigin,
    dst: CoreId,
) -> Vec<CutCarry> {
    let mut out = Vec::new();
    for src in cut.cores() {
        if src == dst {
            continue;
        }
        let Some((_, rows)) = by_core.iter().find(|(core, _)| *core == src) else {
            continue;
        };
        let ids = cut.loose_rows_of(src, rows);
        let folders = cut.folders_of(src);
        let id_set: HashSet<u64> = ids.iter().copied().collect();
        let loose: Vec<(CoreId, &StrategyRow)> = rows
            .iter()
            .filter(|r| id_set.contains(&r.id))
            .map(|r| (src, r))
            .collect();
        let mut clip = copy_rows(&loose);
        // Identity of everything that travels, so retirement can tell "the row I copied" from "a
        // row that happens to be there now".
        let mut carried: Vec<CarriedRow> = loose
            .iter()
            .map(|(_, r)| CarriedRow {
                id: r.id,
                name: r.name.clone(),
                folder_path: r.folder_path.clone(),
            })
            .collect();
        for folder in &folders {
            clip.extend(copy_folder(rows, folder));
            // A folder travels as its CONTENTS, recorded one by one. Retirement then deletes
            // exactly these rows rather than whatever the folder holds by the time the echo lands.
            for row in rows_under(rows, folder) {
                if carried.iter().any(|c| c.id == row.id) {
                    continue;
                }
                carried.push(CarriedRow {
                    id: row.id,
                    name: row.name.clone(),
                    folder_path: row.folder_path.clone(),
                });
            }
        }
        if clip.is_empty() || clip.iter().any(clip_item_is_hidden) {
            continue;
        }
        out.push(CutCarry {
            src,
            clip,
            rows: carried,
            folders,
        });
    }
    out
}

/// What may be retired at the SOURCE once the destination echoed the pasted names back, and what
/// has to stay.
///
/// An ENABLED strategy is never deleted — the same rule the delete guard enforces everywhere else
/// — so a cut whose source rows are running ends as a copy, and the count of what stayed is what
/// the notice reports. A folder goes whole only when every row beneath it may go; otherwise its
/// disabled rows leave individually and the folder remains with the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CutRetire {
    /// Rows that may go: still present, still disabled, and still exactly as they were copied.
    pub delete_rows: Vec<u64>,
    /// Folders that hold nothing but the rows above, so they can be retired once those go.
    pub empty_folders: Vec<Vec<String>>,
    /// Rows left behind because the core still runs them.
    pub kept_enabled: usize,
    /// Rows left behind because they were EDITED after the copy, so the destination has a stale
    /// version and deleting the source would destroy the newer one.
    pub kept_changed: usize,
}

/// Plans the source-side retirement of a confirmed cross-core cut.
///
/// Args:
///     rows: The SOURCE core's complete live strategy list.
///     carry_rows: Loose strategy ids that were carried across.
///     carry_folders: Folders that were carried across whole.
///
/// Returns:
///     The rows and folders to delete, and how many enabled rows were kept.
pub fn cut_retire_plan(
    rows: &[StrategyRow],
    carried: &[CarriedRow],
    carry_folders: &[Vec<String>],
) -> CutRetire {
    // Indexed once: `reconcile_cut_followups` calls this every frame while a cross-core cut is
    // waiting on its echo, and a per-id scan of the core's whole list would pay for that wait
    // over and over.
    let by_id: std::collections::HashMap<u64, &StrategyRow> =
        rows.iter().map(|row| (row.id, row)).collect();

    let mut delete_rows: Vec<u64> = Vec::new();
    let mut kept_enabled = 0usize;
    let mut kept_changed = 0usize;

    for want in carried {
        // Already gone from the source — nothing to retire, and nothing to report.
        let Some(row) = by_id.get(&want.id) else {
            continue;
        };
        if row.blocks_deletion() {
            kept_enabled += 1;
            continue;
        }
        // The row must still be the one that was COPIED. An operator has a whole round trip in
        // which to rename it or move it elsewhere, and the destination holds the version from
        // before that edit — so deleting it here would destroy the newer one and leave the stale
        // copy standing. Compared on the tree's own path identity, not the raw wire spelling.
        let same_place =
            join_path(&split_path(&row.folder_path)) == join_path(&split_path(&want.folder_path));
        if row.name != want.name || !same_place {
            kept_changed += 1;
            continue;
        }
        delete_rows.push(want.id);
    }

    delete_rows.sort_unstable();
    delete_rows.dedup();

    // A carried folder is retired only once NOTHING is left in it that is not already going. A row
    // added to it after the copy was never carried, so deleting the folder wholesale would destroy
    // a strategy the destination never received.
    let empty_folders: Vec<Vec<String>> = carry_folders
        .iter()
        .filter(|folder| {
            rows_under(rows, folder)
                .iter()
                .all(|row| delete_rows.binary_search(&row.id).is_ok())
        })
        .cloned()
        .collect();

    CutRetire {
        delete_rows,
        empty_folders,
        kept_enabled,
        kept_changed,
    }
}

/// Whether every name a paste sent has come back in the destination core's rows.
///
/// The echo is what makes a cross-core cut safe: until the destination reports the names, the
/// source must not lose anything.
pub fn names_echoed(rows: &[StrategyRow], names: &[String]) -> bool {
    // Indexed rather than re-scanned per name: this is polled every frame for as long as the echo
    // is outstanding, against a core that may hold hundreds of rows.
    let present: HashSet<&str> = rows.iter().map(|row| row.name.as_str()).collect();
    names.iter().all(|name| present.contains(name.as_str()))
}

// --- Copying a whole selection of folders ---------------------------------

/// Concatenates [`copy_folder`] over a selection, each folder relative to its OWN parent.
///
/// So pasting two selected folders recreates BOTH by name, which is what a file manager does with
/// a multi-folder copy. A folder nested inside another selected folder contributes nothing of its
/// own: its rows already travel inside the parent, and copying it twice would duplicate them at
/// the destination.
///
/// Args:
///     rows_by_core: Each core's complete live strategy list.
///     folders: The selected `(core, segments)` nodes; an EMPTY path means that core's root, which
///         contributes every one of its rows with its full path.
///
/// Returns:
///     One clipboard item per copied strategy, with the core it was copied from — the text
///     written for it needs that core's schema. EMPTY when every selected folder is empty - the
///     caller must not treat that as "nothing happened" and leave a previous clipboard armed.
pub fn copy_folders(
    rows_by_core: &[(CoreId, &[StrategyRow])],
    folders: &[(CoreId, Vec<String>)],
) -> Vec<(CoreId, ClipItem)> {
    let mut out = Vec::new();
    for (core, path) in folders {
        // A root selection subsumes every other folder of that core, and any folder nested in
        // another selected folder is already carried by it.
        let nested = folders.iter().any(|(other_core, other)| {
            other_core == core && other != path && starts_with(path, other)
        });
        if nested {
            continue;
        }
        let Some((_, rows)) = rows_by_core.iter().find(|(c, _)| c == core) else {
            continue;
        };
        out.extend(
            copy_folder(rows, path)
                .into_iter()
                .map(|item| (*core, item)),
        );
    }
    out
}

// --- Move to a chosen folder ----------------------------------------------

/// What a "Move to folder…" request is moving.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveSources {
    Strategies(Vec<u64>),
    Folders(Vec<Vec<String>>),
}

/// The destinations a "Move to folder…" dialog offers, in the order it lists them.
///
/// Three sources, because a folder can exist in three ways here: as the prefix of a live row's
/// path, as a folder the core reports in its own tree, and as a UI-only folder this window is
/// holding until its first strategy arrives. Folded case-insensitively, the way the core itself
/// compares folder names.
///
/// Args:
///     rows: The core's complete live strategy list.
///     reported: Folders the core reports in its own tree, already split.
///     local: UI-only folder paths this window holds for that core.
///     exclude: Folders being moved; neither they nor their descendants may be a destination.
///
/// Returns:
///     The root (an empty path) first, then every folder ordered case-insensitively.
pub fn move_destinations(
    rows: &[StrategyRow],
    reported: &[Vec<String>],
    local: &[Vec<String>],
    exclude: &[Vec<String>],
) -> Vec<Vec<String>> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<Vec<String>> = Vec::new();

    let mut consider = |parts: Vec<String>, out: &mut Vec<Vec<String>>| {
        if parts.is_empty() {
            return;
        }
        // A folder cannot move into itself or into its own subtree.
        if exclude.iter().any(|bad| starts_with(&parts, bad)) {
            return;
        }
        if seen.insert(join_path(&parts).to_lowercase()) {
            out.push(parts);
        }
    };

    for row in rows {
        // Every cumulative prefix, so an intermediate folder holding no row of its own is still
        // offered — it is drawn in the tree, so it must be reachable here.
        let parts = split_path(&row.folder_path);
        for take in 1..=parts.len() {
            consider(parts[..take].to_vec(), &mut out);
        }
    }
    for parts in reported.iter().chain(local.iter()) {
        for take in 1..=parts.len() {
            consider(parts[..take].to_vec(), &mut out);
        }
    }

    out.sort_by_cached_key(|parts| {
        let joined = join_path(parts);
        (joined.to_lowercase(), joined)
    });
    // The root leads: it is the one destination that always exists, and it is where "out of this
    // folder" means.
    let mut all = vec![Vec::new()];
    all.extend(out);
    all
}

/// Plans a "Move to folder…" confirmation as `move_strategies` intents.
///
/// Args:
///     rows: The core's complete live strategy list.
///     sources: The strategies or folders being moved.
///     target: Destination folder segments; empty means the core root.
///
/// Returns:
///     One intent for the loose strategies, or one per folder; empty when nothing would move.
pub fn move_to_folder_plan(
    rows: &[StrategyRow],
    sources: &MoveSources,
    target: &[String],
) -> Vec<MoveIntent> {
    match sources {
        MoveSources::Strategies(ids) => {
            let target_path = join_path(target);
            let wanted: HashSet<u64> = ids.iter().copied().collect();
            // Normalized before comparing, for the reason `cut_move_plan` documents: the raw wire
            // path may spell the target folder differently from the tree's own identity for it.
            let moving: Vec<&StrategyRow> = rows
                .iter()
                .filter(|r| {
                    wanted.contains(&r.id) && join_path(&split_path(&r.folder_path)) != target_path
                })
                .collect();
            match moving.is_empty() {
                true => Vec::new(),
                false => vec![MoveIntent {
                    moves: move_to(&moving, target),
                    rebase: None,
                }],
            }
        }
        MoveSources::Folders(folders) => folders
            .iter()
            .filter_map(|folder| {
                let mut moved_to = target.to_vec();
                moved_to.extend(folder.last().cloned());
                if moved_to == *folder || starts_with(target, folder) {
                    return None;
                }
                Some(MoveIntent {
                    moves: move_folder(rows, folder, target),
                    rebase: Some((join_path(folder), join_path(&moved_to))),
                })
            })
            .collect(),
    }
}

// --- Renaming a strategy --------------------------------------------------

/// Whether a strategy name is already used on this core, ignoring the strategy being renamed.
///
/// Names are global per core (see [`paste_plan`]), so the check spans every folder. Exact match,
/// the same rule [`moon_strategy_ops::names::unique_name`] encodes: the core distinguishes names that differ only in case,
/// and folding them here would refuse a rename the core would have accepted.
pub fn name_taken(rows: &[StrategyRow], own_id: u64, name: &str) -> bool {
    rows.iter().any(|r| r.id != own_id && r.name == name)
}

#[cfg(test)]
mod tests;
