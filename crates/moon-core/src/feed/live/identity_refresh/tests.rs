use super::*;

fn added(n: usize) -> MarketsEvent {
    MarketsEvent::NewMarketsAdded {
        names: (0..n).map(|i| format!("M{i}USDT")).collect(),
    }
}

/// A full-catalogue core retaining `total` markets.
fn full(total: usize) -> impl FnOnce() -> RetainedCatalog {
    move || RetainedCatalog {
        total,
        compact: false,
    }
}

/// A restart on the same market keeps its venue; respawning there would only discard the client's
/// retained trade history. A restart onto another market arrives as `MarketChanged`.
#[test]
fn no_lifecycle_event_but_a_market_change_is_stale() {
    for ev in [
        LifecycleEvent::ServerRestart,
        LifecycleEvent::Reconnecting,
        LifecycleEvent::Connected { fresh: false },
        LifecycleEvent::Ready,
        LifecycleEvent::Disconnected,
    ] {
        assert_eq!(stale_on_lifecycle(&ev), None, "{ev:?}");
    }
}

/// An N11 market switch re-enters through a primary Hello, which fires no `ServerRestart`; the
/// `MarketChanged` report is then the only lifecycle signal that the published venue is stale.
#[test]
fn a_reported_market_change_is_stale() {
    let info = |currency| {
        std::sync::Arc::new(moonproto::ServerInfo {
            base_currency_code: Some(currency),
            ..Default::default()
        })
    };
    let ev = LifecycleEvent::MarketChanged {
        previous: info(moonproto::BaseCurrency::USDT),
        current: info(moonproto::BaseCurrency::USDC),
    };
    assert_eq!(
        stale_on_lifecycle(&ev),
        Some(IdentityStaleCause::MarketChanged)
    );
}

/// A new venue merged beside the old one adds half the retained list in one refresh.
#[test]
fn a_venue_sized_refresh_is_a_turnover() {
    assert_eq!(
        stale_on_markets(&added(200), full(600)),
        Some(IdentityStaleCause::MarketTurnover {
            added: 200,
            total: 600
        })
    );
    assert!(stale_on_markets(&added(100), full(400)).is_some());
}

#[test]
fn a_routine_listing_is_not_a_turnover() {
    assert_eq!(stale_on_markets(&added(3), full(400)), None);
    assert_eq!(stale_on_markets(&added(99), full(400)), None);
}

/// On a tiny core every listing is a large share; the absolute floor keeps it from counting.
#[test]
fn a_small_core_listing_is_not_a_turnover() {
    assert_eq!(
        stale_on_markets(&added(19), || panic!(
            "the catalogue is not read below the floor"
        )),
        None
    );
}

#[test]
fn a_full_list_refresh_is_not_a_turnover() {
    let ev = MarketsEvent::MarketsListReplaced {
        count: 600,
        corr_count: 0,
    };
    assert_eq!(stale_on_markets(&ev, full(600)), None);
}

/// A whitelist expansion on a Compact core grows a few dozen markets into hundreds in one step;
/// the same numbers on a full core would be a turnover.
#[test]
fn a_compact_core_growing_is_not_a_turnover() {
    let compact = || RetainedCatalog {
        total: 360,
        compact: true,
    };
    assert_eq!(stale_on_markets(&added(320), compact), None);
    assert!(stale_on_markets(&added(320), full(360)).is_some());
}
