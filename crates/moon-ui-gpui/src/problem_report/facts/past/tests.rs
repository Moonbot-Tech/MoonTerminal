//! Historical ownership cannot be inferred from today's list of servers.
use super::*;
use moon_core::{db::OffsetSegment, problem_report::logs::CoreSource};

/// The deleted peer still shared the source file before its clock change.
#[test]
fn keep_removed_peer_boundaries_and_separate_selected_clocks() {
    let before = OffsetSegment {
        from_utc: 10,
        offset_secs: 7200,
    };
    let after = OffsetSegment {
        from_utc: 90,
        offset_secs: 3600,
    };
    let axis = ReportAxis::from_measured(
        [(1, vec![before]), (17, vec![before, after])].into(),
        jiff::tz::TimeZone::UTC,
    );
    let mut request = LogRequest::ending_at(100_000, &Verdict::None);
    request.cores.push(CoreSource {
        uid: 1,
        label: "CORE_A".into(),
        stream_on: true,
        clock: Default::default(),
        offsets: Vec::new(),
        memory: Vec::new(),
    });
    apply_offsets(&mut request, &axis);
    assert_eq!(request.cores[0].offsets, [before]);
    assert_eq!(request.peers, [(17, vec![before, after])]);
}
