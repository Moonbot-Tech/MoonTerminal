use super::overlay_pending_edits;
use crate::view::{OpenEdit, StrategyState, StrategyView};
use moonproto::{FieldValue, MoonTime, StrategyEditStatus, StrategyKind, StrategySnapshot};

/// Make a row with one recognizable desired field and a fixed wire revision.
fn row(id: u64, amount: i32) -> StrategySnapshot {
    let mut row = StrategySnapshot::new(
        id,
        12,
        50,
        false,
        StrategyKind::from_ordinal(0),
        "",
        Default::default(),
    );
    row.fields.insert("Amount", FieldValue::Int32(amount));
    row
}

/// Losing an unresolved edit would revert its field, and losing a pending create would remove it
/// from the next full strategy sync.
#[test]
fn overlays_desired_fields_and_keeps_still_open_creates() {
    let state = StrategyState {
        confirmed: vec![row(10, 1)],
        open_edits: [
            (
                10,
                OpenEdit {
                    status: StrategyEditStatus::TimedOut,
                    submitted_at: MoonTime::from_unix_millis(5),
                    desired: row(10, 2),
                },
            ),
            (
                20,
                OpenEdit {
                    status: StrategyEditStatus::Pending,
                    submitted_at: MoonTime::from_unix_millis(6),
                    desired: row(20, 3),
                },
            ),
        ]
        .into(),
        ..StrategyState::default()
    };
    let (rows, satisfied) = overlay_pending_edits(StrategyView::from_state(&state), None);
    assert!(!satisfied);
    assert_eq!(
        rows.iter()
            .map(|row| (row.strategy_id, row.fields.get("Amount").cloned()))
            .collect::<Vec<_>>(),
        [
            (10, Some(FieldValue::Int32(2))),
            (20, Some(FieldValue::Int32(3)))
        ],
    );
}
