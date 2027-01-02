//! Regression coverage for currency grouping and stable provider selection.

use super::*;

const CORE_A: CoreId = 1;
const CORE_B: CoreId = 2;
const CORE_C: CoreId = 3;
const EXCHANGE: ExchangeId = ExchangeId::new(4);

/// Build the smallest identified core fixture with explicit currency and readiness.
fn core(id: CoreId, currency: Option<&str>, ready: bool) -> ElectionCore<'_> {
    ElectionCore {
        id,
        exchange: Some(EXCHANGE),
        currency,
        ready,
        compact: None,
        partial: Some(false),
        silent: false,
    }
}

/// The same fixture with the core's Compact mode as its Ping reports it.
fn core_mode(id: CoreId, ready: bool, compact: Option<bool>) -> ElectionCore<'static> {
    ElectionCore {
        id,
        exchange: Some(EXCHANGE),
        currency: Some("USDT"),
        ready,
        compact,
        partial: Some(false),
        silent: false,
    }
}

/// A Compact core listed first must not become the group's provider while a full core is Ready:
/// every other core's catalog, prices and order rules would shrink to its at most 400 markets.
#[test]
fn a_ready_full_core_wins_over_a_compact_core_listed_first() {
    let (providers, mapping) = elect(
        &[
            core_mode(CORE_A, true, Some(true)),
            core_mode(CORE_B, true, Some(false)),
        ],
        &HashMap::new(),
    );
    assert_eq!(providers, HashMap::from([(key(Some("USDT")), CORE_B)]));
    assert_eq!(mapping, HashMap::from([(CORE_A, CORE_B), (CORE_B, CORE_B)]));
}

/// The current provider is sticky only within its rank: a full core that becomes Ready takes the
/// group from a Compact provider, and gives it back when it leaves.
#[test]
fn a_full_core_takes_the_group_from_a_compact_provider_and_gives_it_back() {
    let current = HashMap::from([(key(Some("USDT")), CORE_A)]);
    let (providers, _) = elect(
        &[
            core_mode(CORE_A, true, Some(true)),
            core_mode(CORE_B, true, Some(false)),
        ],
        &current,
    );
    assert_eq!(providers, HashMap::from([(key(Some("USDT")), CORE_B)]));
    let (providers, _) = elect(
        &[
            core_mode(CORE_A, true, Some(true)),
            core_mode(CORE_B, false, Some(false)),
        ],
        &providers,
    );
    assert_eq!(providers, HashMap::from([(key(Some("USDT")), CORE_A)]));
}

/// A build older than 7.73 N6 never reports the mode, and it is a full core: it must not lose the
/// group to a Compact core.
#[test]
fn an_unknown_mode_beats_a_compact_core() {
    let (providers, _) = elect(
        &[
            core_mode(CORE_A, true, Some(true)),
            core_mode(CORE_B, true, None),
        ],
        &HashMap::new(),
    );
    assert_eq!(providers, HashMap::from([(key(Some("USDT")), CORE_B)]));
}

/// Without a Compact core nothing moves: an incumbent whose mode is still unknown (an old build,
/// or a core before its first Ping) keeps the group against a core that already reported full.
#[test]
fn an_unknown_incumbent_keeps_the_group_against_a_confirmed_full_core() {
    let current = HashMap::from([(key(Some("USDT")), CORE_B)]);
    let (providers, _) = elect(
        &[
            core_mode(CORE_C, true, Some(false)),
            core_mode(CORE_B, true, None),
        ],
        &current,
    );
    assert_eq!(providers, HashMap::from([(key(Some("USDT")), CORE_B)]));
}

/// A Ready Compact core serves the group while the full one reconnects; a group of Compact cores
/// alone still elects one of them.
#[test]
fn a_ready_compact_core_beats_a_full_core_that_is_not_ready() {
    let (providers, _) = elect(
        &[
            core_mode(CORE_A, false, Some(false)),
            core_mode(CORE_B, true, Some(true)),
        ],
        &HashMap::new(),
    );
    assert_eq!(providers, HashMap::from([(key(Some("USDT")), CORE_B)]));
}

/// Construct expected keys independently of currency normalization.
fn key(currency: Option<&str>) -> ProviderKey {
    ProviderKey {
        exchange: EXCHANGE,
        currency: currency.map(Box::from),
    }
}

/// Merging currencies would route the USDC core to an incomplete USDT tape.
#[test]
fn usdt_usdt_usdc_elects_two_providers() {
    let (providers, mapping) = elect(
        &[
            core(CORE_A, Some("USDT"), true),
            core(CORE_B, Some("USDT"), true),
            core(CORE_C, Some("USDC"), true),
        ],
        &HashMap::new(),
    );
    assert_eq!(
        providers,
        HashMap::from([(key(Some("USDT")), CORE_A), (key(Some("USDC")), CORE_C)])
    );
    assert_eq!(
        mapping,
        HashMap::from([(CORE_A, CORE_A), (CORE_B, CORE_A), (CORE_C, CORE_C)])
    );
}

/// Electing per core would duplicate full tapes on single-currency setups.
#[test]
fn same_currency_elects_one_provider() {
    let (providers, mapping) = elect(
        &[
            core(CORE_A, Some("USDT"), true),
            core(CORE_B, Some("USDT"), true),
        ],
        &HashMap::new(),
    );
    assert_eq!(providers, HashMap::from([(key(Some("USDT")), CORE_A)]));
    assert_eq!(mapping, HashMap::from([(CORE_A, CORE_A), (CORE_B, CORE_A)]));
}

/// Treating blank currencies as distinct would add tapes before CoreBase arrives.
#[test]
fn all_unknown_currency_elects_one_provider() {
    let (providers, mapping) = elect(
        &[core(CORE_A, None, true), core(CORE_B, Some("  "), true)],
        &HashMap::new(),
    );
    assert_eq!(providers, HashMap::from([(key(None), CORE_A)]));
    assert_eq!(mapping, HashMap::from([(CORE_A, CORE_A), (CORE_B, CORE_A)]));
}

/// Choosing alphabetical currency before USDT would misroute an unknown core.
#[test]
fn unknown_currency_joins_the_usdt_group() {
    let (providers, mapping) = elect(
        &[
            core(CORE_A, Some("USDC"), true),
            core(CORE_B, Some("USDT"), true),
            core(CORE_C, None, true),
        ],
        &HashMap::new(),
    );
    assert_eq!(
        providers,
        HashMap::from([(key(Some("USDC")), CORE_A), (key(Some("USDT")), CORE_B)])
    );
    assert_eq!(
        mapping,
        HashMap::from([(CORE_A, CORE_A), (CORE_B, CORE_B), (CORE_C, CORE_B)])
    );
}

/// Input-order fallback would pick USDC instead of alphabetically earlier BTC.
#[test]
fn unknown_currency_joins_alphabetically_first_without_usdt() {
    let (providers, mapping) = elect(
        &[
            core(CORE_A, Some("USDC"), true),
            core(CORE_B, Some("BTC"), true),
            core(CORE_C, Some(" "), true),
        ],
        &HashMap::new(),
    );
    assert_eq!(
        providers,
        HashMap::from([(key(Some("USDC")), CORE_A), (key(Some("BTC")), CORE_B)])
    );
    assert_eq!(mapping[&CORE_C], CORE_B);
}

/// Missing normalization would create two subscriptions for the same account currency.
#[test]
fn currency_is_trimmed_and_case_folded() {
    assert_eq!(normalize_currency("usdc "), Some(Box::from("USDC")));
    assert_eq!(normalize_currency("usdc "), normalize_currency("USDC"));
    assert_eq!(normalize_currency("  "), None);
    let (providers, mapping) = elect(
        &[
            core(CORE_A, Some("usdc "), true),
            core(CORE_B, Some("USDC"), true),
        ],
        &HashMap::new(),
    );
    assert_eq!(providers, HashMap::from([(key(Some("USDC")), CORE_A)]));
    assert_eq!(mapping[&CORE_B], CORE_A);
}

/// Looking up only the new key would flip a healthy provider when CoreBase arrives.
#[test]
fn ready_current_provider_kept_when_key_gains_currency() {
    let (providers, mapping) = elect(
        &[
            core(CORE_A, Some("USDT"), true),
            core(CORE_B, Some("USDT"), true),
        ],
        &HashMap::from([(key(None), CORE_B)]),
    );
    assert_eq!(providers, HashMap::from([(key(Some("USDT")), CORE_B)]));
    assert_eq!(mapping, HashMap::from([(CORE_A, CORE_B), (CORE_B, CORE_B)]));
}

/// Ignoring the DEX discriminator would merge independent market universes.
#[test]
fn different_dex_on_same_code_stays_separate() {
    let mut first = core(CORE_A, Some("USDT"), true);
    first.exchange = Some(ExchangeId::with_dex(4, "DEX_A"));
    let mut second = core(CORE_B, Some("USDT"), true);
    second.exchange = Some(ExchangeId::with_dex(4, "DEX_B"));
    let (providers, mapping) = elect(&[first, second], &HashMap::new());
    assert_eq!(providers.len(), 2);
    assert_eq!(mapping, HashMap::from([(CORE_A, CORE_A), (CORE_B, CORE_B)]));
}

/// Keeping a non-ready provider would bypass the required first-core fallback.
#[test]
fn not_ready_group_falls_back_to_first_core() {
    let (providers, mapping) = elect(
        &[
            core(CORE_B, Some("USDT"), false),
            core(CORE_A, Some("USDT"), false),
        ],
        &HashMap::from([(key(Some("USDT")), CORE_A)]),
    );
    assert_eq!(providers, HashMap::from([(key(Some("USDT")), CORE_B)]));
    assert_eq!(mapping, HashMap::from([(CORE_A, CORE_B), (CORE_B, CORE_B)]));
}

/// Keeping an unavailable provider would prevent failover to the first Ready core.
#[test]
fn first_ready_core_replaces_non_ready_current_provider() {
    let (providers, mapping) = elect(
        &[
            core(CORE_A, Some("USDT"), false),
            core(CORE_C, Some("USDT"), true),
            core(CORE_B, Some("USDT"), true),
        ],
        &HashMap::from([(key(Some("USDT")), CORE_A)]),
    );
    assert_eq!(providers, HashMap::from([(key(Some("USDT")), CORE_C)]));
    assert_eq!(mapping[&CORE_A], CORE_C);
}

/// Reusing a current provider from another group would cross currency boundaries.
#[test]
fn tie_breaks_by_core_order_when_the_current_provider_left_the_group() {
    let (providers, mapping) = elect(
        &[
            core(CORE_C, Some("USDT"), true),
            core(CORE_A, Some("USDT"), true),
            core(CORE_B, Some("USDC"), true),
        ],
        &HashMap::from([(key(Some("USDT")), CORE_B)]),
    );
    assert_eq!(
        providers,
        HashMap::from([(key(Some("USDT")), CORE_C), (key(Some("USDC")), CORE_B)])
    );
    assert_eq!(mapping[&CORE_A], CORE_C);
}

/// A provider moving currencies must not displace that group's healthy retained tape.
#[test]
fn exact_key_provider_beats_a_provider_moving_in() {
    let (providers, mapping) = elect(
        &[
            core(CORE_A, Some("USDC"), true),
            core(CORE_B, Some("USDC"), true),
        ],
        &HashMap::from([(key(Some("USDT")), CORE_A), (key(Some("USDC")), CORE_B)]),
    );
    assert_eq!(providers, HashMap::from([(key(Some("USDC")), CORE_B)]));
    assert_eq!(mapping, HashMap::from([(CORE_A, CORE_B), (CORE_B, CORE_B)]));
}

/// An unidentified core must neither get a provider nor supply a fallback currency.
#[test]
fn unidentified_cores_are_skipped() {
    let mut unidentified = core(CORE_A, Some("USDT"), true);
    unidentified.exchange = None;
    let (providers, mapping) = elect(&[unidentified, core(CORE_B, None, true)], &HashMap::new());
    assert_eq!(providers, HashMap::from([(key(None), CORE_B)]));
    assert_eq!(mapping, HashMap::from([(CORE_B, CORE_B)]));
}

/// Markets as the assignment takes them.
fn markets(names: &[&str]) -> HashSet<Box<str>> {
    names.iter().map(|name| Box::from(*name)).collect()
}

/// Every market goes to exactly one core holding it, and a market two cores hold is not taken
/// twice: that is the whole point of deduplicating a Compact-only group.
#[test]
fn each_market_goes_to_one_core_that_holds_it() {
    let cores = [
        (CORE_A, markets(&["BTC", "ACE", "SOL"])),
        (CORE_B, markets(&["BTC", "ETH"])),
    ];
    let owners = assign_markets(&cores, &HashMap::new());
    assert_eq!(owners.len(), 4);
    assert_eq!(owners[&Box::from("ACE")], CORE_A);
    assert_eq!(owners[&Box::from("ETH")], CORE_B);
    // BTC goes with the core that covers the most, so fewer cores are subscribed.
    assert_eq!(owners[&Box::from("BTC")], CORE_A);
}

/// A core whose markets another core already covers gets nothing, so it is not subscribed at all.
#[test]
fn a_core_covered_by_another_gets_nothing() {
    let cores = [
        (CORE_A, markets(&["BTC", "ACE"])),
        (CORE_B, markets(&["BTC", "ACE", "SOL"])),
    ];
    let owners = assign_markets(&cores, &HashMap::new());
    assert!(owners.values().all(|&owner| owner == CORE_B));
}

/// A core that covers what several owners split takes all of it: the fewest subscribed cores win
/// over keeping owners in place, since every subscribed core sends its whole tape anyway.
#[test]
fn a_core_covering_everything_takes_the_group_from_split_owners() {
    let current = HashMap::from([
        (Box::from("BTC"), CORE_A),
        (Box::from("ACE"), CORE_B),
        (Box::from("SOL"), CORE_B),
    ]);
    let cores = [
        (CORE_A, markets(&["BTC"])),
        (CORE_B, markets(&["ACE", "SOL"])),
        (CORE_C, markets(&["BTC", "ACE", "SOL"])),
    ];
    let owners = assign_markets(&cores, &current);
    assert!(owners.values().all(|&owner| owner == CORE_C));
}

/// Between cores holding as many markets, the current owner keeps them, so an unchanged pass moves
/// nothing whatever the session order — a move costs both cores a resubscription.
#[test]
fn a_tie_keeps_the_current_owner() {
    let current = HashMap::from([(Box::from("BTC"), CORE_B), (Box::from("ACE"), CORE_B)]);
    let cores = [
        (CORE_A, markets(&["BTC", "ACE"])),
        (CORE_B, markets(&["BTC", "ACE"])),
    ];
    let owners = assign_markets(&cores, &current);
    assert!(owners.values().all(|&owner| owner == CORE_B));
}

/// A market its owner no longer holds goes to a core that does.
#[test]
fn a_market_its_owner_lost_moves_to_a_core_that_holds_it() {
    let current = HashMap::from([(Box::from("BTC"), CORE_B), (Box::from("ACE"), CORE_B)]);
    let cores = [(CORE_A, markets(&["ACE"])), (CORE_B, markets(&["BTC"]))];
    let owners = assign_markets(&cores, &current);
    assert_eq!(owners[&Box::from("BTC")], CORE_B);
    assert_eq!(owners[&Box::from("ACE")], CORE_A);
}

/// On a tie the earlier core in session order wins, so the assignment does not depend on hashing.
#[test]
fn a_tie_goes_to_the_earlier_core() {
    let cores = [(CORE_B, markets(&["ACE"])), (CORE_A, markets(&["ACE"]))];
    assert_eq!(
        assign_markets(&cores, &HashMap::new())[&Box::from("ACE")],
        CORE_B
    );
}

/// Two Hyperliquid spot cores of one account currency, one on the Crypto book and one on Predict,
/// list disjoint markets. MoonBot names no deployer on spot, so their venue identities are equal;
/// grouped by it, the Predict core would read the Crypto core's catalogue and prices.
#[test]
fn spot_crypto_and_predict_books_elect_separate_providers() {
    use crate::venue::market::{CoreMarket, SpotBook};
    let spot = ExchangeId::new(12);
    let crypto = CoreMarket::Spot(SpotBook::Crypto);
    let predict = CoreMarket::Spot(SpotBook::Predict);
    let cores = [
        ElectionCore {
            id: CORE_A,
            exchange: Some(provider_identity(spot, Some(&crypto))),
            currency: Some("USDC"),
            ready: true,
            compact: None,
            partial: Some(false),
            silent: false,
        },
        ElectionCore {
            id: CORE_B,
            exchange: Some(provider_identity(spot, Some(&predict))),
            currency: Some("USDC"),
            ready: true,
            compact: None,
            partial: Some(false),
            silent: false,
        },
    ];
    let (_, mapping) = elect(&cores, &HashMap::new());
    assert_eq!(mapping.get(&CORE_B), Some(&CORE_B));
    assert_eq!(mapping.get(&CORE_A), Some(&CORE_A));
    assert_eq!(
        provider_identity(spot, Some(&crypto)),
        spot,
        "the Crypto book keeps the identity every existing group is keyed by"
    );
}

/// Readiness through the grace, as `reconcile_providers` reads it.
fn ready(lapses: &mut ReadyLapses, core: CoreId, ready: bool, serving: bool, now: Instant) -> bool {
    lapses.election_ready(core, ready, serving, now)
}

/// One election pass over A (the group's provider) and B (Ready), with A's status and the time
/// both fed through the grace, as `reconcile_providers` does.
fn pass_with_grace(
    lapses: &mut ReadyLapses,
    current: &HashMap<ProviderKey, CoreId>,
    a_ready: bool,
    now: Instant,
) -> CoreId {
    let serving = |core: CoreId| current.values().any(|provider| *provider == core);
    let cores = [
        core(
            CORE_A,
            Some("USDT"),
            ready(lapses, CORE_A, a_ready, serving(CORE_A), now),
        ),
        core(
            CORE_B,
            Some("USDT"),
            ready(lapses, CORE_B, true, serving(CORE_B), now),
        ),
    ];
    let (providers, _) = elect(&cores, current);
    *providers.values().next().expect("one group")
}

/// A provider whose link drops for less than the grace keeps its group: the core that would take
/// over starts with empty rings, so a blip must not wipe every open chart of the group.
#[test]
fn a_provider_that_lapses_keeps_its_group_until_the_grace_runs_out() {
    let mut lapses = ReadyLapses::default();
    let t0 = Instant::now();
    let mut current = HashMap::new();
    current.insert(
        ProviderKey {
            exchange: EXCHANGE,
            currency: Some("USDT".into()),
        },
        CORE_A,
    );
    assert_eq!(pass_with_grace(&mut lapses, &current, true, t0), CORE_A);
    let lapse = t0 + Duration::from_secs(1);
    assert_eq!(pass_with_grace(&mut lapses, &current, false, lapse), CORE_A);
    assert_eq!(
        pass_with_grace(
            &mut lapses,
            &current,
            false,
            lapse + FAILOVER_GRACE - Duration::from_millis(1),
        ),
        CORE_A,
        "the grace runs from the first pass that saw the lapse, not from each pass"
    );
    assert_eq!(
        pass_with_grace(&mut lapses, &current, false, lapse + FAILOVER_GRACE),
        CORE_B,
        "past the grace the group fails over as before"
    );
}

/// A provider back within the grace starts its next lapse with a full grace again.
#[test]
fn a_provider_back_in_time_gets_a_fresh_grace_on_its_next_lapse() {
    let mut lapses = ReadyLapses::default();
    let t0 = Instant::now();
    assert!(ready(&mut lapses, CORE_A, true, true, t0));
    assert!(ready(
        &mut lapses,
        CORE_A,
        false,
        true,
        t0 + Duration::from_secs(1)
    ));
    assert!(ready(
        &mut lapses,
        CORE_A,
        true,
        true,
        t0 + Duration::from_secs(2)
    ));
    let second = t0 + Duration::from_secs(10);
    assert!(ready(&mut lapses, CORE_A, false, true, second));
    assert!(ready(
        &mut lapses,
        CORE_A,
        false,
        true,
        second + FAILOVER_GRACE - Duration::from_millis(1)
    ));
}

/// The grace protects a tape that exists: a core never seen Ready (a starting one) and a lapsed
/// core that serves no group are not Ready to the election, so neither wins a group it cannot
/// serve.
#[test]
fn only_a_serving_core_once_ready_is_held() {
    let mut lapses = ReadyLapses::default();
    let t0 = Instant::now();
    assert!(!ready(&mut lapses, CORE_A, false, true, t0));
    assert!(ready(&mut lapses, CORE_B, true, false, t0));
    assert!(!ready(
        &mut lapses,
        CORE_B,
        false,
        false,
        t0 + Duration::from_millis(1)
    ));
}

/// A core removed from the session and added back under its id starts as never Ready.
#[test]
fn a_removed_core_forgets_its_readiness() {
    let mut lapses = ReadyLapses::default();
    let t0 = Instant::now();
    assert!(ready(&mut lapses, CORE_A, true, true, t0));
    lapses.retain(|core| core != CORE_A);
    assert!(!ready(
        &mut lapses,
        CORE_A,
        false,
        true,
        t0 + Duration::from_millis(1)
    ));
}

/// The same fixture marked silent or not, as `silence::SilentProviders` reports it.
fn core_silent(id: CoreId, compact: Option<bool>, silent: bool) -> ElectionCore<'static> {
    ElectionCore {
        partial: Some(false),
        silent,
        ..core_mode(id, true, compact)
    }
}

/// A silent provider loses its group to another Ready core of its kind, though the current
/// provider is otherwise sticky: #1650 kept every Binance chart empty for the terminal's whole
/// life because a core that sent nothing stayed Ready and so stayed elected.
#[test]
fn a_silent_provider_loses_its_group_to_another_ready_core() {
    let current = HashMap::from([(key(Some("USDT")), CORE_A)]);
    let (providers, mapping) = elect(
        &[
            core_silent(CORE_A, None, true),
            core_silent(CORE_B, None, false),
        ],
        &current,
    );
    assert_eq!(providers, HashMap::from([(key(Some("USDT")), CORE_B)]));
    assert_eq!(mapping, HashMap::from([(CORE_A, CORE_B), (CORE_B, CORE_B)]));
}

/// A silent full core keeps its group against a Compact core: its mark outlives a quiet spell
/// (an account-only core cannot prove itself), and handing the group to a Compact core would
/// empty every chart outside its whitelist for the rest of the session.
#[test]
fn a_silent_full_core_keeps_its_group_against_a_compact_core() {
    let current = HashMap::from([(key(Some("USDT")), CORE_A)]);
    let (providers, _) = elect(
        &[
            core_silent(CORE_A, Some(false), true),
            core_silent(CORE_B, Some(true), false),
        ],
        &current,
    );
    assert_eq!(providers, HashMap::from([(key(Some("USDT")), CORE_A)]));
}

/// Between Compact cores the mark moves the group like between full ones.
#[test]
fn a_silent_compact_provider_loses_to_a_live_compact_core() {
    let current = HashMap::from([(key(Some("USDT")), CORE_A)]);
    let (providers, _) = elect(
        &[
            core_silent(CORE_A, Some(true), true),
            core_silent(CORE_B, Some(true), false),
        ],
        &current,
    );
    assert_eq!(providers, HashMap::from([(key(Some("USDT")), CORE_B)]));
}

/// A silent core still serves when no other core is Ready: a lapsed sibling must not take the
/// group, and the silent one may only be quiet.
#[test]
fn a_silent_core_keeps_the_group_when_no_other_core_is_ready() {
    let (providers, _) = elect(
        &[
            core_mode(CORE_A, false, None),
            core_silent(CORE_B, None, true),
        ],
        &HashMap::new(),
    );
    assert_eq!(providers, HashMap::from([(key(Some("USDT")), CORE_B)]));
}

/// When every Ready core is silent the group keeps its current provider: on a venue whose whole
/// stream is quiet, rotating would cost each core's tape in turn and gain nothing.
#[test]
fn an_all_silent_group_keeps_its_current_provider() {
    let current = HashMap::from([(key(Some("USDT")), CORE_B)]);
    let (providers, _) = elect(
        &[
            core_silent(CORE_A, None, true),
            core_silent(CORE_B, None, true),
            core_silent(CORE_C, Some(true), true),
        ],
        &current,
    );
    assert_eq!(providers, HashMap::from([(key(Some("USDT")), CORE_B)]));
}

/// A fixture of one kind: Compact, or a full core that leaves most of its trades out.
fn core_kind(id: CoreId, compact: bool, partial: bool, silent: bool) -> ElectionCore<'static> {
    ElectionCore {
        partial: Some(partial),
        silent,
        ..core_mode(id, true, Some(compact))
    }
}

/// The provider `cores` elect for the group core A holds.
fn elected_from_a(cores: &[ElectionCore<'_>]) -> Option<CoreId> {
    let current = HashMap::from([(key(Some("USDT")), CORE_A)]);
    elect(cores, &current).0.get(&key(Some("USDT"))).copied()
}

/// A partial core yields the group only to a full one: neither a silent full core (its mark may
/// outlive the silence by hours) nor a Compact one may lose the group to it or take it from it.
#[test]
fn a_partial_core_ranks_between_the_full_and_the_compact_ones() {
    let full = || core_kind(CORE_B, false, false, false);
    assert_eq!(
        elected_from_a(&[core_kind(CORE_A, false, true, false), full()]),
        Some(CORE_B)
    );
    assert_eq!(
        elected_from_a(&[
            core_kind(CORE_A, false, false, true),
            core_kind(CORE_B, false, true, false),
        ]),
        Some(CORE_A),
        "a silent full core keeps its group"
    );
    assert_eq!(
        elected_from_a(&[
            core_kind(CORE_A, false, true, true),
            core_kind(CORE_B, true, false, false),
        ]),
        Some(CORE_A),
        "a full catalog is not handed to a Compact core"
    );
    assert_eq!(
        elected_from_a(&[
            core_kind(CORE_A, true, true, false),
            core_kind(CORE_B, true, false, false),
        ]),
        Some(CORE_A),
        "the list does not reorder Compact cores"
    );
}

/// A core joins before its settings do. Taking the seat on that guess from a partial provider, or
/// losing it on the guess to a known full core, would cost the group its tape and then maybe again.
#[test]
fn a_core_that_has_not_said_yet_takes_nothing_and_loses_nothing() {
    let unknown = |id| ElectionCore {
        partial: None,
        ..core_kind(id, false, false, false)
    };
    let partial = core_kind(CORE_A, false, true, false);
    assert_eq!(elected_from_a(&[partial, unknown(CORE_B)]), Some(CORE_A));
    let full = core_kind(CORE_B, false, false, false);
    assert_eq!(elected_from_a(&[unknown(CORE_A), full]), Some(CORE_A));
    let partial = core_kind(CORE_B, false, true, false);
    assert_eq!(elected_from_a(&[partial, unknown(CORE_C)]), Some(CORE_C));
}

/// Exactly half still keeps the seat, entries that name no market do not count, and the text is
/// read in any case and spacing.
#[test]
fn a_list_leaves_most_out_only_past_half_of_the_cores_markets() {
    let tickers = ["BTC", "ETH", "SOL", "XAU"].map(String::from);
    assert!(!leaves_most_out("BTC,ETH", &tickers));
    assert!(!leaves_most_out("BTC,ETH,ETH,LUNA,FTT", &tickers));
    assert!(leaves_most_out(" btc, Eth ,SOL", &tickers));
    assert!(!leaves_most_out("BTC", &[]));
}
