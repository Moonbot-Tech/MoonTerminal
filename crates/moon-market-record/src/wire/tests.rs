use super::{TapeCatchup, TapeKeep};

/// Older status remains readable when a newer station adds a purge state.
#[test]
fn an_unknown_purge_preserves_tape_counters() {
    let status: TapeCatchup = serde_json::from_value(serde_json::json!({
        "pending": 2, "filled": 5, "no_route": 0, "out_of_reach": 0, "failed": 0,
        "archive_bytes": 4, "purge": {"retrying": {"attempt": 2}}
    }))
    .expect("future purge is lenient");
    assert_eq!((status.pending, status.filled), (2, 5));
    assert_eq!(status.purge, None);
}

/// Unsupported retention choices stay absent on the wire.
#[test]
fn absent_retention_choices_are_not_serialized() {
    let keep = TapeKeep {
        max_age_days: 180,
        record_emulator: true,
        tuner_only: None,
        min_tail_s: None,
    };
    assert_eq!(
        serde_json::to_value(keep).expect("retention JSON"),
        serde_json::json!({"max_age_days": 180, "record_emulator": true})
    );
}
