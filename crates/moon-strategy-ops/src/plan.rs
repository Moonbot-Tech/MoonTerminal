//! Copy, paste, folder moves, and reorder plans over caller-supplied rows.

use std::collections::HashSet;

use crate::fields::strategy_kind_is_hidden;
use crate::names::{STRATEGY_NAME_FIELD, set_field, unique_name};
use crate::path::{join_path, path_segments, path_starts_with, split_path, starts_with};

/// Identity and placement exposed by a caller's strategy row.
pub trait PlacedRow {
    /// Strategy ID on its core.
    fn id(&self) -> u64;

    /// Raw folder path in MoonProto spelling.
    fn path(&self) -> &str;

    /// Strategy name already shown to the operator.
    fn name(&self) -> &str;

    /// The row's checked flag.
    fn checked(&self) -> bool;
}

/// The extra presentation data already formatted by a caller that copies a strategy.
pub trait CopyRow: PlacedRow {
    /// The original strategy kind ordinal.
    fn kind_ordinal(&self) -> u8;

    /// Kind name shown for the source row.
    fn kind_name(&self) -> &str;

    /// Formatted field text as it appears in the source row.
    fn fields(&self) -> &[(String, String)];
}

/// Specification for a new strategy created or pasted by the UI.
///
/// `fields` contains UI-formatted strings, as in `EditStrategyFields`, and the strategy name is
/// stored in the `"StrategyName"` field. The feed converts the strings to `FieldValue` entries
/// using the kind schema and assigns a new `strategy_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewStrategySpec {
    pub kind_ordinal: u8,
    pub folder_path: String,
    pub fields: Vec<(String, String)>,
    /// `(core, strategy id)` this strategy should sit immediately after; `None` appends.
    ///
    /// A copy belongs beside its source, not at the bottom of a list that can run to a hundred
    /// strategies. A PLACEMENT REQUEST, not a durable guarantee: moonproto keeps the snapshot
    /// order it is handed and an echo never reorders an id it already knows, so the position
    /// holds for the session — but a core reconnect or a terminal restart rebuilds the list in
    /// the server's own wire order, which is the Delphi core's and outside this terminal's say.
    ///
    /// CORE-QUALIFIED on purpose. Strategy ids are small per-core sequences, so an id borrowed
    /// from another core almost certainly EXISTS on the destination — it just belongs to an
    /// unrelated strategy, and the copy would land silently beside that one. Carrying the core
    /// lets the drain drop a foreign anchor where `server.id` is known, instead of asking every
    /// producer to remember the rule.
    pub insert_after: Option<(u64, u64)>,
}

/// Clipboard item containing source strategy data rather than a core reference, plus a path
/// relative to the copy base so it can be pasted into any core or folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyItem {
    pub kind_ordinal: u8,
    /// Kind name the source row displays; the former `[Strategy]` text carried it as `Kind`.
    pub kind: String,
    pub name: String,
    /// Path below the copy base; empty means the clipboard root.
    pub rel_path: Vec<String>,
    pub fields: Vec<(String, String)>,
    /// `(core, strategy id)` this was copied FROM, so a paste back onto that same core can put
    /// the copy beside its source instead of at the end of a hundred-strategy list.
    ///
    /// Meaningful only on that core: ids are per-core, so the feed command drain drops it when
    /// applying the paste to any other core. `None` for a folder copy — a folder's rows have no
    /// single anchor, and anchoring each one individually would interleave the copies through the
    /// original.
    /// The clipboard text deliberately does not carry it: a strategy shared as text arrives on a
    /// different machine where that id belongs to something else entirely.
    pub src: Option<(u64, u64)>,
}

/// Copy rows below the provided base as relative clipboard entries.
fn clip_with_base<R: CopyRow>(rows: &[&R], base: &[String]) -> Vec<CopyItem> {
    rows.iter()
        .map(|r| {
            let path = split_path(r.path());
            let rel = path.get(base.len()..).unwrap_or(&[]).to_vec();
            CopyItem {
                kind_ordinal: r.kind_ordinal(),
                kind: r.kind_name().to_owned(),
                name: r.name().to_owned(),
                rel_path: rel,
                fields: r.fields().to_vec(),
                src: None,
            }
        })
        .collect()
}

/// Copies selected strategies flat, with an empty `rel_path` for every item.
///
/// Paste therefore places each copy directly in the target folder. Original paths are discarded
/// because a multi-selection can span folders and users expect copies at the chosen destination.
/// Each item retains its source `(core, id)` so the feed can honor same-core placement and reject
/// a foreign anchor at the destination drain.
pub fn copy_rows<R: CopyRow>(rows: &[(u64, &R)]) -> Vec<CopyItem> {
    rows.iter()
        .map(|(core, r)| CopyItem {
            kind_ordinal: r.kind_ordinal(),
            kind: r.kind_name().to_owned(),
            name: r.name().to_owned(),
            rel_path: Vec::new(),
            fields: r.fields().to_vec(),
            src: Some((*core, r.id())),
        })
        .collect()
}

/// Copies a folder relative to its parent so paste preserves the folder name like a file manager.
pub fn copy_folder<R: CopyRow>(rows: &[R], folder_prefix: &[String]) -> Vec<CopyItem> {
    let under = rows_under(rows, folder_prefix);
    let parent_len = folder_prefix.len().saturating_sub(1);
    clip_with_base(&under, &folder_prefix[..parent_len])
}

/// Plans clipboard paste into a target folder, creating a uniquely named strategy per item.
///
/// Collisions within the batch are included. `taken_names` contains names already used anywhere
/// in the target core because Moonbot strategy names are global across its folders.
///
/// An item's remembered source travels through as the anchor: a strategy pasted back onto its
/// OWN core lands directly after the row it was copied from. The cross-core case needs no guard
/// here — the anchor is core-qualified and the feed's command drain drops a foreign one where
/// the destination core is known for certain.
pub fn paste_plan(
    clip: &[CopyItem],
    target: &[String],
    taken_names: &HashSet<String>,
) -> Vec<NewStrategySpec> {
    if clip.iter().any(copy_item_is_hidden) {
        return Vec::new();
    }
    let mut taken = taken_names.clone();
    let mut out = Vec::with_capacity(clip.len());
    for item in clip {
        let name = unique_name(&taken, &item.name);
        taken.insert(name.clone());
        let mut full = target.to_vec();
        full.extend(item.rel_path.iter().cloned());
        let mut fields = item.fields.clone();
        set_field(&mut fields, STRATEGY_NAME_FIELD, &name);
        out.push(NewStrategySpec {
            kind_ordinal: item.kind_ordinal,
            folder_path: join_path(&full),
            fields,
            insert_after: item.src,
        });
    }
    out
}

/// Returns every row at or below a path prefix.
pub fn rows_under<'a, R: PlacedRow>(rows: &'a [R], prefix: &[String]) -> Vec<&'a R> {
    rows.iter()
        .filter(|r| path_starts_with(r.path(), prefix))
        .collect()
}

/// Plans a folder rename as `(id, new folder_path)` for rows under `old_prefix`.
/// Replaces the last prefix segment with `new_name` and leaves other rows untouched.
pub fn rename_folder(
    rows: &[impl PlacedRow],
    old_prefix: &[String],
    new_name: &str,
) -> Vec<(u64, String)> {
    if old_prefix.is_empty() {
        return Vec::new();
    }
    let idx = old_prefix.len() - 1;
    rows.iter()
        .filter_map(|r| {
            let path = split_path(r.path());
            if !starts_with(&path, old_prefix) {
                return None;
            }
            let mut np = path.clone();
            np[idx] = new_name.to_string();
            Some((r.id(), join_path(&np)))
        })
        .collect()
}

/// Plans dragging a folder beneath a new parent as `(id, new folder_path)` entries.
///
/// Preserves the folder name and rebases its subtree under `target_parent + name + suffix`.
/// Returns no edits when the target is the folder itself or its descendant, preventing cycles.
pub fn move_folder(
    rows: &[impl PlacedRow],
    folder_path: &[String],
    target_parent: &[String],
) -> Vec<(u64, String)> {
    if folder_path.is_empty() || starts_with(target_parent, folder_path) {
        return Vec::new();
    }
    let name = folder_path[folder_path.len() - 1].clone();
    rows_under(rows, folder_path)
        .iter()
        .map(|r| {
            let path = split_path(r.path());
            let rel = path.get(folder_path.len()..).unwrap_or(&[]).to_vec();
            let mut np = target_parent.to_vec();
            np.push(name.clone());
            np.extend(rel);
            (r.id(), join_path(&np))
        })
        .collect()
}

/// Plans a flat move of selected strategies directly into `target`, discarding their original
/// paths because the multi-selection may span folders.
pub fn move_to<R: PlacedRow>(rows: &[&R], target: &[String]) -> Vec<(u64, String)> {
    let path = join_path(target);
    rows.iter().map(|r| (r.id(), path.clone())).collect()
}

/// Which way one reorder step moves the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveStep {
    /// One place towards the start of the folder.
    Up,
    /// One place towards its end.
    Down,
}

/// Move every selected strategy one place inside its own folder, and return the core's new order.
///
/// A core's strategy list is an ORDER the operator arranged in MoonBot, and moonproto synchronizes
/// it as the row sequence of a Full snapshot (`docs/strats.md`, "Strategy Order"). So a reorder is
/// not a local view preference: the whole list goes back to the core in its new sequence.
///
/// Two rules keep it behaving like every other list reorder:
///
///   * A row moves only inside its own folder. The protocol asks that one folder's strategies stay
///     a contiguous group, and a row that could walk out the top of its folder would silently
///     change what folder it is in — that is what dragging is for.
///   * Only rows the tree currently DRAWS take part. With a filter on, "up" therefore means above
///     the row visibly above it, while a hidden strategy keeps the slot it holds in the core's own
///     list. Moving against invisible neighbours instead would spend a press on nothing.
///
/// A block of adjacent selected rows moves together and stops at its folder's edge, one row at a
/// time, which is the usual behaviour of such a control.
///
/// Args:
///     rows: The core's complete strategy list, in the order the tree currently shows it.
///     selected: Strategy ids the operator is moving.
///     visible: Whether one row is drawn under the active filter.
///     step: Direction to move the selection.
///
/// Returns:
///     The core's complete new id sequence, or `None` when nothing in the selection can move —
///     an empty selection, or a block already sitting against the edge of its folder.
pub fn reorder_step<R: PlacedRow>(
    rows: &[&R],
    selected: &HashSet<u64>,
    visible: impl Fn(&R) -> bool,
    step: MoveStep,
) -> Option<Vec<u64>> {
    // Per folder, the INDEXES of the rows that folder draws. Indexes rather than ids because the
    // permutation is written back into exactly these slots, which leaves every hidden row and every
    // other folder's row untouched wherever it sits.
    let mut slots_by_folder: Vec<Vec<usize>> = Vec::new();
    let mut folder_at: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (at, row) in rows.iter().enumerate() {
        if !visible(row) {
            continue;
        }
        // The tree's own folder identity, so a row groups with the folder it is drawn under even
        // when the wire spelled the path with a backslash or a doubled separator.
        let folder = join_path(&split_path(row.path()));
        let group = match folder_at.get(&folder) {
            Some(&group) => group,
            None => {
                folder_at.insert(folder, slots_by_folder.len());
                slots_by_folder.push(Vec::new());
                slots_by_folder.len() - 1
            }
        };
        slots_by_folder[group].push(at);
    }

    let mut order: Vec<u64> = rows.iter().map(|row| row.id()).collect();
    let mut moved = false;
    for slots in &slots_by_folder {
        let mut ids: Vec<u64> = slots.iter().map(|&at| order[at]).collect();
        match step {
            // Front to back going up, back to front going down: each selected row is swapped with
            // the neighbour beyond it only when that neighbour is NOT itself selected, so a block
            // shifts by one and cannot pass through its own members.
            MoveStep::Up => {
                for at in 1..ids.len() {
                    if selected.contains(&ids[at]) && !selected.contains(&ids[at - 1]) {
                        ids.swap(at - 1, at);
                        moved = true;
                    }
                }
            }
            MoveStep::Down => {
                for at in (0..ids.len().saturating_sub(1)).rev() {
                    if selected.contains(&ids[at]) && !selected.contains(&ids[at + 1]) {
                        ids.swap(at, at + 1);
                        moved = true;
                    }
                }
            }
        }
        for (&at, id) in slots.iter().zip(ids) {
            order[at] = id;
        }
    }
    moved.then_some(order)
}

/// Swap a populated folder's complete subtree with its adjacent sibling block.
///
/// `rows` is the complete displayed order, including filtered-out strategies. A sibling is
/// either a child folder of the same parent (all descendants) or one strategy directly in that
/// parent. Empty folders have no ids and therefore no movable position. Nested moves rewrite
/// only their parent's slots; every block retains its current internal order.
///
/// Args:
///     rows: Complete displayed strategy order, including rows hidden by the active filter.
///     folder: Canonical segments of the folder to move.
///     step: Direction in which to swap the folder subtree.
///
/// Returns:
///     The complete id sequence, or `None` for an empty folder, root, or boundary move.
pub fn reorder_folder_step<R: PlacedRow>(
    rows: &[&R],
    folder: &[String],
    step: MoveStep,
) -> Option<Vec<u64>> {
    let (name, parent) = folder.split_last()?;
    let mut slots = Vec::new();
    let mut blocks: Vec<Vec<u64>> = Vec::new();
    let mut folders = std::collections::HashMap::new();
    for (at, row) in rows.iter().enumerate() {
        if !path_starts_with(row.path(), parent) {
            continue;
        }
        slots.push(at);
        let block = match path_segments(row.path()).nth(parent.len()) {
            Some(child) => *folders.entry(child).or_insert_with(|| {
                blocks.push(Vec::new());
                blocks.len() - 1
            }),
            None => {
                blocks.push(Vec::new());
                blocks.len() - 1
            }
        };
        blocks[block].push(row.id());
    }
    let at = *folders.get(name.as_str())?;
    let neighbor = match step {
        MoveStep::Up => at.checked_sub(1)?,
        MoveStep::Down => (at + 1 < blocks.len()).then_some(at + 1)?,
    };
    blocks.swap(at, neighbor);
    let mut order: Vec<u64> = rows.iter().map(|row| row.id()).collect();
    for (slot, id) in slots.into_iter().zip(blocks.into_iter().flatten()) {
        order[slot] = id;
    }
    Some(order)
}

/// Whether clipboard data identifies the hidden kind by ordinal, display name, or `SignalType`.
pub fn copy_item_is_hidden(item: &CopyItem) -> bool {
    let hidden_name = |value: &str| {
        let value = value.trim();
        value.eq_ignore_ascii_case("ChartWall") || value.eq_ignore_ascii_case("Chart Wall")
    };
    strategy_kind_is_hidden(item.kind_ordinal)
        || hidden_name(&item.kind)
        || item
            .fields
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("SignalType") && hidden_name(value))
}

#[cfg(test)]
mod tests;
