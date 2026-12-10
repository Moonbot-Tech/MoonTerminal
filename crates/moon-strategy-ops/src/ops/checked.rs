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

/// Stage checkbox updates and return refusals in wire order.
pub fn strategies_action(
    wire: &impl StrategyWire,
    checks: &[(u64, bool)],
    start_stop: Option<bool>,
) -> Vec<CheckedFailure> {
    let mut failures = Vec::new();
    // Start/Stop carries pending checkbox edits in the same command.
    for &(id, checked) in checks {
        if let Err(error) = wire.set_checked(id, checked) {
            failures.push(CheckedFailure::Set { id, checked, error });
        }
    }
    let failure = match start_stop {
        Some(true) => wire.start().err().map(CheckedFailure::Start),
        Some(false) => wire.stop().err().map(CheckedFailure::Stop),
        None if !checks.is_empty() => wire.send_checked_delta().err().map(CheckedFailure::Delta),
        None => None,
    };
    failures.extend(failure);
    failures
}
