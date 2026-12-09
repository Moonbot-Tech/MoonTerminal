//! Placement and reservations for copies submitted before the destination echoes.

use super::*;
use crate::recording::{
    WireCall,
    golden::{core, row},
};

/// A same-core copy lands immediately after its source and keeps the checks on the original.
#[test]
fn copy_on_the_same_core_uses_the_source_anchor() {
    let mut source = row(10, "XALPHA", "dir/a");
    source.checked = true;
    let wire = core(vec![source, row(20, "UNIT_01", "")]);
    let outcome = copy_between(
        (1, &wire),
        (1, &wire),
        &[10],
        &["dir".into()],
        100,
        &mut CopyReservations::default(),
    );
    assert_eq!(
        outcome.items[0].result,
        CopyResult::Create(CreateItem::Queued(21))
    );
    let calls = wire.into_calls();
    let [WireCall::Sync { rows }] = calls.as_slice() else {
        panic!("expected one full-list submission");
    };
    assert_eq!(
        rows.iter().map(|row| row.strategy_id).collect::<Vec<_>>(),
        [10, 21, 20]
    );
    assert!(rows[0].checked);
    assert!(!rows[1].checked);
    assert_eq!(rows[1].strategy_name(), Some("(2) XALPHA"));
    assert_eq!(rows[1].path.as_ref(), "dir");
}

/// Foreign anchors append, and a second copy holds the first one's name and ID even before echo.
#[test]
fn cross_core_copies_reserve_names_and_ids_until_published() {
    let mut source = row(10, "XALPHA", "dir/a");
    source.checked = true;
    source.strategy_ver = 12;
    let src = core(vec![source]);
    let mut collision = row(10, "XALPHA", "");
    collision.strategy_ver = 15;
    let dst = core(vec![collision, row(20, "UNIT_01", "")]);
    let mut pending = CopyReservations::default();
    for (now, expected) in [(100, 21), (101, 22)] {
        let outcome = copy_between((1, &src), (2, &dst), &[10, 30], &[], now, &mut pending);
        assert_eq!(
            outcome.items[0].result,
            CopyResult::Create(CreateItem::Queued(expected))
        );
        assert_eq!(outcome.items[1].source_id, 30);
        assert_eq!(outcome.items[1].result, CopyResult::Missing);
    }
    let calls = dst.into_calls();
    let [WireCall::Sync { .. }, WireCall::Sync { rows }] = calls.as_slice() else {
        panic!("expected two full-list submissions");
    };
    assert_eq!(
        rows.iter().map(|row| row.strategy_id).collect::<Vec<_>>(),
        [10, 20, 21, 22]
    );
    for (row, name) in rows[2..].iter().zip(["(2) XALPHA", "(3) XALPHA"]) {
        assert_eq!(row.strategy_name(), Some(name));
        assert_eq!(row.strategy_ver, 15);
        assert!(!row.checked);
    }
}
