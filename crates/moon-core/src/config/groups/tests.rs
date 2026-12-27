//! Persisted group-trade repair regressions.

use super::*;

/// Build a complete visible exit state with one caller-selected fixed-sell percentage.
fn exit_settings(take_profit_pct: f64, first_fixed_sell_pct: f64) -> GroupExitSettings {
    GroupExitSettings {
        take_profit_pct,
        take_profit_mode: TakeProfitMode::Normal,
        fixed_sell_pcts: [first_fixed_sell_pct, 2.0, 3.0, 4.0, 5.0, 6.0],
        fixed_sell_slot: None,
        stop_loss_pct: -5.0,
        stop_loss_enabled: true,
        use_stop_market: false,
    }
}

/// Regression target: changing `GroupExitSettings::default` back to a non-neutral TP makes a new
/// or migrated group submit an exit level that the user never selected.
#[test]
fn missing_group_exit_loads_a_complete_neutral_standard() {
    let trade: GroupTradeSettings =
        toml::from_str("").expect("an older group trade block without exit settings must parse");

    assert_eq!(
        trade.exit,
        GroupExitSettings {
            take_profit_pct: 0.0,
            take_profit_mode: TakeProfitMode::Scalp,
            fixed_sell_pcts: [0.0; 6],
            fixed_sell_slot: None,
            stop_loss_pct: 0.0,
            stop_loss_enabled: false,
            use_stop_market: false,
        }
    );
}

#[test]
fn incompatible_mode_repairs_only_the_mode_before_quantizing() {
    use TakeProfitMode::{Extended, Normal, Scalp};
    for (mode, pct, expected, value) in [
        (Normal, 0.5, Scalp, 0.5),
        (Normal, 0.99, Scalp, 1.0),
        (Scalp, 2.01, Normal, 2.0),
        (Normal, 100.01, Extended, 100.0),
        (Extended, 99.0, Normal, 99.0),
    ] {
        for enabled in [false, true] {
            let mut exit = exit_settings(pct, 1.0);
            exit.take_profit_mode = mode;
            exit.fixed_sell_slot = Some(2);
            exit.stop_loss_enabled = enabled;
            assert!(exit.canonicalize());
            assert_eq!(
                (exit.take_profit_mode, exit.take_profit_pct),
                (expected, value)
            );
            assert_eq!(
                (exit.stop_loss_enabled, exit.stop_loss_pct),
                (enabled, -5.0)
            );
            assert_eq!(exit.fixed_sell_slot, Some(2));
            assert!((exit.effective_take_profit_pct() - 2.0).abs() < 1e-6);
        }
    }
}

#[test]
fn invalid_take_profit_resets_the_complete_exit_generation() {
    for (mode, pct) in [
        (TakeProfitMode::Scalp, -0.01),
        (TakeProfitMode::Extended, 901.0),
        (TakeProfitMode::Normal, f64::INFINITY),
    ] {
        let mut exit = exit_settings(pct, 1.0);
        exit.take_profit_mode = mode;
        let mut trade = GroupTradeSettings {
            exit,
            ..GroupTradeSettings::default()
        };

        assert!(trade.repair());
        assert_eq!(trade.exit, GroupExitSettings::default());
    }
}

/// Regression target: repairing a corrupt S/SL/slot field in place preserves the remaining stale
/// generation, so the toolbar no longer starts from the one documented neutral standard.
#[test]
fn any_corrupt_non_tp_component_resets_the_complete_exit_generation() {
    let fixed_sell_overflow = exit_settings(10.0, 1.0e300);
    let mut nonfinite_stop_loss = exit_settings(10.0, 1.0);
    nonfinite_stop_loss.stop_loss_pct = f32::NAN;
    let mut stop_loss_below_range = exit_settings(10.0, 1.0);
    stop_loss_below_range.stop_loss_pct = -20.01;
    let mut stop_loss_above_range = exit_settings(10.0, 1.0);
    stop_loss_above_range.stop_loss_pct = 1.01;
    let mut invalid_fixed_sell_slot = exit_settings(10.0, 1.0);
    invalid_fixed_sell_slot.fixed_sell_slot = Some(7);

    for corrupt in [
        fixed_sell_overflow,
        nonfinite_stop_loss,
        stop_loss_below_range,
        stop_loss_above_range,
        invalid_fixed_sell_slot,
    ] {
        let mut trade = GroupTradeSettings {
            exit: corrupt,
            ..GroupTradeSettings::default()
        };

        assert!(trade.repair());
        assert_eq!(trade.exit, GroupExitSettings::default());
    }
}

/// Regression target: changing the public interactive canonicalizers from clamp to reject makes a
/// field or slider edit outside its bounds disappear instead of landing on the nearest endpoint.
#[test]
fn interactive_canonicalizers_still_clamp_finite_edits() {
    assert_eq!(
        TakeProfitMode::Scalp.canonical_take_profit_pct(-1.0),
        Some(0.0)
    );
    assert_eq!(
        TakeProfitMode::Scalp.canonical_take_profit_pct(3.0),
        Some(2.0)
    );
    assert_eq!(
        TakeProfitMode::Normal.canonical_take_profit_pct(0.0),
        Some(1.0)
    );
    assert_eq!(
        TakeProfitMode::Normal.canonical_take_profit_pct(101.0),
        Some(100.0)
    );
    assert_eq!(
        TakeProfitMode::Extended.canonical_take_profit_pct(99.0),
        Some(100.0)
    );
    assert_eq!(
        TakeProfitMode::Extended.canonical_take_profit_pct(901.0),
        Some(900.0)
    );
    assert_eq!(
        GroupExitSettings::canonical_stop_loss_pct(-21.0),
        Some(-20.0)
    );
    assert_eq!(GroupExitSettings::canonical_stop_loss_pct(2.0), Some(1.0));
}

/// Regression target: making a persisted range endpoint exclusive in
/// `GroupExitSettings::canonicalize` resets a valid boundary value and all sibling exit fields.
#[test]
fn persisted_exit_range_endpoints_remain_valid() {
    for (mode, pct) in [
        (TakeProfitMode::Scalp, 0.0),
        (TakeProfitMode::Scalp, 2.0),
        (TakeProfitMode::Normal, 1.0),
        (TakeProfitMode::Normal, 100.0),
        (TakeProfitMode::Extended, 100.0),
        (TakeProfitMode::Extended, 900.0),
    ] {
        for stop_loss_pct in [-20.0, 1.0] {
            let mut exit = exit_settings(pct, 1.0);
            exit.take_profit_mode = mode;
            exit.stop_loss_pct = stop_loss_pct;

            assert!(
                exit.canonicalize(),
                "{mode:?} {pct}% with SL {stop_loss_pct}% must stay valid"
            );
        }
    }
}

/// Regression target: sending the stop loss as precisely as the trader set it. The core keeps this
/// number on a 0.1 grid, so a finer value is echoed back changed and the generation carrying it is
/// never confirmed - which stalls everything gated on that confirmation.
#[test]
fn a_wire_stop_loss_lands_on_the_cores_grid() {
    // The value that stalled BULLA on BinF2, and the one the core answered with.
    assert_eq!(GroupExitSettings::wire_stop_loss_pct(-11.42), Some(-11.4));
    // A value already on the grid is left exactly where it is, so re-sending it is idle.
    assert_eq!(GroupExitSettings::wire_stop_loss_pct(-11.4), Some(-11.4));
    // Written "-11.45", this number is really -11.4499998, and the nearest tenth of THAT is -11.4.
    // Scaling in f32 would reach an exact -114.5 and take a whole step the trader never asked for.
    assert_eq!(GroupExitSettings::wire_stop_loss_pct(-11.45), Some(-11.4));
    // A stop closer to zero than half a step keeps its protection instead of becoming "no stop",
    // which is what a zero level means on the wire.
    assert_eq!(GroupExitSettings::wire_stop_loss_pct(-0.04), Some(-0.1));
    assert_eq!(GroupExitSettings::wire_stop_loss_pct(0.04), Some(0.1));
    // Zero itself is a deliberate "no stop" and stays one.
    assert_eq!(GroupExitSettings::wire_stop_loss_pct(0.0), Some(0.0));
    // The clamp still applies, and a non-finite value is still refused.
    assert_eq!(GroupExitSettings::wire_stop_loss_pct(-21.0), Some(-20.0));
    assert_eq!(GroupExitSettings::wire_stop_loss_pct(f32::NAN), None);
    // Snapping is for the packet alone: everything else keeps the precision it was given.
    assert_eq!(
        GroupExitSettings::canonical_stop_loss_pct(-11.42),
        Some(-11.42)
    );
}

/// Protects the newcomer exit the developer specified (19.12): the stop loss ON at −2 % and S1-S6
/// at 1/3/5/10/20/30 %, surviving the repair every loaded settings file goes through unchanged,
/// and protects established profiles: `Default` (what a later group, an old settings file without
/// an exit section and a repaired exit reach) stays without a stop and with zero presets.
#[test]
fn the_newcomer_exit_is_seeded_only_and_survives_repair() {
    let mut trade = GroupTradeSettings {
        exit: GroupExitSettings::newcomer(),
        ..GroupTradeSettings::default()
    };
    assert!(!trade.repair(), "the newcomer exit is already canonical");
    assert!(trade.exit.stop_loss_enabled);
    assert_eq!(trade.exit.stop_loss_pct, -2.0);
    assert_eq!(
        trade.exit.fixed_sell_pcts,
        [1.0, 3.0, 5.0, 10.0, 20.0, 30.0]
    );
    assert_eq!(
        GroupExitSettings::wire_stop_loss_pct(trade.exit.stop_loss_pct),
        Some(-2.0),
        "already on the core's 0.1 % grid"
    );

    let established = GroupConfig::new("default").trade.exit;
    assert!(!established.stop_loss_enabled);
    assert_eq!(established.stop_loss_pct, 0.0);
    assert_eq!(established.fixed_sell_pcts, [0.0; 6]);
    assert_eq!(GroupExitSettings::default(), established);
}
