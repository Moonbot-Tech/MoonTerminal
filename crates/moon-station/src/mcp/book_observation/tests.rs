use super::*;

#[test]
fn expired_boundaries_do_not_present_last_book_as_current() {
    let selection = Selection {
        market: "DOGEUSDT".into(),
        kind: "futures".into(),
        depth: 2,
    };
    let deadline = Deadline::new(Duration::from_secs(2));
    let sample = BookNotice::Sample {
        cursor: 2,
        value: json!({"book":{"revision":"7"}}),
    };
    let shown = selection.view(79, "sample", deadline, sample.clone(), Some(0), false);
    assert_eq!(shown["book"]["revision"], "7");
    assert_eq!(shown["observed_gap"], true);
    assert_eq!(shown["wire_gap"], Value::Null);
    let timeout = selection.view(79, "sample", deadline, sample, Some(2), true);
    assert_eq!(timeout["status"], "wait_timeout");
    assert!(timeout["book"].is_null());
    let lost = selection.view(
        79,
        "sample",
        deadline,
        BookNotice::Ended {
            status: "connection_changed",
            gap: true,
        },
        None,
        false,
    );
    assert_eq!(lost["retained_read"]["arguments"]["market"], "DOGEUSDT");
    assert!(lost["next"].is_null());
    assert!(lost["book"].is_null());
}

#[test]
fn coalesced_apply_is_visible_on_initial_and_continued_reads() {
    let selection = Selection {
        market: "DOGEUSDT".into(),
        kind: "futures".into(),
        depth: 2,
    };
    let deadline = Deadline::new(Duration::from_secs(2));
    let sample = BookNotice::Sample {
        cursor: 9,
        value: json!({"book":{"revision":"11"},
        "coalesced_observations":1,"observed_gap":true}),
    };
    let initial = selection.view(79, "sample", deadline, sample.clone(), None, false);
    assert_eq!(initial["coalesced_observations"], 1);
    assert_eq!(initial["observed_gap"], true);
    let next = selection.view(79, "sample", deadline, sample, Some(7), false);
    assert_eq!(next["skipped_observations"], 1);
    assert_eq!(next["wire_gap"], Value::Null);
}

#[test]
fn expired_reads_keep_the_original_absolute_deadline() {
    let selection = Selection {
        market: "BTCUSDT".into(),
        kind: "futures".into(),
        depth: 3,
    };
    let deadline = Deadline {
        expires: Instant::now(),
        at_ms: 123_456,
    };
    let read = || selection.view(78, "same", deadline, BookNotice::Queued, None, false);
    for reply in [read(), read()] {
        assert_eq!(reply["status"], "expired");
        assert_eq!(reply["deadline_at_ms"], 123_456);
        assert_eq!(reply["expires_in_ms"], 0);
        assert!(reply["book"].is_null());
    }
}
