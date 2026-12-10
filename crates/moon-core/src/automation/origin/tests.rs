use super::*;

fn venue(dex: &str) -> ServerInfo {
    ServerInfo {
        bot_id: Some(5),
        exchange_code: Some(ExchangeCode::Hyper),
        base_currency_code: Some(BaseCurrency::USDT),
        dex_name: Some(dex.into()),
        ..Default::default()
    }
}

fn generation(info: &ServerInfo, reconnects: u32) -> ConnectionOrigin {
    ConnectionOrigin {
        client: Weak::new(),
        identity_pin: None,
        market: MarketIdentity::from_info(info),
        account: None,
        reconnects,
        port_changes: 0,
    }
}

#[test]
fn pending_market_switch_invalidates_preview_even_with_identical_order_values() {
    let old = venue("original");
    let preview = generation(&old, 0);
    let mut status = StartupStatus::default();
    status.state = StartupState::Ready;
    // The SDK publishes the new snapshot before the feed sees MarketChanged.
    // Price, side, account currency, venue enum and order values can all coincide.
    assert!(preview.same_source(&old, status, true, None));
    assert!(!preview.same_source(&venue("replacement"), status, true, None));
    let mut changed = old.clone();
    changed.exchange_type_mask = Some(ExchangeTypeMask::PREDICT);
    assert!(!preview.same_source(&changed, status, true, None));
    changed = old.clone();
    changed.base_currency_code = Some(BaseCurrency::USDC);
    assert!(!preview.same_source(&changed, status, true, None));
}

#[test]
fn reconnect_needs_new_runtime_origin_even_on_identical_market() {
    let info = venue("same");
    let old = generation(&info, 0);
    let mut status = StartupStatus::default();
    status.state = StartupState::Ready;
    assert!(old.same_source(&info, status, true, None));
    status.state = StartupState::Reconnecting;
    assert!(!old.same_source(&info, status, true, None));
    status.state = StartupState::Ready;
    status.reconnect_count = 1;
    assert!(!old.same_source(&info, status, true, None));
    let fresh = generation(&info, 1);
    assert!(fresh.same_source(&info, status, true, None));
    status.local_port_change_count = 1;
    assert!(!fresh.same_source(&info, status, true, None));
}

#[test]
fn ready_transport_cannot_reuse_a_pending_or_changed_account_identity() {
    let info = venue("same");
    let mut origin = generation(&info, 0);
    let mut status = StartupStatus::default();
    status.state = StartupState::Ready;
    let account = AccountIdentity::from_auth("", "", 42);
    origin.account = account.clone();
    assert!(origin.same_source(&info, status, true, account.clone()));
    assert!(!origin.same_source(&info, status, false, account));
    assert!(!origin.same_source(&info, status, true, None));
    assert!(!origin.same_source(&info, status, true, AccountIdentity::from_auth("", "", 43)));
}

#[test]
fn a_published_identity_refresh_cannot_revalidate_or_remint_a_feed_proof() {
    let previous = Arc::new(venue("same"));
    let old_snapshot = previous.clone();
    let refreshed = Arc::new((*previous).clone());
    // The SDK's set_session_identity publishes a new ServerInfo Arc, even when the fields
    // and externally observed transport counters still agree with the preview. Both new and
    // existing proofs must match the pinned feed identity allocation.
    assert!(same_identity_allocation(&previous, &old_snapshot));
    assert!(!same_identity_allocation(&previous, &refreshed));
}

/// A full saved snapshot can qualify on a legacy transport without minting venue authority.
#[test]
fn legacy_transport_proof_requires_its_own_ready_generation() {
    let legacy = ServerInfo::default();
    let proof = generation(&legacy, 0);
    let mut status = StartupStatus::default();
    status.state = StartupState::Ready;
    assert!(!proof.has_market_identity());
    assert!(proof.same_source(&legacy, status, false, None));
    assert!(!proof.same_source(&venue("new"), status, true, None));
    status.reconnect_count = 1;
    assert!(!proof.same_source(&legacy, status, false, None));
    status.reconnect_count = 0;
    status.state = StartupState::Reconnecting;
    assert!(!proof.same_source(&legacy, status, false, None));
}
