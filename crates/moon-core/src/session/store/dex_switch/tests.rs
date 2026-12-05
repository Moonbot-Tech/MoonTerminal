use super::*;

fn wait() -> DexSwitchWait {
    DexSwitchWait {
        to: "xyz".to_string(),
        conn_epoch: 4,
        sent_ms: 1_000,
    }
}

/// The session reset an accepted switch causes is what ends the wait without a toast.
#[test]
fn only_a_later_connection_epoch_counts_as_the_link_dropping() {
    assert!(!wait().link_dropped(4));
    assert!(wait().link_dropped(5));
}

/// The no-answer toast comes at the limit, not before, and a clock stepped back never fires it.
#[test]
fn the_wait_expires_at_its_limit_and_not_on_a_clock_stepped_back() {
    assert!(!wait().expired(1_000 + DEX_SWITCH_WAIT_MS - 1));
    assert!(wait().expired(1_000 + DEX_SWITCH_WAIT_MS));
    assert!(!wait().expired(0));
}
