//! Regression tests for plain-folder ownership of reorder commands.

use super::retire_strategy_for_folder;
use std::collections::HashSet;

#[test]
fn repeated_shift_keeps_the_first_folder_and_can_shrink_back() {
    use super::tree::ops::NavNode;
    let order = ["a", "b", "c", "d"].map(|path| NavNode::Folder(7, path.into()));
    let mut selected = HashSet::new();
    let mut start = None;
    let key = |path: &str| (7, path.to_owned());
    for (path, shift, command, expected) in [
        ("a", false, false, "a"),
        ("a", false, false, "a"),
        ("b", true, false, "ab"),
        ("c", true, false, "abc"),
        ("d", true, false, "abcd"),
        ("c", true, false, "abc"),
        ("b", false, true, "ac"),
        ("d", true, false, "bcd"),
    ] {
        super::select_folders(
            &mut selected,
            &mut start,
            &key(path),
            &order,
            shift,
            command,
        );
        assert_eq!(
            selected,
            expected.chars().map(|ch| key(&ch.to_string())).collect()
        );
    }
    super::select_folders(
        &mut selected,
        &mut start,
        &key("c"),
        &order[2..],
        true,
        false,
    );
    assert_eq!(start, Some(key("c")));
    assert_eq!(selected, HashSet::from([key("c")]));
}

/// Retaining any strategy state after a plain folder click would leave arrows on the old row.
#[test]
fn plain_folder_click_retires_the_previous_strategy() {
    let mut selected = Some((7, 42));
    let mut anchor = selected;
    let mut sel = HashSet::from([(7, 42)]);
    assert!(retire_strategy_for_folder(
        "Folder",
        false,
        false,
        &mut selected,
        &mut anchor,
        &mut sel
    ));
    assert_eq!(selected, None);
    assert_eq!(anchor, None);
    assert!(sel.is_empty());
}

/// Clearing on modified gestures or core clicks would widen the change into existing multiselection.
#[test]
fn modified_and_core_clicks_preserve_strategy_selection() {
    for (path, shift, command) in [
        ("Folder", true, false),
        ("Folder", false, true),
        ("", false, false),
    ] {
        let mut selected = Some((7, 42));
        let mut anchor = selected;
        let mut sel = HashSet::from([(7, 42)]);
        assert!(!retire_strategy_for_folder(
            path,
            shift,
            command,
            &mut selected,
            &mut anchor,
            &mut sel
        ));
        assert_eq!(selected, Some((7, 42)));
        assert_eq!(anchor, selected);
        assert_eq!(sel, HashSet::from([(7, 42)]));
    }
}
