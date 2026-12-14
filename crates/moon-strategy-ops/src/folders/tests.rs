//! Unit tests for folder-tree edits.

use super::{rebase, sendable, with_added, without};

/// The rewrite covers the folder and everything under it. The tree is submitted as the COMPLETE
/// desired set, so a path left un-rewritten is a folder the core is told to keep at its old name,
/// with the renamed one arriving beside it.
#[test]
fn a_rename_rewrites_the_folder_and_its_whole_subtree() {
    let tree = vec![
        "Research".to_string(),
        "Research/Deep".to_string(),
        "Live".to_string(),
    ];
    assert_eq!(
        rebase(&tree, "Research", "Archive"),
        vec!["Archive", "Archive/Deep", "Live"]
    );
}

/// "Under" is a segment boundary, never a character prefix. Rewriting a folder that merely starts
/// with the same letters would rename something nobody touched — and, the tree being complete,
/// delete the original by omission in the same breath.
#[test]
fn a_folder_sharing_a_prefix_is_left_alone() {
    let tree = vec!["Research".to_string(), "Research2".to_string()];
    assert_eq!(
        rebase(&tree, "Research", "Archive"),
        vec!["Archive", "Research2"]
    );
}

/// The core compares folder paths case-insensitively, so the rewrite must too: a tree that kept
/// `RESEARCH/Deep` while renaming `Research` would ask the core to hold one folder under two names,
/// and the one it dropped would be the operator's.
#[test]
fn the_match_ignores_case_while_the_new_spelling_is_kept() {
    let tree = vec!["research".to_string(), "RESEARCH/Deep".to_string()];
    assert_eq!(
        rebase(&tree, "Research", "Archive"),
        vec!["Archive", "Archive/Deep"]
    );
}

/// Renaming onto a name that already exists merges the two folders; the list must say so once.
#[test]
fn a_rename_onto_an_existing_folder_lists_it_once() {
    let tree = vec!["Old".to_string(), "New".to_string()];
    assert_eq!(rebase(&tree, "Old", "New"), vec!["New"]);
}

/// Changing only case would restyle the tree the core still recognizes as the same tree.
#[test]
fn a_case_only_rename_keeps_the_original_tree_spelling() {
    let tree = vec!["Research".to_string(), "Research/Deep".to_string()];
    assert_eq!(rebase(&tree, "Research", "RESEARCH"), tree);
}

/// A root or missing source cannot move any branch in the tree.
#[test]
fn a_tree_with_nothing_to_rebase_comes_back_unchanged() {
    let tree = vec!["Alpha".to_string(), "Alpha/Deep".to_string()];
    assert_eq!(rebase(&tree, "", "Beta"), tree);
    assert_eq!(rebase(&tree, "Missing", "X"), tree);
}

/// A move is the same rewrite with a longer destination — one operation, so a drag and a rename
/// cannot drift apart.
#[test]
fn a_move_reparents_the_subtree() {
    let tree = vec![
        "Live".to_string(),
        "Live/Deep".to_string(),
        "Box".to_string(),
    ];
    assert_eq!(
        rebase(&tree, "Live", "Box/Live"),
        vec!["Box/Live", "Box/Live/Deep", "Box"]
    );
}

/// Adding is idempotent, case-insensitively: the same folder asked for twice is one folder, and a
/// second spelling of it would ask the core to create it again.
#[test]
fn adding_a_folder_the_tree_already_holds_changes_nothing() {
    let tree = vec!["Research".to_string()];
    assert_eq!(
        with_added(&tree, "Research/New"),
        vec!["Research", "Research/New"]
    );
    assert_eq!(with_added(&tree, "research"), tree);
}

/// A `/` inside a folder name is sendable once quoted (MoonBot 7.74 F6+); whitespace no longer
/// decides anything, and an unquoted `/` stays a separator.
#[test]
fn a_quoted_folder_name_with_a_slash_is_sendable() {
    assert!(sendable(["Research", "Research/Deep"].into_iter()));
    assert!(sendable(
        [r#""EMA/USDT""#, r#""EMA/USDT"/UNIT_01"#].into_iter()
    ));
    assert!(sendable(["EMA / ORGANIC"].into_iter()));
    assert!(sendable(["EMA "].into_iter()));
}

/// The library validator's remaining rules: malformed quoting, control characters, empty segments
/// and over-long paths refuse the submission.
#[test]
fn quotes_control_characters_and_overlong_paths_are_not_sendable() {
    assert!(!sendable(["say \"no\""].into_iter()));
    assert!(sendable([r#""say ""no""""#].into_iter()));
    assert!(!sendable(["two\nlines"].into_iter()));
    assert!(!sendable(["a/"].into_iter()));
    // 255 BYTES, not characters: a Cyrillic name half that long already exceeds it.
    let long = "я".repeat(128);
    assert!(!sendable([long.as_str()].into_iter()));
    let fits = "я".repeat(127);
    assert!(sendable([fits.as_str()].into_iter()));
    // An empty path is the root, which is always acceptable.
    assert!(sendable([""].into_iter()));
}

/// Removal is omission, and it takes the whole subtree with it — a descendant left in the desired
/// tree would ask the core to keep the folder it was just told to drop.
#[test]
fn removing_a_folder_takes_its_subtree_and_nothing_else() {
    let tree = vec![
        "Research".to_string(),
        "Research/Deep".to_string(),
        "Research2".to_string(),
        "Live".to_string(),
    ];
    assert_eq!(without(&tree, "Research"), vec!["Research2", "Live"]);
    assert_eq!(without(&tree, "Missing"), tree);
}

/// A path MoonProto cannot decode is one folder of its own in the library's confirmed tree, not a
/// child of the folder its text starts with: removing or renaming `Research` must leave it as it is.
/// A raw-text prefix test (`research/`) would drop it from the desired tree, and the core would
/// delete it by omission.
#[test]
fn an_undecodable_path_is_not_inside_the_folder_its_text_starts_with() {
    let tree = vec![
        "Research".to_string(),
        r#"Research/"x"#.to_string(),
        r#""Research/Deep"/Leaf"#.to_string(),
    ];
    assert_eq!(
        without(&tree, "Research"),
        vec![r#"Research/"x"#, r#""Research/Deep"/Leaf"#]
    );
    assert_eq!(
        rebase(&tree, "Research", "Archive"),
        vec!["Archive", r#"Research/"x"#, r#""Research/Deep"/Leaf"#]
    );
    // A quoted name moved under a new parent keeps its quoting.
    assert_eq!(
        rebase(&tree, r#""Research/Deep""#, "Box"),
        vec!["Research", r#"Research/"x"#, "Box/Leaf"]
    );
    assert_eq!(
        rebase(&["A/B".to_string()], "A", r#""X/Y""#),
        vec![r#""X/Y"/B"#]
    );
}

/// Treating a backslash as a separator would remove a distinct folder from the desired tree.
#[test]
fn removal_preserves_the_folder_with_a_literal_backslash() {
    let tree = vec!["Research/Deep".to_string(), r"Research\Deep".to_string()];
    assert_eq!(without(&tree, "research/deep"), vec![r"Research\Deep"]);
}

/// Treating a backslash as a separator would suppress creation of a distinct folder path.
#[test]
fn addition_distinguishes_a_slash_from_a_backslash() {
    let tree = vec![r"Research\Deep".to_string()];
    assert_eq!(
        with_added(&tree, "Research/Deep"),
        vec![r"Research\Deep", "Research/Deep"]
    );
}

/// Splitting on backslashes would move a sibling and rewrite the spelling of a real descendant.
#[test]
fn rebase_preserves_literal_backslashes_and_subtree_boundaries() {
    let tree = vec![
        "Research".to_string(),
        r"Research\Deep".to_string(),
        r"Research/Deep\Leaf".to_string(),
    ];
    assert_eq!(
        rebase(&tree, "research", "Archive"),
        vec!["Archive", r"Research\Deep", r"Archive/Deep\Leaf"]
    );
    assert_eq!(
        rebase(&tree, r"research\deep", "Archive"),
        vec!["Research", "Archive", r"Research/Deep\Leaf"]
    );
}

/// A folder name whose lowercase form is LONGER than the name itself. `İ` (U+0130) lowercases to
/// two characters, so a rewrite that sliced the raw path at the folded prefix's byte length would
/// cut mid-character and panic — on a string this terminal received from a core.
#[test]
fn a_name_that_changes_length_when_folded_is_still_rebased() {
    let tree = vec!["İ".to_string(), "İ/Deep".to_string(), "Other".to_string()];
    assert_eq!(rebase(&tree, "İ", "Box"), vec!["Box", "Box/Deep", "Other"]);
    assert_eq!(without(&tree, "İ"), vec!["Other"]);
}
