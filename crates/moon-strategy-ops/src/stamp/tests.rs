//! Revision stamps used to create or restore strategies.

use super::*;

/// Build a confirmed row with an explicit initial strategy format revision.
fn placed(id: u64, path: &str) -> StrategySnapshot {
    StrategySnapshot::new(
        id,
        1,
        0,
        false,
        moonproto::StrategyKind::from_ordinal(0),
        path,
        Default::default(),
    )
}

/// A created or restored strategy travels with the revision the core stamps on the ones it holds,
/// so its echo resolves on the fields.
#[test]
fn a_new_strategy_carries_the_cores_revision_stamp() {
    let mut full = vec![placed(1, ""), placed(2, "a")];
    assert_eq!(revision_stamp(&full), 1);
    full[0].strategy_ver = 12;
    full[1].strategy_ver = 12;
    assert_eq!(revision_stamp(&full), 12);
    full[1].strategy_ver = 17;
    assert_eq!(revision_stamp(&full), 17);
}

/// #1286: the first strategy on a core that holds none is sent as current MoonBot format 12, not
/// `0`. Sent as `0`, the core converted it as a pre-format-7 file and a MoonShot arrived with its
/// `TriggerKeyBuy` reset to 0. The literal is the format MoonBot 7.7x stamps on every strategy,
/// written here rather than read from the constant so the test cannot follow a wrong edit to it.
#[test]
fn the_first_strategy_on_an_empty_core_is_sent_in_the_current_format() {
    assert_eq!(revision_stamp(&[]), 12);
}
