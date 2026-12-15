use super::*;
use crate::feed::stop_loss_confirm_supported;

/// The confirmed command goes only to a core whose build answers it, for the stop line of an order
/// MoonProto accepts it on. Anything else keeps the whole-set write.
///
/// Breaks on: sending trailing or take profit this way (it would move the stop instead), dropping
/// the build check (an N10 core ignores the request and the stop never moves), or widening the
/// phases to an unfilled entry (MoonProto refuses it, where the old write is applied).
#[test]
fn only_the_stop_of_an_open_position_on_a_new_core_is_confirmed() {
    use OrderLinePriceKind as Kind;
    use OrderWorkerStatus as Status;
    let path = |build: (Option<u32>, Option<&str>), kind, status, done, cancelling| {
        confirmed_path(
            kind,
            stop_loss_confirm_supported(build.0, build.1),
            status,
            done,
            cancelling,
        )
    };
    let n11 = (Some(773), Some("N11"));

    assert!(path(n11, Kind::StopLoss, Status::SellSet, false, false));
    assert!(path(n11, Kind::StopLoss, Status::BuyDone, false, false));
    assert!(path(
        (Some(775), Some("")),
        Kind::StopLoss,
        Status::SellSet,
        false,
        false
    ));

    for old in [
        (Some(773), Some("N10")),
        (Some(773), Some("")),
        (Some(772), Some("N11")),
        (None, None),
    ] {
        assert!(
            !path(old, Kind::StopLoss, Status::SellSet, false, false),
            "{old:?}"
        );
    }
    for kind in [Kind::Trailing, Kind::TakeProfit] {
        assert!(!path(n11, kind, Status::SellSet, false, false), "{kind:?}");
    }
    for status in [
        Status::None,
        Status::BuySet,
        Status::SellAlmostDone,
        Status::SellDone,
    ] {
        assert!(
            !path(n11, Kind::StopLoss, status, false, false),
            "{status:?}"
        );
    }
    assert!(!path(n11, Kind::StopLoss, Status::SellSet, true, false));
    assert!(!path(n11, Kind::StopLoss, Status::SellSet, false, true));
}

/// A refusal says the stop did not move, an unknown outcome says nobody knows; a confirmation says
/// nothing.
///
/// Breaks on: reporting a timeout as a refusal. The trader would believe the old stop still stands
/// while the core may already hold the new one.
#[test]
fn a_refusal_and_an_unknown_outcome_are_told_apart() {
    let told = |outcome| {
        outcome_failure("GTCUSDT", 0.1234, &outcome).map(|result| {
            assert!(!result.success);
            match result.kind {
                EngineActionKind::MoveStopLoss {
                    market,
                    price,
                    unknown,
                } => {
                    assert_eq!((market.as_str(), price), ("GTCUSDT", 0.1234));
                    (unknown, result.error_msg)
                }
                other => panic!("unexpected kind {other:?}"),
            }
        })
    };
    assert_eq!(told(StopLossOutcome::Applied), None);
    assert_eq!(told(StopLossOutcome::Unchanged), None);
    assert_eq!(
        told(StopLossOutcome::Rejected("order is not an open position")),
        Some((false, "order is not an open position".to_string()))
    );
    assert_eq!(
        told(StopLossOutcome::Unknown("core stop confirmation timed out")),
        Some((true, "core stop confirmation timed out".to_string()))
    );
}

/// A whole-set write made while a stop move is on its way carries the requested stop and leaves the
/// other groups alone.
///
/// Breaks on: building the write from the snapshot alone. Dragging the trailing line right after the
/// stop would put the old stop back on a live position.
#[test]
fn a_write_behind_an_open_stop_move_carries_the_requested_stop() {
    let held = StopSettings::disabled()
        .with_stop_loss_fixed(90.0, 0.3)
        .with_trailing_fixed(95.0, 0.1)
        .with_take_profit_price(120.0);
    let carried = with_requested(held, Some(92.5));
    assert!(carried.stop_loss_enabled() && carried.stop_loss_fixed());
    assert_eq!(
        (carried.stop_loss_level(), carried.stop_loss_spread()),
        (92.5, 0.3)
    );
    assert_eq!(
        (carried.trailing_level(), carried.trailing_spread()),
        (95.0, 0.1)
    );
    assert_eq!(carried.take_profit(), 120.0);
    assert_eq!(with_requested(held, None), held);
}
