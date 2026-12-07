//! The model on synthetic tapes: every rule of the spec's §8, one print at a time.

use std::collections::HashMap;

use super::exit::sell_order::pre_spike_price;
use super::exit::stops::stop_pct as moon_core_stop_pct;
use super::mshot::{Modifiers, PRE_SPIKE_LOOKBACK_MS};
use super::params::{StrategyValues, exit_params, mshot_params, param_keys, params_for};
use super::verify::share;
use super::*;
use crate::feed::types::Side;

/// The ignored run over a live data root.
mod real_data;
mod required;

/// Explicit values override defaults, while omitted values retain the schema's defaults.
#[test]
fn drops_params_read_all_fields_and_defaults() {
    let values = HashMap::from([
        ("DropsMaxTime".into(), "100".into()),
        ("DropsPriceMA".into(), "20".into()),
        ("DropsLastPriceMA".into(), "2".into()),
        ("DropsPriceDelta".into(), "3.5".into()),
        ("DropsPriceIsLow".into(), "YES".into()),
        ("DropsUseLastPrice".into(), "YES".into()),
        ("buyPrice".into(), "-0.5".into()),
        ("buyPriceLastTrade".into(), "YES".into()),
        ("Use30SecOldASK".into(), "NO".into()),
    ]);
    let defaults = HashMap::from([("buyprice".into(), -2.0), ("use30secoldask".into(), 1.0)]);
    let p = params::drops_params(&StrategyValues {
        values: &values,
        defaults: &defaults,
    });
    assert_eq!(
        p,
        drops::DropsParams {
            max_time_s: 100,
            price_ma_s: 20,
            last_price_ma: 2,
            price_delta_pct: 3.5,
            price_is_low: true,
            use_last_price: true,
            buy_price_pct: -0.5,
            buy_price_last_trade: true,
            use_30s_old_ask: false,
        }
    );
    let fallback = params::drops_params(&StrategyValues {
        values: &HashMap::new(),
        defaults: &defaults,
    });
    assert_eq!(fallback.buy_price_pct, -2.0);
    assert!(fallback.use_30s_old_ask);
    assert_eq!(fallback.max_time_s, 0);
}

/// Leaving calibration keys out of the requested snapshot would silently replace strategy inputs.
#[test]
fn param_keys_include_drops_fields() {
    let keys = param_keys();
    for key in [
        "DropsMaxTime",
        "DropsPriceMA",
        "DropsLastPriceMA",
        "DropsPriceDelta",
        "DropsPriceIsLow",
        "DropsUseLastPrice",
        "buyPrice",
        "buyPriceLastTrade",
        "Use30SecOldASK",
    ] {
        assert!(keys.iter().any(|k| k == key), "missing {key}");
    }
}

/// Classifying gated inputs as fixed model fields would hide their Outside grid status.
#[test]
fn drops_inputs_fetched_but_not_model_only() {
    let keys = param_keys();
    for key in [
        "DropsMaxTime",
        "DropsPriceMA",
        "DropsLastPriceMA",
        "DropsPriceDelta",
        "DropsPriceIsLow",
        "DropsUseLastPrice",
        "buyPrice",
        "buyPriceLastTrade",
        "Use30SecOldASK",
    ] {
        assert!(!params::is_model_only(key), "model-only {key}");
        assert!(keys.iter().any(|k| k == key), "missing {key}");
    }
}

/// The own strategy must keep its factual entry even when there is no detector history.
#[test]
fn entry_fill_drops_own_strategy_is_fact() {
    let own = drops::DropsParams {
        price_delta_pct: 3.0,
        ..Default::default()
    };
    let mut d = deal();
    d.kind = drops::KIND_DROPS.into();
    d.own_entry = Some(EntryParams::Drops(own.clone()));
    assert_eq!(
        entry_fill(&d, &[], &EntryParams::Drops(own.clone()), None),
        Some(fact_fill(&d))
    );
    let changed = drops::DropsParams {
        price_delta_pct: 4.0,
        ..own
    };
    assert_eq!(
        entry_fill(&d, &[], &EntryParams::Drops(changed), None),
        None
    );
}

/// Dispatch must not activate DropsDetection ahead of real-data calibration.
#[test]
fn entry_params_for_drops_is_fact_while_gated() {
    let values = HashMap::new();
    let defaults = HashMap::new();
    let sv = StrategyValues {
        values: &values,
        defaults: &defaults,
    };
    assert!(!entry_model_for(drops::KIND_DROPS));
    assert_eq!(
        params::entry_params_for(drops::KIND_DROPS, &sv, ModelSettings::default()),
        EntryParams::Fact
    );
    assert!(matches!(
        params::entry_params_for(entry::KIND_MOONSHOT, &sv, ModelSettings::default()),
        EntryParams::MoonShot(_)
    ));
}

fn tick(t_ms: i64, price: f64, side: Side) -> Tick {
    Tick {
        time_ms: t_ms as f64,
        price: price as f32,
        qty: 1.0,
        side,
    }
}

/// A tape of buy-side prints at `(t_ms, price)`.
pub(super) fn tape(points: &[(i64, f64)]) -> Vec<Tick> {
    points.iter().map(|&(t, p)| tick(t, p, Side::Buy)).collect()
}

pub(super) fn deal() -> Deal {
    Deal {
        report_uid: 1,
        core_uid: 7,
        core_name: String::new(),
        strategy_id: 42,
        kind: "MoonShot".into(),
        coin: "ACE".into(),
        buy_ms: 10_000,
        close_ms: 20_000,
        buy_price: 99.0,
        sell_price: 100.0,
        spent: 1_000.0,
        is_short: false,
        sell_reason: "Sell Price".into(),
        fact_pnl: 10.0,
        sizing: None,
        pnl_pct: false,
        profit: None,
        deltas: Deltas::default(),
        tick: None,
        pre_spike_ask: None,
        archived_take: None,
        fact_modifier: None,
        hook_depth_pct: None,
        drops_detect: None,
        hook_stated_take_pct: None,
        strike_detect: None,
        step_lag_ms: 0.0,
        ticker_phase: None,
        round_trip_ms: None,
        leverage: None,
        stop_anchor: None,
        delta_track: None,
        quotes: None,
        bars: None,
        own_entry: None,
        buy_set_ms: None,
        corridor: None,
        entry_placed: None,
        gap: None,
    }
}

fn short_deal() -> Deal {
    Deal {
        is_short: true,
        buy_price: 101.0,
        sell_price: 100.0,
        ..deal()
    }
}

/// A 1 % / 0.5 % corridor with no waits and a 100 ms latency.
fn mshot() -> MshotParams {
    MshotParams::default()
}

fn fill_of(deal: &Deal, ticks: &[Tick], params: &MshotParams) -> Option<Fill> {
    MshotEntry::new(params).fill(deal, ticks, None)
}

// ---- entry: the level and the fill -------------------------------------------------------

#[test]
fn a_spike_exactly_to_the_level_fills_at_the_level() {
    // Placed off the first print at 100: level 99.
    let ticks = tape(&[(0, 100.0), (500, 99.5), (1_000, 99.0)]);
    let fill = fill_of(&deal(), &ticks, &mshot()).expect("filled");
    assert_eq!(fill.t_ms, 1_000);
    assert!((fill.price - 99.0).abs() < 1e-9);
}

#[test]
fn a_spike_one_step_short_does_not_fill() {
    let ticks = tape(&[(0, 100.0), (500, 99.5), (1_000, 99.01)]);
    assert_eq!(fill_of(&deal(), &ticks, &mshot()), None);
}

#[test]
fn the_fill_price_is_the_level_not_the_print() {
    let ticks = tape(&[(0, 100.0), (1_000, 97.0)]);
    let fill = fill_of(&deal(), &ticks, &mshot()).expect("filled");
    assert!(
        (fill.price - 99.0).abs() < 1e-9,
        "a limit fills at its own price"
    );
}

#[test]
fn an_empty_tape_never_fills() {
    assert_eq!(fill_of(&deal(), &[], &mshot()), None);
}

#[test]
fn the_archived_start_places_the_order_where_the_core_did() {
    // The tape says 100 at t=0, but the archive says the order stood at 98.5 from t=200.
    let ticks = tape(&[(0, 100.0), (300, 99.0), (600, 98.5)]);
    let fill = MshotEntry::new(&mshot())
        .fill(&deal(), &ticks, Some(&[(200, 98.5)]))
        .expect("filled");
    assert_eq!(fill.t_ms, 600);
    assert!((fill.price - 98.5).abs() < 1e-9);
}

#[test]
fn the_archived_level_at_the_tape_start_is_the_last_one_before_it() {
    // The archive: 97 from t=-500, moved to 98.5 at t=-100; the tape begins at t=0. The order
    // stands at 98.5, not at the archive's first level: the prints at 99.2 and 99 leave it
    // inside the 1 % / 0.5 % corridor, and the print at 98.5 fills it. Started at 97 it would
    // be 2.2 % off the first print, re-placed at once to 98.2, and never reached.
    let ticks = tape(&[(0, 99.2), (300, 99.0), (600, 98.5)]);
    let fill = MshotEntry::new(&mshot())
        .fill(&deal(), &ticks, Some(&[(-500, 97.0), (-100, 98.5)]))
        .expect("filled");
    assert_eq!(fill.t_ms, 600);
    assert!((fill.price - 98.5).abs() < 1e-9);
    assert_eq!(
        MshotEntry::new(&mshot()).fill(&deal(), &ticks, Some(&[(-500, 97.0)])),
        None,
        "from the first level the order is re-placed below the tape"
    );
}

#[test]
fn the_archived_level_is_the_latest_by_time_whatever_the_archive_order() {
    // The archive files a move as two points a few milliseconds apart, not always in time
    // order: here the 98.5 level's point precedes the 97 level's in the slice while following
    // it in time. The start is the latest by time, 98.5.
    let ticks = tape(&[(0, 99.2), (300, 99.0), (600, 98.5)]);
    let fill = MshotEntry::new(&mshot())
        .fill(&deal(), &ticks, Some(&[(-100, 98.5), (-131, 97.0)]))
        .expect("filled");
    assert_eq!(fill.t_ms, 600);
    assert!((fill.price - 98.5).abs() < 1e-9);
}

#[test]
fn a_move_archived_inside_the_blind_window_is_applied_as_archived() {
    // Raise wait 30 s. The archive: 97 from t=-60 000 (the price ran away long before the
    // tape), re-placed at 99 at t=300 — 0.3 s into the tape, a wait the model cannot see the
    // start of. The print at 99 at t=1000 fills the archived level. Without the hint, the
    // last command at -60 000 already satisfies RaiseWait and the model moves at t=0.
    let params = MshotParams {
        raise_wait_s: 30.0,
        ..mshot()
    };
    let ticks = tape(&[(0, 100.0), (500, 100.0), (1_000, 99.0), (2_000, 100.0)]);
    let line = [(-60_000, 97.0), (300, 99.0)];
    let fill = MshotEntry::new(&params)
        .fill(&deal(), &ticks, Some(&line))
        .expect("filled at the archived move");
    assert_eq!(fill.t_ms, 1_000);
    assert!((fill.price - 99.0).abs() < 1e-9);
    assert_eq!(
        MshotEntry::new(&params).fill(&deal(), &ticks, Some(&line[..1])),
        Some(Fill {
            t_ms: 1_000,
            price: 99.0
        }),
        "the archived start already satisfies the wait since the last command"
    );
}

#[test]
fn a_move_archived_past_the_blind_window_is_not_applied() {
    // The same, but the archived move sits at t=31 000 — past the 30 s the model can account
    // for on its own; it is left to the model, which by then has re-placed by its own rule
    // (Retreat since the first print, at t=30 000: off the reference 100, level 99, effective
    // at 30 100) — the print at 98 at t=31 500 fills THAT level, not the archived 97.5.
    let params = MshotParams {
        raise_wait_s: 30.0,
        ..mshot()
    };
    let ticks = tape(&[(0, 100.0), (30_000, 100.0), (31_500, 98.0)]);
    let line = [(-60_000, 96.0), (31_000, 97.5)];
    let fill = MshotEntry::new(&params)
        .fill(&deal(), &ticks, Some(&line))
        .expect("filled");
    assert!((fill.price - 99.0).abs() < 1e-9, "{fill:?}");
}

#[test]
fn snap_to_step_keeps_a_level_already_on_the_grid() {
    // 0.3379 / 0.0001 evaluates to 3378.9999999999995: a plain floor loses the step.
    assert!((snap_to_step(0.3379, 0.0001, true) - 0.3379).abs() < 1e-12);
    assert!((snap_to_step(0.33795, 0.0001, true) - 0.3379).abs() < 1e-12);
    assert!((snap_to_step(0.33795, 0.0001, false) - 0.3380).abs() < 1e-12);
    assert_eq!(
        snap_to_step(0.33795, 0.0, true),
        0.33795,
        "no step, no snap"
    );
    assert!((round_to_step(0.196445, 0.0001) - 0.1964).abs() < 1e-12);
    assert!((round_to_step(0.19646, 0.0001) - 0.1965).abs() < 1e-12);
}

// ---- entry: the corridor, the waits and the latency race ----------------------------------

#[test]
fn approaching_inside_price_min_moves_the_order_after_the_latency() {
    // Level 99 off 100. At t=1000 the price is 99.6: distance 0.6 % > 0.5 %, inside the
    // corridor. At t=2000 it is 99.3: distance 0.3 % < PriceMin → replace at once (delay 0),
    // effective at t=2100. A print at 99.0 at t=2050 still fills the OLD level; the same print
    // at t=2200 does not — the order has moved to 99.3 · 0.99.
    let raced = tape(&[(0, 100.0), (1_000, 99.6), (2_000, 99.3), (2_050, 99.0)]);
    let fill = fill_of(&deal(), &raced, &mshot()).expect("filled at the old level");
    assert_eq!(fill.t_ms, 2_050);
    assert!((fill.price - 99.0).abs() < 1e-9);

    let missed = tape(&[(0, 100.0), (1_000, 99.6), (2_000, 99.3), (2_200, 99.0)]);
    assert_eq!(
        fill_of(&deal(), &missed, &mshot()),
        None,
        "the order had moved"
    );
}

/// A core's re-places reach the book on ITS measured round trip, not on the settings' one
/// latency: the same tape the 100 ms setting misses at t=2200 fills on a core that takes 300 ms,
/// and a core with no measurement stays on the setting.
#[test]
fn a_core_replays_its_re_places_on_its_own_round_trip() {
    let missed = tape(&[(0, 100.0), (1_000, 99.6), (2_000, 99.3), (2_200, 99.0)]);
    let unmeasured = deal();
    assert_eq!(
        crate::db::tuner::ticks::mshot::entry_latency_ms(ModelSettings::default(), &unmeasured),
        ModelSettings::default().latency_ms
    );
    assert_eq!(fill_of(&unmeasured, &missed, &mshot()), None);
    let slow = Deal {
        round_trip_ms: Some(300.0),
        leverage: None,
        ..deal()
    };
    assert_eq!(
        crate::db::tuner::ticks::mshot::entry_latency_ms(ModelSettings::default(), &slow),
        300.0
    );
    let fill = fill_of(&slow, &missed, &mshot()).expect("the old level still stood");
    assert_eq!(fill.t_ms, 2_200);
    assert!((fill.price - 99.0).abs() < 1e-9);
}

#[test]
fn without_latency_the_corridor_is_never_reached_by_a_step_down() {
    let params = MshotParams {
        model: ModelSettings {
            latency_ms: 0.0,
            ..ModelSettings::default()
        },
        ..mshot()
    };
    let ticks = tape(&[(0, 100.0), (1_000, 99.3), (1_000, 99.0)]);
    assert_eq!(fill_of(&deal(), &ticks, &params), None);
}

#[test]
fn replace_delay_holds_the_order_while_the_approach_is_shorter_than_it() {
    let params = MshotParams {
        replace_delay_s: 1.0,
        ..mshot()
    };
    // Approach at t=1000 (99.3), still there at t=1500: 500 ms < 1 s, the order is still at
    // 99 and a print at 99.0 fills it.
    let ticks = tape(&[(0, 100.0), (1_000, 99.3), (1_500, 99.3), (1_600, 99.0)]);
    let fill = fill_of(&deal(), &ticks, &params).expect("filled");
    assert_eq!(fill.t_ms, 1_600);
    // Held for 1 s: replaced at t=2000, effective at 2100, and the print at 2200 misses.
    let ticks = tape(&[(0, 100.0), (1_000, 99.3), (2_000, 99.3), (2_200, 99.0)]);
    assert_eq!(fill_of(&deal(), &ticks, &params), None);
}

#[test]
fn raise_wait_follows_the_price_up_only_after_the_wait() {
    let params = MshotParams {
        raise_wait_s: 1.0,
        ..mshot()
    };
    // Level 99 off 100. Price runs to 102 (distance 2.9 % > 1 %) at t=1000; before the wait
    // expires a spike to 99 at t=1500 fills the old order.
    let ticks = tape(&[(0, 100.0), (1_000, 102.0), (1_500, 99.0)]);
    assert!(fill_of(&deal(), &ticks, &params).is_some());
    // After the wait (t=2000) the order moves to 102 · 0.99 = 100.98 (effective 2100); a print
    // at 100.9 at t=2200 fills the NEW level.
    let ticks = tape(&[(0, 100.0), (1_000, 102.0), (2_000, 102.0), (2_200, 100.9)]);
    let fill = fill_of(&deal(), &ticks, &params).expect("filled at the new level");
    assert!((fill.price - 100.98).abs() < 1e-9, "{}", fill.price);
}

/// Resetting Retreat at a later breach would miss the command due as the old low ages out.
#[test]
fn re_entering_the_corridor_fills_the_already_replaced_order() {
    let params = MshotParams {
        raise_wait_s: 1.0,
        ..mshot()
    };
    // The creation low ages out at 1001, after the strict wait from the last command.
    // The re-place at 102 * 0.99 = 100.98 reaches the exchange before the return to 99.8.
    let ticks = tape(&[
        (0, 100.0),
        (1_000, 102.0),
        (1_500, 99.8),
        (1_800, 102.0),
        (2_500, 102.0),
        (2_600, 99.0),
    ]);
    let fill = fill_of(&deal(), &ticks, &params).expect("filled");
    assert_eq!(fill.t_ms, 1_500);
    assert!((fill.price - 100.98).abs() < 1e-9);
}

/// The corridor the core saves is symmetric around the placement: a run-away re-places the order
/// only past `2 · far − near` — 1.5 % on the 1 % / 0.5 % corridor — not past `far`.
#[test]
fn a_run_away_re_places_the_order_only_past_the_corridors_far_edge() {
    // Level 99 off 100. At 100.4 the order is 1.39 % off: inside the corridor, it stays, and
    // the spike to 99 fills it there.
    let ticks = tape(&[(0, 100.0), (1_000, 100.4), (2_000, 99.0)]);
    let fill = fill_of(&deal(), &ticks, &mshot()).expect("filled");
    assert!((fill.price - 99.0).abs() < 1e-9, "{fill:?}");
    // At 100.6 it is 1.59 % off: re-placed at 100.6 · 0.99 ≈ 99.594 (the tape's `f32` 100.6),
    // which the spike fills.
    let ticks = tape(&[(0, 100.0), (1_000, 100.6), (2_000, 99.5)]);
    let fill = fill_of(&deal(), &ticks, &mshot()).expect("filled");
    let re_placed = f64::from(100.6_f32) * 0.99;
    assert!((fill.price - re_placed).abs() < 1e-9, "{fill:?}");
}

// ---- entry: the order's whole life, from its creation --------------------------------------

/// A deal the core stamped with its order's creation at `created_ms`, the record proving the
/// order stood at the buy price from then on (`record::entry_placement`).
fn stamped(created_ms: i64) -> Deal {
    let d = deal();
    Deal {
        buy_set_ms: Some(created_ms),
        entry_placed: Some(d.buy_price),
        ..d
    }
}

/// With no archived line the order never moved: it stood at the buy price from its creation,
/// and reached the book a latency after it — a print at the level before then fills nothing.
/// (A 10 s replace delay keeps that print's approach from moving the order.) Unstamped, the same
/// tape places the order off its first print, on the book at once, and the same print fills it.
#[test]
fn a_stamped_order_stands_at_the_buy_price_from_its_creation() {
    let params = MshotParams {
        replace_delay_s: 10.0,
        ..mshot()
    };
    let ticks = tape(&[
        (0, 100.0),
        (1_000, 100.0),
        (2_050, 99.0),
        (3_000, 100.0),
        (9_000, 99.0),
    ]);
    let fill = fill_of(&stamped(2_000), &ticks, &params).expect("filled");
    assert_eq!((fill.t_ms, fill.price), (9_000, 99.0));
    let unstamped = fill_of(&deal(), &ticks, &params).expect("filled");
    assert_eq!((unstamped.t_ms, unstamped.price), (2_050, 99.0));
}

/// The placement is the record's: the order stands where it proves the core placed it, and from
/// then on the corridor is the model's own — the archived line is not replayed on top. Without a
/// proven placement, or with a tape that starts after the creation, the stamp changes nothing.
#[test]
fn a_stamped_order_starts_at_the_records_placement_or_not_at_all() {
    let ticks = tape(&[(0, 100.0), (2_500, 99.2), (3_000, 98.5)]);
    let placed = Deal {
        entry_placed: Some(98.5),
        ..stamped(2_000)
    };
    let fill = fill_of(&placed, &ticks, &mshot()).expect("filled");
    assert_eq!((fill.t_ms, fill.price), (3_000, 98.5));
    let unproven = Deal {
        entry_placed: None,
        ..stamped(2_000)
    };
    assert_eq!(
        fill_of(&unproven, &ticks, &mshot()),
        fill_of(&deal(), &ticks, &mshot())
    );
    let late_tape = tape(&[(2_500, 99.2), (3_000, 98.5)]);
    assert_eq!(
        fill_of(&placed, &late_tape, &mshot()),
        fill_of(&deal(), &late_tape, &mshot())
    );
}

/// A variant is placed at the creation off the reference the fact's level stood on, by its own
/// far bound: the fact at 99 on a 1 % bound stood off 100, so a 2 % variant stands at 98 and
/// fills on the deeper print. Without the fact's own parameters on the deal — the verdict's
/// case, which replays those very parameters — the order stands at the fact's level.
#[test]
fn a_variant_is_placed_at_the_creation_by_its_own_bound() {
    let mut d = stamped(2_000);
    d.own_entry = Some(EntryParams::MoonShot(mshot()));
    let deeper = MshotParams {
        price_pct: 2.0,
        ..mshot()
    };
    let ticks = tape(&[(0, 100.0), (2_500, 99.5), (3_000, 99.0), (4_000, 98.0)]);
    let fill = fill_of(&d, &ticks, &deeper).expect("filled deeper");
    assert_eq!((fill.t_ms, fill.price), (4_000, 98.0));
    let fact = fill_of(&stamped(2_000), &ticks, &deeper).expect("filled");
    assert_eq!((fact.t_ms, fact.price), (3_000, 99.0));
}

/// On a price grid the fact's level is its placement snapped away from the price, so the
/// reference is read back from half a step toward it: the fact at 99 on a 1-step grid stood off
/// 100 … 101, 100.5 at the middle, and a 1.3 % variant stands at 99.2 → 99 — not at the 98 a
/// reference read off the snapped 99 itself would give.
#[test]
fn a_variants_reference_is_read_back_from_the_middle_of_the_step() {
    let mut d = stamped(2_000);
    d.tick = Some(1.0);
    d.own_entry = Some(EntryParams::MoonShot(mshot()));
    let variant = MshotParams {
        price_pct: 1.3,
        ..mshot()
    };
    let ticks = tape(&[(0, 100.5), (2_500, 99.0)]);
    let fill = fill_of(&d, &ticks, &variant).expect("filled at the variant's level");
    assert_eq!((fill.t_ms, fill.price), (2_500, 99.0));
}

// ---- entry: modifiers, the price grid, the reference --------------------------------------

#[test]
fn delta_modifiers_deepen_a_pumping_coin_and_lift_a_falling_one() {
    // FAQ: MShotAdd3hDelta 0.05, MShotPrice 10, a coin up 20 % on 3 h -> -10 + (-20 * 0.05) =
    // -11, i.e. one per cent deeper.
    let params = MshotParams {
        price_pct: 10.0,
        price_min_pct: 7.0,
        modifiers: Modifiers {
            add_3h: 0.05,
            ..Modifiers::default()
        },
        ..mshot()
    };
    let pumping = Deltas {
        d3h: 20.0,
        ..Deltas::default()
    };
    let (near, far) = params.bounds_pct(&pumping);
    assert!(
        (near - 8.0).abs() < 1e-9 && (far - 11.0).abs() < 1e-9,
        "{near} {far}"
    );
    let falling = Deltas {
        d3h: -20.0,
        ..Deltas::default()
    };
    let (near, far) = params.bounds_pct(&falling);
    assert!(
        (near - 6.0).abs() < 1e-9 && (far - 9.0).abs() < 1e-9,
        "{near} {far}"
    );
}

#[test]
fn add_distance_scales_only_the_far_bound() {
    let params = MshotParams {
        price_pct: 10.0,
        price_min_pct: 7.0,
        modifiers: Modifiers {
            add_1h: 0.05,
            distance_pct: 100.0,
            ..Modifiers::default()
        },
        ..mshot()
    };
    let d = Deltas {
        d1h: 20.0,
        ..Deltas::default()
    };
    let (near, far) = params.bounds_pct(&d);
    assert!((near - 8.0).abs() < 1e-9, "{near}");
    assert!(
        (far - 12.0).abs() < 1e-9,
        "far gets 1 · (1 + 100/100) = 2: {far}"
    );
}

#[test]
fn price_bug_deepens_the_order() {
    let params = MshotParams {
        modifiers: Modifiers {
            add_pricebug: 0.2,
            ..Modifiers::default()
        },
        ..mshot()
    };
    let d = Deltas {
        pricebug: 2.0,
        ..Deltas::default()
    };
    let (_, far) = params.bounds_pct(&d);
    assert!((far - 1.4).abs() < 1e-9, "{far}");
}

/// Keeping a signed MoonShot market delta would pull a falling-market corridor nearer.
#[test]
fn both_modifier_families_read_the_market_as_a_magnitude() {
    // KB PARAMS.md section 13: market deltas are magnitudes in both families.
    let d = Deltas {
        market1h: -2.0,
        market24h: -3.0,
        ..Deltas::default()
    };
    let values: HashMap<String, String> = [
        ("AddMarketDelta", "0.1"),
        ("AddMarket24Delta", "0.1"),
        ("MShotAddMarketDelta", "0.1"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let defaults = HashMap::new();
    let sv = StrategyValues {
        values: &values,
        defaults: &defaults,
    };
    let sell = exit_params(&sv, ModelSettings::default()).sell_mods;
    assert!((sell.near_addition(&d) - 0.5).abs() < 1e-9);
    let corridor = mshot_params(&sv, ModelSettings::default()).modifiers;
    assert!((corridor.near_addition(&d) - 0.2).abs() < 1e-9);
    assert!(param_keys().iter().any(|k| k == "AddMarket24Delta"));
}

#[test]
fn a_dump_cannot_push_the_bounds_below_the_floor_or_cross_them() {
    let params = MshotParams {
        price_pct: 1.0,
        price_min_pct: 0.5,
        modifiers: Modifiers {
            add_1h: 0.1,
            ..Modifiers::default()
        },
        ..mshot()
    };
    let d = Deltas {
        d1h: -50.0,
        ..Deltas::default()
    };
    let (near, far) = params.bounds_pct(&d);
    assert!(near > 0.0 && far >= near);
}

#[test]
fn the_level_snaps_to_the_price_grid_away_from_the_price() {
    let mut d = deal();
    d.tick = Some(0.05);
    // 100 · 0.99 = 99.0 exactly; use 100.07 → 99.0693 → floored to 99.05.
    let ticks = tape(&[(0, 100.07), (1_000, 99.05)]);
    let fill = fill_of(&d, &ticks, &mshot()).expect("filled");
    assert!((fill.price - 99.05).abs() < 1e-9, "{}", fill.price);
}

#[test]
fn minus_satoshi_keeps_two_steps_off_the_reference() {
    let mut d = deal();
    d.tick = Some(0.5);
    let params = MshotParams {
        price_pct: 0.1,
        price_min_pct: 0.05,
        minus_satoshi: true,
        ..mshot()
    };
    // 0.1 % of 100 is 0.1, under two steps (1.0): the order goes to 99.0.
    let ticks = tape(&[(0, 100.0), (1_000, 99.0)]);
    let fill = fill_of(&d, &ticks, &params).expect("filled");
    assert!((fill.price - 99.0).abs() < 1e-9, "{}", fill.price);
}

#[test]
fn an_ask_reference_follows_buy_side_prints_only() {
    let params = MshotParams {
        use_price: UsePrice::Ask,
        ..mshot()
    };
    // A BUY at 100 is the reference: level 99. A SELL at 101 must not move an ASK-referenced
    // order (the distance to 99 is still 1 % off the buy print), so 99.9 does not fill.
    let ticks = vec![
        tick(0, 100.0, Side::Buy),
        tick(1_000, 101.0, Side::Sell),
        tick(1_200, 99.9, Side::Sell),
    ];
    assert_eq!(
        fill_of(&deal(), &ticks, &params),
        None,
        "sell prints do not move an ASK order"
    );
    // The same 101 as a BUY is a retreat (1.98 % > 1 %): the order moves to 99.99 at once,
    // effective +100 ms, and the print at 99.9 fills the new level.
    let ticks = vec![
        tick(0, 100.0, Side::Buy),
        tick(1_000, 101.0, Side::Buy),
        tick(1_200, 99.9, Side::Sell),
    ];
    let fill = fill_of(&deal(), &ticks, &params).expect("moved off the buy print, then filled");
    assert!((fill.price - 99.99).abs() < 1e-9, "{}", fill.price);
}

/// The fact's own parameters, as a prepared deal carries them, and a variant of them replayed by
/// the shift.
fn shifted_variant(price_pct: f64) -> (Deal, MshotParams) {
    let deal = Deal {
        own_entry: Some(EntryParams::MoonShot(mshot())),
        ..deal()
    };
    let variant = MshotParams {
        price_pct,
        model: ModelSettings {
            entry_method: EntryMethod::Shift,
            ..ModelSettings::default()
        },
        ..mshot()
    };
    (deal, variant)
}

/// The shift keeps the fact's order where it stood at the spike — 99, one per cent under 100 —
/// and moves it by the variant's far bound: 1.5 % puts it at 98.5, which the spike's 98.4 fills
/// and a spike to 98.6 does not; a raw 0.5 % far bound beside the 0.5 % near bound is raised to
/// 0.501 % by the minimum width, putting it at 99.499, filled by the fact's own print.
/// A print past the spike's window fills nothing.
#[test]
fn the_shift_moves_the_facts_order_by_the_variants_far_bound() {
    let (d, deeper) = shifted_variant(1.5);
    let spike = tape(&[(9_000, 100.0), (10_000, 99.0), (10_200, 98.4)]);
    let fill = fill_of(&d, &spike, &deeper).expect("the spike reached 98.5");
    assert_eq!(fill.t_ms, 10_200);
    assert!((fill.price - 98.5).abs() < 1e-9, "{fill:?}");
    let shallow_spike = tape(&[(9_000, 100.0), (10_000, 99.0), (10_200, 98.6)]);
    assert_eq!(fill_of(&d, &shallow_spike, &deeper), None);
    let late = tape(&[(9_000, 100.0), (10_000, 99.0), (12_500, 98.0)]);
    assert_eq!(fill_of(&d, &late, &deeper), None, "past the spike's window");
    let (d, shallower) = shifted_variant(0.5);
    let fill = fill_of(&d, &spike, &shallower).expect("reached on the way down");
    assert_eq!(fill.t_ms, 10_000);
    assert!((fill.price - 99.499).abs() < 1e-9, "{fill:?}");
}

/// The short mirror: 101 is one per cent over 100, and 1.5 % puts the order at 101.5.
#[test]
fn a_short_shift_mirrors() {
    let d = Deal {
        own_entry: Some(EntryParams::MoonShot(mshot())),
        ..short_deal()
    };
    let (_, deeper) = shifted_variant(1.5);
    let spike = tape(&[(9_000, 100.0), (10_000, 101.0), (10_300, 101.6)]);
    let fill = fill_of(&d, &spike, &deeper).expect("the spike reached 101.5");
    assert!((fill.price - 101.5).abs() < 1e-9, "{fill:?}");
}

/// The trade's own settings take the fact's fill whichever way a variant is replayed; without
/// the fact's parameters to shift from, the shift falls back to the model.
#[test]
fn the_shift_keeps_the_fact_and_needs_it() {
    let (d, _) = shifted_variant(1.0);
    let own_by_shift = EntryParams::MoonShot(MshotParams {
        model: ModelSettings {
            entry_method: EntryMethod::Shift,
            ..ModelSettings::default()
        },
        ..mshot()
    });
    let spike = tape(&[(9_000, 100.0), (10_000, 99.0), (10_200, 98.4)]);
    let out = simulate(&d, &spike, &own_by_shift, &ExitParams::default(), None);
    assert_eq!(out.fill.map(|f| (f.t_ms, f.price)), Some((10_000, 99.0)));
    let (_, deeper) = shifted_variant(1.5);
    let bare = deal();
    assert_eq!(
        fill_of(&bare, &spike, &deeper),
        fill_of(
            &bare,
            &spike,
            &MshotParams {
                model: ModelSettings {
                    entry_method: EntryMethod::Model,
                    ..ModelSettings::default()
                },
                ..deeper.clone()
            }
        ),
    );
}

/// Measuring Approach from the short extreme would miss a recovery; delaying a due command
/// until another print would use the wrong placement price.
#[test]
fn approach_reads_the_last_print_and_the_timer_places_off_the_short_extreme() {
    let params = MshotParams {
        fast_algo: true,
        raise_wait_s: 30.0,
        replace_delay_s: 0.08,
        model: ModelSettings {
            latency_ms: 0.0,
            ..ModelSettings::default()
        },
        ..mshot()
    };
    // Level 99 off 100. A dip to 99.4 at t=1000 (0.40 % < 0.5 %: an approach) and back to 99.6
    // before the 80 ms delay ran out: the approach is forgotten, and 99.0 at t=1100 fills.
    let dip = tape(&[
        (0, 100.0),
        (1_000, 99.4),
        (1_050, 99.6),
        (1_090, 99.6),
        (1_100, 99.0),
    ]);
    for fast_algo in [true, false] {
        let p = MshotParams {
            fast_algo,
            ..params.clone()
        };
        let fill = fill_of(&deal(), &dip, &p).expect("still at 99");
        assert!(
            (fill.price - 99.0).abs() < 1e-9,
            "fast {fast_algo}: {fill:?}"
        );
    }
    // The approach at 1000 is due at 1048, off the short-window low 99.40. A later
    // approach at 1200 is due at 1248, so the print at 1230 still fills the first move.
    let held = MshotParams {
        replace_delay_s: 0.05,
        ..params
    };
    let ticks = tape(&[
        (0, 100.0),
        (1_000, 99.45),
        (1_020, 99.40),
        (1_060, 99.48),
        (1_200, 98.45),
        (1_230, 98.40),
    ]);
    let fill = fill_of(&deal(), &ticks, &held).expect("filled");
    assert_eq!(fill.t_ms, 1_230);
    assert!(
        (fill.price - f64::from(99.40_f32) * 0.99).abs() < 1e-9,
        "{fill:?}"
    );
}

/// Overlapping commands would move the exchange level too soon; waiting for a new print
/// after the acknowledgement would move it too late.
#[test]
fn no_re_place_while_the_last_is_in_flight() {
    let params = MshotParams {
        model: ModelSettings {
            latency_ms: 300.0,
            ..ModelSettings::default()
        },
        ..mshot()
    };
    // Level 99 off 100, on the book at once (placed off the first print). At t=1000 the price
    // runs 1.59 % away, past the 1.5 % edge: the order is re-placed off 100.6 (99.594), on the
    // book at 1300. At t=1150 101.2 runs away again; the move is in flight, so nothing moves —
    // the next command waits until 1300, when the first reaches the exchange. Its level
    // 100.188 reaches the exchange at 1600, and the print at 99.5 fills it then.
    let ticks = tape(&[
        (0, 100.0),
        (1_000, 100.6),
        (1_150, 101.2),
        (1_500, 100.15),
        (1_600, 99.5),
    ]);
    let (fill, moves) = MshotEntry::new(&params).trace(&deal(), &ticks, None);
    let fill = fill.expect("filled");
    assert_eq!(
        moves.iter().map(|(t, _)| *t).collect::<Vec<_>>(),
        vec![0, 1_000, 1_300]
    );
    assert_eq!(fill.t_ms, 1_600);
    assert!(
        (fill.price - f64::from(101.2_f32) * 0.99).abs() < 1e-9,
        "{fill:?}"
    );
}

#[test]
fn use_price_parses_the_strategy_spellings() {
    assert_eq!(UsePrice::parse("Trade"), UsePrice::Trade);
    assert_eq!(UsePrice::parse("ask"), UsePrice::Ask);
    assert_eq!(UsePrice::parse(" BID "), UsePrice::Bid);
    assert_eq!(UsePrice::parse("whatever"), UsePrice::Trade);
}

// ---- short: the mirror -------------------------------------------------------------------

#[test]
fn a_short_places_above_and_fills_on_a_spike_up() {
    let ticks = tape(&[(0, 100.0), (1_000, 101.0)]);
    let fill = fill_of(&short_deal(), &ticks, &mshot()).expect("filled");
    assert!((fill.price - 101.0).abs() < 1e-9);
    let ticks = tape(&[(0, 100.0), (1_000, 100.99)]);
    assert_eq!(fill_of(&short_deal(), &ticks, &mshot()), None);
}

#[test]
fn a_short_approach_is_a_rise_and_moves_the_order_up() {
    // Level 101 off 100; the price rises to 100.7 (distance 0.3 % < 0.5 %) → the order moves to
    // 101.707 after 100 ms; a print at 101.0 at +200 ms no longer fills.
    let ticks = tape(&[(0, 100.0), (1_000, 100.7), (1_200, 101.0)]);
    assert_eq!(fill_of(&short_deal(), &ticks, &mshot()), None);
}

// ---- exit: the take and the fallback -----------------------------------------------------

#[test]
fn the_take_is_sell_price_above_the_fill() {
    let exit = ExitParams {
        sell_price_pct: 1.0,
        ..ExitParams::default()
    };
    let fill = Fill {
        t_ms: 1_000,
        price: 99.0,
    };
    let ticks = tape(&[(0, 100.0), (1_000, 99.0), (2_000, 99.98), (3_000, 99.99)]);
    let out = ExitModel::new(&exit).exit(&deal(), &ticks, fill);
    assert_eq!(out.kind, ExitKind::Take);
    assert_eq!(out.t_ms, 3_000);
    assert!((out.price - 99.99).abs() < 1e-9);
}

#[test]
fn sell_at_last_price_lifts_the_take_to_the_pre_spike_price_less_the_adjustment() {
    // Pre-spike print (≥ 4 s before the fill): 100 at t=0; adjust 1 % → 99.0 … which is
    // below the plain take 99.99, so the plain one wins. With adjust 0 the pre-spike 100
    // wins over 99.99.
    let ticks = tape(&[(0, 100.0), (5_000, 99.0), (6_000, 99.995), (7_000, 100.0)]);
    let fill = Fill {
        t_ms: 5_000,
        price: 99.0,
    };
    let plain = ExitParams {
        sell_price_pct: 1.0,
        sell_at_last_price: true,
        sell_price_adjust_pct: 1.0,
        ..ExitParams::default()
    };
    let model = ExitModel::new(&plain);
    assert!((model.take_level(&deal(), &ticks, fill) - 99.99).abs() < 1e-9);
    let lifted = ExitParams {
        sell_price_adjust_pct: 0.0,
        ..plain
    };
    let model = ExitModel::new(&lifted);
    assert!((model.take_level(&deal(), &ticks, fill) - 100.0).abs() < 1e-9);
    let out = model.exit(&deal(), &ticks, fill);
    assert_eq!((out.kind, out.t_ms), (ExitKind::Take, 7_000));
}

#[test]
fn the_pre_spike_price_is_the_last_print_at_least_four_seconds_back() {
    let ticks = tape(&[(0, 100.0), (900, 100.5), (1_000, 101.0), (4_000, 95.0)]);
    let at = 5_000;
    assert_eq!(
        pre_spike_price(&ticks, at, PRE_SPIKE_LOOKBACK_MS),
        Some(101.0)
    );
    assert_eq!(
        pre_spike_price(&ticks, PRE_SPIKE_LOOKBACK_MS - 1, PRE_SPIKE_LOOKBACK_MS),
        None
    );
}

#[test]
fn the_pre_spike_price_reads_the_last_taker_buy_else_any_print() {
    // A taker sell prints at the bid, half a spread under the ask the core read.
    let ticks = vec![
        tick(0, 100.25, Side::Buy),
        tick(500, 100.0, Side::Sell),
        tick(4_500, 95.0, Side::Sell),
    ];
    let at = 500 + PRE_SPIKE_LOOKBACK_MS;
    assert_eq!(
        pre_spike_price(&ticks, at, PRE_SPIKE_LOOKBACK_MS),
        Some(100.25)
    );
    // No buy by the cutoff: the last print of either side.
    let sells = vec![tick(0, 100.0, Side::Sell), tick(500, 99.875, Side::Sell)];
    assert_eq!(
        pre_spike_price(&sells, at, PRE_SPIKE_LOOKBACK_MS),
        Some(99.875)
    );
    // A buy from before the window is another market: the last print again.
    let window = super::exit::sell_order::PRE_SPIKE_BUY_WINDOW_MS;
    let stale = vec![
        tick(0, 120.0, Side::Buy),
        tick(window + 1, 99.875, Side::Sell),
    ];
    let at = window + 1 + PRE_SPIKE_LOOKBACK_MS;
    assert_eq!(
        pre_spike_price(&stale, at, PRE_SPIKE_LOOKBACK_MS),
        Some(99.875)
    );
}

#[test]
fn a_short_take_lifted_off_the_tape_reads_the_taker_buy_not_the_sell_under_it() {
    // A short sells into a spike at 101; SellPrice 1 % puts the take at 101 / 1.01 = 100. The
    // ask before the spike, 99.5, is farther down: the take sits there — not on the taker sell
    // at 99, half a spread under the ask.
    let deal = Deal {
        is_short: true,
        ..deal()
    };
    let ticks = vec![
        tick(0, 99.5, Side::Buy),
        tick(500, 99.0, Side::Sell),
        tick(5_000, 101.0, Side::Buy),
    ];
    let fill = Fill {
        t_ms: 5_000,
        price: 101.0,
    };
    let exit = ExitParams {
        sell_price_pct: 1.0,
        sell_at_last_price: true,
        sell_price_adjust_pct: 0.0,
        ..ExitParams::default()
    };
    let take = ExitModel::new(&exit).take_level(&deal, &ticks, fill);
    assert!((take - 99.5).abs() < 1e-9, "{take}");
}

#[test]
fn a_take_the_tape_never_reaches_leaves_the_position_open() {
    let fill = Fill {
        t_ms: 10_000,
        price: 99.0,
    };
    let ticks = tape(&[
        (9_000, 100.0),
        (10_000, 99.0),
        (20_000, 99.5),
        (25_000, 99.5),
    ]);
    let out = ExitModel::new(&ExitParams::default()).exit(&deal(), &ticks, fill);
    assert_eq!(out.kind, ExitKind::OpenAtWindowEnd);
    assert_eq!(out.t_ms, 25_000, "the tape's end");
}

#[test]
fn a_fill_after_the_fact_closed_is_open_at_the_window_end() {
    let fill = Fill {
        t_ms: 21_000,
        price: 99.0,
    };
    let ticks = tape(&[(9_000, 100.0), (21_000, 99.0), (25_000, 99.5)]);
    let out = ExitModel::new(&ExitParams::default()).exit(&deal(), &ticks, fill);
    assert_eq!(out.kind, ExitKind::OpenAtWindowEnd);
}

/// The fact closes at +150 ms, before its take is live at +220 ms, and is still judged at
/// the first live market print; pricing it at the take level would lose that market fill.
#[test]
fn a_moonshot_take_closed_before_its_take_latency_is_still_judged_at_the_market() {
    let mut d = deal();
    d.coin = "XALPHA".into();
    d.buy_price = 100.0;
    d.close_ms = d.buy_ms + 150;
    d.sell_price = 104.0;
    let ticks = tape(&[
        (d.buy_ms, 102.0),
        (d.buy_ms + 150, 103.0),
        (d.buy_ms + 230, 104.0),
    ]);
    let p = ExitParams {
        sell_at_last_price: false,
        ..ExitParams::default()
    };
    let v = verify(&d, &ticks, &EntryParams::Fact, &p, None, None);
    assert_eq!(v.exit_kind, Some(ExitKind::Take));
    assert_eq!(v.exit, Some(true), "{v:?}");
    assert_eq!(v.exit_dev_pct, Some(0.0), "{v:?}");
}

/// Ignoring sell delay or the initial take latency would sell before the first live print.
#[test]
fn sell_delay_arms_the_take_late() {
    let exit = ExitParams {
        sell_delay_ms: 500.0,
        ..ExitParams::default()
    };
    let fill = Fill {
        t_ms: 1_000,
        price: 99.0,
    };
    // The +300 ms print is inside the delay; +700 ms is still before placement lands.
    // The first live print is +730 ms: 500 ms sell delay plus the 220 ms take latency.
    let ticks = tape(&[
        (1_000, 99.0),
        (1_300, 100.5),
        (1_700, 100.2),
        (1_730, 100.2),
        (20_000, 99.0),
    ]);
    let out = ExitModel::new(&exit).exit(&deal(), &ticks, fill);
    assert_eq!((out.kind, out.t_ms), (ExitKind::Take, 1_730));
}

/// A short MoonShot's take sits below the fill, divided off it: `101 / (1 + 1 %)` = 100.
#[test]
fn a_short_take_is_below_the_fill() {
    let fill = Fill {
        t_ms: 1_000,
        price: 101.0,
    };
    let ticks = tape(&[(1_000, 101.0), (2_000, 100.05), (3_000, 99.95)]);
    let out = ExitModel::new(&ExitParams::default()).exit(&short_deal(), &ticks, fill);
    assert_eq!((out.kind, out.t_ms), (ExitKind::Take, 3_000));
    assert!((out.price - 100.0).abs() < 1e-9);
}

// ---- simulate: the whole trade -----------------------------------------------------------

#[test]
fn simulate_chains_entry_and_exit_and_signs_the_result() {
    let ticks = tape(&[(0, 100.0), (1_000, 99.0), (2_000, 100.0)]);
    let out = simulate(
        &deal(),
        &ticks,
        &EntryParams::MoonShot(mshot()),
        &ExitParams::default(),
        None,
    );
    let pct = out.profit_pct.expect("a trade");
    assert!((pct - 1.0).abs() < 1e-9, "{pct}");
    assert!((out.profit_money(&deal()).unwrap() - 10.0).abs() < 1e-9);

    let short = simulate(
        &short_deal(),
        &tape(&[(0, 100.0), (1_000, 101.0), (2_000, 99.9)]),
        &EntryParams::MoonShot(mshot()),
        &ExitParams::default(),
        None,
    );
    // Filled at 101, taken at 101 / 1.01 = 100: 1 − 1/1.01 of the fill.
    let pct = short.profit_pct.unwrap();
    assert!((pct - 100.0 * (1.0 - 1.0 / 1.01)).abs() < 1e-9, "{pct}");
}

/// An outcome that filled at `fill` and closed at `exit` on the take.
fn closed_at(deal: &Deal, fill: f64, exit: f64) -> Outcome {
    Outcome {
        fill: Some(Fill {
            t_ms: deal.buy_ms,
            price: fill,
        }),
        exit: Some(Exit {
            t_ms: deal.close_ms,
            price: exit,
            kind: ExitKind::Take,
        }),
        profit_pct: profit_pct(deal, fill, exit),
    }
}

/// A 5× margin deal: 1 000 spent, a 5 000 position bought at 99 and sold at 100, 48 booked.
fn margin_deal() -> Deal {
    let notional = 5_000.0;
    let gross = notional * (100.0 - 99.0) / 99.0;
    Deal {
        sizing: Some(Sizing {
            notional,
            cost: gross - 48.0,
        }),
        fact_pnl: 48.0,
        ..deal()
    }
}

#[test]
fn a_variant_that_repeats_the_fact_makes_the_fact_profit() {
    let deal = margin_deal();
    let money = closed_at(&deal, 99.0, 100.0).profit_money(&deal).unwrap();
    assert!((money - 48.0).abs() < 1e-9, "{money}");
}

#[test]
fn a_variant_move_is_leveraged_and_pays_the_fact_cost() {
    let deal = margin_deal();
    let cost = deal.sizing.unwrap().cost;
    // One per cent more from the same fill: 1 % of the 5 000 position, not of the 1 000 spent.
    let fact = closed_at(&deal, 99.0, 100.0).profit_money(&deal).unwrap();
    let further = closed_at(&deal, 99.0, 100.99).profit_money(&deal).unwrap();
    assert!((further - fact - 50.0).abs() < 1e-9, "{further} vs {fact}");
    // A break-even exit still pays the cost.
    let flat = closed_at(&deal, 99.0, 99.0).profit_money(&deal).unwrap();
    assert!((flat + cost).abs() < 1e-9, "{flat}");
}

/// A position left open is valued at its tape's last print, through the same money as a closed
/// one; a closed position, or an open one with no print to value it at, has no estimate.
#[test]
fn an_open_position_is_valued_at_the_tapes_last_print() {
    let deal = margin_deal();
    let open = Outcome {
        exit: Some(Exit {
            t_ms: deal.close_ms,
            price: f64::NAN,
            kind: ExitKind::OpenAtWindowEnd,
        }),
        profit_pct: None,
        ..closed_at(&deal, 99.0, 100.0)
    };
    let ticks = tape(&[(0, 98.0), (1_000, 100.0)]);
    let marked = open.open_metric_at_tape_end(&deal, &ticks).unwrap();
    assert!((marked - 48.0).abs() < 1e-4, "{marked}");
    assert_eq!(open.open_metric_at_tape_end(&deal, &[]), None);
    let closed = closed_at(&deal, 99.0, 100.0);
    assert_eq!(closed.open_metric_at_tape_end(&deal, &ticks), None);
}

#[test]
fn a_percent_scope_scores_a_variant_on_its_spend() {
    let deal = Deal {
        pnl_pct: true,
        fact_pnl: 4.8,
        ..margin_deal()
    };
    let outcome = closed_at(&deal, 99.0, 100.0);
    // The report's Profit column: 48 booked on 1 000 spent, as `fact_pnl` holds it.
    let metric = outcome.profit_metric(&deal).unwrap();
    assert!((metric - deal.fact_pnl).abs() < 1e-9, "{metric}");
    let money_scope = Deal {
        pnl_pct: false,
        ..deal.clone()
    };
    assert!((outcome.profit_metric(&money_scope).unwrap() - 48.0).abs() < 1e-9);
}

#[test]
fn a_deal_sized_on_its_spend_still_repeats_the_fact() {
    // An inverse row: 1 000 spent, bought at 99, sold at 100 short, 12 lost net.
    let sizing = Sizing::on_spend(99.0, 100.0, true, 1_000.0, -12.0).unwrap();
    let deal = Deal {
        is_short: true,
        sizing: Some(sizing),
        fact_pnl: -12.0,
        ..deal()
    };
    let money = closed_at(&deal, 99.0, 100.0).profit_money(&deal).unwrap();
    assert!((money + 12.0).abs() < 1e-9, "{money}");
    assert_eq!(Sizing::on_spend(99.0, 100.0, false, 0.0, 1.0), None);
    assert_eq!(Sizing::on_spend(0.0, 100.0, false, 1_000.0, 1.0), None);
}

#[test]
fn a_deal_without_sizing_keeps_the_move_on_its_spend() {
    let deal = deal();
    let money = closed_at(&deal, 99.0, 100.0).profit_money(&deal).unwrap();
    assert!((money - 1_000.0 / 99.0).abs() < 1e-9, "{money}");
    let spent_nothing = Deal {
        spent: 0.0,
        pnl_pct: true,
        ..deal
    };
    assert_eq!(
        closed_at(&spent_nothing, 99.0, 100.0).profit_metric(&spent_nothing),
        None
    );
}

#[test]
fn a_degenerate_price_is_no_trade_not_a_break_even_one() {
    assert_eq!(profit_pct(&deal(), 0.0, 100.0), None);
    assert_eq!(profit_pct(&deal(), 99.0, f64::NAN), None);
    assert_eq!(profit_pct(&deal(), -1.0, 100.0), None);
    assert!((profit_pct(&deal(), 100.0, 101.0).unwrap() - 1.0).abs() < 1e-9);
}

#[test]
fn a_fact_entry_uses_the_report_fill() {
    let ticks = tape(&[(9_000, 100.0), (10_000, 99.0), (11_000, 100.5)]);
    let out = simulate(
        &deal(),
        &ticks,
        &EntryParams::Fact,
        &ExitParams::default(),
        None,
    );
    assert_eq!(
        out.fill,
        Some(Fill {
            t_ms: 10_000,
            price: 99.0
        })
    );
    assert_eq!(out.exit.map(|e| e.kind), Some(ExitKind::Take));
}

#[test]
fn an_unfilled_variant_is_not_a_trade() {
    let ticks = tape(&[(0, 100.0), (1_000, 99.5)]);
    let out = simulate(
        &deal(),
        &ticks,
        &EntryParams::MoonShot(mshot()),
        &ExitParams::default(),
        None,
    );
    assert!(!out.is_trade());
    assert_eq!(out.profit_money(&deal()), None);
}

// ---- verify: reproducing the fact --------------------------------------------------------

/// Freeze the complete replay and verification outputs for one synthetic MoonShot trade.
#[test]
fn synthetic_replay_and_verify_golden_output() {
    let deal = Deal {
        core_name: "CORE_A".into(),
        coin: "AAA".into(),
        ..deal()
    };
    let ticks = tape(&[(0, 100.0), (10_000, 99.0), (20_000, 100.0)]);
    let entry = EntryParams::MoonShot(mshot());
    let exit = ExitParams::default();
    let replay = simulate(&deal, &ticks, &entry, &exit, None);
    let verdict = verify(&deal, &ticks, &entry, &exit, None, None);
    let serialized = serde_json::to_string(&(format!("{replay:?}"), format!("{verdict:?}")))
        .expect("serialize golden replay and verdict");
    assert_eq!(
        serialized,
        concat!(
            r#"["Outcome { fill: Some(Fill { t_ms: 10000, price: 99.0 }), exit: Some(Exit { t_ms: 20000, "#,
            r#"price: 99.99, kind: Take }), profit_pct: Some(0.9999999999999948) }","Verdict { entry: "#,
            r#"Some(true), entry_dev_pct: Some(0.0), exit: Some(true), exit_dev_pct: "#,
            r#"Some(-0.010000000000005116), fill: Some(Fill { t_ms: 10000, price: 99.0 }), exit_kind: "#,
            r#"Some(Take), line_points: None, entry_finding: Hit, exit_finding: Hit, fill_clock_ms: "#,
            r#"Some(0), rules: RuleFlags { stop: true, fast_stop: true, ladder: false, trailing: false, "#,
            r#"price_down: false, sell_level: false, pump_move: false, sell_delay: false, sell_at_last: "#,
            r#"false, sell_modifier: false, stop_modifier: false, delta_terms: false, corridor_terms: "#,
            r#"false, price_bug: false }, stop: StopFacts { trigger: None, moment_ms: None, quote: None, "#,
            r#"ticker_age_ms: None }, ticker_phase: None }"]"#,
        )
    );
}

#[test]
fn verify_marks_an_entry_inside_the_tolerance() {
    // Fact buy at 99.0; the model fills at 99.0 exactly → ✓, and the take at 99.99 → ✓ against
    // a fact sell of 100.0? No: 0.01 % off is inside 0.05 % → ✓.
    let ticks = tape(&[(0, 100.0), (10_000, 99.0), (20_000, 100.0)]);
    let v = verify(
        &deal(),
        &ticks,
        &EntryParams::MoonShot(mshot()),
        &ExitParams::default(),
        None,
        None,
    );
    assert_eq!(v.entry, Some(true));
    assert_eq!(v.exit, Some(true));
    assert!(v.exit_dev_pct.unwrap().abs() < 0.05);
}

#[test]
fn verify_marks_a_missed_entry_and_judges_the_exit_from_the_fact() {
    let ticks = tape(&[(0, 100.0), (10_000, 99.5), (20_000, 100.0)]);
    let v = verify(
        &deal(),
        &ticks,
        &EntryParams::MoonShot(mshot()),
        &ExitParams::default(),
        None,
        None,
    );
    assert_eq!(v.entry, Some(false));
    assert_eq!(v.fill, None);
    // The exit is judged from the factual entry, so a missed entry does not silence it: the
    // take off the fact's 99.0 is reached at t=20000.
    assert_eq!(v.exit, Some(true));

    // Fact entry, and no print reaches the take: the line still STOOD at 99.99 when the core
    // sold at 100.0 — which print would have filled it is the queue's business, not the
    // verdict's — so the exit is reproduced.
    let ticks = tape(&[
        (9_000, 100.0),
        (10_000, 99.0),
        (20_000, 99.5),
        (25_000, 99.5),
    ]);
    let v = verify(
        &deal(),
        &ticks,
        &EntryParams::Fact,
        &ExitParams::default(),
        None,
        None,
    );
    assert_eq!(v.entry, None);
    assert_eq!(v.exit, Some(true));
    assert_eq!(v.exit_kind, Some(ExitKind::Take));
    // A sell delay that outlives the trade leaves no line at the close: a miss.
    let late = ExitParams {
        sell_delay_ms: 30_000.0,
        ..ExitParams::default()
    };
    let v = verify(&deal(), &ticks, &EntryParams::Fact, &late, None, None);
    assert_eq!(v.exit, Some(false));
    assert_eq!(v.exit_kind, Some(ExitKind::OpenAtWindowEnd));
}

#[test]
fn verify_reports_the_deviation_of_an_entry_off_the_fact() {
    // The 1 % / 0.5 % corridor is 0.5 % wide: a fill 1.02 % off the fact is another order.
    let mut d = deal();
    d.buy_price = 98.0;
    let ticks = tape(&[(0, 100.0), (10_000, 99.0)]);
    let v = verify(
        &d,
        &ticks,
        &EntryParams::MoonShot(mshot()),
        &ExitParams::default(),
        None,
        None,
    );
    assert_eq!(v.entry, Some(false));
    let dev = v.entry_dev_pct.unwrap();
    assert!((dev - 99.0 / 98.0 * 100.0 + 100.0).abs() < 1e-6, "{dev}");
}

#[test]
fn verify_holds_the_entry_to_the_corridors_width() {
    // The same 0.5 %-wide corridor: a fill 0.3 % off the fact is the same order re-placed off
    // a neighbouring print, and passes; the floor is the 0.05 % step for a corridor narrower
    // than it.
    let mut d = deal();
    d.buy_price = 99.0 / 1.003;
    let ticks = tape(&[(0, 100.0), (10_000, 99.0), (20_000, 100.0)]);
    let v = verify(
        &d,
        &ticks,
        &EntryParams::MoonShot(mshot()),
        &ExitParams::default(),
        None,
        None,
    );
    assert_eq!(v.entry, Some(true), "{:?}", v.entry_dev_pct);
    assert!((verify::entry_tolerance_pct(&mshot(), &d) - 0.5).abs() < 1e-9);
    let narrow = MshotParams {
        price_pct: 1.0,
        price_min_pct: 0.99,
        ..mshot()
    };
    assert!((verify::entry_tolerance_pct(&narrow, &d) - 0.05).abs() < 1e-9);
    let v = verify(
        &d,
        &ticks,
        &EntryParams::MoonShot(narrow),
        &ExitParams::default(),
        None,
        None,
    );
    assert_eq!(v.entry, Some(false), "0.3 % off on a 0.01 % corridor");
}

#[test]
fn verify_leaves_a_take_unanswered_against_a_fact_another_rule_closed() {
    // The tape reaches the take, but the core closed by Auto Price Down: not the same rule,
    // so the exit neither hits nor misses.
    let mut d = deal();
    d.sell_reason = "Auto Price Down".into();
    let ticks = tape(&[(0, 100.0), (10_000, 99.0), (20_000, 100.0)]);
    let v = verify(
        &d,
        &ticks,
        &EntryParams::MoonShot(mshot()),
        &ExitParams::default(),
        None,
        None,
    );
    assert_eq!(v.exit_kind, Some(ExitKind::Take));
    assert_eq!(v.exit, None);
    assert_eq!(v.exit_dev_pct, None);
}

#[test]
fn verify_takes_a_limits_better_fill_and_ignores_the_archived_fill_point() {
    // Fact: buy 99.0, a 1 % take at 99.99 placed and never moved, sold at 100.2 — a gap fill
    // 0.21 % ABOVE the limit. The archive files the take and then the fill itself at the
    // close; the fill is not a move the model has to make.
    let mut d = deal();
    d.sell_price = 100.2;
    d.close_ms = 20_000;
    let ticks = tape(&[(0, 100.0), (10_000, 99.0), (20_000, 100.2)]);
    let archived = [
        (10_000, 99.99),
        (20_000, 99.99),
        (19_990, 100.2),
        (20_000, 100.2),
    ];
    let v = verify(
        &d,
        &ticks,
        &EntryParams::MoonShot(mshot()),
        &ExitParams::default(),
        None,
        Some(&archived),
    );
    assert_eq!(v.exit_kind, Some(ExitKind::Take));
    assert_eq!(v.exit, Some(true), "{v:?}");
    assert_eq!(v.line_points, Some((1, 1)), "the fill point is not a move");
    // The same better fill without the archive to say the line was the same line: not taken.
    let v = verify(
        &d,
        &ticks,
        &EntryParams::MoonShot(mshot()),
        &ExitParams::default(),
        None,
        None,
    );
    assert_eq!(
        v.exit,
        Some(false),
        "a better fill needs the archive behind it"
    );
    // A fact far beyond the level is another exit, not a better fill of this one — with the
    // archive corroborating the line, so it is the bound that refuses it.
    d.sell_price = 100.5;
    let ticks = tape(&[(0, 100.0), (10_000, 99.0), (20_000, 100.5)]);
    let archived = [
        (10_000, 99.99),
        (20_000, 99.99),
        (19_990, 100.5),
        (20_000, 100.5),
    ];
    let v = verify(
        &d,
        &ticks,
        &EntryParams::MoonShot(mshot()),
        &ExitParams::default(),
        None,
        Some(&archived),
    );
    assert_eq!(v.line_points, Some((1, 1)));
    assert_eq!(v.exit, Some(false), "0.51 % beyond the level, {v:?}");
    // Worse than the level is never a fill of it, archive or not — the sign, not the bound.
    d.sell_price = 99.9;
    let archived = [
        (10_000, 99.99),
        (20_000, 99.99),
        (19_990, 99.9),
        (20_000, 99.9),
    ];
    let v = verify(
        &d,
        &ticks,
        &EntryParams::MoonShot(mshot()),
        &ExitParams::default(),
        None,
        Some(&archived),
    );
    assert_eq!(v.line_points, Some((1, 1)));
    assert_eq!(v.exit, Some(false), "{v:?}");
}

/// A level placed THROUGH the market is taken at once by the book: the archive files the fill
/// a moment after the move, at the sale price and better than the level, and up to a second
/// before `closedatems` — the report books the close later. The fill is not a move, and the
/// improvement is the book's, not another exit's.
#[test]
fn verify_takes_a_level_placed_through_the_market() {
    let mut d = deal();
    d.sell_price = 100.5;
    d.close_ms = 10_500;
    let ticks = tape(&[(0, 100.0), (10_000, 99.0), (10_030, 100.5)]);
    // The take at 99.99 placed at the fill; the core's fill point 30 ms later at 100.5, 470 ms
    // before the close — past the latency window the close stamp alone allowed.
    let archived = [(10_000, 99.99), (10_030, 100.5)];
    let v = verify(
        &d,
        &ticks,
        &EntryParams::Fact,
        &ExitParams::default(),
        None,
        Some(&archived),
    );
    assert_eq!(v.line_points, Some((1, 1)), "the fill point is not a move");
    assert_eq!(v.exit, Some(true), "{v:?}");
    // Worse than the level it follows is never its fill: a move the model did not make.
    d.sell_price = 99.5;
    let archived = [(10_000, 99.99), (10_030, 99.5)];
    let v = verify(
        &d,
        &ticks,
        &EntryParams::Fact,
        &ExitParams::default(),
        None,
        Some(&archived),
    );
    assert_eq!(v.line_points, Some((1, 2)));
    assert_eq!(v.exit, Some(false), "{v:?}");
}

#[test]
fn share_counts_a_verdict_not_judged_against_the_share() {
    // verify.rs `share`: a deal not judged (None) is in the total and never a hit — dropping it
    // from the denominator would print 2/3 for a sample where only half the deals reproduced.
    assert_eq!(share([Some(true), None, Some(false), Some(true)]), (2, 4));
    assert_eq!(share([None, None]), (0, 2));
}

// ---- parameters out of a strategy ----------------------------------------------------------

fn values(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn mshot_params_read_the_strategy_then_the_schema_then_the_model_default() {
    let v = values(&[
        ("MShotPrice", "1.4"),
        ("MShotPriceMin", "1,1"),
        ("MShotUsePrice", "Trade"),
        ("MShotMinusSatoshi", "YES"),
        ("MShotAdd3hDelta", "0.0005"),
        ("MShotAddDistance", "50"),
    ]);
    let defaults: HashMap<String, f64> = [("mshotreplacedelay".to_string(), 0.3)].into();
    let p = mshot_params(
        &StrategyValues {
            values: &v,
            defaults: &defaults,
        },
        ModelSettings::default(),
    );
    assert!((p.price_pct - 1.4).abs() < 1e-9);
    assert!(
        (p.price_min_pct - 1.1).abs() < 1e-9,
        "a comma decimal parses"
    );
    assert!(p.minus_satoshi);
    assert!(
        (p.replace_delay_s - 0.3).abs() < 1e-9,
        "the schema default fills a missing key"
    );
    assert!(
        (p.raise_wait_s - 0.0).abs() < 1e-9,
        "the model default fills the rest"
    );
    assert!((p.modifiers.add_3h - 0.0005).abs() < 1e-12);
    assert!((p.modifiers.distance_pct - 50.0).abs() < 1e-9);
}

#[test]
fn exit_params_read_the_sell_fields() {
    let v = values(&[
        ("SellPrice", "0.8%"),
        ("MShotSellAtLastPrice", "NO"),
        ("MShotSellPriceAdjust", "1"),
    ]);
    let defaults = HashMap::new();
    let p = exit_params(
        &StrategyValues {
            values: &v,
            defaults: &defaults,
        },
        ModelSettings::default(),
    );
    assert!((p.sell_price_pct - 0.8).abs() < 1e-9);
    assert!(!p.sell_at_last_price);
    assert!((p.sell_price_adjust_pct - 1.0).abs() < 1e-9);
}

/// The stop's switch and trigger: `StopLoss` stays in the dump of a strategy whose stop is off,
/// and a dump without `FastStopLoss` is at the core's default — the book-watching stop.
#[test]
fn exit_params_read_the_stop_switch_and_trigger() {
    let defaults = HashMap::new();
    let read = |pairs: &[(&str, &str)]| {
        let v = values(pairs);
        exit_params(
            &StrategyValues {
                values: &v,
                defaults: &defaults,
            },
            ModelSettings::default(),
        )
    };
    let off = read(&[("UseStopLoss", "NO"), ("StopLoss", "-2")]);
    assert!(!off.use_stop_loss, "a switched-off stop arms nothing");
    let on = read(&[
        ("UseStopLoss", "YES"),
        ("StopLoss", "-2"),
        ("StopLossEMA", "3"),
    ]);
    assert_eq!(on.stop_loss_pct, -2.0);
    assert!(on.use_stop_loss);
    assert!(!on.fast_stop_loss, "absent is the core default, NO");
    assert_eq!(on.stop_loss_ema, 3.0);
    let unswitched = read(&[("StopLoss", "-2"), ("FastStopLoss", "YES")]);
    assert_eq!(unswitched.stop_loss_pct, -2.0, "no switch keeps the stop");
    assert!(unswitched.fast_stop_loss);
}

/// `StopLoss` is read as is with `UseStopLoss` off; only the switch says the stop is unarmed.
#[test]
fn exit_params_keeps_stop_loss_when_use_stop_loss_is_off() {
    let defaults = HashMap::new();
    let v = values(&[("UseStopLoss", "NO"), ("StopLoss", "-2")]);
    let p = exit_params(
        &StrategyValues {
            values: &v,
            defaults: &defaults,
        },
        ModelSettings::default(),
    );
    assert_eq!(p.stop_loss_pct, -2.0);
    assert!(!p.use_stop_loss);
}

#[test]
fn the_stated_stop_level_is_read_only_when_it_is_a_usable_price() {
    use super::verify::stated_stop_level;
    let reason = "StopLoss AutoActivated on price drop: BID = 0.025326 ASK: 0.025999 \
                  (strategy <HookTestN1>); StopLoss fixed: 0.025334 Allow";
    assert_eq!(stated_stop_level(reason), Some(0.025334));
    // A zero, or a level printed too coarsely for its price.
    assert_eq!(
        stated_stop_level("StopLoss fixed: 0.00000 AllowedDrop"),
        None
    );
    assert_eq!(
        stated_stop_level("StopLoss fixed: 0.00012 AllowedDrop"),
        None
    );
    // Cut off by the column's length — live reasons end on `0.` — the digits are incomplete.
    assert_eq!(stated_stop_level("StopLoss fixed: 0."), None);
    assert_eq!(stated_stop_level("StopLoss fixed: 0.0253"), None);
    assert_eq!(stated_stop_level("StopLoss Market Sell"), None);
}

#[test]
fn the_descriptor_keys_every_field_the_builders_read_and_splits_the_groups() {
    let keys = param_keys();
    for key in [
        "MShotPrice",
        "MShotPriceMin",
        "MShotUsePrice",
        "MShotRaiseWait",
        "MShotReplaceDelay",
        "MShotMinusSatoshi",
        "MShotAddHourlyDelta",
        "MShotAddPriceBug",
        "MShotAddDistance",
        "SellPrice",
        "MShotSellAtLastPrice",
        "MShotSellPriceAdjust",
        "SellDelay",
        // Read by the builders, not shown in the grid — and just as fatal when unfetched: an
        // absent key reads as the model's fallback, silently.
        "HookSellLevel",
        "HookSellFixed",
        "SellModifier",
        "MaxModifier",
        "Add5minDelta",
        "AddHourlyDelta",
        "AddBTC1mDelta",
    ] {
        assert!(
            keys.iter().any(|k| k == key),
            "{key} missing from the keys the models read"
        );
    }
    // The allowlist above cannot see a field that is missing from BOTH lists, which is exactly
    // how `SellShotPriceDown`/`SellShotPriceDownDelay` ran on their fallback from the day the
    // axis was written. So the builders' own source is the authority: every strategy field
    // `mshot_params`/`exit_params` reads must be a key the load asks the database for.
    let source = include_str!("params.rs");
    for call in [".num(\"", ".bool(\"", ".text(\""] {
        let mut rest = source;
        while let Some(at) = rest.find(call) {
            rest = &rest[at + call.len()..];
            let key = &rest[..rest.find('"').expect("a closing quote")];
            assert!(
                keys.iter().any(|k| k == key),
                "{key} is read by a builder but never fetched: add it to TICK_PARAMS or to                  MODEL_ONLY_KEYS, or it silently reads as the model's fallback"
            );
        }
    }
    assert!(params_for(ParamGroup::Entry, "Spread").next().is_none());
    assert!(params_for(ParamGroup::Entry, "MoonShot").count() > 10);
    let exit_any: Vec<_> = params_for(ParamGroup::Exit, "PumpsDetection")
        .map(|p| p.key)
        .collect();
    assert!(exit_any.starts_with(&["SellPrice", "SellDelay", "PriceDownTimer"]));
    // A Spread's take is the spread it detected, not `SellPrice` (`exit::sell_order::take_is_recorded`).
    let spread: Vec<_> = params_for(ParamGroup::Exit, "Spread")
        .map(|p| p.key)
        .collect();
    assert!(spread.starts_with(&["SellDelay", "PriceDownTimer"]));
    assert!(
        !exit_any.contains(&"MShotSellAtLastPrice"),
        "a MoonShot-only field"
    );
    assert!(exit_any.contains(&"StopLoss"));
    // SellShot and SellSpread are not modelled: no knob of theirs (`ParamSection::modelled`).
    assert!(
        TICK_PARAMS
            .iter()
            .all(|p| p.section.modelled() && !p.key.starts_with("SellShot")),
        "a knob of an unmodelled section"
    );
    assert!(entry_model_for("MoonShot") && !entry_model_for("Spread"));
}

// ---- the price step off the tape -----------------------------------------------------------

#[test]
fn infer_tick_reads_the_grid_and_snaps_float_noise() {
    let ticks = tape(&[(0, 1.2345), (1, 1.2346), (2, 1.2349), (3, 1.2346)]);
    let step = infer_tick(&ticks).expect("a step");
    assert!((step - 0.0001).abs() < 1e-12, "{step}");
    assert_eq!(infer_tick(&tape(&[(0, 1.0), (1, 1.0)])), None);
    assert_eq!(infer_tick(&[]), None);
}

// ---- MoonHook: the take is a share of the detect depth, not `SellPrice` -------------------

/// A hook deal: 4 % detect depth, bought at 100, the core's own take stated at 2 %.
fn hook_deal() -> Deal {
    Deal {
        kind: KIND_MOONHOOK.into(),
        buy_price: 100.0,
        hook_depth_pct: Some(4.0),
        hook_stated_take_pct: Some(2.0),
        step_lag_ms: 0.0,
        round_trip_ms: None,
        leverage: None,
        stop_anchor: None,
        delta_track: None,
        quotes: None,
        bars: None,
        own_entry: None,
        buy_set_ms: None,
        corridor: None,
        entry_placed: None,
        ..deal()
    }
}

/// A fixed `HookSellLevel` = 50 of a 4 % depth is a 2 % take; `SellPrice` is ignored.
#[test]
fn a_hook_takes_a_share_of_its_detect_depth() {
    let params = ExitParams {
        sell_price_pct: 1.0,
        hook_sell_level_pct: 50.0,
        hook_sell_fixed: true,
        ..ExitParams::default()
    };
    let fill = Fill {
        t_ms: 10_000,
        price: 100.0,
    };
    let take = ExitModel::new(&params).take_level(&hook_deal(), &[], fill);
    assert!((take - 102.0).abs() < 1e-9, "{take}");
    // The level scales with the parameter — that is what makes it searchable.
    let doubled = ExitParams {
        hook_sell_level_pct: 100.0,
        ..params.clone()
    };
    let take = ExitModel::new(&doubled).take_level(&hook_deal(), &[], fill);
    assert!((take - 104.0).abs() < 1e-9, "{take}");
}

/// With `HookSellFixed` on, a take-closed hook sold at `HookSellLevel · depth / 100` per cent off
/// the buy is judged and reproduced, and one sold a per cent past it is judged and missed —
/// never left unjudged as a take the model does not know.
#[test]
fn a_fixed_hook_take_is_judged() {
    let params = ExitParams {
        hook_sell_level_pct: 50.0,
        hook_sell_fixed: true,
        ..ExitParams::default()
    };
    let ticks = tape(&[
        (9_000, 100.0),
        (10_000, 100.0),
        (20_000, 102.0),
        (25_000, 103.0),
    ]);
    let on_level = Deal {
        sell_price: 102.0,
        ..hook_deal()
    };
    let v = verify(&on_level, &ticks, &EntryParams::Fact, &params, None, None);
    assert_eq!(v.exit, Some(true), "{:?}", v.exit_finding);
    let off_level = Deal {
        sell_price: 103.0,
        close_ms: 25_000,
        ..hook_deal()
    };
    let v = verify(&off_level, &ticks, &EntryParams::Fact, &params, None, None);
    assert_eq!(v.exit, Some(false), "{:?}", v.exit_finding);
}

/// A short hook sells below the entry, by the same share divided off the fill — every per cent of
/// a short off the buy divides (`exit::level_off_buy`).
#[test]
fn a_short_hook_takes_below_the_entry() {
    let params = ExitParams {
        hook_sell_level_pct: 50.0,
        hook_sell_fixed: true,
        ..ExitParams::default()
    };
    let d = Deal {
        is_short: true,
        ..hook_deal()
    };
    let fill = Fill {
        t_ms: 10_000,
        price: 100.0,
    };
    let take = ExitModel::new(&params).take_level(&d, &[], fill);
    assert!((take - 100.0 / 1.02).abs() < 1e-9, "{take}");
}

/// Without a depth (or without a level) the rule cannot be computed — the model still needs a
/// line to walk, so it falls back, but it must SAY that it does not know.
#[test]
fn a_hook_without_its_depth_is_not_a_known_take() {
    let params = ExitParams {
        hook_sell_level_pct: 50.0,
        ..ExitParams::default()
    };
    let model = ExitModel::new(&params);
    assert!(
        model.take_known(&hook_deal()),
        "the core's stated take makes a non-fixed take known"
    );
    assert!(
        !model.take_known(&Deal {
            hook_stated_take_pct: None,
            ..hook_deal()
        }),
        "a non-fixed take without the core's stated take has no depth to scale"
    );
    let no_depth = Deal {
        hook_depth_pct: None,
        drops_detect: None,
        ..hook_deal()
    };
    assert!(!model.take_known(&no_depth));
    let no_level = ExitParams {
        hook_sell_level_pct: 0.0,
        ..params.clone()
    };
    assert!(!ExitModel::new(&no_level).take_known(&hook_deal()));
    // Fixed takes require only the depth and level.
    let fixed = ExitParams {
        hook_sell_fixed: true,
        ..params.clone()
    };
    assert!(ExitModel::new(&fixed).take_known(&hook_deal()));
    // The kinds that take by `SellPrice` have it — with or without an archive.
    assert!(model.take_known(&deal()), "MoonShot");
    for kind in ["PumpsDetection", "Combo"] {
        let d = Deal {
            kind: kind.into(),
            ..deal()
        };
        assert!(model.take_known(&d), "{kind} takes by SellPrice");
    }
    // A variant runs the hook's FORMULA: the level the core recorded is the fact's answer, and
    // a variant of a hook whose depth is unknown has nowhere to put its take.
    assert!(!model.take_known(&Deal {
        archived_take: Some(101.0),
        fact_modifier: None,
        ..no_depth
    }));
}

/// The take of a Spread is the spread it detected, a level the core recorded, not a rule: the
/// record or nothing, for the fact and for every variant — and never `SellPrice`.
#[test]
fn a_spread_takes_the_level_its_core_recorded() {
    let spread = Deal {
        kind: "Spread".into(),
        archived_take: Some(102.3),
        fact_modifier: None,
        ..deal()
    };
    let far = ExitParams {
        sell_price_pct: 5.0,
        ..ExitParams::default()
    };
    let model = ExitModel::new(&far);
    let fill = Fill {
        t_ms: 10_000,
        price: 100.0,
    };
    assert!(model.take_known(&spread));
    assert!((model.take_level(&spread, &[], fill) - 102.3).abs() < 1e-9);
    let unrecorded = Deal {
        archived_take: None,
        fact_modifier: None,
        ..spread
    };
    assert!(!model.take_known(&unrecorded));
}

/// A MoonShot lifted to the pre-spike ask places its take off the ask the core's record gives
/// back; a variant with nothing but the tape's print would place it lower, and on a stopped
/// trade sell there before the stop (30 of 88 live, 2026-09-23).
#[test]
fn a_moonshot_lifted_to_the_ask_needs_the_recorded_ask() {
    let lifted = ExitParams {
        sell_at_last_price: true,
        sell_price_adjust_pct: 0.1,
        ..ExitParams::default()
    };
    let model = ExitModel::new(&lifted);
    assert!(!model.take_known(&deal()));
    assert!(model.take_known(&Deal {
        pre_spike_ask: Some(103.0),
        ..deal()
    }));
    // Without the lift the take is `SellPrice`, known either way.
    assert!(ExitModel::new(&ExitParams::default()).take_known(&deal()));
}

/// The sum's sign does not reach the sell — the core takes its magnitude — and a negative
/// COEFFICIENT moves the sell after the `SellPrice` floor, so it can take it under that floor
/// (the core developer via LinKvo, 2026-09-24).
#[test]
fn a_negative_coefficient_takes_the_sell_under_its_floor() {
    let mods = Modifiers {
        add_1h: 1.0,
        ..Modifiers::default()
    };
    let params = ExitParams {
        sell_price_pct: 1.0,
        sell_modifier: -0.5,
        sell_mods: mods,
        ..ExitParams::default()
    };
    let deal_at = |d1h: f64| Deal {
        deltas: Deltas {
            d1h,
            ..Deltas::default()
        },
        ..deal()
    };
    let fill = Fill {
        t_ms: 10_000,
        price: 100.0,
    };
    // Σ = |±1| = 1, times −0.5 = −0.5 % off the placed 101: 100.495, under the floor of 101 and
    // still over the buy.
    for d1h in [1.0, -1.0] {
        let take = ExitModel::new(&params).take_level(&deal_at(d1h), &[], fill);
        assert!((take - 100.495).abs() < 1e-9, "Σ {d1h}: {take}");
    }
}

/// The grid must not offer a knob that moves nothing: `SellPrice` is not a MoonHook's take.
#[test]
fn the_grid_hides_sell_price_from_a_hook_and_offers_its_own_level() {
    let hook: Vec<&str> = params_for(ParamGroup::Exit, KIND_MOONHOOK)
        .map(|p| p.key)
        .collect();
    assert!(!hook.contains(&"SellPrice"), "the hook has no such field");
    assert!(hook.contains(&"HookSellLevel"));
    assert!(
        !hook.contains(&"HookSellFixed"),
        "read, but it moves no take — so not a knob"
    );
    let pump: Vec<&str> = params_for(ParamGroup::Exit, "PumpsDetection")
        .map(|p| p.key)
        .collect();
    assert!(pump.contains(&"SellPrice"));
    assert!(!pump.contains(&"HookSellLevel"), "a hook-only field");
    // Nor is `SellPrice` a Spread's take: the core places it on the spread it detected.
    let spread: Vec<&str> = params_for(ParamGroup::Exit, "Spread")
        .map(|p| p.key)
        .collect();
    assert!(!spread.contains(&"SellPrice"));
}

/// The verdict on a take it cannot place is nothing, not a miss — the whole point of the
/// exercise: data we hold must not be filed as "the model was wrong".
#[test]
fn an_unknown_take_leaves_the_exit_unanswered() {
    let ticks = tape(&[(10_000, 100.0), (15_000, 101.0), (20_000, 102.0)]);
    let params = ExitParams {
        hook_sell_level_pct: 50.0,
        take_from_archive: true,
        ..ExitParams::default()
    };
    let known = verify(
        &hook_deal(),
        &ticks,
        &EntryParams::Fact,
        &params,
        None,
        None,
    );
    assert!(
        known.exit.is_some(),
        "a depth is a level the model can place"
    );
    let blind = Deal {
        hook_depth_pct: None,
        drops_detect: None,
        ..hook_deal()
    };
    let v = verify(&blind, &ticks, &EntryParams::Fact, &params, None, None);
    assert_eq!(v.exit, None, "no level, no verdict");
    assert_eq!(v.exit_dev_pct, None);
    // A stopped trade is no exception: its stop may fire right, but a variant of it walks a line
    // off a take it cannot place, and on live trades sold there before the stop (2026-09-23,
    // 30 of 88 stopped MoonShot trades) — not a trade the search can run.
    let stopped = Deal {
        sell_reason: "StopLoss Market Sell".into(),
        sell_price: 97.0,
        ..blind.clone()
    };
    let stop_params = ExitParams {
        stop_loss_pct: -2.0,
        ..params.clone()
    };
    let down = tape(&[(10_000, 100.0), (15_000, 97.9), (20_000, 97.0)]);
    let v = verify(
        &stopped,
        &down,
        &EntryParams::Fact,
        &stop_params,
        None,
        None,
    );
    assert_eq!(
        v.exit, None,
        "a stop on an unknown take is still an unknown take"
    );
    // With the depth the take is placeable and the stop is judged as a stop.
    let v = verify(
        &Deal {
            hook_depth_pct: hook_deal().hook_depth_pct,
            ..stopped
        },
        &down,
        &EntryParams::Fact,
        &stop_params,
        None,
        None,
    );
    assert!(v.exit.is_some(), "{v:?}");
}

// ---- the stop and its modifier -------------------------------------------------------------

/// The core's FAQ spells the stop's adjustment as `StopLoss adjusted [-1.00% - (10.00*0.98=9.75%)
/// => -10.75%]`: the configured stop, deepened by `StopLossModifier · Σ`.
#[test]
fn the_stop_modifier_deepens_the_stop_by_the_summed_deltas() {
    let mods = Modifiers {
        add_1h: 1.0,
        ..Modifiers::default()
    };
    let params = ExitParams {
        stop_loss_pct: -2.0,
        stop_loss_modifier: 0.2,
        sell_mods: mods,
        ..ExitParams::default()
    };
    let d = Deal {
        deltas: Deltas {
            d1h: 1.86,
            ..Deltas::default()
        },
        ..deal()
    };
    let pct = moon_core_stop_pct(&params, &d, d.buy_ms);
    assert!((pct - -2.372).abs() < 1e-9, "{pct}");
    // No coefficient, no movement; `StopLoss` 0 is a stop at the buy, moved like any other.
    let off = ExitParams {
        stop_loss_modifier: 0.0,
        ..params.clone()
    };
    assert_eq!(moon_core_stop_pct(&off, &d, d.buy_ms), -2.0);
    let no_stop = ExitParams {
        stop_loss_pct: 0.0,
        ..params.clone()
    };
    assert!((moon_core_stop_pct(&no_stop, &d, d.buy_ms) - -0.372).abs() < 1e-9);
    // `MaxModifier` caps the sum before the coefficient, as it does for the sell.
    let capped = ExitParams {
        max_modifier: 1.0,
        ..params
    };
    assert!((moon_core_stop_pct(&capped, &d, d.buy_ms) - -2.2).abs() < 1e-9);
}

/// The adjustment may pull the stop toward the entry — live strategies carry a negative
/// `StopLossModifier` — and one that pulls it THROUGH the entry gives a positive stop, kept as
/// is (matches the core's rule).
#[test]
fn an_adjustment_through_the_entry_keeps_a_positive_stop() {
    let mods = Modifiers {
        add_1h: 1.0,
        ..Modifiers::default()
    };
    let base = ExitParams {
        stop_loss_pct: -2.0,
        stop_loss_modifier: -0.3,
        sell_mods: mods,
        ..ExitParams::default()
    };
    let far = Deal {
        deltas: Deltas {
            d1h: 70.0,
            ..Deltas::default()
        },
        ..deal()
    };
    // −2 − 70·(−0.3) = +19: a stop nineteen per cent in profit.
    assert!((moon_core_stop_pct(&base, &far, far.buy_ms) - 19.0).abs() < 1e-9);
    // A falling coin does not: the sum is a magnitude, so a positive coefficient deepens the
    // stop whichever way the deltas went — −2 − |−70|·0.3 = −23.
    let other = ExitParams {
        stop_loss_modifier: 0.3,
        ..base.clone()
    };
    let down = Deal {
        deltas: Deltas {
            d1h: -70.0,
            ..Deltas::default()
        },
        ..deal()
    };
    assert!((moon_core_stop_pct(&other, &down, down.buy_ms) - -23.0).abs() < 1e-9);
    // A modifier that only moves the stop within its own side is applied as it is.
    let mild = Deal {
        deltas: Deltas {
            d1h: 2.0,
            ..Deltas::default()
        },
        ..deal()
    };
    assert!((moon_core_stop_pct(&base, &mild, mild.buy_ms) - -1.4).abs() < 1e-9);
    // A stop the strategy itself put on the profit side stays where it put it — that is its own
    // setting, not something the adjustment did.
    let positive = ExitParams {
        stop_loss_pct: 1.0,
        stop_loss_modifier: 0.3,
        ..base.clone()
    };
    let up = Deal {
        deltas: Deltas {
            d1h: 2.0,
            ..Deltas::default()
        },
        ..deal()
    };
    assert!((moon_core_stop_pct(&positive, &up, up.buy_ms) - 0.4).abs() < 1e-9);
}

/// An adjustment that exactly cancels the stop leaves a stop at the buy price, armed by
/// `UseStopLoss` (matches the core's rule): the first print under the entry fires it.
#[test]
fn a_cancelled_stop_is_a_stop_at_the_entry() {
    let mods = Modifiers {
        add_1h: 1.0,
        ..Modifiers::default()
    };
    let params = ExitParams {
        stop_loss_pct: -2.0,
        stop_loss_modifier: -0.2,
        sell_price_pct: 5.0,
        sell_mods: mods,
        ..ExitParams::default()
    };
    // Σ = 10, so −2 − (10·(−0.2)) = 0 exactly without the clamp.
    let d = Deal {
        deltas: Deltas {
            d1h: 10.0,
            ..Deltas::default()
        },
        ..deal()
    };
    // The adjustment cancels the distance exactly: the stop stands at the entry.
    assert!(moon_core_stop_pct(&params, &d, d.buy_ms).abs() < 1e-9);
    let walk = ExitModel::new(&params).walk(
        &d,
        // A real move down past the entry trips the stop standing on it.
        &tape(&[(10_000, 100.0), (11_000, 99.99), (12_000, 100.02)]),
        Fill {
            t_ms: 10_000,
            price: 100.0,
        },
    );
    assert_eq!(walk.exit.kind, ExitKind::Stop, "{:?}", walk.exit);
}

/// A short's stop sits ABOVE the entry, the adjusted distance included (`exit::level_off_buy`
/// divides the fill by it).
#[test]
fn a_short_stop_sits_above_with_the_modifier() {
    let mods = Modifiers {
        add_1h: 1.0,
        ..Modifiers::default()
    };
    let params = ExitParams {
        stop_loss_pct: -2.0,
        stop_loss_modifier: 0.2,
        sell_mods: mods,
        ..ExitParams::default()
    };
    let d = Deal {
        deltas: Deltas {
            d1h: 5.0,
            ..Deltas::default()
        },
        ..short_deal()
    };
    // −2 − 0.2·5 = −3 per cent, and a short's stop is the fill over 0.97: 103.09, ABOVE it.
    let walk = ExitModel::new(&params).walk(
        &d,
        &tape(&[(10_000, 100.0), (15_000, 103.5)]),
        Fill {
            t_ms: 10_000,
            price: 100.0,
        },
    );
    assert_eq!(walk.exit.kind, ExitKind::Stop, "the price crossed 103.09");
    assert!((walk.exit.price - 103.5).abs() < 1e-9, "{:?}", walk.exit);
}

// ---- the sell-side delta modifiers ---------------------------------------------------------

/// FAQ: a summed delta of 5 % with `SellModifier = 0.2` places the sell 1 % higher.
#[test]
fn sell_modifiers_lift_the_take_by_the_faq_example() {
    let mods = Modifiers {
        add_1h: 1.0,
        ..Modifiers::default()
    };
    let params = ExitParams {
        sell_price_pct: 1.0,
        sell_modifier: 0.2,
        sell_mods: mods,
        ..ExitParams::default()
    };
    let d = Deal {
        deltas: Deltas {
            d1h: 5.0,
            ..Deltas::default()
        },
        ..deal()
    };
    let fill = Fill {
        t_ms: 10_000,
        price: 100.0,
    };
    // The 101 of SellPrice, then 5 % * 0.2 = 1 % higher.
    let take = ExitModel::new(&params).take_level(&d, &[], fill);
    assert!((take - 102.01).abs() < 1e-9, "{take}");
    // `MaxModifier` caps the SUM before the coefficient: min(2, 5) * 0.2 = 0.4.
    let capped = ExitParams {
        max_modifier: 2.0,
        ..params.clone()
    };
    let take = ExitModel::new(&capped).take_level(&d, &[], fill);
    assert!((take - 101.404).abs() < 1e-9, "{take}");
    // No coefficient, no movement — whatever the deltas.
    let off = ExitParams {
        sell_modifier: 0.0,
        ..params
    };
    let take = ExitModel::new(&off).take_level(&d, &[], fill);
    assert!((take - 101.0).abs() < 1e-9, "{take}");
}

/// Every knob's fallback section is the one `assets/param_deps.toml` files it under — the
/// repository's copy of the schema's sections. A knob tagged elsewhere would be drawn in the
/// wrong section of the grid whenever no core with a schema is connected.
#[test]
fn knob_sections_match_the_schema_copy() {
    use super::params::ParamSection;
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/param_deps.toml");
    let text = std::fs::read_to_string(&path).expect("param_deps.toml");
    let mut section = String::new();
    let mut filed: HashMap<String, String> = HashMap::new();
    for line in text.lines() {
        if let Some(title) = line
            .strip_prefix("# === ")
            .and_then(|l| l.strip_suffix(" ==="))
        {
            section = title.to_string();
        } else if let Some((key, _)) = line.strip_prefix('"').and_then(|r| r.split_once('"')) {
            filed.insert(key.to_string(), section.clone());
        }
    }
    // Knobs the copy does not list at all: read off MoonBot.exe after the copy was made (the
    // spec's §11, 20.09), so its section there is unconfirmed. A new absence fails below.
    const NOT_IN_COPY: &[&str] = &["MShotAdd24hDelta"];
    for p in TICK_PARAMS {
        if super::params::formula_slot(p.key).is_some() {
            assert_eq!(p.section, ParamSection::SellOrder);
            assert!(!filed.contains_key(p.key), "{} is virtual", p.key);
            continue;
        }
        if NOT_IN_COPY.contains(&p.key) {
            assert!(!filed.contains_key(p.key), "{} is in the copy now", p.key);
            continue;
        }
        assert_eq!(
            filed.get(p.key).map(String::as_str),
            Some(p.section.schema_title()),
            "{} is tagged {:?}",
            p.key,
            p.section
        );
    }
    // Every section the grid draws is one the schema copy has.
    for s in ParamSection::GRID_ORDER {
        assert!(
            filed.values().any(|t| t == s.schema_title()),
            "{s:?} has no section in param_deps.toml"
        );
    }
}

// ---- MoonStrike: the take is a share of the strike's span off its detect price -------------

/// A strike deal: detect at 100 with a 4 % depth, bought at 100.
fn strike_deal(is_short: bool) -> Deal {
    Deal {
        kind: KIND_MOONSTRIKE.into(),
        buy_price: 100.0,
        is_short,
        strike_detect: Some(StrikeDetect {
            depth_pct: 4.0,
            trade_price: 100.0,
        }),
        ..hook_deal()
    }
}

fn strike_fill(price: f64) -> Fill {
    Fill {
        t_ms: 10_000,
        price,
    }
}

/// Accepting only the archived line would admit strikes whose variant formula cannot replay it.
#[test]
fn archived_strike_take_must_match_the_variant_formula() {
    let p = ExitParams {
        strike_sell_level_pct: 50.0,
        price_down_timer_s: 1.0,
        price_down_delay_s: 30.0,
        price_down_pct: 0.5,
        price_down_relative: false,
        model: ModelSettings {
            latency_ms: 0.0,
            ..ModelSettings::default()
        },
        use_stop_loss: false,
        ..ExitParams::default()
    };
    // The span formula gives 102; the archive is either exact or 1% above it.
    for (take, expected) in [(102.0, Some(true)), (103.02, None)] {
        let d = Deal {
            coin: "XALPHA".into(),
            core_name: "CORE_A".into(),
            archived_take: Some(take),
            sell_price: take - 0.5,
            sell_reason: "Auto Price Down".into(),
            ..strike_deal(false)
        };
        let ticks = tape(&[(10_000, 100.0), (11_001, 100.0), (20_000, take - 0.5)]);
        let line = [(10_000, take), (11_000, take - 0.5)];
        let v = verify(&d, &ticks, &EntryParams::Fact, &p, None, Some(&line));
        assert_eq!(
            v.exit, expected,
            "archived take {take}: {:?}",
            v.exit_finding
        );
        if expected.is_none() {
            assert_eq!(
                v.exit_finding,
                verify::ExitFinding::Unjudged(verify::Unjudged::TakeUnknown)
            );
            assert!(!record::fit_for_search(&v));
        } else {
            assert!(record::fit_for_search(&v));
        }
    }
}

/// Omitting the short strike check would admit an archived take its variants cannot reproduce.
#[test]
fn archived_short_strike_take_must_match_the_variant_formula() {
    let p = ExitParams {
        strike_sell_level_pct: 50.0,
        model: ModelSettings {
            latency_ms: 0.0,
            ..ModelSettings::default()
        },
        ..ExitParams::default()
    };
    // Half the span from 100 to 96 gives 98 for a short; 97.02 is 1% below it.
    for (take, expected) in [(98.0, Some(true)), (97.02, None)] {
        let d = Deal {
            archived_take: Some(take),
            sell_price: take,
            sell_reason: "Sell Price".into(),
            ..strike_deal(true)
        };
        let ticks = tape(&[(10_000, 100.0), (20_000, take)]);
        let line = [(10_000, take)];
        let v = verify(&d, &ticks, &EntryParams::Fact, &p, None, Some(&line));
        assert_eq!(
            v.exit, expected,
            "archived take {take}: {:?}",
            v.exit_finding
        );
        if expected.is_none() {
            assert_eq!(
                v.exit_finding,
                verify::ExitFinding::Unjudged(verify::Unjudged::TakeUnknown)
            );
            assert!(!record::fit_for_search(&v));
        } else {
            assert!(record::fit_for_search(&v));
        }
    }
}

/// Omitting the hook formula check would admit an archived take its variants cannot rebuild.
#[test]
fn archived_hook_take_must_match_the_variant_formula() {
    let p = ExitParams {
        hook_sell_level_pct: 50.0,
        price_down_timer_s: 1.0,
        price_down_delay_s: 30.0,
        price_down_pct: 0.5,
        price_down_relative: false,
        model: ModelSettings {
            latency_ms: 0.0,
            ..ModelSettings::default()
        },
        ..ExitParams::default()
    };
    // Half the 4% detect depth gives 102, not the archived 103.02.
    let d = Deal {
        archived_take: Some(103.02),
        sell_price: 102.52,
        sell_reason: "Auto Price Down".into(),
        ..hook_deal()
    };
    let ticks = tape(&[(10_000, 100.0), (11_001, 100.0), (20_000, 102.52)]);
    let line = [(10_000, 103.02), (11_000, 102.52)];
    let v = verify(&d, &ticks, &EntryParams::Fact, &p, None, Some(&line));
    assert_eq!(v.exit, None, "{:?}", v.exit_finding);
    assert_eq!(
        v.exit_finding,
        verify::ExitFinding::Unjudged(verify::Unjudged::TakeUnknown)
    );
    assert!(!record::fit_for_search(&v));
}

/// Applying the archive consistency check to MoonShot would discard its independent take model.
#[test]
fn archived_moonshot_take_does_not_override_its_own_model() {
    let p = ExitParams {
        sell_price_pct: 2.0,
        model: ModelSettings {
            latency_ms: 0.0,
            ..ModelSettings::default()
        },
        ..ExitParams::default()
    };
    let d = Deal {
        buy_price: 100.0,
        archived_take: Some(103.02),
        sell_price: 102.0,
        sell_reason: "Sell Price".into(),
        ..deal()
    };
    let ticks = tape(&[(10_000, 100.0), (20_000, 102.0)]);
    let v = verify(&d, &ticks, &EntryParams::Fact, &p, None, None);
    assert_eq!(v.exit, Some(true), "{:?}", v.exit_finding);
}

/// Requiring a formula for Spread would discard the recorded level that defines its take.
#[test]
fn archived_spread_take_remains_the_recorded_level() {
    let p = ExitParams {
        sell_price_pct: 2.0,
        model: ModelSettings {
            latency_ms: 0.0,
            ..ModelSettings::default()
        },
        ..ExitParams::default()
    };
    let d = Deal {
        kind: "Spread".into(),
        archived_take: Some(103.02),
        sell_price: 103.02,
        sell_reason: "Sell Price".into(),
        ..deal()
    };
    let ticks = tape(&[(10_000, 100.0), (20_000, 103.02)]);
    let v = verify(&d, &ticks, &EntryParams::Fact, &p, None, None);
    assert_eq!(v.exit, Some(true), "{:?}", v.exit_finding);
}

/// Rejecting price-grid rounding would remove reproducible low-priced strikes from the sample.
#[test]
fn archived_strike_take_allows_half_a_price_step() {
    let p = ExitParams {
        strike_sell_level_pct: 50.0,
        model: ModelSettings {
            latency_ms: 0.0,
            ..ModelSettings::default()
        },
        use_stop_loss: false,
        ..ExitParams::default()
    };
    let d = Deal {
        core_name: "CORE_A".into(),
        coin: "XALPHA".into(),
        buy_price: 0.01,
        sell_price: 0.01,
        archived_take: Some(0.01),
        tick: Some(0.001),
        strike_detect: Some(strike::StrikeDetect {
            trade_price: 0.01,
            depth_pct: 4.0,
        }),
        ..strike_deal(false)
    };
    let ticks = tape(&[(10_000, 0.01), (20_000, 0.01)]);
    let v = verify(
        &d,
        &ticks,
        &EntryParams::Fact,
        &p,
        None,
        Some(&[(10_000, 0.01)]),
    );
    assert_eq!(v.exit, Some(true), "rounded strike: {:?}", v.exit_finding);
}

#[test]
fn strike_take_level_long_end_to_end() {
    let p = ExitParams {
        sell_price_pct: 1.0,
        strike_sell_level_pct: 50.0,
        strike_sell_adjust: true,
        strike_buy_level_pct: Some(0.0),
        strike_buy_relative: true,
        ..ExitParams::default()
    };
    // top 104, low the fill 99: half way 101.5 — `SellPrice` not consulted.
    let take = ExitModel::new(&p).take_level(&strike_deal(false), &[], strike_fill(99.0));
    assert!((take - 101.5).abs() < 1e-9, "{take}");
}

#[test]
fn strike_take_level_short_end_to_end() {
    let p = ExitParams {
        strike_sell_level_pct: 50.0,
        strike_sell_adjust: true,
        strike_buy_level_pct: Some(0.0),
        strike_buy_relative: true,
        ..ExitParams::default()
    };
    // top 96, low the detect 100 (fill 99.5 is shallower): half way 98.
    let take = ExitModel::new(&p).take_level(&strike_deal(true), &[], strike_fill(99.5));
    assert!((take - 98.0).abs() < 1e-9, "{take}");
}

#[test]
fn strike_take_level_applies_sell_modifier_after() {
    let p = ExitParams {
        strike_sell_level_pct: 50.0,
        strike_sell_adjust: true,
        strike_buy_level_pct: Some(0.0),
        strike_buy_relative: true,
        sell_modifier: 1.0,
        sell_mods: Modifiers {
            add_1h: 1.0,
            ..Modifiers::default()
        },
        ..ExitParams::default()
    };
    let d = Deal {
        deltas: Deltas {
            d1h: 2.0,
            ..Deltas::default()
        },
        ..strike_deal(false)
    };
    // 102 from the span, then +2 % of its own price.
    let take = ExitModel::new(&p).take_level(&d, &[], strike_fill(100.0));
    assert!((take - 102.0 * 1.02).abs() < 1e-9, "{take}");
}

#[test]
fn strike_take_unknown_without_level() {
    let p = ExitParams::default();
    assert!(!ExitModel::new(&p).take_known(&strike_deal(false)));
    let known = ExitParams {
        strike_sell_level_pct: 50.0,
        ..p
    };
    assert!(ExitModel::new(&known).take_known(&strike_deal(false)));
}

#[test]
fn strike_take_unknown_without_detect() {
    let p = ExitParams {
        strike_sell_level_pct: 50.0,
        ..ExitParams::default()
    };
    let d = Deal {
        strike_detect: None,
        ..strike_deal(false)
    };
    assert!(!ExitModel::new(&p).take_known(&d));
}

#[test]
fn strike_take_unknown_with_zero_depth() {
    let p = ExitParams {
        strike_sell_level_pct: 50.0,
        ..ExitParams::default()
    };
    let d = Deal {
        strike_detect: Some(StrikeDetect {
            depth_pct: 0.0,
            trade_price: 100.0,
        }),
        ..strike_deal(false)
    };
    assert!(!ExitModel::new(&p).take_known(&d));
}

/// A strike whose detect the scan could not read has no level a variant could place: the exit
/// answers nothing rather than a miss.
#[test]
fn strike_without_detect_answers_no_exit_verdict() {
    let ticks = tape(&[(10_000, 100.0), (15_000, 101.0), (20_000, 102.0)]);
    let params = ExitParams {
        strike_sell_level_pct: 50.0,
        take_from_archive: true,
        ..ExitParams::default()
    };
    let blind = Deal {
        strike_detect: None,
        ..strike_deal(false)
    };
    let v = verify(&blind, &ticks, &EntryParams::Fact, &params, None, None);
    assert_eq!(v.exit, None, "no detect, no verdict");
    assert_eq!(v.exit_dev_pct, None);
}

/// A fill past the strike's top: the span rule would place the take on the losing side, so it
/// is held at the fill.
#[test]
fn strike_take_never_below_fill_without_shift() {
    let p = ExitParams {
        strike_sell_level_pct: 50.0,
        ..ExitParams::default()
    };
    // Detect 100, top 104; a fill at 106 puts half the span at 103.
    let take = ExitModel::new(&p).take_level(&strike_deal(false), &[], strike_fill(106.0));
    assert!((take - 106.0).abs() < 1e-9, "{take}");
}

#[test]
fn strike_take_never_above_fill_without_shift_short() {
    let p = ExitParams {
        strike_sell_level_pct: 50.0,
        ..ExitParams::default()
    };
    // Detect 100, top 96; a fill at 94 puts half the span at 97.
    let take = ExitModel::new(&p).take_level(&strike_deal(true), &[], strike_fill(94.0));
    assert!((take - 94.0).abs() < 1e-9, "{take}");
}

/// A tie between two steps lands on the odd multiple — half to even counted from the grid's
/// first step — and everything else on the nearest. Rounding ties away from zero put 3.5 on 4,
/// a step past the core's order on every second halving of a PriceDown at 50 %.
#[test]
fn a_level_between_two_steps_rounds_to_the_odd_one() {
    let rounded = [2.4, 2.5, 2.6, 3.5, 4.5, 0.3].map(|level| round_to_step(level, 1.0));
    assert_eq!(rounded, [2.0, 3.0, 3.0, 3.0, 5.0, 0.0]);
    assert_eq!(round_to_step(2.5, 0.0), 2.5);
}
