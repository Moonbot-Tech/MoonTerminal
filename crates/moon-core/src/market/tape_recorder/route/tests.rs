use super::*;

fn set(markets: &[&str]) -> HashSet<Box<str>> {
    markets.iter().map(|m| Box::from(*m)).collect()
}

fn wanted(markets: &[&str]) -> BTreeSet<String> {
    markets.iter().map(|m| (*m).to_string()).collect()
}

fn compact(id: CoreId, catalog: &HashSet<Box<str>>) -> Candidate<'_> {
    Candidate {
        id,
        compact: Some(true),
        catalog: Some(catalog),
        running: false,
    }
}

fn routed(pairs: &[(&str, CoreId)]) -> HashMap<String, CoreId> {
    pairs.iter().map(|(m, c)| ((*m).to_string(), *c)).collect()
}

/// A core that loads every market records them all, whatever the Compact cores around it load,
/// and a running one is kept rather than traded for another full core of a lower id.
#[test]
fn a_full_core_records_every_pair_and_a_running_one_stays() {
    let a = set(&["XUSDT", "YUSDT"]);
    let full = |id, running| Candidate {
        id,
        compact: None,
        catalog: None,
        running,
    };
    let markets = wanted(&["XUSDT", "ZUSDT"]);
    let none = HashMap::new();
    assert_eq!(
        route(&[compact(1, &a), full(5, false)], &markets, &none),
        routed(&[("XUSDT", 5), ("ZUSDT", 5)])
    );
    assert_eq!(
        route(&[full(2, false), full(5, true)], &markets, &none),
        routed(&[("XUSDT", 5), ("ZUSDT", 5)])
    );
}

/// Only Compact cores: each pair goes to a core that loads it, over as few cores as cover them,
/// and a pair none of them loads gets no donor.
#[test]
fn compact_cores_split_the_pairs_over_the_fewest_cores() {
    let a = set(&["XUSDT", "YUSDT"]);
    let b = set(&["ZUSDT"]);
    let c = set(&["XUSDT", "YUSDT", "ZUSDT"]);
    let none = HashMap::new();
    assert_eq!(
        route(
            &[compact(1, &a), compact(2, &b)],
            &wanted(&["XUSDT", "ZUSDT", "QUSDT"]),
            &none
        ),
        routed(&[("XUSDT", 1), ("ZUSDT", 2)])
    );
    assert_eq!(
        route(
            &[compact(1, &a), compact(2, &b), compact(3, &c)],
            &wanted(&["XUSDT", "YUSDT", "ZUSDT"]),
            &none
        ),
        routed(&[("XUSDT", 3), ("YUSDT", 3), ("ZUSDT", 3)])
    );
}

/// Two Compact cores that load the same pairs: the current route holds, so a pass over unchanged
/// lists does not reseed a recording on another core.
#[test]
fn an_equal_choice_keeps_the_current_route() {
    let a = set(&["XUSDT", "YUSDT"]);
    let b = set(&["XUSDT", "YUSDT"]);
    let current: HashMap<Box<str>, CoreId> =
        [(Box::from("XUSDT"), 2), (Box::from("YUSDT"), 2)].into();
    assert_eq!(
        route(
            &[compact(1, &a), compact(2, &b)],
            &wanted(&["XUSDT", "YUSDT"]),
            &current
        ),
        routed(&[("XUSDT", 2), ("YUSDT", 2)])
    );
}

/// A core whose mode is not known yet — just restarted, its Ping still to come — does not take
/// the pairs from a running Compact donor; with no Compact donor running it is taken as the full
/// core it is on builds that never report the mode.
#[test]
fn an_unknown_mode_does_not_tear_down_a_running_compact_donor() {
    let a = set(&["XUSDT"]);
    let unknown = || Candidate {
        id: 1,
        compact: None,
        catalog: None,
        running: false,
    };
    let running = || Candidate {
        running: true,
        ..compact(2, &a)
    };
    let current: HashMap<Box<str>, CoreId> = [(Box::from("XUSDT"), 2)].into();
    // The pair the running Compact donor loads stays with it; one it does not load goes to the
    // core of unknown mode, which is full on a build that never reports the mode.
    assert_eq!(
        route(
            &[unknown(), running()],
            &wanted(&["XUSDT", "ZUSDT"]),
            &current
        ),
        routed(&[("XUSDT", 2), ("ZUSDT", 1)])
    );
    assert_eq!(
        route(
            &[unknown(), compact(2, &a)],
            &wanted(&["XUSDT"]),
            &HashMap::new()
        ),
        routed(&[("XUSDT", 1)])
    );
}

/// A Compact core whose list has not arrived is not handed a pair it may not load.
#[test]
fn a_compact_core_without_its_list_records_nothing() {
    let unknown = Candidate {
        id: 1,
        compact: Some(true),
        catalog: None,
        running: true,
    };
    assert!(route(&[unknown], &wanted(&["XUSDT"]), &HashMap::new()).is_empty());
}
