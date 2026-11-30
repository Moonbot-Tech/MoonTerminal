use super::*;

/// The core's sentinels survive the projection: a count of -1 is "not checked", not zero
/// packages, and a check time of 0 is "never" — reading either as a number would offer an update
/// nobody checked for, or claim a check in 1970.
#[test]
fn not_checked_and_never_checked_stay_absent() {
    let wire: moonproto::LinuxUpdateState = serde_json::from_str(
        r#"{"host_id":"a","host":"vps","revision":4,"phase":"idle","count":-1,"severity":"unknown",
            "checked":0,"check_error":"","severity_error":"","detail":"","cores":["one"],"events":[]}"#,
    )
    .expect("wire sample parses");
    let s = state_from_proto(&wire);
    assert_eq!(s.available, None);
    assert_eq!(s.checked_utc, None);
    assert_eq!(s.offered_action(), None);
}

#[test]
fn installing_carries_its_progress_and_journal() {
    let wire: moonproto::LinuxUpdateState = serde_json::from_str(
        r#"{"host_id":"a","host":"vps","revision":9,"phase":"installing","count":7,
            "severity":"critical","checked":1700000000,"check_error":"","severity_error":"",
            "detail":"Installing Ubuntu packages","cores":["one","two"],
            "progress":{"stage":"apt","percent":"40","message":"Unpacking"},
            "events":[{"utc":1700000100,"text":"Preparation started"}]}"#,
    )
    .expect("wire sample parses");
    let s = state_from_proto(&wire);
    assert_eq!(s.phase, LinuxUpdatePhase::Installing);
    assert_eq!(s.available, Some(7));
    assert_eq!(s.severity, LinuxUpdateSeverity::Critical);
    assert_eq!(s.progress_percent, "40");
    assert_eq!(s.progress_message, "Unpacking");
    assert_eq!(s.events.len(), 1);
    assert_eq!(s.cores, vec!["one".to_string(), "two".to_string()]);
}
