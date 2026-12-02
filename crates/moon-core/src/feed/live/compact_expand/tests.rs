use super::*;

const YES: Option<bool> = Some(true);

/// Whether one confirmed change asks for an expansion, on a core that can also restart.
fn asks<'a>(
    watch: &mut WhitelistWatch,
    whitelists: impl Iterator<Item = &'a str>,
    eligible: Option<bool>,
) -> bool {
    watch.observe(whitelists, eligible, true).expand
}

/// A watch holding `first` as its baseline, after the full snapshot every connection starts with.
fn watch_after(first: &[&str]) -> WhitelistWatch {
    let mut watch = WhitelistWatch::default();
    watch.note_full_snapshot();
    assert!(
        !asks(&mut watch, first.iter().copied(), YES),
        "the first set is a baseline"
    );
    watch
}

#[test]
fn a_new_coin_in_a_checked_whitelist_asks_for_expansion() {
    let mut watch = watch_after(&["BTC ETH", "SOL"]);
    assert!(asks(&mut watch, ["BTC ETH", "SOL,ACE"].into_iter(), YES));
    watch.settled(true);
    // The same set again is not a second gain.
    assert!(!asks(&mut watch, ["BTC ETH", "SOL,ACE"].into_iter(), YES));
}

/// The core never unloads a market, so neither a removal nor a re-spelling has anything to load.
#[test]
fn removing_or_respelling_a_coin_does_not_ask() {
    let mut watch = watch_after(&["BTC, ETH", "sol"]);
    assert!(!asks(&mut watch, ["BTC", "SOL"].into_iter(), YES));
    assert!(!asks(&mut watch, ["btc;SOL"].into_iter(), YES));
}

/// A coin moving between two checked strategies is not new to the core.
#[test]
fn a_coin_moving_between_strategies_does_not_ask() {
    let mut watch = watch_after(&["BTC", "ETH"]);
    assert!(!asks(&mut watch, ["BTC ETH", ""].into_iter(), YES));
}

/// Unchecking a strategy drops its coins from the set; checking it again brings them back, and the
/// core, which reads only checked strategies, may never have loaded them.
#[test]
fn checking_a_strategy_again_asks() {
    let mut watch = watch_after(&["BTC", "ACE"]);
    assert!(!asks(&mut watch, ["BTC"].into_iter(), YES));
    assert!(asks(&mut watch, ["BTC", "ACE"].into_iter(), YES));
}

/// moonproto empties its strategy list on a hard reconnect before the core resends it; the resent
/// list is the same one, not an edit.
#[test]
fn an_empty_list_is_never_the_baseline() {
    let mut watch = WhitelistWatch::default();
    assert!(!asks(&mut watch, std::iter::empty(), YES));
    assert!(
        !asks(&mut watch, ["BTC ETH"].into_iter(), YES),
        "the first real list is the baseline"
    );
    assert!(!asks(&mut watch, std::iter::empty(), YES));
    assert!(!asks(&mut watch, ["BTC ETH"].into_iter(), YES));
}

/// A failed request leaves the coins unloaded; the next strategy change must ask for them again.
#[test]
fn a_failed_request_is_asked_again_on_the_next_change() {
    let mut watch = watch_after(&["BTC"]);
    assert!(asks(&mut watch, ["BTC ACE"].into_iter(), YES));
    watch.settled(false);
    assert!(asks(&mut watch, ["BTC ACE", "ETH"].into_iter(), YES));
    watch.settled(true);
    assert!(!asks(&mut watch, ["BTC ACE", "ETH"].into_iter(), YES));
}

/// Before the first Ping says whether the core is Compact, a gained coin stays new.
#[test]
fn an_unknown_mode_keeps_the_gain_for_later() {
    let mut watch = watch_after(&["BTC"]);
    assert!(!asks(&mut watch, ["BTC ACE"].into_iter(), None));
    assert!(asks(&mut watch, ["BTC ACE"].into_iter(), YES));
}

#[test]
fn an_ineligible_core_never_asks_and_keeps_its_baseline_current() {
    let mut watch = watch_after(&["BTC"]);
    assert!(!asks(&mut watch, ["BTC ACE"].into_iter(), Some(false)));
    assert!(!asks(&mut watch, ["BTC ACE"].into_iter(), YES));
}

/// A coin dropped from every checked whitelist stays loaded until the core restarts: the change
/// offers that restart, naming the coin, and asks for no expansion.
#[test]
fn a_coin_left_every_whitelist_offers_a_restart() {
    let mut watch = watch_after(&["BTC ETH", "SOL ACE"]);
    let change = watch.observe(["BTC", "sol"].into_iter(), YES, true);
    assert_eq!(
        change,
        WhitelistChange {
            expand: false,
            unloaded: vec!["ACE".to_string(), "ETH".to_string()],
        }
    );
    // Already offered: the same list again offers nothing new.
    assert_eq!(
        watch.observe(["BTC", "SOL"].into_iter(), YES, true),
        WhitelistChange::default()
    );
}

/// A coin moving to another checked strategy never left the core's set.
#[test]
fn a_coin_moving_between_strategies_offers_nothing() {
    let mut watch = watch_after(&["BTC", "ETH"]);
    assert!(
        watch
            .observe(["BTC ETH", ""].into_iter(), YES, true)
            .unloaded
            .is_empty()
    );
}

/// A core that cannot restart on request gets no offer — the button would do nothing — but its
/// baseline still follows the edit, so a later re-add asks for the coin again.
#[test]
fn a_core_without_the_restart_request_is_offered_nothing() {
    let mut watch = watch_after(&["BTC ACE"]);
    assert!(
        watch
            .observe(["BTC"].into_iter(), YES, false)
            .unloaded
            .is_empty()
    );
    assert!(watch.observe(["BTC ACE"].into_iter(), YES, false).expand);
}

/// A fresh client can see strategies before the core's full snapshot lands; a smaller list then
/// is not an edit: no offer, and the baseline keeps the coins so the full list that follows is
/// neither a loss nor a gain.
#[test]
fn a_list_before_the_first_full_snapshot_offers_nothing() {
    let mut watch = WhitelistWatch::default();
    assert_eq!(
        watch.observe(["BTC", "ACE", "SOL"].into_iter(), YES, true),
        WhitelistChange::default(),
        "the first set is a baseline"
    );
    assert_eq!(
        watch.observe(["ACE"].into_iter(), YES, true),
        WhitelistChange::default(),
        "a partial list is not a narrowing"
    );
    watch.note_full_snapshot();
    assert_eq!(
        watch.observe(["BTC", "ACE", "SOL"].into_iter(), YES, true),
        WhitelistChange::default(),
        "the full list restates the baseline"
    );
    // Complete again, so a real edit offers again.
    assert_eq!(
        watch
            .observe(["BTC", "ACE"].into_iter(), YES, true)
            .unloaded,
        vec!["SOL".to_string()]
    );
}

/// moonproto never clears the list mid-session, so an empty list is the operator unchecking every
/// strategy; it must not switch restart offers off for the rest of the connection.
#[test]
fn unchecking_every_strategy_keeps_later_losses_offered() {
    let mut watch = watch_after(&["BTC", "ACE"]);
    assert_eq!(
        watch.observe(std::iter::empty(), YES, true),
        WhitelistChange::default()
    );
    assert_eq!(
        watch.observe(["BTC", "ACE"].into_iter(), YES, true),
        WhitelistChange::default()
    );
    assert_eq!(
        watch.observe(["BTC"].into_iter(), YES, true).unloaded,
        vec!["ACE".to_string()]
    );
}

/// N8 is the first build with the request; N6 and N7 already report Compact in Ping.
#[test]
fn only_a_build_from_7_73_n8_supports_the_request() {
    assert!(supports_expand(Some(773), Some("N8")));
    assert!(supports_expand(Some(773), Some("N12")));
    assert!(supports_expand(Some(774), Some("")));
    assert!(supports_expand(Some(774), None));
    assert!(!supports_expand(Some(773), Some("N7")));
    assert!(!supports_expand(Some(773), Some("")), "the 7.73 release");
    assert!(!supports_expand(Some(773), None), "no letter reported");
    assert!(!supports_expand(Some(773), Some("L9")));
    assert!(!supports_expand(Some(772), Some("N9")));
    assert!(!supports_expand(None, Some("N8")));
}

#[test]
fn the_compact_flag_survives_the_gap_after_a_reconnect() {
    let mut flag = CompactFlag::default();
    let mut health = moonproto::state::KernelHealth::default();
    assert_eq!(flag.read(&health), None, "no Ping yet");
    health.extreme_memory_mode = Some(true);
    assert_eq!(flag.read(&health), Some(true));
    health.extreme_memory_mode = None;
    assert_eq!(flag.read(&health), Some(true), "reset by a reconnect");
    health.extreme_memory_mode = Some(false);
    assert_eq!(flag.read(&health), Some(false));
}

#[test]
fn eligibility_needs_both_compact_and_a_supporting_build() {
    assert_eq!(eligibility(None, true), None);
    assert_eq!(eligibility(Some(false), true), Some(false));
    assert_eq!(eligibility(Some(true), false), Some(false));
    assert_eq!(eligibility(Some(true), true), Some(true));
}

fn result(kind: EngineActionKind, success: bool) -> EngineActionResult {
    EngineActionResult {
        kind,
        success,
        error_code: 0,
        error_msg: String::new(),
    }
}

#[test]
fn only_an_empty_successful_expansion_skips_the_toast() {
    let expand = |added| EngineActionKind::ExpandCompactMarkets { added };
    assert!(!toasts(&result(expand(Some(0)), true)));
    assert!(toasts(&result(expand(Some(3)), true)));
    assert!(toasts(&result(expand(None), false)));
    assert!(toasts(&result(EngineActionKind::CancelAllOrders, true)));
}
