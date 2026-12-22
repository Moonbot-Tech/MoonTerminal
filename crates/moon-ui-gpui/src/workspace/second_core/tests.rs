//! When a save counts as a group's second core (`groups_reaching_second_core`).

use moon_core::config::ServerConfig;

use super::groups_reaching_second_core;
use crate::settings::connections::table::new_server_row;

/// One saved row: `uid` in `group`, active or not.
fn row(uid: u64, group: &str, active: bool) -> ServerConfig {
    let mut s = new_server_row(uid, format!("core{uid}"), group.to_owned(), "", [0, 0, 0]);
    s.uid = uid;
    s.active = active;
    s
}

/// Every group is active.
fn all_active(_: &str) -> bool {
    true
}

/// The ask itself: one core in the group, a new one saved into it.
#[test]
fn a_second_core_added_to_a_group_asks() {
    let offer = include_str!("../second_core.rs")
        .split_once("fn offer_auto_for_second_core(")
        .expect("offer")
        .1
        .split_once("fn tick_second_core(")
        .expect("end of offer")
        .0;
    assert!(
        !offer.contains("edit_lite("),
        "offering AUTO must not modify the active preset"
    );
    let before = [row(1, "default", true)];
    let after = [row(1, "default", true), row(2, "default", true)];
    assert_eq!(
        groups_reaching_second_core(&before, &after, all_active),
        vec!["default".to_string()]
    );
}

/// A third core does not ask again: the group was already several.
#[test]
fn a_third_core_does_not_ask() {
    let before = [row(1, "default", true), row(2, "default", true)];
    let after = [
        row(1, "default", true),
        row(2, "default", true),
        row(3, "default", true),
    ];
    assert!(groups_reaching_second_core(&before, &after, all_active).is_empty());
}

/// Two cores saved at once into an empty group are the same moment — the group became several —
/// and must ask, or a newcomer who saves both together never sees the question.
#[test]
fn two_cores_saved_together_ask() {
    let after = [row(1, "default", true), row(2, "default", true)];
    assert_eq!(
        groups_reaching_second_core(&[], &after, all_active),
        vec!["default".to_string()]
    );
}

/// A second core in ANOTHER group is that group's first: no window gets a second core.
#[test]
fn the_first_core_of_another_group_does_not_ask() {
    let before = [row(1, "default", true)];
    let after = [row(1, "default", true), row(2, "night", true)];
    assert!(groups_reaching_second_core(&before, &after, all_active).is_empty());
}

/// Moving an existing core into the group keeps its row: only an ADDED core asks.
#[test]
fn a_core_moved_into_the_group_does_not_ask() {
    let before = [row(1, "default", true), row(2, "night", true)];
    let after = [row(1, "default", true), row(2, "default", true)];
    assert!(groups_reaching_second_core(&before, &after, all_active).is_empty());
}

/// A replaced row (one removed, one added) leaves the group at one core.
#[test]
fn a_replaced_core_does_not_ask() {
    let before = [row(1, "default", true)];
    let after = [row(2, "default", true)];
    assert!(groups_reaching_second_core(&before, &after, all_active).is_empty());
}

/// An inactive core does not connect, so it neither is the second core nor makes the new one
/// second.
#[test]
fn inactive_cores_do_not_count() {
    let before = [row(1, "default", false)];
    let after = [row(1, "default", false), row(2, "default", true)];
    assert!(groups_reaching_second_core(&before, &after, all_active).is_empty());
    let before = [row(1, "default", true)];
    let after = [row(1, "default", true), row(2, "default", false)];
    assert!(groups_reaching_second_core(&before, &after, all_active).is_empty());
}

/// An inactive group has no window to ask in and no panel to fill.
#[test]
fn an_inactive_group_does_not_ask() {
    let before = [row(1, "night", true)];
    let after = [row(1, "night", true), row(2, "night", true)];
    assert!(groups_reaching_second_core(&before, &after, |g| g != "night").is_empty());
}

/// Two groups reaching their second core in one save are each named once.
#[test]
fn each_group_is_named_once() {
    let before = [row(1, "a", true), row(2, "b", true)];
    let after = [
        row(1, "a", true),
        row(2, "b", true),
        row(3, "a", true),
        row(4, "a", true),
        row(5, "b", true),
    ];
    assert_eq!(
        groups_reaching_second_core(&before, &after, all_active),
        vec!["a".to_string(), "b".to_string()]
    );
}
