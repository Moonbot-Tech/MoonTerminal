//! Submit checkbox updates and their delta or engine action.

use moonproto::MoonClientError;

use crate::wire::StrategyWire;

/// One checkbox or engine submission that the wire refused.
#[derive(Debug)]
pub enum CheckedFailure {
    Set {
        id: u64,
        checked: bool,
        error: MoonClientError,
    },
    Delta(MoonClientError),
    Start(MoonClientError),
    Stop(MoonClientError),
}

/// What one checkbox/engine submission left behind.
#[derive(Debug, Default)]
pub struct CheckedOutcome {
    /// Refusals in wire order.
    pub failures: Vec<CheckedFailure>,
    /// The request UID of a Start or Stop that left, for matching the core's receipt.
    pub request_uid: Option<u64>,
}

/// Stage checkbox updates and return refusals in wire order, plus the Start/Stop request UID.
pub fn strategies_action(
    wire: &impl StrategyWire,
    checks: &[(u64, bool)],
    start_stop: Option<bool>,
) -> CheckedOutcome {
    let mut outcome = CheckedOutcome::default();
    // Start/Stop carries pending checkbox edits in the same command.
    for &(id, checked) in checks {
        if let Err(error) = wire.set_checked(id, checked) {
            outcome
                .failures
                .push(CheckedFailure::Set { id, checked, error });
        }
    }
    let failure = match start_stop {
        Some(true) => wire
            .start()
            .map(|uid| outcome.request_uid = Some(uid))
            .err()
            .map(CheckedFailure::Start),
        Some(false) => wire
            .stop()
            .map(|uid| outcome.request_uid = Some(uid))
            .err()
            .map(CheckedFailure::Stop),
        None if !checks.is_empty() => wire.send_checked_delta().err().map(CheckedFailure::Delta),
        None => None,
    };
    outcome.failures.extend(failure);
    outcome
}
