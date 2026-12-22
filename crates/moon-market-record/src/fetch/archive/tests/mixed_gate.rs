use std::cell::Cell;

use super::*;
use crate::fetch::gate::{self, settle_verdict};
use crate::fetch::kline_walk::{WalkEnd, walk_klines_with};
use crate::fetch::paging::{
    FetchError, TickAbandon, TickObserver, TickPlan, TickVerdict, paginate_ticks,
};
use crate::fetch::venue_caps::{KlineRoute, TradeRoute};

/// Model two REST transports mounted at the archive host without changing the route directory.
struct SharedHostObserver {
    gate: &'static ReplayGate,
    route: TradeRoute,
    fixture_host: &'static str,
}

impl TickObserver for SharedHostObserver {
    /// Apply the real previous-refusal check using the shared fixture host.
    fn claim(&mut self, host: &str) -> Result<(), u32> {
        assert_eq!(host, self.route.host());
        self.gate.claim(self.fixture_host, Instant::now())
    }

    /// Book its actual trade weight and rate floor on the shared fixture host.
    fn pace(&mut self, host: &str) {
        assert_eq!(host, self.route.host());
        self.gate.pace_weighted(
            self.fixture_host,
            self.route.page_interval(),
            self.route.request_weight(),
        );
    }
}

/// A reserve adapter whose probe can prove that admission used the configured archive directory.
struct Reserve<'a> {
    root: &'a Path,
    available: Cell<Option<u64>>,
}

impl ArchiveReserve for Reserve<'_> {
    /// Deny or grant the supplied storage snapshot.
    fn limit(&self, directory: &Path) -> Option<u64> {
        assert_eq!(directory, self.root);
        self.available.get()
    }
}

/// Compare the remaining wait with the expected step, allowing elapsed time in the fake calls.
fn assert_wait(gate: &ReplayGate, host: &'static str, expected: u32) {
    let remaining = gate
        .claim(host, Instant::now())
        .expect_err("shared host must be refused");
    assert!(
        (expected - 10..=expected).contains(&remaining),
        "expected approximately {expected}s, got {remaining}s"
    );
}

/// Release the mixed-path refusal even if an assertion stops the test early.
struct ClearSharedRefusal {
    gate: &'static ReplayGate,
    host: &'static str,
}

impl Drop for ClearSharedRefusal {
    /// Clear the failed fixture request when the shared gate is no longer needed here.
    fn drop(&mut self) {
        self.gate
            .clear(self.host, Instant::now() + Duration::from_secs(1));
    }
}

/// Three in-flight paths spend the same refusal history, even though the built-in routes use
/// distinct archive and REST hosts. Subsequent admissions see the full mixed-path wait.
#[test]
fn shared_gate_backoff_counts_archive_trade_and_kline_refusals() {
    let gate = gate::shared();
    let archive = ArchiveRoute::BinanceUmDaily;
    let kline = KlineRoute::BinanceUsdM;
    let trade = TradeRoute::BinanceUsdMAggTrades;
    let host = archive.host();
    let _refusal_cleanup = ClearSharedRefusal { gate, host };
    assert_eq!(trade.host(), kline.host());
    assert_ne!(host, kline.host());
    let root = root();
    let reserve = Reserve {
        root: root.path(),
        available: Cell::new(None),
    };
    let market = "SYNMIXED";
    let span = (1000, 2000);
    let coverage = Coverage::one(span);
    let storage = || ArchiveStorage::with_reserve(root.path(), &reserve, 4096);

    let (result, spent) =
        fill_counted_with_cancel(archive, market, &coverage, gate, storage(), None, |_| {
            panic!("reserve refusal must precede archive transport")
        });
    assert_eq!(result.unwrap_err(), ArchiveError::NoRoom);
    assert_eq!(spent, 0);
    reserve.available.set(Some(4096));

    let mut observer = SharedHostObserver {
        gate: gate::shared(),
        route: trade,
        fixture_host: host,
    };
    let plan = TickPlan {
        slices: vec![span],
        trade_len: 1,
        focus_len: 1,
    };
    let asked_at = Instant::now();
    assert!(gate.claim(host, asked_at).is_ok());
    let deadline = asked_at + Duration::from_secs(30);
    let cancel = AtomicBool::new(false);
    let request = (gate::Priority::Now, host, kline.page_interval());
    let weight = |_, _| kline.request_weight();
    let pages = [span];
    let walked = walk_klines_with(
        gate::shared(),
        request,
        weight,
        &pages,
        asked_at,
        deadline,
        &cancel,
        |_, _| {
            let verdict = paginate_ticks(
                trade,
                &plan,
                100,
                1,
                || false,
                |_| false,
                &mut observer,
                |_, _, _| {
                    let (result, spent) = fill_counted_with_cancel(
                        archive,
                        market,
                        &coverage,
                        gate::shared(),
                        storage(),
                        None,
                        |_| {
                            Ok(DayResponse {
                                status: 503,
                                retry_after_s: None,
                                content_length: None,
                                reader: Box::new(Cursor::new(Vec::<u8>::new())),
                            })
                        },
                    );
                    assert_eq!(result.unwrap_err(), ArchiveError::Http(503));
                    assert_eq!(spent, 0);
                    assert_wait(gate, host, 30);
                    Err(FetchError::Transient("synthetic trade refusal".into()))
                },
            );
            assert!(matches!(
                verdict,
                TickVerdict::Abandoned(TickAbandon::Transient)
            ));
            assert!(!settle_verdict(gate::shared(), host, &verdict, asked_at));
            assert_wait(gate, host, 60);
            Err(FetchError::Transient("synthetic kline refusal".into()))
        },
    );
    assert!(matches!(walked.end, WalkEnd::Failed(_)));
    assert_wait(gate, host, 120);
    assert!(gate.claim(kline.host(), Instant::now()).is_ok());

    let trade = paginate_ticks(
        trade,
        &plan,
        100,
        1,
        || false,
        |_| false,
        &mut observer,
        |_, _, _| panic!("a new tick walk must see the mixed-path refusal"),
    );
    assert!(matches!(
        trade,
        TickVerdict::Abandoned(TickAbandon::RateLimited)
    ));
    let (result, spent) = fill_counted_with_cancel(
        archive,
        "SYNBLOCKED",
        &coverage,
        gate::shared(),
        storage(),
        None,
        |_| panic!("a new archive fetch must see the mixed-path refusal"),
    );
    assert!(matches!(result, Err(ArchiveError::Throttled { .. })));
    assert_eq!(spent, 0);

    let two_pages = [span, (2001, 3000)];
    let later = walk_klines_with(
        gate::shared(),
        request,
        weight,
        &two_pages,
        asked_at,
        deadline,
        &cancel,
        |_, _| panic!("a refusal recorded since the opening claim must stop the walk"),
    );
    assert_eq!((later.answered, later.sent), (0, false));
    assert!(matches!(later.end, WalkEnd::RateLimited));
}

/// The standalone transfer cannot bypass its explicit cap via a known-size body.
#[test]
fn standalone_archive_enforces_explicit_cap_on_the_transfer_path() {
    let root = root();
    let route = ArchiveRoute::BinanceUmDaily;
    let bytes = body(route);
    let size = bytes.len() as u64;
    let gate = ReplayGate::new();
    let coverage = Coverage::one((1000, 2000));

    let (rejected, spent) = fill_counted_with_cancel(
        route,
        "SYNCAP",
        &coverage,
        &gate,
        ArchiveStorage::bounded(root.path(), size - 1),
        None,
        |_| Ok(response(bytes.clone())),
    );
    assert_eq!(rejected.unwrap_err(), ArchiveError::BudgetDeferred);
    assert_eq!(spent, 0);

    let (accepted, spent) = fill_counted_with_cancel(
        route,
        "SYNCAP",
        &coverage,
        &gate,
        ArchiveStorage::bounded(root.path(), size * 4),
        None,
        |_| Ok(response(bytes.clone())),
    );
    assert_eq!(accepted.unwrap().ticks.len(), 2);
    assert_eq!(spent, size);
}
