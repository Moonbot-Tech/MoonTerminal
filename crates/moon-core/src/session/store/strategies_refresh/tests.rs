use super::*;
use crate::feed::FeedMsg;

/// A connected core of the given build.
fn core(version: u32, suffix: &str) -> CoreData {
    let mut core = CoreData::new();
    core.apply(FeedMsg::Status(ConnStatus::Ready));
    core.apply(FeedMsg::CoreVersion {
        version,
        suffix: Some(suffix.to_string()),
        api_key: None,
    });
    core
}

/// One answer to the list request.
fn answer(success: bool) -> FeedMsg {
    FeedMsg::EngineActions(vec![EngineActionResult {
        kind: EngineActionKind::RequestStrategiesSnapshot,
        success,
        error_code: 0,
        error_msg: String::new(),
    }])
}

/// The request reaches only a connected core of a build that takes it, one at a time.
///
/// Mutation: drop any of the three checks. The build check is the one that keeps an older Linux
/// core alive.
#[test]
fn a_refresh_is_offered_only_to_a_connected_core_that_takes_it() {
    let mut cd = core(772, "L7");
    assert_eq!(cd.strategies_refresh_block(), None);
    cd.strategies_refreshing = true;
    assert_eq!(
        cd.strategies_refresh_block(),
        Some(StrategiesRefreshBlock::Running)
    );
    assert_eq!(
        core(772, "L6").strategies_refresh_block(),
        Some(StrategiesRefreshBlock::OldBuild)
    );
    let mut lost = core(774, "");
    lost.apply(FeedMsg::Status(ConnStatus::Connecting));
    assert_eq!(
        lost.strategies_refresh_block(),
        Some(StrategiesRefreshBlock::NotConnected)
    );
}

/// Every way a request can end makes the action available again, and only an adopted list counts.
///
/// Mutation: leave the flag on a failure or on a lost link, and the window says "refreshing" until
/// a restart; count a failure, and the window throws away drafts for a list that never came.
#[test]
fn an_answer_or_a_lost_link_ends_the_wait_and_only_success_counts() {
    for (ending, counted) in [
        (answer(true), 1),
        (answer(false), 0),
        (FeedMsg::Status(ConnStatus::Connecting), 0),
    ] {
        let mut cd = core(772, "L7");
        cd.strategies_refreshing = true;
        cd.apply(ending);
        assert!(!cd.strategies_refreshing);
        assert_eq!(cd.strategies_refreshed_rev, counted);
    }
}

/// Another action's result must not end the wait, and the Strategies window must not swallow the
/// toasts that belong to the shell.
#[test]
fn other_engine_actions_stay_out_of_the_refresh() {
    let mut cd = core(772, "L7");
    cd.strategies_refreshing = true;
    cd.apply(FeedMsg::EngineActions(vec![EngineActionResult::not_sent(
        EngineActionKind::CoreRestart,
        "offline".into(),
    )]));
    assert!(cd.strategies_refreshing);
    assert!(cd.take_strategies_refresh_results().is_empty());

    cd.apply(answer(true));
    assert_eq!(cd.take_strategies_refresh_results().len(), 1);
    let left = cd.take_engine_actions();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].kind, EngineActionKind::CoreRestart);
}
