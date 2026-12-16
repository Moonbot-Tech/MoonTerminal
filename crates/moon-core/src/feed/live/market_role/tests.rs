use super::*;

/// `market_role.rs:MarketRoleState::default` pre-filling an account-only desired plan would make
/// the first coordinator assignment a no-op and leave unsolicited TradesStream packets flowing.
#[test]
fn first_account_only_assignment_is_actionable_and_repeats_are_idempotent() {
    let mut role = MarketRoleState::default();

    assert!(role.update(false, Vec::new(), Vec::new(), None));
    assert!(!role.update(false, Vec::new(), Vec::new(), None));
}

/// `market_role.rs:begin_client` clearing `desired` would lose the coordinator's only
/// account-only assignment after a failed Init and application-level retry.
#[test]
fn a_new_client_reapplies_the_retained_complete_plan() {
    let mut role = MarketRoleState {
        desired: Some(MarketPlan::new(false, Vec::new(), Vec::new(), None)),
        applied: Some(MarketPlan::new(false, Vec::new(), Vec::new(), None)),
        ..Default::default()
    };
    role.begin_client();

    assert!(role.applied.is_none());
    assert!(role.needs_apply());
}

/// A failed subscribe must not be recorded as applied, or the next drain never retries the book.
#[test]
fn reconcile_orderbook_subs_omits_a_failed_subscribe_so_the_next_pass_retries() {
    let desired = vec!["BTCUSDT".to_string(), "ETHUSDT".to_string()];
    let applied: Vec<String> = Vec::new();
    let live =
        super::reconcile_orderbook_subs(&desired, &applied, |market| market == "BTCUSDT", |_| true);
    assert_eq!(live, vec!["BTCUSDT".to_string()]);
}

/// A failed unsubscribe must stay applied, otherwise the book is left subscribed with nothing
/// that will try to drop it again.
#[test]
fn reconcile_orderbook_subs_keeps_a_failed_unsubscribe() {
    let desired = vec!["BTCUSDT".to_string()];
    let applied = vec!["BTCUSDT".to_string(), "ETHUSDT".to_string()];
    let live =
        super::reconcile_orderbook_subs(&desired, &applied, |_| true, |market| market != "ETHUSDT");
    assert_eq!(live, vec!["BTCUSDT".to_string(), "ETHUSDT".to_string()]);
}

/// Both sides succeeding must produce the desired set, sorted, so `needs_apply` can go idle.
#[test]
fn reconcile_orderbook_subs_matches_desired_when_every_call_succeeds() {
    let desired = vec!["AA".to_string(), "BB".to_string()];
    let applied = vec!["BB".to_string(), "CC".to_string()];
    let live = super::reconcile_orderbook_subs(&desired, &applied, |_| true, |_| true);
    assert_eq!(live, desired);
}

#[test]
fn exact_agent_book_names_share_ownership_without_enabling_the_market_role() {
    let mut role = MarketRoleState::default();
    role.update(false, Vec::new(), Vec::new(), None);
    role.set_agent_books(
        ["DOGEUSDT", "ETHUSDT", "DOGEUSDT"]
            .into_iter()
            .map(str::to_owned),
    );
    assert!(!role.is_provider());
    assert_eq!(role.desired_books, ["DOGEUSDT", "ETHUSDT"]);
    let applied = role.desired_books.clone();
    role.set_agent_books(["ETHUSDT", "DOGEUSDT"].into_iter().map(str::to_owned));
    let mut released = Vec::new();
    let unchanged = reconcile_orderbook_subs(
        &role.desired_books,
        &applied,
        |_| panic!("no new owner"),
        |market| {
            released.push(market.to_owned());
            true
        },
    );
    assert!(released.is_empty());
    assert_eq!(unchanged, applied);
    role.set_agent_books(["ETHUSDT"].into_iter().map(str::to_owned));
    let remaining = reconcile_orderbook_subs(
        &role.desired_books,
        &unchanged,
        |_| panic!("no new owner"),
        |market| {
            released.push(market.to_owned());
            true
        },
    );
    assert_eq!(released, ["DOGEUSDT"]);
    assert_eq!(remaining, ["ETHUSDT"]);
    role.begin_client();
    assert!(role.desired_books.is_empty());
}

/// The market subscriptions one pass queues, as `+name` / `-name`.
fn applied_books(role: &mut MarketRoleState) -> Vec<String> {
    let queued = std::cell::RefCell::new(Vec::new());
    let note = |sign: char, market: &str| {
        queued.borrow_mut().push(format!("{sign}{market}"));
        true
    };
    role.applied_books = reconcile_orderbook_subs(
        &role.desired_books,
        &role.applied_books,
        |market| note('+', market),
        |market| note('-', market),
    );
    queued.into_inner()
}

/// A terminal chart and an AI observation can hold the same book: whichever closes first must
/// leave it subscribed for the other, and the last one releases it.
#[test]
fn a_chart_and_an_agent_lease_release_a_shared_book_only_together() {
    let book = || vec!["DOGEUSDT".to_string()];
    let chart = |role: &mut MarketRoleState, open: bool| {
        let books = if open { book() } else { Vec::new() };
        role.update(true, book(), books, None);
    };
    for agent_ends_first in [true, false] {
        let mut role = MarketRoleState::default();
        chart(&mut role, true);
        assert_eq!(applied_books(&mut role), ["+DOGEUSDT"]);
        role.set_agent_books(book().into_iter());
        assert!(applied_books(&mut role).is_empty());
        if agent_ends_first {
            role.set_agent_books(std::iter::empty());
        } else {
            chart(&mut role, false);
        }
        assert!(applied_books(&mut role).is_empty());
        chart(&mut role, false);
        role.set_agent_books(std::iter::empty());
        assert_eq!(applied_books(&mut role), ["-DOGEUSDT"]);
    }
}
