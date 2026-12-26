use super::{OrderStopKind, StopGroupEdit, target_group};

/// Fixed SL remains a price, fixed TS is a negative drop on both sides. Editing another group
/// keeps the wire percentage and spread. Clearing Fixed returns to the general setting.
#[test]
fn trailing_edits_do_not_reuse_stop_loss_prices() {
    let resolve =
        |kind, edit| target_group(42, 77, kind, edit, true, true, -3.0, 0.2, false, None, -1.0);
    let fixed = |level| {
        Some(StopGroupEdit {
            on: true,
            fixed: true,
            level,
        })
    };
    assert_eq!(
        resolve(OrderStopKind::StopLoss, fixed(95.0)),
        Some((true, true, 95.0, 0.2))
    );
    for pct in [-2.5, 2.5] {
        assert_eq!(
            resolve(OrderStopKind::Trailing, fixed(pct)),
            Some((true, true, -2.5, 0.2))
        );
    }
    assert_eq!(
        resolve(OrderStopKind::Trailing, None),
        Some((true, true, -3.0, 0.2))
    );
    let global = Some(StopGroupEdit {
        on: true,
        fixed: false,
        level: -3.0,
    });
    assert_eq!(
        resolve(OrderStopKind::Trailing, global),
        Some((true, false, 0.0, 0.2))
    );
}

/// The editor and the table restore the same group, even for a legacy positive value.
#[test]
fn re_enabling_trailing_preserves_the_spread_and_signed_level() {
    use super::trade;
    let (core, uid, kind) = (920_433, 7, OrderStopKind::Trailing);
    let restored = |fixed, level| {
        let edit = StopGroupEdit {
            on: true,
            fixed,
            level,
        };
        target_group(
            core,
            uid,
            kind,
            Some(edit),
            false,
            false,
            0.0,
            0.0,
            false,
            None,
            0.0,
        )
    };
    for (fixed, level) in [(true, -3.0), (true, 95.0), (false, 0.0)] {
        let stops = if fixed {
            moonproto::StopSettings::default().with_trailing_fixed(level, 0.2)
        } else {
            moonproto::StopSettings::default().with_trailing_percent(level, 0.2)
        };
        trade::remember_stop_group(core, uid, kind, &stops);
        assert_eq!(restored(fixed, level), Some((true, fixed, level, 0.2)));
        assert_eq!(restored(true, -4.0), Some((true, true, -4.0, 0.2)));
    }
    trade::forget_stop_core(core);
}
