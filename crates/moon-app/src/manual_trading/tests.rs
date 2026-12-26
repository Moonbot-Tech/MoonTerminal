//! Manual-trading state, conversion, and group-generation regressions.

use std::time::{Duration, Instant};

/// Removing the mismatch check sends BTCUSDT on a USDC spot account; making it strict also
/// blocks valid same-quote orders, incompletely identified accounts, and derivatives.
#[test]
fn manual_quote_guard_compares_only_known_spot_currencies() {
    use super::terms::manual_quote_mismatch;
    use moon_core::venue::MarketKind::{Futures, Quarterly, Spot};

    let mismatch = |kind, account, quote| manual_quote_mismatch(kind, account, quote, Some(false));
    let account_currency = "USDC";
    let other_quote = "USDT";
    assert!(mismatch(Some(Spot), Some(account_currency), other_quote));
    assert!(mismatch(Some(Spot), Some(account_currency), "BTC"));
    assert!(!mismatch(Some(Spot), Some(" USDC "), "usdc"));
    for account in [None, Some(""), Some("  ")] {
        assert!(!mismatch(Some(Spot), account, "USDT"));
    }
    for quote in ["", "  "] {
        assert!(!mismatch(Some(Spot), Some("USDC"), quote));
    }
    for kind in [None, Some(Futures), Some(Quarterly)] {
        assert!(!mismatch(kind, Some("USDC"), "USD"));
        assert!(!mismatch(kind, Some("USDC"), ""));
    }
    // Hyperliquid spot offers both quotes for a token: the selected pair alone decides.
    assert!(mismatch(Some(Spot), Some("USDC"), "USDH"));
    assert!(!mismatch(Some(Spot), Some("USDC"), "USDC"));
    for borrowing in [Some(true), None] {
        assert!(!manual_quote_mismatch(
            Some(Spot),
            Some(account_currency),
            other_quote,
            borrowing
        ));
    }
}

/// The quote guard reads the account's borrowing only from a fresh configuration, and refuses
/// before any sizing or strategy resolution runs. The routes that must reach this guard are pinned
/// by the owner's `manual_quote_guard_covers_every_order_opening_route`.
#[test]
fn manual_quote_guard_runs_before_any_terms_are_resolved() {
    let sizing = include_str!("sizing.rs");
    assert!(sizing.contains(".filter(|data| !data.core_config_stale)"));
    assert!(sizing.contains(".map(|config| config.special.auto_margin_borrow)"));
    let guard = sizing.find("if manual_quote_mismatch(").unwrap();
    let resolve = sizing.find("self.resolve_manual_order_terms(").unwrap();
    assert!(
        guard < resolve,
        "guard must precede sizing and strategy resolution"
    );
}

/// Roster churn must retain exactly the same cores as set membership, including duplicates.
#[test]
fn live_id_scratch_reuses_its_buffer_and_matches_hashset() {
    let mut live = Vec::new();
    super::strategy_state::refresh_live_ids(&mut live, 0..200);
    let capacity = live.capacity();
    let pointer = live.as_ptr();
    for refresh in 0..100 {
        let ids: Vec<moon_core::session::CoreId> =
            (0..200).rev().map(|id| (id + refresh) % 173).collect();
        let expected: std::collections::HashSet<_> = ids.iter().copied().collect();
        super::strategy_state::refresh_live_ids(&mut live, ids.into_iter());
        assert_eq!(live.capacity(), capacity);
        assert_eq!(live.as_ptr(), pointer);
        for id in 0..250 {
            assert_eq!(live.binary_search(&id).is_ok(), expected.contains(&id));
        }
    }
    super::strategy_state::refresh_live_ids(&mut live, std::iter::empty());
    assert!(live.is_empty());
    assert_eq!(live.capacity(), capacity);
    assert_eq!(live.as_ptr(), pointer);
}

/// Measure roster refresh plus three bookkeeping membership passes for 200 synthetic cores.
#[test]
#[ignore]
fn bench_live_id_refresh_200_cores() {
    let iterations = 100_000;
    let mut live = Vec::new();
    super::strategy_state::refresh_live_ids(&mut live, 0..200);
    let start = Instant::now();
    let mut matches = 0;
    for _ in 0..iterations {
        super::strategy_state::refresh_live_ids(&mut live, std::hint::black_box(0..200));
        for _ in 0..3 {
            for id in 0..250 {
                matches += usize::from(live.binary_search(std::hint::black_box(&id)).is_ok());
            }
        }
    }
    assert_eq!(matches, iterations * 3 * 200);
    println!(
        "live_id_refresh: {} ns/iter",
        start.elapsed().as_nanos() / iterations as u128
    );
}

use moon_core::config::{
    DEFAULT_ORDER_SIZES_USD, GroupExitSettings, GroupTradeSettings, TakeProfitMode,
};
use moon_core::feed::{ClientSettingsEdit, ConnStatus, OrderRow, StrategyRow};

use super::selectors::{cancel_all_buys_markets, ready_cores};
use super::terms::{
    apply_group_exit_edit, core_take_profit_is_visible, effective_ignore_sell,
    effective_manual_strat_state, exit_source, expected_fill, manual_selection_is_broken,
    manual_strat_seed, manual_strategy_id, planned_sell_price, resolve_manual_selection,
    stop_write_is_redundant, update_group_trade_pair, usd_to_base_amount,
};
use super::types::{
    HOOK_STRATEGY_KIND, IGNORE_SELL_LOCAL_TTL, MANUAL_STRATEGY_KIND, PANIC_TOGGLE_DEBOUNCE,
    PinStep, panic_press_absorbed, pin_at_fill_step, seed_on_enable, stop_price,
};

/// Regression target, three times over in one session: the rule deciding whether the per-order stop
/// write can be skipped. Skipping it wrongly is silent — the order simply keeps a stop the trader
/// cannot see — which is how a visible -3% shipped as a hook's -4.51%.
#[test]
fn the_per_order_stop_write_is_skipped_only_when_it_would_change_nothing() {
    assert!(
        stop_write_is_redundant((true, 3.0), (true, -3.0)),
        "the strategy's positive distance is the visible signed percent: nothing to send"
    );
    assert!(
        stop_write_is_redundant((false, 3.0), (false, -3.0)),
        "both sides disabled: the percentage is not on screen and cannot differ"
    );
    assert!(
        !stop_write_is_redundant((true, 3.0), (true, -5.0)),
        "the trader moved the stop, so the order must carry the new one"
    );
    assert!(
        !stop_write_is_redundant((true, 3.0), (false, -3.0)),
        "the trader turned the stop off, which the order must be told"
    );
    assert!(
        !stop_write_is_redundant((false, 0.0), (true, -3.0)),
        "the strategy has no stop but the screen shows one: it has to be written"
    );
    // The asymmetry that matters: the overlay was clamped to the protocol range on the way in, the
    // strategy's own value was not. Calling these equal would let the order ride -30% while the
    // toolbar reads -20%.
    assert!(
        !stop_write_is_redundant((true, 30.0), (true, -20.0)),
        "an out-of-range strategy stop is exactly what the per-order write must override"
    );
}
use moon_core::config::ManualStratState;

/// Build a stored selection as the config holds it.
///
/// Args:
///     name: Strategy name the trader selected.
///     id: Pinned strategy id, or `0` for a config written before ids were kept.
///
/// Returns:
///     The stored per-core manual-strategy state.
fn stored(name: &str, id: u64) -> ManualStratState {
    ManualStratState {
        on: true,
        strategy: name.to_string(),
        id,
        ..ManualStratState::default()
    }
}

/// Regression target (BB1, 2026-09-01): re-deriving the id from the stored NAME before every order.
///
/// Moonbot substitutes manual hook strategies while they run — its own log says "Manual strategy
/// HookTest12 turned into Hook HookTest1" — so the same name can resolve to a different strategy
/// between two clicks. Two live orders went out on HookTest1 with its -4.51% stop while the trader
/// had HookTest12 with -3% selected and had touched nothing. The pinned id is what makes the
/// selection hold still.
#[test]
fn a_pinned_id_outranks_a_name_that_now_resolves_elsewhere() {
    let rows = [
        manual_strategy(7394, "HookTest12"),
        manual_strategy(2981, "HookTest12"),
    ];
    assert_eq!(
        resolve_manual_selection(&rows, &stored("HookTest12", 2981)),
        Some(2981),
        "the strategy the trader actually picked, not whichever the name reaches first"
    );
}

/// The name is the anchor for exactly one case: the pinned strategy is gone, because a re-created
/// strategy keeps its name and loses its number. Without this the selection would die with the id.
#[test]
fn the_name_takes_over_once_the_pinned_id_is_gone() {
    let rows = [manual_strategy(555, "HookTest12")];
    assert_eq!(
        resolve_manual_selection(&rows, &stored("HookTest12", 2981)),
        Some(555),
        "a rebuilt strategy is found again by name"
    );
    assert_eq!(
        resolve_manual_selection(
            &[manual_strategy(555, "Other")],
            &stored("HookTest12", 2981)
        ),
        None,
        "neither the pinned id nor the name resolves, so there is nothing to place on"
    );
}

/// A pinned id that names a NON-Manual row must not be honoured: ids are per-core numbers and
/// another kind of strategy can inherit one, which would place a manual order on it.
#[test]
fn a_pinned_id_must_still_name_a_manual_strategy() {
    let rows = [
        strategy(2981, MANUAL_STRATEGY_KIND - 1),
        manual_strategy(555, "HookTest12"),
    ];
    assert_eq!(
        resolve_manual_selection(&rows, &stored("HookTest12", 2981)),
        Some(555),
        "the pin is ignored when it no longer names a Manual strategy"
    );
}

/// Build a NAMED Manual-kind strategy row, for the seed's id-to-name resolution.
///
/// Args:
///     id: Stable strategy id.
///     name: Strategy name as the core reports it.
///
/// Returns:
///     Minimal retained Manual-kind row carrying that name.
fn manual_strategy(id: u64, name: &str) -> StrategyRow {
    StrategyRow {
        name: name.to_string(),
        ..strategy(id, MANUAL_STRATEGY_KIND)
    }
}

/// Regression target (BB1, 2026-09-01): reading the SELECTED strategy's own stop while a MoonHook
/// supplied the real one. Both the seed and the per-order comparison resolve the source here, so a
/// wrong answer either shows a stop no order uses or suppresses the write that would have fixed it.
#[test]
fn the_exit_source_is_the_hook_whenever_one_is_named() {
    let manual = manual_strategy(7, "manual2");
    let hook = StrategyRow {
        name: "HookTest1".to_string(),
        ..strategy(31, HOOK_STRATEGY_KIND)
    };
    let snapshot = [manual.clone(), hook.clone()];
    assert_eq!(
        exit_source(&snapshot, "", 7),
        Some(7),
        "no hook: the strategy carries its own exits"
    );
    assert_eq!(
        exit_source(&snapshot, "HookTest1", 7),
        Some(31),
        "a named hook owns both the sell price and the stop, so it is the source"
    );
    assert_eq!(
        exit_source(&snapshot, "HookTest9", 7),
        None,
        "a hook this core does not have leaves the exits unknowable, which is not the same as none"
    );
    // The kind is part of the match, not decoration: `UseHookStrategy` is a picklist over MoonHook
    // strategies, and a Manual strategy sharing the name has entirely different exits.
    let namesake = [
        manual,
        StrategyRow {
            name: "HookTest1".to_string(),
            ..strategy(44, MANUAL_STRATEGY_KIND)
        },
    ];
    assert_eq!(
        exit_source(&namesake, "HookTest1", 7),
        None,
        "only a MoonHook-kind row can be a hook, whatever else carries the name"
    );
}

/// Regression target: gating the seed on a non-zero revision instead of on a non-empty list. The
/// feed publishes `InitialStrategies::new(0, Vec::new())` during init, so a revision check alone
/// lets the seed resolve every id against nothing and store that answer permanently.
#[test]
fn the_seed_waits_while_no_strategy_has_arrived() {
    // The mode is OFF here on purpose: with it on, the unresolved-selection guard would answer
    // `None` too and this would pass with the empty-list rule reverted.
    assert_eq!(
        manual_strat_seed(false, 0, &[]),
        None,
        "an empty list is 'ask again', not 'this core has no manual strategy'"
    );
}

/// Regression target: answering at all for an enabled core whose selection does not resolve. The
/// strategy list arrives in partial payloads, so the first non-empty one can simply not carry the
/// selected row yet — and either possible answer is destructive, because a stored value is what
/// stops the seed from running again: `on` with no name latches a mode that names no strategy, and
/// `off` discards the selection this seed exists to carry across the upgrade.
#[test]
fn the_seed_waits_for_an_enabled_core_whose_selection_has_not_arrived() {
    let rows = [manual_strategy(11, "Alpha")];
    assert_eq!(
        manual_strat_seed(true, 77, &rows),
        None,
        "an incompletely read core must be asked again, not answered"
    );
}

/// A core that has selected NOTHING is answerable whatever its list holds: there is no selection
/// to lose, so the seed must settle it rather than re-examine it on every later tick.
#[test]
fn the_seed_settles_a_core_that_selected_nothing() {
    let rows = [strategy(11, MANUAL_STRATEGY_KIND - 1)];
    assert_eq!(
        manual_strat_seed(false, 0, &rows),
        Some(ManualStratState::default()),
        "a resolved 'nothing to select' is an answer, not a reason to wait"
    );
}

/// Regression target: applying the unresolved-selection guard only while the mode is ON. A core
/// with the mode off still HAS a selection, and it is what the trader gets back the moment they
/// switch the mode on — settling it as "nothing selected" throws that away for good, because a
/// stored answer is what stops the seed from asking again.
#[test]
fn the_seed_waits_for_an_unresolved_selection_even_with_the_mode_off() {
    let rows = [manual_strategy(11, "Alpha")];
    assert_eq!(
        manual_strat_seed(false, 77, &rows),
        None,
        "the selection has not arrived yet, whatever the mode says"
    );
}

/// The upgrade path this whole change hinges on: a trader who left Moonbot on a manual strategy
/// must find the terminal on that same strategy, stored by NAME.
#[test]
fn the_seed_adopts_the_core_selection_by_name() {
    let rows = [
        manual_strategy(11, "Alpha"),
        manual_strategy(77, "  Beta  "),
    ];
    let seeded = manual_strat_seed(true, 77, &rows).expect("a resolved selection must answer");
    assert!(seeded.on, "the core had the mode on and it resolved");
    assert_eq!(
        seeded.strategy, "Beta",
        "the seed trims on the way in, so the stored name is the canonical one"
    );
    assert_eq!(
        seeded.id, 77,
        "the id is pinned at the same moment, so no later order re-derives it"
    );
}

/// Regression target, twice over: an EMPTY strategy list read as "this core has no manual
/// strategies" (which switches the refusal off in exactly the window where the selection cannot be
/// resolved, so a bare order goes out under the group's TP/SL), and a CONFIRMED list without any
/// Manual strategy read as a broken selection (which refuses every order on a core whose whole MS
/// cluster is hidden, leaving no control able to clear it).
#[test]
fn a_broken_selection_is_told_apart_from_a_list_that_has_not_arrived() {
    let selection = stored("HookTest12", 2981);
    assert!(
        manual_selection_is_broken(&[], &selection),
        "an empty list cannot resolve the selection, so the order must be refused"
    );
    assert!(
        !manual_selection_is_broken(&[strategy(11, MANUAL_STRATEGY_KIND - 1)], &selection),
        "a confirmed list with no Manual strategy is a core this mode does not apply to"
    );
    assert!(
        manual_selection_is_broken(&[manual_strategy(11, "Other")], &selection),
        "Manual strategies exist but not this one: renamed, deleted, or not published yet"
    );
    assert!(
        !manual_selection_is_broken(&[manual_strategy(2981, "HookTest12")], &selection),
        "the selection resolves, so there is nothing to refuse"
    );
    assert!(
        !manual_selection_is_broken(&[], &ManualStratState::default()),
        "no selection at all is never broken, whatever the list holds"
    );
    // The two halves of that first guard, each on its own: a selection the trader turned OFF, and
    // the mode left ON with nothing chosen. Neither can be refused — there is no strategy an order
    // is missing.
    assert!(
        !manual_selection_is_broken(
            &[],
            &ManualStratState {
                on: false,
                ..selection.clone()
            }
        ),
        "the mode is off, so no order is waiting on this selection"
    );
    assert!(
        !manual_selection_is_broken(
            &[],
            &ManualStratState {
                on: true,
                strategy: "   ".to_string(),
                id: 0,
                ..ManualStratState::default()
            }
        ),
        "the mode is on but nothing is chosen, which is an ordinary manual order"
    );
}

/// Regression target: trimming only one side of the name comparison. The seed stores a trimmed
/// name while the core reports it untrimmed, so a one-sided test would fail to resolve the very
/// strategy that was just stored — and every order on that core would be refused, permanently.
#[test]
fn the_name_lookup_trims_both_sides() {
    let rows = [manual_strategy(77, "  Beta  ")];
    assert_eq!(
        manual_strategy_id(&rows, "Beta"),
        Some(77),
        "the stored, trimmed name must resolve against the core's untrimmed one"
    );
    assert_eq!(
        manual_strategy_id(&rows, "   "),
        None,
        "a blank name is no selection at all"
    );
    assert_eq!(
        manual_strategy_id(&[strategy(77, MANUAL_STRATEGY_KIND - 1)], "Test"),
        None,
        "only Manual-kind rows may be selected"
    );
}

/// The mode being off on the core must still record the SELECTION, or turning the switch on in the
/// terminal would find nothing chosen and force the trader to pick their strategy again.
#[test]
fn the_seed_keeps_the_selection_of_a_core_with_the_mode_off() {
    let rows = [manual_strategy(77, "Beta")];
    let seeded = manual_strat_seed(false, 77, &rows).expect("a populated list must answer");
    assert!(!seeded.on, "the core had the mode off");
    assert_eq!(
        seeded.strategy, "Beta",
        "the selection is still worth keeping"
    );
    assert_eq!(seeded.id, 77, "and so is the id it resolved to");
}

/// Build a strategy row carrying only the kind used by manual-state validation.
///
/// Args:
///     id: Stable strategy id.
///     kind_ordinal: Strategy kind used by the effective-state filter.
///
/// Returns:
///     Minimal retained strategy row.
fn strategy(id: u64, kind_ordinal: u8) -> StrategyRow {
    StrategyRow {
        id,
        name: "Test".to_string(),
        kind: "Test".to_string(),
        kind_ordinal,
        folder_path: String::new(),
        last_edit_ms: 0,
        active: Some(false),
        checked: false,
        is_short: false,
        fields: Vec::new(),
    }
}

/// Regression target: seeding a core's own generation on EVERY enable (rather than only when it has
/// none) throws away the set the trader configured the last time the switch was on, so toggling off
/// and back on silently replaces their per-core numbers with the group's current ones.
#[test]
fn enabling_own_trade_seeds_from_the_group_only_when_the_core_has_no_set() {
    let mut group = GroupTradeSettings::default();
    group.order_sizes_usd[0] = 111.0;
    let mut own = GroupTradeSettings::default();
    own.order_sizes_usd[0] = 999.0;

    assert_eq!(
        seed_on_enable(None, &group),
        Some(group.clone()),
        "a core with no generation must start from the group's"
    );
    assert_eq!(
        seed_on_enable(Some(&own), &group),
        None,
        "a core that already has one must keep it across an off/on cycle"
    );
}

/// Regression target: rendering the sell-price checkbox from the core's value alone leaves a click
/// with no effect on screen for a whole slow-channel round trip, and holding the override past the
/// core's agreement makes the NEXT click look like the no-op instead.
#[test]
fn a_queued_sell_price_request_outranks_the_core_until_it_agrees() {
    // Fresh disagreement: what the trader asked for is what the checkbox shows.
    assert!(effective_ignore_sell(
        Some((true, Duration::from_secs(1))),
        false
    ));
    // The core came back with the same value: the override has nothing left to assert.
    assert!(effective_ignore_sell(
        Some((true, Duration::from_secs(1))),
        true
    ));
    // Stale request the core never took: the core's own value comes back rather than a lie.
    assert!(!effective_ignore_sell(
        Some((true, IGNORE_SELL_LOCAL_TTL)),
        false
    ));
    // No request at all.
    assert!(effective_ignore_sell(None, true));
}

/// Regression target: the visible take profit reaches a manual order ONLY as a price stored with
/// it, so getting the direction wrong puts a short's target ABOVE its entry — an order that closes
/// at a loss the moment it fills.
#[test]
fn a_planned_sell_target_mirrors_for_a_short() {
    let long = planned_sell_price(100.0, 2.0, false).expect("a long target");
    let short = planned_sell_price(100.0, 2.0, true).expect("a short target");
    assert!((long - 102.0).abs() < 1e-9, "long target {long}");
    assert!((short - 100.0 / 1.02).abs() < 1e-9, "short target {short}");
    // The core divides a short's per cent off the buy; the long keeps its product.
    for pct in [1.0_f64, 2.5, 10.0] {
        let gain = 1.0 + pct / 100.0;
        let short = planned_sell_price(100.0, pct, true).expect("short");
        let long = planned_sell_price(100.0, pct, false).expect("long");
        assert!((short - 100.0 / gain).abs() < 1e-9, "short +{pct}% {short}");
        assert!((long - 100.0 * gain).abs() < 1e-9, "long +{pct}% {long}");
    }

    // No percentage set, or nonsense input: no target, which the wire spells as zero.
    assert_eq!(planned_sell_price(100.0, 0.0, false), None);
    assert_eq!(planned_sell_price(0.0, 2.0, false), None);
    assert_eq!(planned_sell_price(100.0, f64::NAN, false), None);
    // A short of 100% divides by two rather than reaching zero.
    assert_eq!(planned_sell_price(100.0, 100.0, true), Some(50.0));
}

/// Regression target (reported 2026-11-30): a long clicked at 102 above an ask of 100 fills at
/// 100, and its 10% take profit landed at 112.2 because it was measured from the CLICK. Moonbot
/// measures from the fill, so the expected fill is the base: 110.
///
/// Mutation: return `price` unconditionally from `expected_fill` and the 110 goes red.
#[test]
fn a_take_profit_set_at_placement_is_measured_from_the_expected_fill() {
    let entry = expected_fill(102.0, false, Some(100.0));
    let target = planned_sell_price(entry, 10.0, false).expect("a target");
    assert!((target - 110.0).abs() < 1e-9, "long target {target}");

    // A short clicked BELOW the bid fills at the bid and sells below that.
    let entry = expected_fill(98.0, true, Some(99.9));
    let target = planned_sell_price(entry, 10.0, true).expect("a target");
    assert!((target - 99.9 / 1.1).abs() < 1e-9, "short target {target}");
}

/// A click on the resting side of the book is a limit that fills at its own price, so the click
/// IS the expected fill there; with no book known the click is all there is.
///
/// Mutation: take the ask for a long unconditionally and the resting long at 99 would be priced
/// from 100.
#[test]
fn a_resting_limit_fills_at_its_own_price() {
    assert_eq!(expected_fill(99.0, false, Some(100.0)), 99.0);
    assert_eq!(expected_fill(101.0, true, Some(99.9)), 101.0);
    assert_eq!(expected_fill(102.0, false, None), 102.0);
    assert_eq!(expected_fill(98.0, true, None), 98.0);
}

/// Regression target: a manual order with a strategy takes its stop FROM THE STRATEGY, so the stop
/// the trader sees only reaches the order as an absolute price computed here. Getting the direction
/// wrong puts a long's stop above its entry, where it fires immediately.
#[test]
fn a_visible_stop_becomes_an_absolute_price_on_the_correct_side() {
    let long = stop_price(100.0, -3.0, false).expect("a long stop");
    let short = stop_price(100.0, -3.0, true).expect("a short stop");
    assert!((long - 97.0).abs() < 1e-9, "long stop {long}");
    assert!((short - 100.0 / 0.97).abs() < 1e-9, "short stop {short}");

    // Nothing usable: the order keeps whatever the core would have applied.
    assert_eq!(stop_price(100.0, 0.0, false), None);
    assert_eq!(stop_price(0.0, -3.0, false), None);
    assert_eq!(stop_price(100.0, -100.0, false), None);
    // A short of 100% used to become entry * 2. The divisor is not positive, so there is no price.
    assert_eq!(stop_price(100.0, -100.0, true), None);
}

/// A short's manual stop is the price the core would arm, sent as a fixed level.
///
/// The per-order write does not send a percentage: the core would resolve that from the
/// strategy this write exists to override. `StopLoss = -pct` on a short is
/// `entry / (1 - pct/100)`. At -2.5%, -5% and -10% of 100 that is 102.564, 105.263 and
/// 111.111. The mirrored product sits closer to the entry. A long stays
/// `entry * (1 - pct/100)`.
///
/// Mutation: multiply the short by `(1 + pct/100)`. The order's fixed stop is inside the
/// core's trigger and these three distances go red.
///
/// Returns:
///     Nothing; each short matches the division and each long is unchanged.
#[test]
fn a_short_manual_stop_matches_the_core_division() {
    let entry = 100.0;
    for (pct, keep) in [(2.5_f64, 0.975), (5.0, 0.95), (10.0, 0.9)] {
        let short = stop_price(entry, -pct, true).expect("short");
        let long = stop_price(entry, -pct, false).expect("long");
        assert!((short - entry / keep).abs() < 1e-9, "short -{pct}% {short}");
        assert!((long - entry * keep).abs() < 1e-9, "long -{pct}% {long}");
    }
    // buyPrice 0.22650 stop -2.50% => 0.23231, which is the division rounded to five decimals.
    let logged = stop_price(0.22650, -2.5, true).expect("logged short");
    assert!((logged - 0.22650 / 0.975).abs() < 1e-12, "{logged}");
    assert!((logged - 0.23231).abs() < 5e-6, "{logged}");
}

/// Regression target: treating an EMPTY list as a confirmed answer. The feed publishes an empty
/// list at revision 1 during init, so a revision-based gate reads every fresh connection as "no
/// manual strategy here" — which silently turns the mode off for a while after each reconnect and,
/// since the order now names its own strategy, places a bare order instead of refusing.
#[test]
fn pending_strategy_snapshot_keeps_raw_manual_state() {
    assert_eq!(effective_manual_strat_state((true, 77), &[]), (true, 77));
}

/// Preserving raw enabled state after a confirmed zero-Manual snapshot would strand TP/SL disabled.
#[test]
fn confirmed_snapshot_without_manual_strategies_disables_effective_mode() {
    assert_eq!(
        effective_manual_strat_state((true, 77), &[strategy(11, MANUAL_STRATEGY_KIND - 1)]),
        (false, 77)
    );
}

/// Requiring the selected id to resolve would erase the existing invalid-id warning and repair UI.
#[test]
fn any_manual_strategy_preserves_raw_state_and_selected_id() {
    assert_eq!(
        effective_manual_strat_state((true, 77), &[strategy(11, MANUAL_STRATEGY_KIND)]),
        (true, 77)
    );
}

#[test]
/// Regression target: removing the preview branch in `terms::update_group_trade_pair` lets an
/// already-open Settings window save its stale TP and undo the value the user sees in the toolbar.
fn live_group_edits_are_mirrored_without_erasing_preview_imports() {
    let mut live = GroupTradeSettings::default();
    let mut preview = live.clone();
    preview.order_sizes_usd = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];

    update_group_trade_pair(&mut live, Some(&mut preview), |trade| {
        trade.order_size_sel = 4;
    });

    assert_eq!(live.order_size_sel, 4);
    assert_eq!(preview.order_size_sel, 4);
    assert_eq!(preview.order_sizes_usd, [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    assert_eq!(live.order_sizes_usd, DEFAULT_ORDER_SIZES_USD);
}

#[test]
/// Regression target: changing `terms::usd_to_base_amount` to default a missing/zero FX rate to
/// one places a base-coin order with the visible dollar number and can oversize it catastrophically.
fn usd_conversion_fails_closed_without_a_positive_rate() {
    assert_eq!(usd_to_base_amount(100.0, None), None);
    assert_eq!(usd_to_base_amount(100.0, Some(0.0)), None);
    assert_eq!(usd_to_base_amount(100.0, Some(f64::NAN)), None);
    assert_eq!(usd_to_base_amount(f64::MAX, Some(f64::MIN_POSITIVE)), None);
    assert_eq!(usd_to_base_amount(100.0, Some(50_000.0)), Some(0.002));
}

/// Regression target: removing the finite guard from `terms::apply_group_exit_edit` persists NaN;
/// because NaN never equals its echo, every later manual order remains behind the settings barrier.
#[test]
fn nonfinite_exit_edits_cannot_poison_the_group_generation() {
    let mut exit = GroupExitSettings {
        take_profit_pct: 10.0,
        take_profit_mode: TakeProfitMode::Normal,
        fixed_sell_pcts: [1.0; 6],
        fixed_sell_slot: None,
        stop_loss_pct: -2.0,
        stop_loss_enabled: true,
        use_stop_market: false,
    };
    let original = exit;

    assert!(!apply_group_exit_edit(
        &mut exit,
        ClientSettingsEdit::TakeProfit {
            pct: f64::NAN,
            extended: false,
        }
    ));
    assert!(!apply_group_exit_edit(
        &mut exit,
        ClientSettingsEdit::StopLossPct(f32::NAN)
    ));
    assert!(!apply_group_exit_edit(
        &mut exit,
        ClientSettingsEdit::SetFixedSellPct {
            slot: 1,
            pct: f64::NAN,
        }
    ));
    assert!(!apply_group_exit_edit(
        &mut exit,
        ClientSettingsEdit::SetFixedSellPct {
            slot: 1,
            pct: 1.0e300,
        }
    ));
    assert_eq!(exit, original);
}

/// Regression target: removing the absorbed-branch timestamp insert in
/// `manual_trading::ManualEdit::panic_sell_hotkey` reanchors a press burst to its first
/// command, so the 800 ms re-jab executes a disarm while the trader believes it was ignored.
#[test]
fn panic_hotkey_bursts_restart_the_debounce_window_after_every_press() {
    let start = Instant::now();
    let presses = [
        start,
        start + Duration::from_millis(400),
        start + Duration::from_millis(800),
    ];
    let mut last_press = None;
    let mut executed = 0;
    for press in presses {
        if !panic_press_absorbed(last_press, press) {
            executed += 1;
        }
        last_press = Some(press);
    }

    assert_eq!(
        executed, 1,
        "a 0/400/800 ms burst must not execute a second toggle"
    );
    assert!(
        !panic_press_absorbed(Some(presses[2]), presses[2] + PANIC_TOGGLE_DEBOUNCE),
        "the exact debounce boundary remains an intentional reversal"
    );

    let source = include_str!("panic.rs");
    let hotkey = source
        .split("fn panic_sell_hotkey(")
        .nth(1)
        .and_then(|tail| tail.split("fn tick_panic_local(").next())
        .expect("panic_sell_hotkey must remain a distinct manual-trading method");
    let absorbed_branch = hotkey
        .split("if panic_press_absorbed(")
        .nth(1)
        .and_then(|tail| tail.split("let accepted =").next())
        .expect("panic_sell_hotkey must retain a separate absorbed-press branch");
    assert!(
        absorbed_branch.contains("self.state.last_panic_press.insert(key, now);"),
        "an absorbed press must become the next debounce anchor"
    );
}

/// Regression target: removing `panic_rev`'s reconciliation bump in
/// `manual_trading::ManualEdit::tick_panic_local` leaves a stale Stop Panic label on a quiet
/// market, where clicking that label recomputes from the core snapshot and arms panic sell. The
/// settle rule itself is `moon_core::session::panic_override`'s, tested there. That the owner runs
/// this tick at all is pinned on the owner's side
/// (`panic_reconciliation_runs_on_the_slow_coordination_tick`).
#[test]
fn panic_reconciliation_repaints_from_the_slow_tick() {
    let source = include_str!("panic.rs");
    let tick = source
        .split("fn tick_panic_local(")
        .nth(1)
        .and_then(|tail| tail.split("fn cancel_all_buys_for_core(").next())
        .expect("tick_panic_local must remain a distinct manual-trading method");
    assert!(
        tick.contains("self.state.panic_rev = self.state.panic_rev.wrapping_add(1);"),
        "settling an override must advance the revision that repaints the control"
    );
}

/// A retained order row as the live feed builds one: a long limit buy resting on the exchange —
/// `pending` is false because moonproto clears the buy condition once the order is placed.
pub(super) fn resting_buy(uid: u64, market: &str) -> OrderRow {
    OrderRow {
        market: market.into(),
        market_display: market.into(),
        coin: market.trim_end_matches("USDT").into(),
        quote: "USDT".into(),
        is_short: false,
        size: 0.01,
        remaining_size: 0.01,
        sl_on: false,
        ts_on: false,
        vstop_on: false,
        sl_fixed: false,
        ts_fixed_pct: None,
        vstop_fixed: false,
        vstop_level: 0.0,
        vstop_vol: 0.0,
        buy_price: 60_000.0,
        sell_price: 0.0,
        create_time_ms: 1_000.0,
        sell_create_time_ms: 0.0,
        entry_fill_time_ms: 0.0,
        exit_close_time_ms: 0.0,
        price: 60_000.0,
        fill_pct: 0.0,
        strat: "test".into(),
        strat_name: String::new(),
        strat_id: 0,
        status: String::new(),
        uid,
        target: uid.into(),
        emulator: false,
        job_is_done: false,
        pending: false,
        filled: false,
        stop_loss: None,
        trailing: None,
        take_profit: None,
        vstop: None,
        pending_cond: None,
        liq: None,
        panic_sell: false,
        immune_for_clicks: false,
        is_moon_shot: false,
        corridor_price_down: 0.0,
        corridor_price_up: 0.0,
        buy_trace: None,
        sell_trace: None,
    }
}

/// Regression target: the Cancel All Buys hotkey addressed only markets holding a LONG PENDING
/// order. A pending buy condition exists only while the order has not reached the exchange, so a
/// trader with ordinary limit buys resting in the book pressed the key and nothing at all was sent
/// (reported 2026-09-11). The hotkey is the chart's Cancel Buy button across every market of the
/// core, and that button pulls resting buys, pendings and shorts alike.
#[test]
fn cancel_all_buys_addresses_every_market_with_an_unfinished_order() {
    let resting = resting_buy(1, "BTCUSDT");
    let short = OrderRow {
        is_short: true,
        ..resting_buy(2, "ETHUSDT")
    };
    let pending = OrderRow {
        pending: true,
        pending_cond: Some(0.5),
        ..resting_buy(3, "ADAUSDT")
    };
    let done = OrderRow {
        job_is_done: true,
        ..resting_buy(4, "XRPUSDT")
    };
    let twice = resting_buy(5, "BTCUSDT");

    let markets = cancel_all_buys_markets(&[resting, short, pending, done, twice]);
    assert_eq!(
        markets,
        vec!["ADAUSDT", "BTCUSDT", "ETHUSDT"],
        "every market with a live order, once each; the finished one dropped"
    );
    assert!(
        cancel_all_buys_markets(&[]).is_empty(),
        "an empty snapshot names no market"
    );
}

/// Regression target (reported 2026-12-04): the Assets Order button left a position without the
/// stop it had, because the core's limit close is built with its stop OFF. What gets carried is the
/// stop the position's own filled orders hold on that market — per side, the tightest — and nothing
/// where there was no stop.
///
/// Mutation A: drop the `filled` gate and a resting entry's promised stop is pinned onto the close.
/// Mutation B: take `min` for a long and the looser stop wins. Mutation C: ignore `sl_on` and a stop
/// the trader switched off comes back.
#[test]
fn the_order_button_carries_only_a_stop_the_position_had() {
    use super::selectors::position_stops_to_carry;

    let held = |uid, short, stop| OrderRow {
        is_short: short,
        sl_on: true,
        filled: true,
        fill_pct: 100.0,
        stop_loss: Some(stop),
        ..resting_buy(uid, "BTCUSDT")
    };
    assert_eq!(
        position_stops_to_carry(&[held(1, false, 95.0), held(2, false, 97.0)], "BTCUSDT"),
        vec![(false, 97.0)],
        "two entries of one long: the higher, tighter stop is kept"
    );
    assert_eq!(
        position_stops_to_carry(&[held(2, false, 97.0), held(1, false, 95.0)], "BTCUSDT"),
        vec![(false, 97.0)],
        "whichever order comes first: the tighter stop is chosen, not the last one read"
    );
    assert_eq!(
        position_stops_to_carry(&[held(3, true, 106.0), held(4, true, 104.0)], "BTCUSDT"),
        vec![(true, 104.0)],
        "a short's tighter stop is the lower one"
    );
    assert_eq!(
        position_stops_to_carry(&[held(4, true, 104.0), held(3, true, 106.0)], "BTCUSDT"),
        vec![(true, 104.0)],
        "and for a short too, regardless of order"
    );
    assert_eq!(
        position_stops_to_carry(&[held(5, true, 104.0), held(6, false, 95.0)], "BTCUSDT"),
        vec![(false, 95.0), (true, 104.0)],
        "a hedged market carries each side's own stop"
    );

    let switched_off = OrderRow {
        sl_on: false,
        ..held(7, false, 95.0)
    };
    let not_filled = OrderRow {
        filled: false,
        fill_pct: 0.0,
        ..held(8, false, 95.0)
    };
    let finished = OrderRow {
        job_is_done: true,
        ..held(9, false, 95.0)
    };
    let no_price = OrderRow {
        stop_loss: None,
        ..held(10, false, 95.0)
    };
    let other_market = OrderRow {
        market: "ETHUSDT".into(),
        ..held(11, false, 95.0)
    };
    let pending = OrderRow {
        pending: true,
        ..held(12, false, 95.0)
    };
    assert!(
        position_stops_to_carry(
            &[
                switched_off,
                not_filled,
                finished,
                no_price,
                other_market,
                pending,
                held(13, false, 0.0),
                held(14, false, -95.0),
                held(15, false, f64::NAN),
            ],
            "BTCUSDT"
        )
        .is_empty(),
        "no stop on the position, nothing carried: the close stays as the core makes it"
    );
}

/// The all-cores key (#767) must reach every online core and nothing else: a core that is still
/// connecting, failed or dropped gets no command, and is counted so the log line can say so.
#[test]
fn cancel_buys_on_all_cores_addresses_only_the_online_ones() {
    let statuses = [
        (7, ConnStatus::Ready),
        (3, ConnStatus::Disconnected),
        (2, ConnStatus::Ready),
        (5, ConnStatus::Connecting),
        (9, ConnStatus::Stage("auth".into())),
        (4, ConnStatus::Failed("refused".into())),
    ];
    let (ready, offline) = ready_cores(statuses.into_iter());
    assert_eq!(ready, vec![2, 7], "the online cores, in a stable order");
    assert_eq!(offline, 4, "every other status is skipped and counted");

    let (ready, offline) = ready_cores(std::iter::empty());
    assert!(ready.is_empty() && offline == 0, "no cores, no requests");
}

/// A bare order's row after its entry, carrying the unfixed stop the core arms from its general
/// level: `buy_price` is the average fill.
fn bare_filled(status: &str, fill: f64, short: bool) -> OrderRow {
    OrderRow {
        status: status.into(),
        buy_price: fill,
        is_short: short,
        sl_on: true,
        sl_fixed: false,
        fill_pct: 100.0,
        filled: true,
        ..resting_buy(9, "FIGHTUSDT")
    }
}

/// Regression target (BB1, 2026-12-01): a bare order's stop was the core's GENERAL drop level, so
/// -1% on one position and -5% on the next left both at -5%. Once the entry fills, the stop is
/// pinned at exactly the price the core already arms from that fill, so the chart line does not
/// move and the stop becomes the order's own.
///
/// Mutation: pin from anything but `buy_price`, or before the entry is done, and the 99 / 105.263
/// or the `Wait` goes red.
#[test]
fn a_bare_orders_stop_is_pinned_at_its_fill() {
    assert_eq!(
        pin_at_fill_step(&bare_filled("BuySet", 100.0, false), -1.0),
        PinStep::Wait
    );
    // Entry done but the sell not placed yet: the core is about to set the take profit with it.
    assert_eq!(
        pin_at_fill_step(&bare_filled("BuyDone", 100.0, false), -1.0),
        PinStep::Wait
    );
    let PinStep::Write(long) = pin_at_fill_step(&bare_filled("SellSet", 100.0, false), -1.0) else {
        panic!("a filled long is pinned");
    };
    assert!((long - 99.0).abs() < 1e-6, "long pin {long}");
    let PinStep::Write(short) = pin_at_fill_step(&bare_filled("SellSet", 100.0, true), -5.0) else {
        panic!("a filled short is pinned");
    };
    assert!((short - 100.0 / 0.95).abs() < 1e-6, "short pin {short}");
}

/// What the pin leaves alone: a stop the trader already fixed at a price of their own, a stop
/// switched off, and an order that is gone.
#[test]
fn a_fixed_off_or_finished_stop_is_not_pinned() {
    let fixed = OrderRow {
        sl_fixed: true,
        ..bare_filled("SellSet", 100.0, false)
    };
    assert_eq!(pin_at_fill_step(&fixed, -1.0), PinStep::Drop);
    let off = OrderRow {
        sl_on: false,
        ..bare_filled("SellSet", 100.0, false)
    };
    assert_eq!(pin_at_fill_step(&off, -1.0), PinStep::Drop);
    let done = OrderRow {
        job_is_done: true,
        ..bare_filled("SellSet", 100.0, false)
    };
    assert_eq!(pin_at_fill_step(&done, -1.0), PinStep::Drop);
}

/// A bare order leaves its sell to the core only where the core lands exactly on the visible take
/// profit; scalp mode, leverage-for-take and random price each bend it, so the order then keeps
/// carrying the target itself.
///
/// Mutation: drop any one condition and that core setting silently moves every manual take profit.
#[test]
fn the_core_prices_the_sell_only_where_it_matches_the_screen() {
    assert!(core_take_profit_is_visible(
        TakeProfitMode::Normal,
        false,
        false
    ));
    assert!(core_take_profit_is_visible(
        TakeProfitMode::Extended,
        false,
        false
    ));
    assert!(!core_take_profit_is_visible(
        TakeProfitMode::Scalp,
        false,
        false
    ));
    assert!(!core_take_profit_is_visible(
        TakeProfitMode::Normal,
        true,
        false
    ));
    assert!(!core_take_profit_is_visible(
        TakeProfitMode::Normal,
        false,
        true
    ));
}

/// A delayed click cannot claim an order already present at submission, nor can a
/// discarded sibling remove its receipt.
#[test]
fn stops_wait_for_their_own_dispatch_and_exclude_intervening_orders() {
    use super::types::{PendingStop, StopIntent};
    use std::sync::mpsc::{TryRecvError, sync_channel};
    let pending = || {
        let (arm, dispatch) = sync_channel(1);
        (
            arm,
            PendingStop {
                dispatch,
                before_uids: [7].into_iter().collect(),
                incarnation: Some(1),
                entry: None,
                short: false,
                intent: StopIntent::Carry(95.0),
                at: None,
            },
        )
    };
    let (first, mut lost) = pending();
    let (second, mut kept) = pending();
    drop(first);
    assert_eq!(lost.submitted(), Err(TryRecvError::Disconnected));
    assert_eq!(kept.submitted(), Err(TryRecvError::Empty));
    let sent = Instant::now();
    second.send((sent, vec![8])).unwrap();
    drop(second);
    assert_eq!(kept.submitted(), Ok(sent));
    assert_eq!(kept.before_uids, [7, 8].into_iter().collect());
    assert_eq!(kept.submitted(), Ok(sent));
}

/// An opposing entry and snapshot order never select the exit side.
#[test]
fn join_needs_one_side_with_a_pair() {
    use super::selectors::join_side;
    let exit = |uid, short| OrderRow {
        is_short: short,
        status: "SellSet".into(),
        ..resting_buy(uid, "BTCUSDT")
    };
    let mut rows = vec![
        OrderRow {
            is_short: true,
            ..resting_buy(1, "BTCUSDT")
        },
        exit(2, false),
    ];
    let side = |rows: &[OrderRow]| join_side(rows, "BTCUSDT");
    assert_eq!(side(&rows), None);
    rows.push(exit(3, false));
    for _ in 0..2 {
        assert_eq!(side(&rows), Some(false));
        rows.reverse();
    }
    rows.push(exit(4, true));
    assert_eq!(side(&rows), Some(false));
    rows.push(exit(5, true));
    assert_eq!(side(&rows), None);
    rows[1].emulator = true;
    assert_eq!(side(&rows), Some(true));
    rows[1].emulator = false;
    rows[1].job_is_done = true;
    assert_eq!(side(&rows), Some(true));
    rows[3].immune_for_clicks = true;
    assert_eq!(side(&rows), None);
}

/// The order may switch to its hook, round to a tick or cross the spread before its first publication.
#[test]
fn a_visible_stop_follows_its_limit_and_strategy() {
    use super::types::StopEntry;
    use moon_core::session::order_lines::OrderLineStore;
    let buy = |uid, price| OrderRow {
        buy_price: price,
        strat_id: 7,
        ..resting_buy(uid, "BTCUSDT")
    };
    let click = |price| StopEntry {
        price,
        tick: 0.01,
        marketable: false,
        strategy: 7,
        hook: Some(11),
    };
    let matches = |entry: &StopEntry, row: &OrderRow| {
        let mut lines = OrderLineStore::default();
        lines.update(std::slice::from_ref(row), 0);
        lines.iter_market("BTCUSDT").any(|o| entry.matches(o))
    };
    let mut other = buy(3, 90.01);
    assert!(!matches(&click(90.0), &other));
    other.strat_id = 8;
    assert!(!matches(&click(90.008), &other));
    other.strat_id = 11;
    assert!(matches(&click(90.008), &other));
    let crossing = StopEntry {
        marketable: true,
        ..click(100.0)
    };
    assert!(!matches(&crossing, &other));
    other.fill_pct = 100.0;
    assert!(matches(&crossing, &other));
}
