use super::*;

#[test]
fn delivers_only_asked_uids_once() {
    let (tx, handle) = crate::feed::trade_sound_test_feed();
    let mut asks = UiTraceAsks::new(&tx);
    let ready = ReportTracesOutcome::Ready(Vec::new().into());
    asks.ask(1);
    asks.answered(2, ready.clone());
    asks.answered(1, ready.clone());
    asks.answered(1, ready);
    assert!(matches!(
        handle.rx.try_recv(),
        Ok(FeedMsg::ReportTraces {
            report_uid: 1,
            outcome: ReportTracesOutcome::Ready(_),
        })
    ));
    assert!(handle.rx.try_recv().is_err());
}

#[test]
fn overflow_and_disconnect_settle_every_window_row_without_background_replies() {
    let (tx, handle) = crate::feed::trade_sound_test_feed();
    let mut asks = UiTraceAsks::new(&tx);
    for uid in 1..=1025 {
        asks.ask(uid);
    }
    asks.answered(-1, ReportTracesOutcome::Ready(Vec::new().into()));
    assert!(matches!(
        handle.rx.try_recv(),
        Ok(FeedMsg::ReportTraces {
            report_uid: 1,
            outcome: ReportTracesOutcome::Failed(_),
        })
    ));
    assert!(handle.rx.try_recv().is_err());
    drop(asks);
    let mut expected: HashSet<_> = (2..=1025).collect();
    while let Ok(FeedMsg::ReportTraces {
        report_uid,
        outcome,
    }) = handle.rx.try_recv()
    {
        assert!(matches!(outcome, ReportTracesOutcome::Failed(_)));
        assert!(expected.remove(&report_uid));
    }
    assert!(expected.is_empty());
}
