//! Copy, paste, movement and reorder contracts over neutral source rows.

use super::*;

/// Neutral placed row implementing the same read projections as the feed.
struct TestRow {
    id: u64,
    name: String,
    folder_path: String,
    checked: bool,
    fields: Vec<(String, String)>,
}

impl PlacedRow for TestRow {
    /// Use the original strategy ID for placement anchors.
    fn id(&self) -> u64 {
        self.id
    }

    /// Keep the core spelling until the planner applies its path rules.
    fn path(&self) -> &str {
        &self.folder_path
    }

    /// Keep the name already resolved by the feed.
    fn name(&self) -> &str {
        &self.name
    }

    /// Report the latest checked flag without inferring engine activity.
    fn checked(&self) -> bool {
        self.checked
    }
}

impl CopyRow for TestRow {
    /// Forward the row's strategy kind.
    fn kind_ordinal(&self) -> u8 {
        1
    }

    /// Keep the original display kind in clipboard data.
    fn kind_name(&self) -> &str {
        "Long"
    }

    /// Copy the field text that the feed already formatted for this row.
    fn fields(&self) -> &[(String, String)] {
        &self.fields
    }
}

/// Build one row with a stable kind and a formatted amount.
fn row(id: u64, name: &str, path: &str, checked: bool) -> TestRow {
    TestRow {
        id,
        name: name.into(),
        folder_path: path.into(),
        checked,
        fields: vec![
            (STRATEGY_NAME_FIELD.into(), name.into()),
            ("Amount".into(), "10".into()),
        ],
    }
}

/// Moving only direct children instead of the full prefix would strand nested strategies.
/// The frozen sequence also catches splitting the neighboring subtree or losing an id.
#[test]
fn folder_reorder_moves_recursive_blocks_and_stops_at_boundaries() {
    let rows = [
        row(1, "a", "F", false),
        row(2, "b", "F/N", false),
        row(3, "c", "F/N/Deep", false),
        row(4, "d", "G/N", false),
        row(5, "e", "G", false),
    ];
    let refs: Vec<_> = rows.iter().collect();
    let folder = split_path("F");
    let moved = reorder_folder_step(&refs, &folder, MoveStep::Down).unwrap();
    assert_eq!(moved, [4, 5, 1, 2, 3]);
    assert_eq!(
        moved.iter().copied().collect::<HashSet<_>>(),
        HashSet::from([1, 2, 3, 4, 5])
    );
    assert_eq!(reorder_folder_step(&refs, &folder, MoveStep::Up), None);
    assert_eq!(
        reorder_folder_step(&refs, &split_path("G"), MoveStep::Down),
        None
    );
    assert_eq!(
        reorder_folder_step(&refs, &split_path("Empty"), MoveStep::Down),
        None
    );
    let reordered: Vec<_> = moved
        .iter()
        .map(|id| rows.iter().find(|row| row.id == *id).unwrap())
        .collect();
    assert_eq!(
        reorder_folder_step(&reordered, &folder, MoveStep::Down),
        None
    );
    assert_eq!(
        reorder_folder_step(&reordered, &folder, MoveStep::Up),
        Some(vec![1, 2, 3, 4, 5])
    );
}

/// Using string prefixes or the root sibling level would move unrelated folders; ignoring
/// loose siblings would prevent a folder from crossing a strategy directly inside its parent.
#[test]
fn folder_reorder_respects_parent_segments_and_loose_siblings() {
    let rows = [
        row(1, "outside", "Pine", false),
        row(2, "a", "P/F", false),
        row(3, "b", "P\\F\\Deep", false),
        row(4, "loose", "P", false),
        row(5, "sibling", "P/G", false),
        row(6, "outside", "Q", false),
    ];
    let refs: Vec<_> = rows.iter().collect();
    assert_eq!(
        reorder_folder_step(&refs, &split_path("P/F"), MoveStep::Down),
        Some(vec![1, 4, 2, 3, 5, 6])
    );
    assert_eq!(
        reorder_folder_step(&refs, &split_path("P/F"), MoveStep::Up),
        None
    );
    assert_eq!(reorder_folder_step(&refs, &[], MoveStep::Down), None);
}

#[test]
fn copy_rows_flattens_to_target() {
    // A multi-selection from different folders has empty relative paths, so paste puts all in target.
    let rows = [
        row(1, "a", "grpA/p1", false),
        row(2, "b", "grpB/sub/p2", false),
    ];
    let refs: Vec<_> = rows.iter().map(|r| (7, r)).collect();
    let clip = copy_rows(&refs);
    assert!(clip.iter().all(|c| c.rel_path.is_empty()));
    // `paste_plan` therefore places both directly in the target folder.
    let plan = paste_plan(&clip, &split_path("dest"), &HashSet::new());
    assert!(plan.iter().all(|n| n.folder_path == "dest"));
}

/// A pasted strategy carries its source anchor, CORE-QUALIFIED.
///
/// Plausible edit this catches: the anchor is reduced to a bare id "because the caller knows
/// the core" — and a cross-core paste then anchors to whatever unrelated strategy holds that
/// small id on the destination. `placement::anchor_on_core` is what drops a foreign
/// one; it can only do that if the core travels with the id.
#[test]
fn a_paste_carries_its_source_anchor_with_the_core() {
    let src = row(42, "S", "fld", false);
    let clip = copy_rows(&[(7, &src)]);
    let plan = paste_plan(&clip, &split_path("fld"), &HashSet::new());
    assert_eq!(plan[0].insert_after, Some((7, 42)));
}

/// A FOLDER copy carries no anchor: its rows would otherwise interleave with the originals.
#[test]
fn a_folder_copy_carries_no_anchor() {
    let rows = vec![
        row(1, "a", "parent/fld", false),
        row(2, "b", "parent/fld/sub", false),
    ];
    let clip = copy_folder(&rows, &split_path("parent/fld"));
    assert!(clip.iter().all(|c| c.src.is_none()));
    let plan = paste_plan(&clip, &split_path("dest"), &HashSet::new());
    assert!(plan.iter().all(|n| n.insert_after.is_none()));
}

#[test]
fn copy_folder_keeps_folder_name() {
    let rows = vec![
        row(1, "a", "parent/fld", false),
        row(2, "b", "parent/fld/sub", false),
        row(3, "c", "other", false),
    ];
    let clip = copy_folder(&rows, &split_path("parent/fld"));
    // Relative to parent, the `fld` segment is preserved.
    let rels: Vec<Vec<String>> = clip.iter().map(|c| c.rel_path.clone()).collect();
    assert!(rels.contains(&split_path("fld")));
    assert!(rels.contains(&split_path("fld/sub")));
    assert_eq!(clip.len(), 2);
}

#[test]
fn paste_plan_rebases_and_dedups() {
    let clip = vec![
        CopyItem {
            kind_ordinal: 1,
            kind: "Long".to_string(),
            name: "S".to_string(),
            rel_path: vec![],
            fields: vec![(STRATEGY_NAME_FIELD.to_string(), "S".to_string())],
            src: None,
        },
        CopyItem {
            kind_ordinal: 1,
            kind: "Long".to_string(),
            name: "S".to_string(),
            rel_path: split_path("sub"),
            fields: vec![(STRATEGY_NAME_FIELD.to_string(), "S".to_string())],
            src: None,
        },
    ];
    let mut taken = HashSet::new();
    taken.insert("S".to_string());
    let plan = paste_plan(&clip, &split_path("dest"), &taken);
    assert_eq!(plan[0].folder_path, "dest");
    assert_eq!(plan[1].folder_path, "dest/sub");
    // Both names are unique and do not collide with each other.
    let n0 = plan[0]
        .fields
        .iter()
        .find(|(n, _)| n == STRATEGY_NAME_FIELD)
        .unwrap()
        .1
        .clone();
    let n1 = plan[1]
        .fields
        .iter()
        .find(|(n, _)| n == STRATEGY_NAME_FIELD)
        .unwrap()
        .1
        .clone();
    assert_eq!(n0, "(2) S");
    assert_eq!(n1, "(3) S");
    assert_ne!(n0, n1);
}

#[test]
fn rename_folder_rewrites_matching_only() {
    let rows = vec![
        row(1, "a", "a/old", false),
        row(2, "b", "a/old/sub", false),
        row(3, "c", "a/keep", false),
    ];
    let edits = rename_folder(&rows, &split_path("a/old"), "new");
    assert_eq!(edits.len(), 2);
    assert!(edits.contains(&(1, "a/new".to_string())));
    assert!(edits.contains(&(2, "a/new/sub".to_string())));
}

#[test]
fn move_folder_keeps_name_and_guards_self() {
    let rows = vec![
        row(1, "a", "src/fld", false),
        row(2, "b", "src/fld/sub", false),
        row(3, "c", "other", false),
    ];
    let edits = tree_ops_move_folder(&rows, "src/fld", "dest");
    assert!(edits.contains(&(1, "dest/fld".to_string())));
    assert!(edits.contains(&(2, "dest/fld/sub".to_string())));
    assert_eq!(edits.len(), 2);
    // Moving into itself or a descendant is a no-op.
    assert!(tree_ops_move_folder(&rows, "src/fld", "src/fld/sub").is_empty());
}

fn tree_ops_move_folder(rows: &[TestRow], folder: &str, target: &str) -> Vec<(u64, String)> {
    move_folder(rows, &split_path(folder), &split_path(target))
}

#[test]
fn move_to_flattens_to_target() {
    // Moving a multi-selection from different folders puts every row directly in the target.
    let rows = [
        row(1, "a", "src/p1", false),
        row(2, "b", "other/grp/p2", false),
    ];
    let refs: Vec<&TestRow> = rows.iter().collect();
    let edits = move_to(&refs, &split_path("dest"));
    assert!(edits.contains(&(1, "dest".to_string())));
    assert!(edits.contains(&(2, "dest".to_string())));
}

/// Runs one step over a core list, with every row visible unless `hidden` names it.
fn step(rows: &[TestRow], selected: &[u64], hidden: &[u64], dir: MoveStep) -> Option<Vec<u64>> {
    let refs: Vec<&TestRow> = rows.iter().collect();
    let picked: HashSet<u64> = selected.iter().copied().collect();
    reorder_step(&refs, &picked, |row| !hidden.contains(&row.id), dir)
}

/// The whole core list comes back, not just the moved pair: the sequence IS the payload the core
/// is sent, so a partial list would tell it to rearrange everything else too.
#[test]
fn one_step_swaps_with_the_neighbour_and_returns_the_whole_list() {
    let rows = vec![
        row(1, "a", "f", false),
        row(2, "b", "f", false),
        row(3, "c", "f", false),
    ];
    assert_eq!(step(&rows, &[3], &[], MoveStep::Up), Some(vec![1, 3, 2]));
    assert_eq!(step(&rows, &[1], &[], MoveStep::Down), Some(vec![2, 1, 3]));
}

/// A row at the edge of its folder has nowhere to go, and `None` is what disables the button rather
/// than sending the core an order identical to the one it holds.
#[test]
fn a_row_against_the_edge_of_its_folder_reports_nothing_to_do() {
    let rows = vec![row(1, "a", "f", false), row(2, "b", "f", false)];
    assert_eq!(step(&rows, &[1], &[], MoveStep::Up), None);
    assert_eq!(step(&rows, &[2], &[], MoveStep::Down), None);
    assert_eq!(step(&rows, &[], &[], MoveStep::Up), None);
}

/// Folders are independent lists. A row must not walk out of the top of its own folder into the one
/// drawn above it — that would change what folder it is in, silently, through a button whose whole
/// promise is that it only moves things around.
#[test]
fn a_row_never_leaves_its_own_folder() {
    let rows = vec![
        row(1, "a", "one", false),
        row(2, "b", "two", false),
        row(3, "c", "two", false),
    ];
    assert_eq!(step(&rows, &[2], &[], MoveStep::Up), None);
    // ... and moving inside the second folder leaves the first one's row exactly where it sits.
    assert_eq!(step(&rows, &[3], &[], MoveStep::Up), Some(vec![1, 3, 2]));
}

/// The same folder spelled two ways is ONE folder in the tree, so it has to be one list here too.
#[test]
fn folder_identity_follows_the_trees_own_path_split() {
    let rows = vec![
        row(1, "a", "deep/inner", false),
        row(2, "b", "deep\\inner", false),
    ];
    assert_eq!(step(&rows, &[2], &[], MoveStep::Up), Some(vec![2, 1]));
}

/// A selected block moves as a block and stops at the edge together, instead of collapsing onto
/// itself when its members swap through each other.
#[test]
fn a_block_moves_together_and_stops_at_the_edge() {
    let rows = vec![
        row(1, "a", "f", false),
        row(2, "b", "f", false),
        row(3, "c", "f", false),
        row(4, "d", "f", false),
    ];
    assert_eq!(
        step(&rows, &[3, 4], &[], MoveStep::Up),
        Some(vec![1, 3, 4, 2])
    );
    assert_eq!(step(&rows, &[1, 2], &[], MoveStep::Up), None);
}

/// With a filter on, "up" means above the row visibly above it. A hidden strategy keeps the slot it
/// holds in the core's list — the press moves the selection past it, not into its place.
#[test]
fn a_hidden_row_keeps_its_slot_while_the_visible_ones_move_around_it() {
    let rows = vec![
        row(1, "a", "f", false),
        row(2, "hidden", "f", false),
        row(3, "c", "f", false),
    ];
    // Slots 0 and 2 are the drawn ones; they exchange, and slot 1 still holds the hidden row.
    assert_eq!(step(&rows, &[3], &[2], MoveStep::Up), Some(vec![3, 2, 1]));
}
