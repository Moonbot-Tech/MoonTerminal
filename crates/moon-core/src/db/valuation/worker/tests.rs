//! Valuation worker invalidation regression tests.

use super::*;
use crate::db::valuation::{RateOrientation, RatePriceBasis, ResolvedRate, trade_source_from_code};

/// Disambiguate parallel report fixtures whose creation stamps share one millisecond.
static REPORT_FIXTURE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Inspect the full temporary queue only in small regression fixtures, independently of retry filtering.
fn deferred_snapshot(store: &Connection) -> BTreeMap<(i64, i64, i64), TradeInput> {
    store.prepare("SELECT source_kind,core_uid,row_id,closedate,quote_ordinal,profit_quote,spent_quote FROM temp.deferred_trades").unwrap()
        .query_map([],|row| {
            let input=TradeInput { source:trade_source_from_code(row.get(0)?)?,core_uid:row.get(1)?,row_id:row.get(2)?,closedate:row.get(3)?,quote_ordinal:row.get(4)?,profit_quote:row.get(5)?,spent_quote:row.get(6)? };
            Ok((trade_key(&input),input))
        }).unwrap().collect::<rusqlite::Result<BTreeMap<_,_>>>().unwrap()
}

/// A later SQL chunk failure must leave neither partial prepared money nor retired retries.
#[test]
fn ready_batch_failure_rolls_back_every_chunk_and_keeps_retries() {
    let store = super::super::open_store(std::path::Path::new(":memory:")).unwrap();
    let inputs = (0..130)
        .map(|id| TradeInput {
            source: TradeSource::Typed,
            core_uid: 1,
            row_id: id,
            closedate: 1_700_000_000,
            quote_ordinal: 1,
            profit_quote: 1.25,
            spent_quote: Some(10.0),
        })
        .collect::<Vec<_>>();
    prefetch_rates(&store, &NoNetwork, &axis(), &inputs).unwrap();
    for input in &inputs {
        defer_trade(&store, &axis(), input).unwrap();
    }
    store.execute_batch("CREATE TEMP TRIGGER fail_ready BEFORE INSERT ON main.trade_values WHEN NEW.row_id=65 BEGIN SELECT RAISE(ABORT,'synthetic batch failure'); END;").unwrap();
    assert!(prepare_ready_trades(&store, &axis(), &inputs).is_err());
    assert_eq!(
        store
            .query_row("SELECT count(*) FROM trade_values", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(deferred_snapshot(&store).len(), 130);
    store.execute_batch("DROP TRIGGER fail_ready").unwrap();
    assert_eq!(
        prepare_ready_trades(&store, &axis(), &inputs)
            .unwrap()
            .0
            .len(),
        130
    );
    assert!(!has_deferred(&store));
}

/// Skipping RELEASE after a rollback error leaves standalone deferred batches in a transaction.
/// A nested batch must instead release only its own savepoint and preserve the outer transaction.
#[test]
fn ready_batch_releases_savepoint_even_when_rollback_fails() {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization, TransactionOperation};

    for nested in [false, true] {
        let mut store = super::super::open_store(std::path::Path::new(":memory:")).unwrap();
        let input = TradeInput {
            source: TradeSource::Typed,
            core_uid: 1,
            row_id: 10,
            closedate: 1_700_000_000,
            quote_ordinal: 1,
            profit_quote: 1.25,
            spent_quote: Some(10.0),
        };
        prefetch_rates(&store, &NoNetwork, &axis(), std::slice::from_ref(&input)).unwrap();
        store.execute_batch("CREATE TEMP TRIGGER fail_ready BEFORE INSERT ON main.trade_values BEGIN SELECT RAISE(ABORT,'synthetic batch failure'); END;").unwrap();
        if nested {
            store.execute_batch("BEGIN").unwrap();
        }
        let releases = Arc::new(AtomicU64::new(0));
        let seen = releases.clone();
        store
            .authorizer(Some(move |context: AuthContext<'_>| match context.action {
                AuthAction::Savepoint {
                    operation: TransactionOperation::Rollback,
                    savepoint_name: "ready_values",
                } => Authorization::Deny,
                AuthAction::Savepoint {
                    operation: TransactionOperation::Release,
                    savepoint_name: "ready_values",
                } => {
                    seen.fetch_add(1, Ordering::Relaxed);
                    Authorization::Allow
                }
                _ => Authorization::Allow,
            }))
            .unwrap();
        let error = prepare_ready_trades(&store, &axis(), &[input]).unwrap_err();
        assert_eq!(error.kind, FailureKind::CacheWrite);
        assert!(
            error.detail.contains("not authorized"),
            "keep the rollback error: {error:?}"
        );
        assert_eq!(
            releases.load(Ordering::Relaxed),
            1,
            "release must still be attempted"
        );
        assert_eq!(store.is_autocommit(), !nested);
        if nested {
            store.execute_batch("ROLLBACK").unwrap();
        }
    }
}

/// Batched outbox inserts must preserve sequence, duplicate ids and surrounding reset barriers.
#[test]
fn batched_outbox_has_exact_scalar_event_parity() {
    let scalar = Connection::open_in_memory().unwrap();
    let batched = Connection::open_in_memory().unwrap();
    let ids = (0..513).map(|id| id % 300 - 1).collect::<Vec<_>>();
    for conn in [&scalar, &batched] {
        super::super::init_report_outbox(conn).unwrap();
        super::super::stage_rescan_core(conn, 1).unwrap();
    }
    for id in &ids {
        super::super::stage_row(&scalar, TradeSource::Typed, 1, *id).unwrap();
    }
    super::super::stage_rows(&batched, TradeSource::Typed, 1, ids).unwrap();
    for conn in [&scalar, &batched] {
        super::super::stage_delete(conn, TradeSource::Legacy, 2, 9).unwrap();
    }
    assert_eq!(
        super::super::read_outbox(&scalar, 1000).unwrap(),
        super::super::read_outbox(&batched, 1000).unwrap()
    );
}

/// Chunked reads must keep every slot's source, core, missing-row and non-row identity.
#[test]
fn batched_report_loads_keep_slots_across_sources_and_chunk_boundaries() {
    let (dir, reports) = report_fixture(&[(1, 7, 200), (2, 7, 300)]);
    reports.execute_batch("CREATE UNIQUE INDEX fixture_identity ON orders_rep(core_uid,newrecid);
        CREATE TABLE closed_sell_reports(core_uid INTEGER,db_id INTEGER,closedate INTEGER,basecurrency INTEGER,profitbtc REAL,spentbtc REAL);
        INSERT INTO closed_sell_reports VALUES(1,7,110,1,6.0,NULL);").unwrap();
    let mut events = Vec::new();
    let mut expected = Vec::new();
    for slot in 0..600 {
        let source = if slot % 5 == 0 {
            TradeSource::Legacy
        } else {
            TradeSource::Typed
        };
        let core_uid = slot % 2 + 1;
        let row_id = if slot % 11 == 0 { 404 } else { 7 };
        let action = if slot % 7 == 0 {
            OutboxAction::Delete
        } else {
            OutboxAction::Row
        };
        events.push(OutboxEvent {
            seq: slot,
            source,
            core_uid,
            row_id,
            action,
        });
        let input = if action != OutboxAction::Row
            || row_id == 404
            || (source == TradeSource::Legacy && core_uid == 2)
        {
            None
        } else {
            Some(TradeInput {
                source,
                core_uid,
                row_id,
                closedate: if source == TradeSource::Legacy {
                    110
                } else if core_uid == 1 {
                    200
                } else {
                    300
                },
                quote_ordinal: 1,
                profit_quote: if source == TradeSource::Legacy {
                    6.0
                } else {
                    1.0
                },
                spent_quote: if source == TradeSource::Legacy {
                    None
                } else {
                    Some(10.0)
                },
            })
        };
        expected.push(input);
    }
    assert_eq!(load_trades(&reports, &events).unwrap(), expected);
    drop(reports);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Moving ready writes across resets, deletes, missing slots or duplicates changes final money.
#[test]
fn ready_event_batches_preserve_mutation_barriers_and_last_observation() {
    let store = super::super::open_store(std::path::Path::new(":memory:")).unwrap();
    let rows = [
        (OutboxAction::Row, 1, 1, Some(1.0)),
        (OutboxAction::Row, 2, 1, Some(2.0)),
        (OutboxAction::RescanCore, 1, 0, None),
        (OutboxAction::Row, 1, 1, Some(3.0)),
        (OutboxAction::Delete, 2, 1, None),
        (OutboxAction::Row, 1, 1, Some(4.0)),
        (OutboxAction::Row, 1, 1, None),
        (OutboxAction::Row, 1, 2, Some(9.0)),
        (OutboxAction::Row, 1, 2, Some(11.0)),
    ];
    let mut events = Vec::new();
    let mut loaded = Vec::new();
    for (index, (action, core_uid, row_id, profit)) in rows.into_iter().enumerate() {
        events.push(OutboxEvent {
            seq: index as i64 + 1,
            source: TradeSource::Typed,
            core_uid,
            row_id,
            action,
        });
        loaded.push(profit.map(|profit_quote| TradeInput {
            source: TradeSource::Typed,
            core_uid,
            row_id,
            closedate: 1_700_000_000,
            quote_ordinal: 1,
            profit_quote,
            spent_quote: None,
        }));
    }
    let row_inputs = loaded.iter().flatten().cloned().collect::<Vec<_>>();
    let prefetched = prefetch_rates(&store, &NoNetwork, &axis(), &row_inputs).unwrap();
    let turn = commit_batch(&store, || {
        apply_loaded_events(&store, &axis(), &events, &loaded, prefetched)
    })
    .unwrap();
    assert!(turn.fault.is_none());
    assert!(turn.provider_fault.is_none());
    assert_eq!(turn.acknowledged, Some(9));
    let values = store
        .prepare("SELECT core_uid,row_id,profit_usdt FROM trade_values")
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, f64>(2)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(values, vec![(1, 2, 11.0)]);
}

thread_local! {
    /// Statement text retained only during this thread's synthetic measurement.
    static SCALE_SQL: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Count actual executions rather than prepared handles; other tests have independent threads.
fn scale_trace(event: rusqlite::trace::TraceEvent<'_>) {
    if let rusqlite::trace::TraceEvent::Stmt(statement, _) = event {
        SCALE_SQL.with_borrow_mut(|sql| sql.push(statement.expanded_sql().unwrap()));
    }
}

/// Measure a fixture operation and print executed statements plus elapsed milliseconds.
fn scale_measure(label: &str, body: impl FnOnce()) {
    SCALE_SQL.with_borrow_mut(Vec::clear);
    let start = std::time::Instant::now();
    body();
    let elapsed = start.elapsed();
    SCALE_SQL.with_borrow(|sql| {
        eprintln!(
            "{label}: {:.4} ms, statements={}",
            elapsed.as_secs_f64() * 1000.0,
            sql.len()
        )
    });
}

/// Explain the actual expanded statement just measured, including its bound batch identities.
fn scale_plan(conn: &Connection, needle: &str) {
    let sql = SCALE_SQL.with_borrow(|sql| {
        sql.iter()
            .find(|sql| sql.contains(needle))
            .cloned()
            .unwrap()
    });
    let plan = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap()
        .query_map([], |row| row.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    eprintln!("{needle} plan: {plan:?}");
}

/// Former point-read shape on the exact same neutral 20k fixture as the batched measurement.
fn scalar_fixture_loads(conn: &Connection, events: &[OutboxEvent]) -> Vec<TradeInput> {
    source_layout(conn, TradeSource::Typed).unwrap();
    let mut statement = conn
        .prepare_cached(
            "SELECT r.core_uid,r.newrecid,r.closedate,r.basecurrency,r.profitbtc,r.spentbtc
        FROM orders_rep r WHERE r.core_uid=?1 AND r.newrecid=?2
        AND typeof(r.closedate)='integer' AND r.closedate>0 AND r.basecurrency BETWEEN 0 AND 20
        AND typeof(r.profitbtc) IN ('integer','real')",
        )
        .unwrap();
    events
        .iter()
        .map(|event| {
            statement
                .query_row(rusqlite::params![event.core_uid, event.row_id], |row| {
                    Ok(TradeInput {
                        source: TradeSource::Typed,
                        core_uid: row.get(0)?,
                        row_id: row.get(1)?,
                        closedate: row.get(2)?,
                        quote_ordinal: row.get(3)?,
                        profit_quote: row.get(4)?,
                        spent_quote: row.get(5)?,
                    })
                })
                .unwrap()
        })
        .collect()
}

/// Former eligibility pass materializes blocked rate keys for this same pending population.
fn scalar_deferred_eligible(
    store: &Connection,
    pending: &BTreeMap<(i64, i64, i64), TradeInput>,
) -> bool {
    let mut statement=store.prepare("SELECT quote_ordinal,minute_utc FROM rate_searches WHERE algorithm_version=?1 AND next_retry_at_ms>?2").unwrap();
    let blocked = statement
        .query_map(
            rusqlite::params![super::super::ALGORITHM_VERSION, now_unix_ms_i64()],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )
        .unwrap()
        .collect::<rusqlite::Result<BTreeSet<_>>>()
        .unwrap();
    let current = current_minute_utc();
    let axis = axis();
    pending.values().any(|input| {
        let minute = valuation_minute(&axis, input);
        minute < current && !blocked.contains(&(input.quote_ordinal, minute))
    })
}

/// Synthetic heavy-user probe pins all 100k reconciliation identities and stored monetary parity.
#[test]
#[ignore = "synthetic 100k-row valuation timing probe"]
fn valuation_scale_probe() {
    let rows = (0..100_000)
        .map(|id| (id % 10 + 1, id / 10 + 1, 1_700_000_000 + id / 10))
        .collect::<Vec<_>>();
    let (dir, mut reports) = report_fixture(&rows);
    let (burst_dir, mut burst) = report_fixture(&rows[..20_000]);
    burst
        .execute_batch("CREATE UNIQUE INDEX scale_pk ON orders_rep(core_uid,newrecid)")
        .unwrap();
    reports.execute_batch("CREATE UNIQUE INDEX scale_pk ON orders_rep(core_uid,newrecid); CREATE INDEX idx_rep_closedate ON orders_rep(closedate);").unwrap();
    super::super::init_report_outbox(&burst).unwrap();
    let mut store = super::super::open_store(&dir.join("valuation.sqlite")).unwrap();
    reports
        .trace_v2(
            rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
            Some(scale_trace),
        )
        .unwrap();
    burst
        .trace_v2(
            rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
            Some(scale_trace),
        )
        .unwrap();
    store
        .trace_v2(
            rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
            Some(scale_trace),
        )
        .unwrap();
    for id in 0..5000 {
        let input = TradeInput {
            source: TradeSource::Typed,
            core_uid: id % 10 + 1,
            row_id: 1_000_000 + id,
            closedate: 1_600_000_020 + id * 60,
            quote_ordinal: 8,
            profit_quote: 1.25,
            spent_quote: Some(10.0),
        };
        let minute = valuation_minute(&axis(), &input);
        super::super::store_rate_search(&store, 8, minute, minute, now_unix_ms_i64(), false)
            .unwrap();
        defer_trade(&store, &axis(), &input).unwrap();
    }
    let pending_reference = deferred_snapshot(&store);
    let events = (0..2000)
        .map(|id| OutboxEvent {
            seq: id,
            source: TradeSource::Typed,
            core_uid: id % 10 + 1,
            row_id: id / 10 + 1,
            action: OutboxAction::Row,
        })
        .collect::<Vec<_>>();
    for _ in 0..3 {
        let inputs = (0..2000)
            .map(|id| TradeInput {
                source: TradeSource::Typed,
                core_uid: id % 10 + 1,
                row_id: id / 10 + 1,
                closedate: 1_700_000_000,
                quote_ordinal: 1,
                profit_quote: 1.25,
                spent_quote: Some(10.0),
            })
            .collect::<Vec<_>>();
        store.execute("DELETE FROM trade_values", []).unwrap();
        scale_measure("ready values 2000", || {
            commit_batch(&store, || {
                prefetch_rates(&store, &NoNetwork, &axis(), &inputs).unwrap();
                assert_eq!(
                    prepare_ready_trades(&store, &axis(), &inputs)
                        .unwrap()
                        .0
                        .len(),
                    inputs.len()
                );
            })
            .unwrap();
        });
        scale_plan(&store, "INSERT INTO trade_values");
        scale_plan(&store, "FROM requested JOIN rates");
        assert_eq!(
            store
                .query_row(
                    "SELECT sum(profit_usdt),sum(spent_usdt) FROM trade_values",
                    [],
                    |row| Ok((row.get::<_, f64>(0)?, row.get::<_, f64>(1)?))
                )
                .unwrap(),
            (2500.0, 20000.0)
        );
        store.execute("DELETE FROM trade_values", []).unwrap();
        scale_measure("outbox 2000", || {
            let tx = burst.unchecked_transaction().unwrap();
            for core in 1..=10 {
                super::super::stage_rows(&tx, TradeSource::Typed, core, 1..=200).unwrap();
            }
            tx.commit().unwrap();
        });
        scale_plan(&burst, "INSERT INTO valuation_outbox");
        let scalar_outbox_plan=burst.prepare("EXPLAIN QUERY PLAN INSERT INTO valuation_outbox(source_kind,core_uid,row_id,action) VALUES(0,1,1,0)").unwrap().query_map([],|row|row.get::<_,String>(3)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
        eprintln!("scalar outbox plan: {scalar_outbox_plan:?}");
        scale_measure("scalar load burst 2000 over 20000", || {
            assert_eq!(scalar_fixture_loads(&burst, &events).len(), events.len());
        });
        scale_plan(&burst, "FROM orders_rep r WHERE");
        scale_measure("load burst 2000 over 20000", || {
            assert!(
                load_trades(&burst, &events)
                    .unwrap()
                    .iter()
                    .all(Option::is_some)
            );
        });
        scale_plan(&burst, "FROM requested JOIN orders_rep");
        scale_measure("scalar blocked deferred 5000", || {
            assert!(!scalar_deferred_eligible(&store, &pending_reference))
        });
        scale_plan(&store, "SELECT quote_ordinal,minute_utc FROM rate_searches");
        scale_measure("blocked deferred 5000", || {
            assert!(!current_minute_closed_any(&store))
        });
        scale_plan(&store, "FROM temp.deferred_trades");
        scale_measure("reconcile 100000", || {
            let mut cursor = None;
            let mut count = 0;
            loop {
                let batch = reconciliation_batch(&reports, TradeSource::Typed, cursor, 256)
                    .unwrap()
                    .unwrap();
                if batch.is_empty() {
                    break;
                }
                let last = batch.last().unwrap();
                cursor = Some((last.closedate, last.core_uid, last.row_id));
                count += batch.len();
            }
            assert_eq!(count, 100_000);
        });
        let sql = SCALE_SQL.with_borrow(|sql| {
            sql.iter()
                .find(|sql| sql.contains("LEFT JOIN valuation.trade_values"))
                .unwrap()
                .clone()
        });
        let plan = reports
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap()
            .query_map([], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        eprintln!("reconcile plan: {plan:?}");
    }
    assert_eq!(
        store
            .query_row("SELECT count(*) FROM temp.deferred_trades", [], |row| row
                .get::<_, i64>(
                0
            ))
            .unwrap(),
        5000
    );
    let mut reference = super::super::open_store(std::path::Path::new(":memory:")).unwrap();
    let inputs = (0..20_000)
        .map(|id| TradeInput {
            source: TradeSource::Typed,
            core_uid: id % 10 + 1,
            row_id: id / 10 + 1,
            closedate: 1_700_000_000,
            quote_ordinal: 1,
            profit_quote: 1.25,
            spent_quote: Some(10.0),
        })
        .collect::<Vec<_>>();
    store.execute("DELETE FROM trade_values", []).unwrap();
    reference
        .trace_v2(
            rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
            Some(scale_trace),
        )
        .unwrap();
    SCALE_SQL.with_borrow_mut(Vec::clear);
    assert!(matches!(
        prepare_trade(&reference, &NoNetwork, &axis(), &inputs[0], false),
        PrepareResult::Complete { .. }
    ));
    scale_plan(&reference, "SELECT resolved_minute_utc");
    scale_plan(&reference, "INSERT INTO trade_values");
    reference
        .trace_v2(
            rusqlite::trace::TraceEventCodes::empty(),
            None::<fn(rusqlite::trace::TraceEvent<'_>)>,
        )
        .unwrap();
    reference.execute("DELETE FROM trade_values", []).unwrap();
    commit_batch(&reference, || {
        for input in &inputs {
            assert!(matches!(
                prepare_trade(&reference, &NoNetwork, &axis(), input, false),
                PrepareResult::Complete { .. }
            ));
        }
    })
    .unwrap();
    commit_batch(&store, || {
        prefetch_rates(&store, &NoNetwork, &axis(), &inputs).unwrap();
        assert_eq!(
            prepare_ready_trades(&store, &axis(), &inputs)
                .unwrap()
                .0
                .len(),
            20_000
        );
    })
    .unwrap();
    assert_eq!(stored_values(&store), stored_values(&reference));
    assert_eq!(
        store
            .query_row("SELECT count(*) FROM temp.deferred_trades", [], |row| row
                .get::<_, i64>(
                0
            ))
            .unwrap(),
        5000
    );
    let pages: i64 = store
        .query_row("PRAGMA temp.page_count", [], |row| row.get(0))
        .unwrap();
    let page_size: i64 = store
        .query_row("PRAGMA temp.page_size", [], |row| row.get(0))
        .unwrap();
    let cache: i64 = store
        .query_row("PRAGMA temp.cache_size", [], |row| row.get(0))
        .unwrap();
    eprintln!(
        "deferred 5000 retained: temp_bytes={}, configured_cache_kib={cache}; parity 20000 complete",
        pages * page_size
    );
    drop((reports, burst, store));
    std::fs::remove_dir_all(dir).unwrap();
    std::fs::remove_dir_all(burst_dir).unwrap();
}

/// Load one current eligible report row after a durable outbox event.
///
/// Args:
///     conn: Report reader observing committed source data.
///     source: Typed or legacy physical source.
///     core_uid: Runtime core identity.
///     row_id: `newrecid` or `db_id` according to `source`.
///
/// Returns:
///     Complete valuation inputs, no eligible/current row, or a classified read failure.
fn load_trade(
    conn: &Connection,
    source: TradeSource,
    core_uid: i64,
    row_id: i64,
) -> ReadResult<Option<TradeInput>> {
    Ok(load_trades(
        conn,
        &[OutboxEvent {
            seq: 0,
            source,
            core_uid,
            row_id,
            action: OutboxAction::Row,
        }],
    )?
    .pop()
    .flatten())
}

/// Time axis every worker call below resolves its rate minutes against.
///
/// Returns:
///     The identity axis, which leaves a stored `closedate` exactly as the core wrote it.
fn axis() -> ReportAxis {
    ReportAxis::identity_core_local()
}

/// Provider boundary that fails a test if an invalidation-only event touches the network.
struct NoNetwork;

impl SpotRateSource for NoNetwork {
    /// Reject every unexpected provider call.
    ///
    /// Args:
    ///     _provider: Unexpected provider identifier.
    ///     _symbol: Unexpected provider-native symbol.
    ///     _start_minute_utc: Unexpected first UTC minute.
    ///     _end_minute_utc: Unexpected last UTC minute.
    ///
    /// Returns:
    ///     Never returns because invalidation-only work must not fetch market data.
    ///
    /// Panics:
    ///     Always panics to expose an unexpected network boundary crossing.
    fn candles(
        &self,
        _provider: &'static str,
        _symbol: &str,
        _start_minute_utc: i64,
        _end_minute_utc: i64,
    ) -> Result<Vec<super::super::provider::SpotCandle>, FetchFailure> {
        panic!("invalidation events must not request market data")
    }
}

/// Provider boundary proving every canonical route absent.
struct MissingSource;

impl SpotRateSource for MissingSource {
    /// Return a permanent route miss for every requested market.
    ///
    /// Args:
    ///     _provider: Canonical provider identifier.
    ///     _symbol: Provider-native spot symbol.
    ///     _start_minute_utc: First requested UTC minute.
    ///     _end_minute_utc: Last requested UTC minute.
    ///
    /// Returns:
    ///     Permanent missing-route failure.
    fn candles(
        &self,
        _provider: &'static str,
        _symbol: &str,
        _start_minute_utc: i64,
        _end_minute_utc: i64,
    ) -> Result<Vec<super::super::provider::SpotCandle>, FetchFailure> {
        Err(FetchFailure::Missing)
    }
}

/// Build a status sink over fresh handles, mirroring what `spawn_worker_with_source` publishes.
///
/// Returns:
///     The sink plus the health slot, revision counter, and wake edge a `ValuationHandle` exposes.
fn status_sink() -> (
    StatusSink,
    Arc<RwLock<ValuationStatus>>,
    Arc<AtomicU64>,
    Arc<AtomicBool>,
) {
    let status = Arc::new(RwLock::new(ValuationStatus::default()));
    let revision = Arc::new(AtomicU64::new(0));
    let dirty = Arc::new(AtomicBool::new(false));
    let sink = StatusSink {
        status: status.clone(),
        revision: revision.clone(),
        dirty: dirty.clone(),
        published: ValuationStatus::default().signature(0),
    };
    (sink, status, revision, dirty)
}

/// A failing run must reach the handle, and a retry that changes nothing must not wake the UI.
///
/// Breakage: `worker/schedule.rs:note_failure` bumping `sink.revision` unconditionally instead of through
/// `StatusSink::publish`'s signature comparison. A permanently unreachable provider retries for as
/// long as the terminal runs, so the report panel and the Analytics window would take a fresh
/// status snapshot and repaint every 30 seconds forever for a chip whose text never changes.
#[test]
fn a_failing_run_publishes_once_per_transition_and_not_per_retry() {
    let (mut sink, status, revision, dirty) = status_sink();
    let mut health = ValuationStatus::default();
    let start = 1_700_000_000_000;

    note_failure(
        &mut health,
        &mut sink,
        FaultCause::new(FailureKind::Provider, "binance HTTP 429").at(ValuationStage::Reconcile),
        start,
    );
    assert_eq!(revision.load(Ordering::Acquire), 1);
    assert!(dirty.load(Ordering::Acquire));
    let published = status.read().expect("read published health").clone();
    let fault = published
        .stage(ValuationStage::Reconcile)
        .fault
        .as_ref()
        .expect("the failing stage keeps its fault")
        .clone();
    assert_eq!(fault.stage, ValuationStage::Reconcile);
    assert_eq!(fault.kind.code(), "provider");

    note_failure(
        &mut health,
        &mut sink,
        FaultCause::new(FailureKind::Provider, "binance HTTP 429").at(ValuationStage::Reconcile),
        start + 30_000,
    );
    assert_eq!(
        revision.load(Ordering::Acquire),
        1,
        "a retry repeating the same cause is not a transition"
    );
}

/// Progress on one stage must publish, and must leave another stage's failing run untouched.
///
/// Breakage: `worker.rs:run_worker` calling `record_progress` for a fixed stage rather than the one
/// whose turn just completed. The deferred-minute stage is marked healthy whenever nothing is due,
/// so stamping its progress onto `Reconcile` would repeatedly clear a permanently stuck
/// reconciliation and the footer could never report it.
#[test]
fn progress_publishes_and_is_scoped_to_its_own_stage() {
    let (mut sink, status, revision, _dirty) = status_sink();
    let mut health = ValuationStatus::default();
    let start = 1_700_000_000_000;

    for attempt in 0..3 {
        note_failure(
            &mut health,
            &mut sink,
            FaultCause::new(FailureKind::CacheWrite, "disk is full").at(ValuationStage::Reconcile),
            start + attempt * 100_000,
        );
    }
    let stalled_at = start + 300_000;
    assert!(health.stalled(stalled_at).is_some());

    record_progress(
        &mut health,
        &mut sink,
        ValuationStage::DeferredMinute,
        stalled_at,
    );
    assert!(
        status
            .read()
            .expect("read published health")
            .stalled(stalled_at)
            .is_some(),
        "an unrelated healthy stage must not clear the published stall"
    );

    let before = revision.load(Ordering::Acquire);
    record_progress(
        &mut health,
        &mut sink,
        ValuationStage::Reconcile,
        stalled_at,
    );
    assert!(revision.load(Ordering::Acquire) > before);
    assert!(!status.read().expect("read published health").is_retrying());
}

/// A turn the stage could not act on must not clear an unresolved failing run.
///
/// Breakage: `worker/schedule.rs:attempt` calling `record_progress` for every `Ok` instead of gating on
/// `StageTurn::is_progress`. `reports.sqlite` being absent is a healthy startup state that the
/// reconcile or outbox stage can report, so a provider outage the user is already being warned
/// about would be silently retracted when either stage found the replica missing — and the retry
/// counter would restart from one when it became available.
#[test]
fn a_turn_with_nothing_to_do_leaves_an_open_failing_run_alone() {
    let (mut sink, status, revision, _dirty) = status_sink();
    let mut health = ValuationStatus::default();
    let now = 1_700_000_000_000;
    let mut retry_after = None;

    note_failure(
        &mut health,
        &mut sink,
        FaultCause::new(FailureKind::Provider, "binance HTTP 503").at(ValuationStage::Reconcile),
        now,
    );
    let published = revision.load(Ordering::Acquire);

    // Far enough past the backoff that the stage is eligible, so the gate cannot mask the result.
    let later = now + 60_000;
    let outcome = attempt(
        &mut health,
        &mut sink,
        ValuationStage::Reconcile,
        later,
        &mut retry_after,
        || Ok(StageTurn::AwaitingReplica),
    );

    assert!(matches!(outcome, Attempt::Done(StageTurn::AwaitingReplica)));
    assert_eq!(
        health.stage(ValuationStage::Reconcile).consecutive_failures,
        1,
        "an absent replica says nothing about the provider that failed"
    );
    assert_eq!(
        retry_after,
        Some(REPLICA_POLL),
        "it still has to wait, or the loop spins on the missing replica"
    );
    assert_eq!(
        revision.load(Ordering::Acquire),
        published,
        "and nothing new was published"
    );
    assert!(
        status
            .read()
            .expect("read published health")
            .stage(ValuationStage::Reconcile)
            .fault
            .is_some(),
        "the published fault is still the provider one"
    );
}

/// Store one prepared row for partition and hard-delete assertions.
///
/// Args:
///     store: Open in-memory valuation database.
///     source: Typed or legacy source partition.
///     core_uid: Test core identity.
///     row_id: Test row identity.
fn seed_value(store: &Connection, source: TradeSource, core_uid: i64, row_id: i64) {
    let minute = 1_700_000_040;
    let rate = ResolvedRate {
        quote_ordinal: 8,
        minute_utc: minute,
        resolved_minute_utc: minute,
        rate_usdt: 0.999,
        provider: "fixture".to_string(),
        symbol: "USDCUSDT".to_string(),
        orientation: RateOrientation::Direct,
        price_basis: RatePriceBasis::ExactClose,
        candle_open_ms: minute * 1_000,
        candle_close_ms: minute * 1_000 + 59_999,
        leg2_provider: None,
        leg2_symbol: None,
        leg2_orientation: None,
        leg1_rate: 0.999,
        leg2_rate: None,
    };
    let input = TradeInput {
        source,
        core_uid,
        row_id,
        closedate: minute + 5,
        quote_ordinal: 8,
        profit_quote: row_id as f64,
        spent_quote: Some(100.0),
    };
    super::super::store_trade_value(store, &input, &rate, minute * 1_000 + 120_000)
        .expect("seed prepared value");
}

/// `worker/reconcile.rs:process_event` must invalidate exactly the source/core partition named by reset or
/// legacy-purge events; widening either delete would discard unrelated cached history, while
/// narrowing it would leave stale prepared rows visible after a report database replacement.
#[test]
fn partition_events_delete_only_the_named_source_and_core() {
    let store =
        super::super::open_store(std::path::Path::new(":memory:")).expect("open valuation fixture");
    seed_value(&store, TradeSource::Typed, 1, 10);
    seed_value(&store, TradeSource::Typed, 2, 20);
    seed_value(&store, TradeSource::Legacy, 1, 30);
    let deferred = BTreeMap::from([
        (
            (TradeSource::Typed.code(), 1, 10),
            TradeInput {
                source: TradeSource::Typed,
                core_uid: 1,
                row_id: 10,
                closedate: current_minute_utc(),
                quote_ordinal: 8,
                profit_quote: 10.0,
                spent_quote: None,
            },
        ),
        (
            (TradeSource::Typed.code(), 2, 20),
            TradeInput {
                source: TradeSource::Typed,
                core_uid: 2,
                row_id: 20,
                closedate: current_minute_utc(),
                quote_ordinal: 8,
                profit_quote: 20.0,
                spent_quote: None,
            },
        ),
    ]);

    for input in deferred.values() {
        defer_trade(&store, &axis(), input).unwrap();
    }
    let reset = process_event(
        &store,
        &axis(),
        OutboxEvent {
            seq: 1,
            source: TradeSource::Typed,
            core_uid: 1,
            row_id: 0,
            action: OutboxAction::RescanCore,
        },
        None,
        &PrefetchOutcome::default(),
    );
    assert!(matches!(reset, PrepareResult::Complete { changed: true }));
    assert!(!deferred_snapshot(&store).contains_key(&(TradeSource::Typed.code(), 1, 10)));
    assert!(deferred_snapshot(&store).contains_key(&(TradeSource::Typed.code(), 2, 20)));

    let rows = store
        .prepare(
            "SELECT source_kind, core_uid, row_id FROM trade_values ORDER BY source_kind, core_uid",
        )
        .expect("prepare remaining rows")
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .expect("query remaining rows")
        .map(|row| row.expect("decode remaining row"))
        .collect::<Vec<_>>();
    assert_eq!(rows, vec![(0, 2, 20), (1, 1, 30)]);

    let purge = process_event(
        &store,
        &axis(),
        OutboxEvent {
            seq: 2,
            source: TradeSource::Legacy,
            core_uid: 1,
            row_id: 0,
            action: OutboxAction::PurgeLegacy,
        },
        None,
        &PrefetchOutcome::default(),
    );
    assert!(matches!(purge, PrepareResult::Complete { changed: true }));
    assert_eq!(
        store
            .query_row("SELECT COUNT(*) FROM trade_values", [], |row| row
                .get::<_, i64>(0))
            .expect("count remaining rows"),
        1
    );
}

/// `worker/reconcile.rs:process_event` must remove one exact prepared identity on a hard delete; retaining it
/// would let a deleted report row reappear in coverage if that identity were later reused.
#[test]
fn hard_delete_removes_one_exact_prepared_identity() {
    let store =
        super::super::open_store(std::path::Path::new(":memory:")).expect("open valuation fixture");
    seed_value(&store, TradeSource::Typed, 1, 10);
    seed_value(&store, TradeSource::Typed, 1, 11);
    let deleted = process_event(
        &store,
        &axis(),
        OutboxEvent {
            seq: 1,
            source: TradeSource::Typed,
            core_uid: 1,
            row_id: 10,
            action: OutboxAction::Delete,
        },
        None,
        &PrefetchOutcome::default(),
    );

    assert!(matches!(deleted, PrepareResult::Complete { changed: true }));
    let remaining = store
        .query_row("SELECT row_id FROM trade_values", [], |row| {
            row.get::<_, i64>(0)
        })
        .expect("read surviving identity");
    assert_eq!(remaining, 11);
}

/// Breakage: retaining an older deferred copy when a row event becomes immediately valueable lets
/// the stale input retry later and overwrite the current prepared value.
#[test]
fn row_event_replaces_a_stale_deferred_copy() {
    let store =
        super::super::open_store(std::path::Path::new(":memory:")).expect("open valuation fixture");
    let reports = Connection::open_in_memory().expect("open report fixture");
    let closedate = current_minute_utc() - 60;
    reports
        .execute_batch(&format!(
            "CREATE TABLE orders_rep (
                 core_uid INTEGER, newrecid INTEGER, closedate INTEGER,
                 basecurrency INTEGER, profitbtc REAL, spentbtc REAL
             );
             INSERT INTO orders_rep VALUES (1, 10, {closedate}, 1, 7.0, 3.0);"
        ))
        .expect("seed current report row");
    let stale = TradeInput {
        source: TradeSource::Typed,
        core_uid: 1,
        row_id: 10,
        closedate: closedate - 600,
        quote_ordinal: 8,
        profit_quote: 999.0,
        spent_quote: None,
    };
    defer_trade(&store, &axis(), &stale).unwrap();
    let loaded = load_trade(&reports, TradeSource::Typed, 1, 10)
        .expect("load the row observed by its outbox event")
        .expect("the staged row remains eligible");
    let prefetched = prefetch_rates(&store, &NoNetwork, &axis(), std::slice::from_ref(&loaded))
        .expect("resolve the current identity rate");

    let result = process_event(
        &store,
        &axis(),
        OutboxEvent {
            seq: 1,
            source: TradeSource::Typed,
            core_uid: 1,
            row_id: 10,
            action: OutboxAction::Row,
        },
        Some(loaded),
        &prefetched,
    );

    assert!(matches!(result, PrepareResult::Complete { changed: true }));
    assert!(!has_deferred(&store));
    assert_eq!(
        store
            .query_row(
                "SELECT closedate, quote_ordinal, profit_quote FROM trade_values",
                [],
                |row| Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, f64>(2)?
                )),
            )
            .expect("read current prepared value"),
        (closedate, 1, 7.0)
    );
}

/// Restricting partition re-arms to idle walks strands passed rows; re-arming on Row/Delete
/// instead would make live updates repeatedly scan the whole history.
#[test]
fn partition_invalidation_restarts_idle_and_running_reconciliation_only() {
    let rescan = OutboxEvent {
        seq: 1,
        source: TradeSource::Typed,
        core_uid: 7,
        row_id: 0,
        action: OutboxAction::RescanCore,
    };
    let row = OutboxEvent {
        seq: 2,
        source: TradeSource::Typed,
        core_uid: 7,
        row_id: 10,
        action: OutboxAction::Row,
    };

    for action in [OutboxAction::RescanCore, OutboxAction::PurgeLegacy] {
        for source_index in [0, 1] {
            for mut state in [
                None,
                Some(ReconcileState {
                    source_index,
                    after: Some((120, 7, 10)),
                    reader: None,
                }),
            ] {
                rearm_reconciliation_for_outbox(&mut state, &[OutboxEvent { action, ..rescan }]);
                let state = state.expect("partition invalidation must start a walk");
                assert_eq!(state.source_index, 0);
                assert_eq!(state.after, None);
            }
        }
    }
    for events in [
        vec![],
        vec![row],
        vec![OutboxEvent {
            action: OutboxAction::Delete,
            ..row
        }],
    ] {
        let mut idle = None;
        rearm_reconciliation_for_outbox(&mut idle, &events);
        assert!(idle.is_none());
        let mut running = Some(ReconcileState {
            source_index: 1,
            after: Some((120, 7, 10)),
            reader: None,
        });
        rearm_reconciliation_for_outbox(&mut running, &events);
        let running = running.unwrap();
        assert_eq!(running.source_index, 1);
        assert_eq!(running.after, Some((120, 7, 10)));
    }
}

/// Keeping a running cursor after a rescan strands already-visited rows without dollar values.
#[test]
fn mid_walk_rescan_revalues_rows_already_passed_by_the_cursor() {
    let _health = super::super::test_health_guard();
    let (dir, reports) = report_fixture(&[(1, 10, 1_700_000_120), (2, 20, 1_700_000_060)]);
    let store = super::super::open_store(&dir.join("valuation.sqlite")).unwrap();
    let mut reconciliation = Some(ReconcileState::new());
    let first = reconciliation_batch(&reports, TradeSource::Typed, None, 1)
        .unwrap()
        .unwrap();
    assert_eq!((first[0].core_uid, first[0].row_id), (1, 10));
    prefetch_rates(&store, &NoNetwork, &axis(), &first).unwrap();
    prepare_ready_trades(&store, &axis(), &first).unwrap();
    reconciliation.as_mut().unwrap().after = Some((first[0].closedate, 1, 10));

    // Offset adoption keeps the report rows and emits only a partition reset, no Row events.
    let rescan = OutboxEvent {
        seq: 1,
        source: TradeSource::Typed,
        core_uid: 1,
        row_id: 0,
        action: OutboxAction::RescanCore,
    };
    rearm_reconciliation_for_outbox(&mut reconciliation, &[rescan]);
    let turn = commit_batch(&store, || {
        apply_loaded_events(
            &store,
            &axis(),
            &[rescan],
            &[None],
            PrefetchOutcome::default(),
        )
    })
    .unwrap();
    assert!(turn.fault.is_none());
    assert_eq!(turn.acknowledged, Some(1));
    assert_eq!(
        store
            .query_row("SELECT count(*) FROM trade_values", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );

    let mut state = reconciliation.unwrap();
    for source in [TradeSource::Typed, TradeSource::Legacy]
        .into_iter()
        .skip(state.source_index)
    {
        loop {
            let batch = reconciliation_batch(&reports, source, state.after, 1)
                .unwrap()
                .unwrap();
            if batch.is_empty() {
                state.after = None;
                break;
            }
            prefetch_rates(&store, &NoNetwork, &axis(), &batch).unwrap();
            prepare_ready_trades(&store, &axis(), &batch).unwrap();
            state.after = batch
                .last()
                .map(|input| (input.closedate, input.core_uid, input.row_id));
        }
    }
    let valued = store.prepare("SELECT core_uid,row_id,profit_usdt,spent_usdt FROM trade_values ORDER BY core_uid,row_id")
        .unwrap().query_map([], |row| Ok((row.get::<_,i64>(0)?,row.get::<_,i64>(1)?,row.get::<_,f64>(2)?,row.get::<_,f64>(3)?)))
        .unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
    assert_eq!(valued, vec![(1, 10, 1.0, 10.0), (2, 20, 1.0, 10.0)]);
    drop(store);
    drop(reports);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Event-aligned observations must let a later missing row delete the value prepared by an earlier
/// observation. Breakage: `worker/reconcile.rs:consume_outbox` retaining only `Some` observations would
/// preserve a stale figure after a same-key row is removed, so the user could read deleted profit.
#[test]
fn a_later_missing_row_observation_deletes_the_earlier_prepared_value() {
    let store =
        super::super::open_store(std::path::Path::new(":memory:")).expect("open valuation fixture");
    let reports = Connection::open_in_memory().expect("open report fixture");
    let closedate = current_minute_utc() - 60;
    reports
        .execute_batch(&format!(
            "CREATE TABLE orders_rep (
                 core_uid INTEGER, newrecid INTEGER, closedate INTEGER,
                 basecurrency INTEGER, profitbtc REAL, spentbtc REAL
             );
             INSERT INTO orders_rep VALUES (1, 10, {closedate}, 1, 7.0, 3.0);"
        ))
        .expect("seed report row for the first observation");
    let event = OutboxEvent {
        seq: 1,
        source: TradeSource::Typed,
        core_uid: 1,
        row_id: 10,
        action: OutboxAction::Row,
    };
    let first = load_trade(&reports, TradeSource::Typed, 1, 10)
        .expect("load the first row observation")
        .expect("first observation finds the row");
    reports
        .execute(
            "DELETE FROM orders_rep WHERE core_uid=1 AND newrecid=10",
            [],
        )
        .expect("remove the row before the later observation");
    let second =
        load_trade(&reports, TradeSource::Typed, 1, 10).expect("load the later row observation");
    assert!(
        second.is_none(),
        "fixture must provide a later missing observation"
    );
    let prefetched = prefetch_rates(&store, &NoNetwork, &axis(), std::slice::from_ref(&first))
        .expect("resolve the first identity rate");

    assert!(matches!(
        process_event(&store, &axis(), event, Some(first), &prefetched),
        PrepareResult::Complete { changed: true }
    ));
    assert_eq!(
        store
            .query_row("SELECT COUNT(*) FROM trade_values", [], |row| row
                .get::<_, i64>(0))
            .expect("count first prepared value"),
        1
    );

    assert!(matches!(
        process_event(
            &store,
            &axis(),
            OutboxEvent { seq: 2, ..event },
            second,
            &PrefetchOutcome::default(),
        ),
        PrepareResult::Complete { changed: true }
    ));
    assert_eq!(
        store
            .query_row("SELECT COUNT(*) FROM trade_values", [], |row| row
                .get::<_, i64>(0))
            .expect("count values after the missing observation"),
        0,
        "the later missing observation must remove the earlier prepared figure"
    );
}

/// Deferred-minute wakeups must be capped at the next boundary without shortening unrelated
/// backoff. Breakage: `worker/schedule.rs:park_delay` omitting `until_next_minute` lets an eligible candle
/// wait for a multi-minute retry, while applying it without deferred work turns recovery into a
/// needless one-minute loop.
#[test]
fn deferred_minute_deadline_caps_only_the_deferred_park() {
    let status = ValuationStatus::default();
    let now_ms = 1_700_000_010_000;
    let long_delay = Duration::from_secs(300);
    let idle = CurrentRateState::default();

    assert_eq!(
        park_delay(&status, &idle, false, true, long_delay, now_ms),
        Duration::from_millis(30_250),
        "a deferred row at this mid-minute instant must wake at 00:00.250"
    );
    assert_eq!(
        park_delay(&status, &idle, false, false, long_delay, now_ms),
        long_delay,
        "recovery and ordinary backoff are not minute-capped without deferred work"
    );

    let mut fresh = CurrentRateState::default();
    fresh.rates.insert(
        8,
        super::super::CurrentRate {
            rate_usdt: 1.0,
            provider: "fixture".to_string(),
            symbol: "USDCUSDT".to_string(),
            fetched_at_ms: now_ms + 5_000 - super::super::FRESHNESS_MS,
        },
    );
    assert_eq!(
        park_delay(&status, &fresh, true, true, long_delay, now_ms),
        Duration::from_secs(5),
        "the earliest freshness deadline still wins over the minute cap"
    );
    assert!(
        !park_delay(&status, &idle, false, true, long_delay, 1_700_000_040_250).is_zero(),
        "the next boundary must remain a positive future delay at a boundary margin"
    );
}

/// Breakage: removing `DEFERRED_BATCH` lets a large restored history monopolize one worker turn,
/// delaying newly committed report events until every old row has been retried.
#[test]
fn deferred_processing_yields_after_one_bounded_batch() {
    let store =
        super::super::open_store(std::path::Path::new(":memory:")).expect("open valuation fixture");
    let minute = current_minute_utc() - 60;
    let deferred = (0..=DEFERRED_BATCH)
        .map(|offset| {
            let input = TradeInput {
                source: TradeSource::Typed,
                core_uid: 1,
                row_id: offset as i64,
                closedate: minute,
                quote_ordinal: 1,
                profit_quote: 1.0,
                spent_quote: None,
            };
            (trade_key(&input), input)
        })
        .collect::<BTreeMap<_, _>>();
    let generation = AtomicU64::new(0);
    let dirty = AtomicBool::new(false);

    for input in deferred.values() {
        defer_trade(&store, &axis(), input).unwrap();
    }
    let turn = process_deferred(&store, &NoNetwork, &axis(), &generation, &dirty)
        .expect("process one deferred batch");

    assert!(matches!(turn, StageTurn::Ran { more: true }));
    assert_eq!(deferred_snapshot(&store).len(), 1);
}

/// A provider range with no candle must persist retry pacing without creating a terminal rate.
///
/// Breakage: restoring a permanent-miss row makes the trade disappear from pending coverage and
/// prevents the later market observation from ever entering the user's historical total.
#[test]
fn unresolved_rate_remains_retryable_without_a_terminal_cache_entry() {
    let store =
        super::super::open_store(std::path::Path::new(":memory:")).expect("open valuation fixture");
    let minute = current_minute_utc() - 120;
    let input = TradeInput {
        source: TradeSource::Typed,
        core_uid: 1,
        row_id: 10,
        closedate: minute + 5,
        quote_ordinal: 8,
        profit_quote: 5.0,
        spent_quote: Some(100.0),
    };

    let result = prepare_trade(&store, &MissingSource, &axis(), &input, false);
    assert!(matches!(result, PrepareResult::Deferred { changed: false }));
    assert_eq!(
        super::super::cached_rate(&store, 8, minute).expect("read unresolved rate"),
        None
    );
    assert!(
        super::super::rate_search_start(&store, 8, minute, now_unix_ms_i64())
            .expect("read retry schedule")
            .is_none()
    );
}

/// Breakage: dropping the canonical-exact miss set from `prefetch_rates` makes per-row preparation
/// repeat the same Binance/Bybit exact requests that the batch already proved empty.
#[test]
fn exact_prefetch_misses_are_not_requested_again_per_row() {
    let store =
        super::super::open_store(std::path::Path::new(":memory:")).expect("open valuation fixture");
    let minute = current_minute_utc() - 120;
    let input = TradeInput {
        source: TradeSource::Typed,
        core_uid: 1,
        row_id: 10,
        closedate: minute,
        quote_ordinal: 8,
        profit_quote: 5.0,
        spent_quote: None,
    };
    let source = CountingSource::new(&[]);

    let prefetched = prefetch_rates(&store, &source, &axis(), std::slice::from_ref(&input))
        .expect("prefetch exact routes");
    assert!(
        prefetched
            .canonical_exact_missing
            .contains(&(input.quote_ordinal, minute))
    );
    source.calls.lock().expect("clear prefetch calls").clear();

    assert!(matches!(
        prepare_trade(&store, &source, &axis(), &input, true),
        PrepareResult::Deferred { .. }
    ));
    assert!(
        source
            .calls
            .lock()
            .expect("read preparation calls")
            .iter()
            .all(|(provider, symbol, start, end)| {
                !matches!(*provider, "binance_spot" | "bybit_spot")
                    || !matches!(symbol.as_str(), "USDCUSDT" | "USDTUSDC")
                    || *start != minute
                    || *end != minute
            })
    );
}

/// A persisted retry that becomes due must consume a newly retained successor without any new
/// report event. Breakage: dropping the deferred row after acknowledging its outbox event leaves
/// the user's historical total pending forever on a long-running server.
#[test]
fn due_retry_values_the_row_when_a_successor_appears() {
    let store =
        super::super::open_store(std::path::Path::new(":memory:")).expect("open valuation fixture");
    let requested = current_minute_utc() - 180;
    let successor = requested + 60;
    let input = TradeInput {
        source: TradeSource::Typed,
        core_uid: 1,
        row_id: 10,
        closedate: requested + 5,
        quote_ordinal: 8,
        profit_quote: 5.0,
        spent_quote: Some(100.0),
    };
    assert!(matches!(
        prepare_trade(&store, &MissingSource, &axis(), &input, false),
        PrepareResult::Deferred { changed: false }
    ));
    store
        .execute(
            "UPDATE rate_searches SET searched_through_minute=?1, next_retry_at_ms=0",
            [requested],
        )
        .expect("make the next minute newly searchable");
    let source = CountingSource::new(&[("USDCUSDT", 1.001)]).at_minute(successor);
    let generation = AtomicU64::new(0);
    let dirty = AtomicBool::new(false);
    defer_trade(&store, &axis(), &input).unwrap();

    process_deferred(&store, &source, &axis(), &generation, &dirty).expect("process due successor");

    assert!(!has_deferred(&store));
    let stored = store
        .query_row(
            "SELECT resolved_minute_utc, price_basis FROM rates WHERE quote_ordinal=8",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )
        .expect("read successor provenance");
    assert_eq!(stored, (successor, RatePriceBasis::SuccessorOpen.code()));
    assert_eq!(
        store
            .query_row("SELECT COUNT(*) FROM trade_values", [], |row| row
                .get::<_, i64>(0))
            .expect("count prepared rows"),
        1
    );
}

/// Removing the error-side publication from `worker/trades.rs:settle_prefetch` would leave earlier
/// prepared rows invisible while a later provider retry keeps failing.
#[test]
fn partial_prefetch_failure_publishes_committed_progress() {
    let generation = AtomicU64::new(7);
    let dirty = AtomicBool::new(false);

    let result = settle_prefetch(
        Err(PrefetchError {
            fault: FaultCause::new(FailureKind::Provider, "later route timed out"),
            changed: true,
        }),
        &generation,
        &dirty,
    );

    assert_eq!(
        result,
        Err(FaultCause::new(
            FailureKind::Provider,
            "later route timed out"
        ))
    );
    assert_eq!(generation.load(Ordering::Acquire), 8);
    assert!(dirty.load(Ordering::Acquire));
}

/// Omitting unresolved rows from startup reconciliation loses their in-memory wake after restart;
/// ignoring the persisted boundary then turns the restored row into a provider hot loop.
#[test]
fn reconciliation_restores_pending_rows_without_bypassing_the_retry_boundary() {
    let _health = super::super::test_health_guard();
    let dir = std::env::temp_dir().join(format!(
        "moonterminal-reconcile-miss-{}-{}",
        std::process::id(),
        crate::util::now_unix_ms_i64()
    ));
    std::fs::create_dir_all(&dir).expect("create reconciliation fixture directory");
    let path = dir.join("valuation.sqlite");
    let minute = 1_700_000_040;
    {
        let store = super::super::open_store(&path).expect("open valuation fixture");
        super::super::store_rate_search(&store, 8, minute, minute + 60, now_unix_ms_i64(), false)
            .expect("persist retry boundary");
    }
    let reports = Connection::open_in_memory().expect("open report fixture");
    reports
        .execute_batch(
            "CREATE TABLE orders_rep (
                 core_uid INTEGER, newrecid INTEGER, closedate INTEGER,
                 basecurrency INTEGER, profitbtc REAL, spentbtc REAL
             );
             INSERT INTO orders_rep VALUES (1, 10, 1700000045, 8, 5.0, 100.0);",
        )
        .expect("seed report fixture");
    let attach = format!(
        "ATTACH DATABASE '{}' AS valuation",
        path.to_string_lossy()
            .replace('\\', "/")
            .replace('\'', "''")
    );
    reports
        .execute(&attach, [])
        .expect("attach valuation fixture");

    let pending = reconciliation_batch(&reports, TradeSource::Typed, None, 256)
        .expect("scan startup reconciliation")
        .expect("valuation cache attached");

    assert_eq!(pending.len(), 1);
    let store = super::super::open_store(&path).expect("reopen valuation fixture");
    defer_trade(&store, &axis(), &pending[0]).unwrap();
    assert!(!current_minute_closed_any(&store));
    drop(store);
    drop(reports);
    std::fs::remove_dir_all(&dir).expect("remove reconciliation fixture directory");
}

/// Adding an empty-outbox early return to `worker/trades.rs:reconciliation_batch` would strand historical
/// rows whose events were acknowledged before cache quarantine; reconciliation must discover them
/// independently of durable change notifications.
#[test]
fn empty_replacement_reconciles_rows_after_outbox_acknowledgement() {
    let _health = super::super::test_health_guard();
    let dir = std::env::temp_dir().join(format!(
        "moonterminal-reconcile-acked-{}-{}",
        std::process::id(),
        crate::util::now_unix_ms_i64()
    ));
    std::fs::create_dir_all(&dir).expect("create acknowledged reconciliation fixture");
    let path = dir.join("valuation.sqlite");
    drop(super::super::open_store(&path).expect("open empty replacement cache"));
    let reports = Connection::open_in_memory().expect("open acknowledged report fixture");
    reports
        .execute_batch(
            "CREATE TABLE orders_rep (
                 core_uid INTEGER, newrecid INTEGER, closedate INTEGER,
                 basecurrency INTEGER, profitbtc REAL, spentbtc REAL
             );
             INSERT INTO orders_rep VALUES (4, 99, 1700000045, 8, 5.0, 100.0);",
        )
        .expect("seed historical report row");
    super::super::init_report_outbox(&reports).expect("initialize empty report outbox");
    assert!(
        super::super::read_outbox(&reports, 10)
            .expect("read acknowledged outbox")
            .is_empty()
    );
    let attach = format!(
        "ATTACH DATABASE '{}' AS valuation",
        path.to_string_lossy()
            .replace('\\', "/")
            .replace('\'', "''")
    );
    reports
        .execute(&attach, [])
        .expect("attach empty replacement");

    let pending = reconciliation_batch(&reports, TradeSource::Typed, None, 256)
        .expect("scan historical rows independently of outbox")
        .expect("valuation cache attached");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].core_uid, 4);
    assert_eq!(pending[0].row_id, 99);
    assert_eq!(pending[0].quote_ordinal, 8);

    drop(reports);
    std::fs::remove_dir_all(&dir).expect("remove acknowledged reconciliation fixture");
}

/// Changing `worker/stage.rs:reset_after_recovery` to leave reconciliation as `None` or retain the old
/// in-flight ACK would omit acknowledged historical trades or skip work tied to the retired cache.
#[test]
fn recovery_resets_the_full_reconciliation_cursor() {
    let input = TradeInput {
        source: TradeSource::Typed,
        core_uid: 4,
        row_id: 99,
        closedate: 1_700_000_045,
        quote_ordinal: 8,
        profit_quote: 5.0,
        spent_quote: Some(100.0),
    };
    let retired = super::super::open_store(std::path::Path::new(":memory:")).unwrap();
    defer_trade(&retired, &axis(), &input).unwrap();
    drop(retired);
    let replacement = super::super::open_store(std::path::Path::new(":memory:")).unwrap();
    let mut reconciliation = None;
    let mut pending_ack = Some(512);
    let mut outbox_reader = None;

    reset_after_recovery(&mut reconciliation, &mut pending_ack, &mut outbox_reader);

    assert!(!has_deferred(&replacement));
    let state = reconciliation.expect("full reconciliation must restart");
    assert_eq!(state.source_index, 0);
    assert_eq!(state.after, None);
    assert!(state.reader.is_none());
    assert_eq!(pending_ack, None);
    assert!(outbox_reader.is_none());
}

/// Changing `worker/stage.rs:unacknowledged_events` to return the full batch would process and enqueue
/// the same 512-event prefix repeatedly while the report writer is still applying its first ACK.
#[test]
fn in_flight_ack_filters_the_same_durable_prefix() {
    let events = (1..=512)
        .map(|seq| OutboxEvent {
            seq,
            source: TradeSource::Typed,
            core_uid: 1,
            row_id: seq,
            action: OutboxAction::Delete,
        })
        .collect::<Vec<_>>();
    let mut pending_ack = Some(512);

    assert!(unacknowledged_events(&events, &mut pending_ack).is_empty());
    assert_eq!(pending_ack, Some(512));

    let next = [OutboxEvent {
        seq: 513,
        source: TradeSource::Typed,
        core_uid: 1,
        row_id: 513,
        action: OutboxAction::Delete,
    }];
    assert_eq!(unacknowledged_events(&next, &mut pending_ack), &next);
    assert_eq!(pending_ack, None);
}

/// Minimal attached report fixture for reconciliation-walk tests.
///
/// Args:
///     rows: `(core_uid, newrecid, closedate)` tuples inserted in the given order.
///
/// Returns:
///     Fixture directory and an in-memory report connection with an attached valuation cache.
fn report_fixture(rows: &[(i64, i64, i64)]) -> (std::path::PathBuf, Connection) {
    let dir = std::env::temp_dir().join(format!(
        "moonterminal-reconcile-order-{}-{}-{}",
        std::process::id(),
        crate::util::now_unix_ms_i64(),
        REPORT_FIXTURE_SEQUENCE.fetch_add(1, Ordering::Relaxed),
    ));
    std::fs::create_dir_all(&dir).expect("create reconciliation order fixture directory");
    let path = dir.join("valuation.sqlite");
    drop(super::super::open_store(&path).expect("open valuation fixture"));
    let reports = Connection::open_in_memory().expect("open report fixture");
    reports
        .execute_batch(
            "CREATE TABLE orders_rep (
                 core_uid INTEGER, newrecid INTEGER, closedate INTEGER,
                 basecurrency INTEGER, profitbtc REAL, spentbtc REAL
             );",
        )
        .expect("create report fixture");
    for (core_uid, row_id, closedate) in rows {
        reports
            .execute(
                "INSERT INTO orders_rep VALUES (?1, ?2, ?3, 1, 1.0, 10.0)",
                rusqlite::params![core_uid, row_id, closedate],
            )
            .expect("seed report fixture row");
    }
    // Attach through the production helper so the fixture exercises the same read-only URI and
    // validation path the app uses, rather than a connection shape production never creates.
    assert!(
        super::super::attach_store(&reports, &path).expect("attach valuation fixture"),
        "fixture cache must attach"
    );
    (dir, reports)
}

/// Restoring the ascending `ORDER BY r.core_uid, r.{id_column}` in
/// `worker/trades.rs:reconciliation_batch` would value the oldest trades of the lowest-numbered core
/// first, so a user watching today's report waits out the entire history before their rows carry a
/// USDT value — the 47-minute, 539k-row backfill this ordering exists to avoid.
#[test]
fn reconciliation_values_the_newest_trades_before_older_ones() {
    let _health = super::super::test_health_guard();
    // Deliberately adversarial: the NEWEST trade belongs to the HIGHEST core uid, so an ascending
    // core-ordered walk would return it last rather than first.
    let (dir, reports) = report_fixture(&[
        (1, 10, 1_700_000_060),
        (1, 11, 1_700_000_120),
        (22, 100, 1_700_009_000),
        (22, 101, 1_700_008_000),
        (7, 55, 1_700_005_000),
    ]);

    let batch = reconciliation_batch(&reports, TradeSource::Typed, None, 256)
        .expect("scan newest-first reconciliation")
        .expect("valuation cache attached");

    let order = batch
        .iter()
        .map(|input| (input.core_uid, input.row_id))
        .collect::<Vec<_>>();
    assert_eq!(
        order,
        vec![(22, 100), (22, 101), (7, 55), (1, 11), (1, 10)],
        "batch must descend by closedate regardless of core uid"
    );
    drop(reports);
    std::fs::remove_dir_all(&dir).expect("remove reconciliation order fixture directory");
}

/// Dropping `core_uid`/`row_id` from the descending keyset in `worker/trades.rs:reconciliation_batch`
/// would leave the cursor unable to separate rows that share a `closedate`: the walk either
/// re-reads a tied group forever or steps over its remainder. Both are silent — the first spins the
/// worker, the second permanently leaves those trades unvalued.
#[test]
fn reconciliation_visits_every_row_once_when_close_dates_tie() {
    let _health = super::super::test_health_guard();
    // Five rows share one closedate across three cores; two more sit on either side of it.
    let seeded = [
        (1, 10, 1_700_000_500),
        (3, 20, 1_700_000_400),
        (3, 21, 1_700_000_400),
        (9, 30, 1_700_000_400),
        (9, 31, 1_700_000_400),
        (2, 40, 1_700_000_400),
        (5, 50, 1_700_000_300),
    ];
    let (dir, reports) = report_fixture(&seeded);

    // Batch size 2 forces the cursor to resume inside the tied group.
    let mut cursor = None;
    let mut visited = Vec::new();
    // Bounded on purpose: a lost tie-break must fail this test, never hang the suite.
    let max_turns = seeded.len() * 2 + 4;
    for turn in 0..=max_turns {
        assert!(
            turn < max_turns,
            "reconciliation cursor failed to terminate"
        );
        let batch = reconciliation_batch(&reports, TradeSource::Typed, cursor, 2)
            .expect("scan tied reconciliation batch")
            .expect("valuation cache attached");
        if batch.is_empty() {
            break;
        }
        cursor = batch
            .last()
            .map(|input| (input.closedate, input.core_uid, input.row_id));
        visited.extend(batch.iter().map(|input| (input.core_uid, input.row_id)));
    }

    let mut seen = visited;
    seen.sort_unstable();
    let mut expected = seeded
        .iter()
        .map(|(core_uid, row_id, _)| (*core_uid, *row_id))
        .collect::<Vec<_>>();
    expected.sort_unstable();
    // Comparing sorted vectors (not sets) catches a duplicate visit as well as a missing one.
    assert_eq!(
        seen, expected,
        "every seeded row must be visited exactly once"
    );
    drop(reports);
    std::fs::remove_dir_all(&dir).expect("remove reconciliation order fixture directory");
}

/// Lowering `worker/trades.rs:reconciliation_batch`'s `(i64::MAX, i64::MAX, i64::MAX)` seed to any value
/// at or below a real key — the plausible shape being a leftover ascending `(-1, -1, -1)` — makes a
/// restart resume below the newest rows instead of above them. Trades that arrived while the app
/// was closed then stay unvalued until the whole remaining backlog drains, which is the very wait
/// the descending walk exists to remove.
#[test]
fn a_restart_covers_trades_that_arrived_above_the_previous_cursor() {
    let _health = super::super::test_health_guard();
    let (dir, reports) = report_fixture(&[
        (1, 10, 1_700_000_100),
        (1, 11, 1_700_000_200),
        (1, 12, 1_700_000_300),
    ]);
    // Walk down to the oldest row, as a long backfill would.
    let cursor = Some((1_700_000_200, 1, 11));
    let tail = reconciliation_batch(&reports, TradeSource::Typed, cursor, 256)
        .expect("scan reconciliation tail")
        .expect("valuation cache attached");
    assert_eq!(
        tail.iter().map(|i| i.row_id).collect::<Vec<_>>(),
        vec![10],
        "a descended cursor must only see older rows"
    );

    // A newer trade lands while the cursor sits in history.
    reports
        .execute(
            "INSERT INTO orders_rep VALUES (4, 99, ?1, 1, 1.0, 10.0)",
            rusqlite::params![1_700_000_900_i64],
        )
        .expect("insert a newer trade");

    let resumed = reconciliation_batch(&reports, TradeSource::Typed, None, 256)
        .expect("scan after restart")
        .expect("valuation cache attached");

    assert_eq!(
        resumed.first().map(|input| (input.core_uid, input.row_id)),
        Some((4, 99)),
        "a restart must start at the newest row, not the previous cursor"
    );
    drop(reports);
    std::fs::remove_dir_all(&dir).expect("remove reconciliation order fixture directory");
}

/// Provider boundary that records every request and answers from a scripted price table.
struct CountingSource {
    /// Symbols that resolve, and the close they resolve to.
    prices: std::collections::HashMap<&'static str, f64>,
    /// Every `(provider, symbol, start minute, end minute)` asked for, in request order.
    calls: Mutex<Vec<(&'static str, String, i64, i64)>>,
    /// When set, every request fails transiently with this reason instead of answering.
    transient: Option<&'static str>,
    /// Optional fixed candle minute used to model a sparse provider response.
    candle_minute: Option<i64>,
}

/// Complete synthetic candle history gives scalar and range requests the same rate provenance.
struct DenseSource;

impl SpotRateSource for DenseSource {
    /// Return every requested USDC candle so batching cannot manufacture sparse-history gaps.
    fn candles(
        &self,
        _provider: &'static str,
        symbol: &str,
        start: i64,
        end: i64,
    ) -> Result<Vec<super::super::provider::SpotCandle>, FetchFailure> {
        if symbol != "USDCUSDT" {
            return Err(FetchFailure::Missing);
        }
        Ok((start..=end)
            .step_by(60)
            .map(|minute| super::super::provider::SpotCandle {
                open_ms: minute * 1000,
                close_ms: minute * 1000 + 59_999,
                open: 1.001,
                close: 1.001,
            })
            .collect())
    }
}

impl CountingSource {
    /// Build a source answering only the listed symbols.
    ///
    /// Args:
    ///     prices: Provider symbols and the closes they should return.
    ///
    /// Returns:
    ///     A scripted source that treats every unlisted route as permanently absent.
    fn new(prices: &[(&'static str, f64)]) -> Self {
        Self {
            prices: prices.iter().copied().collect(),
            calls: Mutex::new(Vec::new()),
            transient: None,
            candle_minute: None,
        }
    }

    /// Build a source whose every route fails transiently.
    ///
    /// Returns:
    ///     A scripted source that reports a connection failure for every request.
    fn unreachable() -> Self {
        Self {
            prices: std::collections::HashMap::new(),
            calls: Mutex::new(Vec::new()),
            transient: Some("connection reset"),
            candle_minute: None,
        }
    }

    /// Pin every scripted candle to one provider minute.
    ///
    /// Args:
    ///     minute: Fixed UTC candle-open minute in Unix seconds.
    ///
    /// Returns:
    ///     This source configured to return the candle only when the request contains that minute.
    fn at_minute(mut self, minute: i64) -> Self {
        self.candle_minute = Some(minute);
        self
    }

    /// How many provider requests have been made so far.
    ///
    /// Returns:
    ///     The number of calls recorded across all routes.
    fn call_count(&self) -> usize {
        self.calls.lock().expect("call log").len()
    }
}

impl SpotRateSource for CountingSource {
    /// Answer a scripted symbol with one closed candle, or report the route absent.
    ///
    /// Args:
    ///     provider: Canonical provider identifier.
    ///     symbol: Provider-native market symbol.
    ///     start_minute_utc: First requested UTC minute.
    ///     end_minute_utc: Last requested UTC minute.
    ///
    /// Returns:
    ///     One candle for a scripted symbol, or a route/range or transient failure.
    fn candles(
        &self,
        provider: &'static str,
        symbol: &str,
        start_minute_utc: i64,
        end_minute_utc: i64,
    ) -> Result<Vec<super::super::provider::SpotCandle>, FetchFailure> {
        self.calls.lock().expect("call log").push((
            provider,
            symbol.to_string(),
            start_minute_utc,
            end_minute_utc,
        ));
        if let Some(reason) = self.transient {
            return Err(FetchFailure::Transient(reason.to_string()));
        }
        let candle_minute = self.candle_minute.unwrap_or(start_minute_utc);
        if !(start_minute_utc..=end_minute_utc).contains(&candle_minute) {
            return Err(FetchFailure::Missing);
        }
        match self.prices.get(symbol) {
            Some(&close) => Ok(vec![super::super::provider::SpotCandle {
                open_ms: candle_minute * 1000,
                close_ms: candle_minute * 1000 + 59_999,
                open: close,
                close,
            }]),
            None => Err(FetchFailure::Missing),
        }
    }
}

/// The minute every current-rate fixture resolves against.
const RATE_MINUTE: i64 = 1_800_000_000;

/// Serializes the tests that publish a current-rate snapshot.
///
/// `publish_current_rates` replaces ONE process-wide cell, so tests that publish run against
/// shared state whatever their own fixtures say. Only a test that READS that cell back strictly
/// needs the lock, but a writer running unserialized beside it would overwrite the value under
/// assertion — so every publisher takes it.
static PUBLISH_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Claim the publication lock, ignoring a poisoning left by an unrelated failed test.
fn publish_guard() -> std::sync::MutexGuard<'static, ()> {
    PUBLISH_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Build a pass already scoped to the given ordinals, as if the report scan had just run.
///
/// Args:
///     ordinals: Quote ordinals queued for the pass.
///
/// Returns:
///     Current-rate state scoped to [`RATE_MINUTE`].
fn scoped_pass(ordinals: &[i64]) -> CurrentRateState {
    CurrentRateState {
        minute: Some(RATE_MINUTE),
        pending: ordinals.to_vec(),
        scanned: Some(RATE_MINUTE),
        ordinals: ordinals.to_vec(),
        ..CurrentRateState::default()
    }
}

/// The refresh throttle must be read in the unit its operands actually carry.
///
/// Breakage: `worker/live_rates.rs::refresh_is_due` comparing `minute - armed` against
/// `CURRENT_REFRESH_MINUTES` without the `* 60`. `current_minute_utc` returns Unix SECONDS rounded
/// to a minute, so adjacent minutes differ by 60 and `60 >= 5` holds immediately — the five-minute
/// throttle silently becomes a one-minute one, and both the provider traffic and the requery of
/// every open Report host and the Analytics window go back to once a minute. It reads correct at a
/// glance, which is exactly why it needs pinning; the scan throttle three lines below carries the
/// `* 60` and would keep working, so nothing else would flag it.
#[test]
fn the_refresh_throttle_counts_seconds_not_minutes() {
    let armed = RATE_MINUTE;
    assert!(
        refresh_is_due(armed, None, true),
        "a pass that has never run is due"
    );
    assert!(
        !refresh_is_due(armed + 60, Some(armed), true),
        "one minute later is NOT due"
    );
    assert!(
        !refresh_is_due(armed + CURRENT_REFRESH_MINUTES * 60 - 1, Some(armed), true),
        "one second short of the interval is not due"
    );
    assert!(
        refresh_is_due(armed + CURRENT_REFRESH_MINUTES * 60, Some(armed), true),
        "the interval itself is due"
    );
    assert!(
        !refresh_is_due(armed + 3_600, Some(armed), false),
        "a pass still draining is never re-armed under itself"
    );
}

/// A cold refresh of K currencies must cost K turns, not one turn of K sequential network waits.
///
/// Breakage: `worker/live_rates.rs::resolve_next_rate` draining `state.pending` in a loop instead of taking
/// one entry per call. Each currency costs up to four sequential provider routes at a fifteen
/// second timeout, so a batched turn would park reconciliation and the outbox behind minutes of
/// network wait while the user watches an unmoving backfill.
#[test]
fn a_refresh_pass_asks_one_provider_per_turn() {
    let _published = publish_guard();
    let source = CountingSource::new(&[("BTCUSDT", 60_000.0), ("ETHUSDT", 3_000.0)]);
    let generation = AtomicU64::new(0);
    let dirty = AtomicBool::new(false);
    let mut state = scoped_pass(&[0, 2]);

    let first = resolve_next_rate(&source, &generation, &dirty, &mut state, RATE_MINUTE);
    assert_eq!(first, Ok(StageTurn::Ran { more: true }));
    assert_eq!(source.call_count(), 1, "one currency per turn");

    let second = resolve_next_rate(&source, &generation, &dirty, &mut state, RATE_MINUTE);
    assert_eq!(second, Ok(StageTurn::Drained));
    assert_eq!(source.call_count(), 2);
    assert_eq!(
        generation.load(Ordering::Relaxed),
        1,
        "the finished pass publishes exactly once, through the DATA generation"
    );
    assert!(dirty.load(Ordering::Relaxed));
}

/// Breakage: changing `worker/live_rates.rs::resolve_next_rate` back to an exact `minute - 60` request would
/// leave a sparse USDC rate unavailable, preventing Analytics from aggregating current PnL even
/// though a closed candle still exists inside freshness.
#[test]
fn a_current_refresh_requests_the_full_closed_freshness_window() {
    let _published = publish_guard();
    let sparse_minute = RATE_MINUTE - 120;
    let source = CountingSource::new(&[("USDCUSDT", 1.001)]).at_minute(sparse_minute);
    let generation = AtomicU64::new(0);
    let dirty = AtomicBool::new(false);
    let mut state = scoped_pass(&[8]);

    assert_eq!(
        resolve_next_rate(&source, &generation, &dirty, &mut state, RATE_MINUTE),
        Ok(StageTurn::Drained)
    );
    assert_eq!(state.rates.get(&8).map(|rate| rate.rate_usdt), Some(1.001));
    assert_eq!(
        source.calls.lock().expect("call log").as_slice(),
        &[(
            "binance_spot",
            "USDCUSDT".to_string(),
            RATE_MINUTE - super::super::FRESHNESS_MS / 1_000,
            RATE_MINUTE - 60,
        )],
    );
}

/// A drained pass must issue no further requests until the refresh gate arms another one.
///
/// Breakage: `worker/live_rates.rs::resolve_next_rate` refilling `pending` when it empties. The worker
/// re-runs every stage each 25 ms while reconciling, so that would hammer the exchange
/// continuously and get the user's address rate-limited.
///
/// The refresh gate in `refresh_current_rates` that decides WHEN `pending` is refilled is a
/// separate guard, and this test does not reach it: it calls `resolve_next_rate` directly, because
/// the enclosing function opens a report reader against the real data directory.
#[test]
fn a_drained_pass_stops_asking_within_the_same_minute() {
    let _published = publish_guard();
    let source = CountingSource::new(&[("BTCUSDT", 60_000.0)]);
    let generation = AtomicU64::new(0);
    let dirty = AtomicBool::new(false);
    let mut state = scoped_pass(&[0]);

    assert_eq!(
        resolve_next_rate(&source, &generation, &dirty, &mut state, RATE_MINUTE),
        Ok(StageTurn::Drained)
    );
    let after_first_pass = source.call_count();
    for _ in 0..5 {
        assert_eq!(
            resolve_next_rate(&source, &generation, &dirty, &mut state, RATE_MINUTE),
            Ok(StageTurn::Drained)
        );
    }
    assert_eq!(
        source.call_count(),
        after_first_pass,
        "a drained pass must cost nothing"
    );
}

/// A currency whose routes have all gone permanently absent must lose its cached price.
///
/// Breakage: `worker/live_rates.rs::resolve_next_rate` inserting into `missing` without removing from
/// `rates` — a delisted market's last price would keep rendering as the current rate forever,
/// because nothing else would ever refresh it away.
#[test]
fn a_permanently_missing_route_drops_the_price_it_used_to_have() {
    let _published = publish_guard();
    let generation = AtomicU64::new(0);
    let dirty = AtomicBool::new(false);
    let mut state = scoped_pass(&[0]);
    let listed = CountingSource::new(&[("BTCUSDT", 60_000.0)]);
    resolve_next_rate(&listed, &generation, &dirty, &mut state, RATE_MINUTE).expect("first pass");
    assert!(state.rates.contains_key(&0));

    state.pending = vec![0];
    let delisted = CountingSource::new(&[]);
    resolve_next_rate(&delisted, &generation, &dirty, &mut state, RATE_MINUTE)
        .expect("second pass");
    assert!(
        !state.rates.contains_key(&0),
        "the stale price must be gone"
    );
    assert!(state.missing.contains(&0));
}

/// A transient provider failure must leave the currency queued rather than silently skipped.
///
/// Breakage: `worker/live_rates.rs::resolve_next_rate` popping `pending` before the request rather than after
/// it resolves — one connection reset would drop that currency until a later refresh pass, and its
/// trades would read as permanently unconvertible rather than as still being fetched.
#[test]
fn a_transient_failure_leaves_the_currency_queued() {
    let source = CountingSource::unreachable();
    let generation = AtomicU64::new(0);
    let dirty = AtomicBool::new(false);
    let mut state = scoped_pass(&[0, 2]);

    let outcome = resolve_next_rate(&source, &generation, &dirty, &mut state, RATE_MINUTE);
    assert!(
        outcome.is_err(),
        "a transient failure is reported, not swallowed"
    );
    assert_eq!(state.pending, vec![0, 2], "nothing is consumed");
    assert!(state.rates.is_empty());
    assert!(state.missing.is_empty(), "transient is not permanent");
    assert_eq!(
        generation.load(Ordering::Relaxed),
        0,
        "nothing was published"
    );
}

/// A rate that ages past the window must be dropped even when nothing new can be fetched.
///
/// Breakage: `worker/live_rates.rs::refresh_current_rates` checking freshness only on the success path, or
/// dropping the `CurrentRateState::expire_stale` call before the provider request. Freshness is evaluated when
/// SQL is built, and SQL is only rebuilt when the data generation moves — so during a provider
/// outage longer than the window nothing would ever move it, and an expired rate would keep
/// rendering under a label that calls it current.
#[test]
fn an_expired_rate_is_dropped_even_while_the_provider_is_unreachable() {
    let mut state = scoped_pass(&[0, 2]);
    let fresh_at = RATE_MINUTE * 1000;
    for ordinal in [0, 2] {
        state.rates.insert(
            ordinal,
            super::super::CurrentRate {
                rate_usdt: 1.0,
                provider: "binance_spot".to_string(),
                symbol: "X".to_string(),
                fetched_at_ms: fresh_at,
            },
        );
    }

    assert!(
        !state.expire_stale(fresh_at + super::super::FRESHNESS_MS - 1),
        "one millisecond inside the window keeps both"
    );
    assert_eq!(state.rates.len(), 2);

    assert!(
        state.expire_stale(fresh_at + super::super::FRESHNESS_MS),
        "reaching the window edge must report a change so the caller republishes"
    );
    assert!(state.rates.is_empty());
}

/// The wake deadline must be the EARLIEST expiry, not the latest.
///
/// Breakage: `worker/live_rates.rs::CurrentRateState::next_expiry_ms` using `.max()` instead of `.min()`, or
/// the park cap in `run_worker` reading it without one. The worker evaluates expiry when its loop
/// turns, so a deadline taken from the freshest rate would let the stalest one sit on screen past
/// the cutoff for as long as the difference between them — and during a provider outage the park
/// is a five-minute backoff, so nothing else would wake it.
#[test]
fn the_wake_deadline_follows_the_rate_that_expires_first() {
    let mut state = scoped_pass(&[0, 2]);
    assert_eq!(
        state.next_expiry_ms(),
        None,
        "nothing held, nothing to wake for"
    );

    let base = RATE_MINUTE * 1000;
    for (ordinal, fetched_at_ms) in [(0, base + 90_000), (2, base)] {
        state.rates.insert(
            ordinal,
            super::super::CurrentRate {
                rate_usdt: 1.0,
                provider: "binance_spot".to_string(),
                symbol: "X".to_string(),
                fetched_at_ms,
            },
        );
    }

    assert_eq!(
        state.next_expiry_ms(),
        Some(base + super::super::FRESHNESS_MS),
        "the oldest rate sets the deadline"
    );
}

/// The scan must return the currencies needing a rate, and only those.
///
/// Breakage: `worker/live_rates.rs::report_quote_ordinals` dropping the identity-USDT exclusion or the
/// storage-class guard — every quote scan would schedule needless provider requests for USDT and
/// placeholder values that decode to no currency at all.
#[test]
fn the_quote_scan_returns_only_currencies_that_need_a_rate() {
    let conn = Connection::open_in_memory().expect("in-memory database");
    conn.execute_batch(
        "CREATE TABLE orders_rep (core_uid INTEGER NOT NULL, closedate INTEGER,
                                  basecurrency, profitbtc REAL, newrecid INTEGER);
         INSERT INTO orders_rep VALUES (1, 10, 1, 1.0, 1),
                                       (1, 11, 0, 1.0, 2),
                                       (1, 12, 8, 1.0, 3),
                                       (1, 13, 8, 1.0, 4),
                                       (1, 14, 99, 1.0, 5),
                                       (1, 15, 'x', 1.0, 6),
                                       (1, 16, NULL, 1.0, 7)",
    )
    .expect("schema");
    let ordinals = report_quote_ordinals(&conn).expect("scan");
    assert_eq!(ordinals, vec![0, 8]);
}

/// Re-fetching prices that have not moved must wake nobody, while the snapshot itself is stored.
///
/// Breakage: `worker/live_rates.rs::CurrentRateState::publish_snapshot` bumping the generation
/// unconditionally, or `renders_differently` folding `fetched_at_ms` into the comparison — every
/// open Report host and the Analytics window requery on that generation and reload their whole
/// tree, so a refresh that changed no figure redraws every surface for nothing. The refresh
/// interval alone does not remove it: a pegged quote's price never moves, and its rate would still
/// be republished for as long as the mode stays on.
///
/// The mirror-image breakage is publishing NOTHING when unchanged — an `if changed` wrapped around
/// the `publish_current_rates` call as well as the generation bump. Freshness is judged against the
/// PUBLISHED snapshot, so a re-fetch that stored nothing would let the cutoff retire a rate the
/// worker had in fact just refreshed. That half is asserted through the published snapshot itself,
/// not through the private diff baseline, because the baseline is not what any reader consults.
#[test]
fn republishing_the_same_prices_costs_no_requery() {
    /// Judged from an instant where every fixture rate below is inside the freshness window, so
    /// only the PRICE comparison can decide the bump here.
    const NOW: i64 = 600_000;

    let _published = publish_guard();
    let generation = AtomicU64::new(0);
    let dirty = AtomicBool::new(false);
    let mut state = scoped_pass(&[0]);
    let rate = |rate_usdt: f64, fetched_at_ms: i64| super::super::CurrentRate {
        rate_usdt,
        provider: "binance_spot".to_string(),
        symbol: "BTCUSDT".to_string(),
        fetched_at_ms,
    };
    // Whether the published snapshot still serves the quote at `now_ms`, which is the exact
    // question `valuation::projection` asks of it.
    let served_at = |now_ms: i64| {
        super::super::current::current_rates_at()
            .0
            .fresh(now_ms)
            .any(|(ordinal, _)| ordinal == 0)
    };

    state.rates.insert(0, rate(60_000.0, 1_000));
    state.publish_snapshot(&generation, &dirty, NOW);
    assert_eq!(
        generation.load(Ordering::Relaxed),
        1,
        "the first snapshot is new to every surface"
    );
    assert!(dirty.swap(false, Ordering::Relaxed), "a bump wakes the UI");

    state.rates.insert(0, rate(60_000.0, 400_000));
    state.publish_snapshot(&generation, &dirty, NOW);
    assert_eq!(
        generation.load(Ordering::Relaxed),
        1,
        "an unchanged price must cost no requery"
    );
    assert!(
        !dirty.load(Ordering::Relaxed),
        "withholding the bump must withhold the wake edge with it"
    );
    // The re-fetch happened at 400_000, so the quote must survive to 400_000 + FRESHNESS_MS. Had
    // the store been skipped, the published snapshot would still carry the 1_000 fetch and this
    // instant would already be past its cutoff.
    assert!(
        served_at(400_000 + super::super::FRESHNESS_MS - 1),
        "the refreshed fetch instant must reach the published snapshot"
    );
    assert!(
        !served_at(400_000 + super::super::FRESHNESS_MS),
        "and the cutoff must still be measured from it"
    );

    state.rates.insert(0, rate(61_000.0, 500_000));
    state.publish_snapshot(&generation, &dirty, NOW);
    assert_eq!(
        generation.load(Ordering::Relaxed),
        2,
        "a moved price must reach every surface"
    );
    assert!(dirty.swap(false, Ordering::Relaxed), "a bump wakes the UI");

    // An expiry shrinks the map, and that IS a visible change: the retired quote falls back to
    // uncovered. The freshness contract therefore survives the conditional bump.
    state.rates.clear();
    state.publish_snapshot(&generation, &dirty, NOW);
    assert_eq!(
        generation.load(Ordering::Relaxed),
        3,
        "an expiry must still reach the screen on schedule"
    );
}

/// A pass that outlived the freshness window must reach the screen even at an unchanged price.
///
/// Breakage: `worker/live_rates.rs::CurrentRateState::renders_differently` comparing only prices, provenance
/// and the missing set. The snapshot is published once the pass DRAINS, and a pass can outlive the
/// window it refreshes: each currency permits four
/// sequential provider routes, and a transient failure adds the stage's 30-300 s backoff. In that
/// interval the previously published rate ages past the cutoff and every surface renders the quote
/// as uncovered. If the pass then lands the same price, a price-only comparison withholds the bump
/// and the screen keeps saying "uncovered" over a snapshot that covers it — until some unrelated
/// change happens along.
#[test]
fn a_refresh_that_outlived_the_window_wakes_the_surfaces_at_an_unchanged_price() {
    let _published = publish_guard();
    let generation = AtomicU64::new(0);
    let dirty = AtomicBool::new(false);
    let mut state = scoped_pass(&[0]);
    let rate = |fetched_at_ms: i64| super::super::CurrentRate {
        rate_usdt: 60_000.0,
        provider: "binance_spot".to_string(),
        symbol: "BTCUSDT".to_string(),
        fetched_at_ms,
    };

    state.rates.insert(0, rate(0));
    state.publish_snapshot(&generation, &dirty, 0);
    assert_eq!(generation.load(Ordering::Relaxed), 1);

    // The pass took longer than the window. At this instant the published rate has expired, so the
    // quote is rendering as uncovered — and the fetch that just landed carries the same price.
    let late = super::super::FRESHNESS_MS + 60_000;
    state.rates.insert(0, rate(late));
    state.publish_snapshot(&generation, &dirty, late);
    assert_eq!(
        generation.load(Ordering::Relaxed),
        2,
        "a quote re-entering the freshness window changes what renders, price or no price"
    );
}

/// Build a minimal trade input carrying only what `valuation_minute` reads.
///
/// Args:
///     closedate: Core-local stored value to convert.
///     core_uid: Core identity the axis resolves an offset for.
///
/// Returns:
///     A trade input otherwise irrelevant to the funnel itself.
fn minute_input(closedate: i64, core_uid: i64) -> TradeInput {
    TradeInput {
        source: TradeSource::Typed,
        core_uid,
        row_id: 1,
        closedate,
        quote_ordinal: 8,
        profit_quote: 1.0,
        spent_quote: None,
    }
}

/// On the identity axis, `valuation_minute` must reproduce the raw floor exactly — including for a
/// negative `closedate` and one that is not a whole minute, which is where a plain `/` would round
/// toward zero instead of toward negative infinity and silently diverge from `div_euclid`.
///
/// The expected minute below is computed by hand for each case, independently of the
/// implementation's own `div_euclid` call, rather than by re-running the same formula under test.
#[test]
fn identity_axis_reproduces_the_raw_div_euclid_floor() {
    let axis = axis();
    let cases = [
        // A whole-minute closedate: the ordinary case.
        (1_700_000_040_i64, 1_700_000_040_i64),
        // Not a whole minute: 1_700_000_075 = 1_700_000_040 + 35.
        (1_700_000_075_i64, 1_700_000_040_i64),
        // Negative and not a whole minute: -125 = -180 + 55, so a truncating `/` would give -120.
        (-125_i64, -180_i64),
        // Negative and exactly on a minute boundary.
        (-120_i64, -120_i64),
    ];
    for (closedate, expected_minute) in cases {
        let input = minute_input(closedate, 1);
        assert_eq!(
            valuation_minute(&axis, &input),
            expected_minute,
            "identity axis must floor closedate={closedate} toward {expected_minute}"
        );
    }
}

/// On an axis carrying a real measured offset, `valuation_minute` must convert `closedate` to true
/// UTC BEFORE flooring to the minute, not floor the core-local value and then translate it.
///
/// The two orders only disagree when the offset itself is not a whole number of minutes — an
/// offset that IS minute-aligned cancels out of the floor either way. Real civil-time offsets are
/// almost always minute-aligned, but not always: Liberia used UTC-00:44:30 (-2670 seconds) until
/// 1972, and that shape is exactly what exposes a `floor(closedate) - offset` regression here.
#[test]
fn a_non_minute_aligned_offset_converts_before_it_floors() {
    const CORE_UID: u64 = 7;
    const OFFSET_SECS: i32 = -2_670; // UTC-00:44:30, historical Liberia Mean Time.
    let mut measured = std::collections::HashMap::new();
    measured.insert(
        CORE_UID,
        vec![crate::db::OffsetSegment {
            from_utc: 0,
            offset_secs: OFFSET_SECS,
        }],
    );
    let offset_axis = ReportAxis::from_measured(measured, chrono_tz::Tz::UTC);

    // Chosen so closedate.div_euclid(60)*60 != (closedate - OFFSET_SECS).div_euclid(60)*60 —
    // the two candidate implementations must actually disagree here, or the assertion below would
    // pass for the wrong reason.
    let closedate = 1_700_000_050_i64;
    let input = minute_input(closedate, CORE_UID as i64);

    let true_utc = closedate - i64::from(OFFSET_SECS);
    let convert_then_floor = true_utc.div_euclid(60) * 60;
    let floor_then_convert = (closedate.div_euclid(60) * 60) - i64::from(OFFSET_SECS);
    assert_ne!(
        convert_then_floor, floor_then_convert,
        "fixture must straddle a minute boundary under this offset, or it proves nothing"
    );

    assert_eq!(
        valuation_minute(&offset_axis, &input),
        convert_then_floor,
        "valuation_minute must convert to true UTC before flooring to the minute"
    );
    assert_ne!(
        valuation_minute(&offset_axis, &input),
        closedate.div_euclid(60) * 60,
        "a measured offset must actually move the rate-key minute away from the raw closedate"
    );
}

/// A failed USDC lookup must not suppress a ready USDT row in the same deferred batch.
#[test]
fn unavailable_currency_does_not_block_ready_rows_and_retries_exact_minute() {
    let store = super::super::open_store(std::path::Path::new(":memory:")).expect("store");
    let minute = current_minute_utc() - 120;
    let usdc = minute_input(minute + 5, 1);
    let mut usdt = minute_input(minute + 6, 2);
    usdt.quote_ordinal = 1;
    usdt.profit_quote = 17.0;
    defer_trade(&store, &axis(), &usdc).unwrap();
    defer_trade(&store, &axis(), &usdt).unwrap();
    let generation = AtomicU64::new(0);
    let dirty = AtomicBool::new(false);
    let source = CountingSource::unreachable();
    let result = process_deferred(&store, &source, &axis(), &generation, &dirty);
    assert!(matches!(
        result,
        Err(FaultCause {
            kind: FailureKind::Provider,
            ..
        })
    ));
    assert!(deferred_snapshot(&store).contains_key(&trade_key(&usdc)));
    assert!(!deferred_snapshot(&store).contains_key(&trade_key(&usdt)));
    assert_eq!(
        store
            .query_row(
                "SELECT profit_quote FROM trade_values WHERE core_uid=2",
                [],
                |row| row.get::<_, f64>(0)
            )
            .expect("ready sibling"),
        17.0
    );
    assert!(!current_minute_closed_any(&store));
    let start = super::super::rate_search_start(&store, 8, minute, now_unix_ms_i64() + 301_000)
        .expect("durable retry");
    assert_eq!(
        start,
        Some(minute),
        "outage did not prove the exact minute absent"
    );
    store
        .execute("UPDATE rate_searches SET next_retry_at_ms=0", [])
        .expect("retry due");
    let recovered = CountingSource::new(&[("USDCUSDT", 1.001)]).at_minute(minute);
    process_deferred(&store, &recovered, &axis(), &generation, &dirty).expect("recovered");
    assert!(!has_deferred(&store));
    assert_eq!(
        super::super::cached_rate(&store, 8, minute)
            .expect("cache")
            .expect("rate")
            .price_basis,
        RatePriceBasis::ExactClose
    );
}

/// Persistent failed currencies must neither starve a sibling nor suppress its periodic refresh.
#[test]
fn current_failures_leave_healthy_currencies_eligible_for_every_refresh() {
    struct SelectiveFailure {
        outage: bool,
    }
    impl SpotRateSource for SelectiveFailure {
        /// Fail ETH routes while BTC always supplies a fresh candle.
        fn candles(
            &self,
            _: &'static str,
            symbol: &str,
            start: i64,
            end: i64,
        ) -> Result<Vec<super::super::provider::SpotCandle>, FetchFailure> {
            if symbol.contains("ETH") {
                return Err(if self.outage {
                    FetchFailure::Unavailable("offline".into())
                } else {
                    FetchFailure::Transient("bad JSON".into())
                });
            }
            assert!(symbol.contains("BTC"));
            assert!(start <= end);
            Ok(vec![super::super::provider::SpotCandle {
                open_ms: end * 1000,
                close_ms: end * 1000 + 59_999,
                open: 60_000.0,
                close: 60_001.0,
            }])
        }
    }
    let _published = publish_guard();
    for outage in [false, true] {
        let source = SelectiveFailure { outage };
        let generation = AtomicU64::new(0);
        let dirty = AtomicBool::new(false);
        let mut state = scoped_pass(&[0, 2]);
        assert!(resolve_next_rate(&source, &generation, &dirty, &mut state, RATE_MINUTE).is_err());
        assert_eq!(
            state.pending,
            vec![0, 2],
            "failure retains the original queue membership"
        );
        resolve_next_rate(&source, &generation, &dirty, &mut state, RATE_MINUTE)
            .expect("healthy sibling");
        assert!(state.rates.contains_key(&0));
        assert!(
            state
                .published
                .as_ref()
                .expect("partial publication")
                .0
                .contains_key(&0)
        );
        assert_eq!(state.pending, vec![2]);
        for pass in 1..=4 {
            let minute = RATE_MINUTE + pass * CURRENT_REFRESH_MINUTES * 60;
            assert!(refresh_is_due(
                minute,
                state.minute,
                state.pending.is_empty() || state.had_outage
            ));
            state.rearm(minute);
            resolve_next_rate(&source, &generation, &dirty, &mut state, minute)
                .expect("healthy refresh ahead of failed currency");
            assert_eq!(state.pending, vec![2]);
            assert!(resolve_next_rate(&source, &generation, &dirty, &mut state, minute).is_err());
        }
    }
}

/// Breakage: `mod.rs:purge_hyperliquid_collisions` dropping the poisoned rate but keeping its
/// trade value leaves startup reconciliation blind to the row, so a RUB trade keeps its
/// collision-priced USDT total forever instead of being revalued through the fixed router.
#[test]
fn collision_purge_hands_poisoned_rows_back_to_startup_reconciliation() {
    let _health = super::super::test_health_guard();
    let dir = std::env::temp_dir().join(format!(
        "moonterminal-reconcile-purge-{}-{}",
        std::process::id(),
        crate::util::now_unix_ms_i64()
    ));
    std::fs::create_dir_all(&dir).expect("create purge reconciliation fixture directory");
    let path = dir.join("valuation.sqlite");
    let minute: i64 = 1_700_000_040;
    {
        let store = super::super::open_store(&path).expect("open valuation fixture");
        for (row_id, quote, provider, symbol) in [
            (10, 13, "hyperliquid_spot", "RUB/USDC"),
            (11, 8, "binance_spot", "USDCUSDT"),
        ] {
            store
                .execute(
                    "INSERT INTO rates (
                         algorithm_version, quote_ordinal, minute_utc, resolved_minute_utc,
                         rate_usdt, price_basis, provider, symbol, orientation, candle_open_ms,
                         candle_close_ms, leg1_rate, fetched_at_ms
                     ) VALUES (?1,?2,?3,?3,0.5,0,?4,?5,0,?6,?7,0.5,1)",
                    rusqlite::params![
                        super::super::ALGORITHM_VERSION,
                        quote,
                        minute,
                        provider,
                        symbol,
                        minute * 1_000,
                        minute * 1_000 + 59_999
                    ],
                )
                .expect("seed rate");
            store
                .execute(
                    "INSERT INTO trade_values (
                         source_kind, core_uid, row_id, algorithm_version, closedate,
                         quote_ordinal, profit_quote, spent_quote, rate_minute_utc, rate_usdt,
                         profit_usdt, spent_usdt, valued_at_ms
                     ) VALUES (0,1,?1,?2,1700000045,?3,5.0,100.0,?4,0.5,2.5,50.0,1)",
                    rusqlite::params![row_id, super::super::ALGORITHM_VERSION, quote, minute],
                )
                .expect("seed trade value");
        }
        store
            .execute_batch("PRAGMA user_version = 0")
            .expect("rewind schema version");
    }
    drop(super::super::open_store(&path).expect("reopen runs the collision purge"));
    let reports = Connection::open_in_memory().expect("open report fixture");
    reports
        .execute_batch(
            "CREATE TABLE orders_rep (
                 core_uid INTEGER, newrecid INTEGER, closedate INTEGER,
                 basecurrency INTEGER, profitbtc REAL, spentbtc REAL
             );
             INSERT INTO orders_rep VALUES (1, 10, 1700000045, 13, 5.0, 100.0);
             INSERT INTO orders_rep VALUES (1, 11, 1700000045, 8, 5.0, 100.0);",
        )
        .expect("seed report fixture");
    let attach = format!(
        "ATTACH DATABASE '{}' AS valuation",
        path.to_string_lossy()
            .replace('\\', "/")
            .replace('\'', "''")
    );
    reports
        .execute(&attach, [])
        .expect("attach valuation fixture");

    let pending = reconciliation_batch(&reports, TradeSource::Typed, None, 256)
        .expect("scan startup reconciliation")
        .expect("valuation cache attached");

    assert_eq!(
        pending
            .iter()
            .map(|input| (input.core_uid, input.row_id, input.quote_ordinal))
            .collect::<Vec<_>>(),
        vec![(1, 10, 13)]
    );
    drop(reports);
    std::fs::remove_dir_all(&dir).expect("remove purge reconciliation fixture directory");
}

/// Synthetic closed trades spread over a few minutes, all priced through one scripted route.
///
/// Args:
///     count: Number of trades to build.
///     first_minute: UTC minute the oldest trade closes in.
///
/// Returns:
///     Typed-source inputs with distinct row ids.
fn batch_inputs(count: i64, first_minute: i64) -> Vec<TradeInput> {
    (0..count)
        .map(|row_id| TradeInput {
            source: TradeSource::Typed,
            core_uid: 1 + row_id % 3,
            row_id,
            closedate: first_minute + (row_id % 4) * 60 + 7,
            quote_ordinal: 8,
            profit_quote: 0.25 * row_id as f64 - 3.0,
            spent_quote: (row_id % 2 == 0).then_some(10.0 + row_id as f64),
        })
        .collect()
}

/// Open a fresh file-backed valuation store, as production does, in its own directory.
///
/// Args:
///     tag: Distinguishes stores opened by one test.
///
/// Returns:
///     Fixture directory and the open store.
fn file_store(tag: &str) -> (std::path::PathBuf, Connection) {
    let dir = std::env::temp_dir().join(format!(
        "moonterminal-valuation-batch-{tag}-{}-{}",
        std::process::id(),
        crate::util::now_unix_ms_i64()
    ));
    std::fs::create_dir_all(&dir).expect("create valuation batch fixture directory");
    let store = super::super::open_store(&dir.join("valuation.sqlite")).expect("open store");
    (dir, store)
}

/// Every stored value and rate, without the wall-clock stamps.
///
/// Args:
///     store: Valuation store to read.
///
/// Returns:
///     Prepared values and cached rates, ordered by identity.
fn stored_values(store: &Connection) -> (Vec<String>, Vec<String>) {
    let read = |sql: &str| {
        let mut stmt = store.prepare(sql).expect("prepare snapshot");
        // Both schemas put their nondeterministic local write stamp last. Compare every other
        // field, including all rate legs and candle provenance, without decimal rounding.
        let columns = stmt.column_count() - 1;
        stmt.query_map([], |row| {
            (0..columns)
                .map(|index| row.get_ref(index).map(|value| format!("{value:?}")))
                .collect::<rusqlite::Result<Vec<_>>>()
                .map(|fields| fields.join("|"))
        })
        .expect("read snapshot")
        .collect::<rusqlite::Result<Vec<_>>>()
        .expect("decode snapshot")
    };
    (
        read("SELECT * FROM trade_values ORDER BY source_kind, core_uid, row_id"),
        read("SELECT * FROM rates ORDER BY quote_ordinal, minute_utc"),
    )
}

/// One transaction per batch must store exactly what one autocommit per statement stored.
/// Breakage: a `commit_batch` that dropped or rolled back the batch's writes in
/// `worker.rs` would leave the batched store empty or short while the per-statement one is full.
#[test]
fn a_batched_transaction_stores_the_same_values_as_per_trade_commits() {
    let first_minute = current_minute_utc() - 600;
    let inputs = batch_inputs(200, first_minute);
    let source = DenseSource;
    let (single_dir, single) = file_store("single");
    let (batched_dir, batched) = file_store("batched");

    for input in &inputs {
        assert!(matches!(
            prepare_trade(&single, &source, &axis(), input, false),
            PrepareResult::Complete { .. }
        ));
    }
    let ready = commit_batch(&batched, || {
        prefetch_rates(&batched, &source, &axis(), &inputs).unwrap();
        prepare_ready_trades(&batched, &axis(), &inputs).unwrap().0
    })
    .expect("commit the batch");
    assert_eq!(ready.len(), inputs.len());

    let expected = stored_values(&single);
    assert_eq!(expected.0.len(), inputs.len());
    assert_eq!(stored_values(&batched), expected);
    drop((single, batched));
    std::fs::remove_dir_all(&single_dir).expect("remove single fixture");
    std::fs::remove_dir_all(&batched_dir).expect("remove batched fixture");
}

/// Synthetic write-path timing: 50k trades, one commit per trade versus one per outbox batch.
///
/// Run on demand: `cargo test -p moon-core valuation_batch_timing -- --ignored --nocapture`.
#[test]
#[ignore = "timing probe, prints numbers"]
fn valuation_batch_timing() {
    let inputs = batch_inputs(50_000, current_minute_utc() - 600);
    let source = CountingSource::new(&[("USDCUSDT", 1.001)]);
    let (single_dir, single) = file_store("timing-single");
    let (batched_dir, batched) = file_store("timing-batched");
    // The pre-change store: synchronous FULL, one autocommit per statement.
    single
        .pragma_update(None, "synchronous", "FULL")
        .expect("restore the old sync level");

    let started = std::time::Instant::now();
    for input in &inputs {
        prepare_trade(&single, &source, &axis(), input, false);
    }
    let per_trade = started.elapsed();
    let started = std::time::Instant::now();
    for chunk in inputs.chunks(OUTBOX_BATCH) {
        commit_batch(&batched, || {
            for input in chunk {
                prepare_trade(&batched, &source, &axis(), input, false);
            }
        })
        .expect("commit the batch");
    }
    let per_batch = started.elapsed();
    eprintln!(
        "valuation write path, {} trades: per-trade commits {per_trade:?}, batched {per_batch:?}",
        inputs.len()
    );
    assert_eq!(stored_values(&batched), stored_values(&single));
    drop((single, batched));
    std::fs::remove_dir_all(&single_dir).expect("remove single fixture");
    std::fs::remove_dir_all(&batched_dir).expect("remove batched fixture");
}

/// Reopening a reader for every 256-row or 512-event step repeats connection and ATTACH work;
/// reusing it beyond the pass would instead retain a descriptor and its budget slot unnecessarily.
#[test]
fn pass_reader_reuses_one_connection_only_within_the_pass() {
    let opens = AtomicU64::new(0);
    let open = || {
        opens.fetch_add(1, Ordering::Relaxed);
        Ok(Connection::open_in_memory().unwrap())
    };
    let mut slot = None;
    let first = pass_reader(&mut slot, open).unwrap() as *const Connection;
    let second = pass_reader(&mut slot, open).unwrap() as *const Connection;
    assert_eq!(first, second);
    assert_eq!(opens.load(Ordering::Relaxed), 1);
    slot = None;
    let _ = pass_reader(&mut slot, open).unwrap();
    assert_eq!(opens.load(Ordering::Relaxed), 2);
}

/// A provider request issued after `BEGIN` holds the valuation write transaction across network
/// latency; the SQL and provider event order must prove the entire batch prefetch happens first.
#[test]
fn provider_batch_prefetch_precedes_the_write_transaction() {
    thread_local! {
        /// Provider and SQL events from this test thread only.
        static EVENTS: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    /// Synthetic provider that misses exact routes and answers only successor requests.
    struct EventSource {
        calls: AtomicU64,
    }
    impl SpotRateSource for EventSource {
        /// Record each call, miss the initial batch and exact routes, then return successors.
        fn candles(
            &self,
            _provider: &'static str,
            symbol: &str,
            start: i64,
            end: i64,
        ) -> Result<Vec<super::super::provider::SpotCandle>, FetchFailure> {
            EVENTS.with_borrow_mut(|events| events.push("provider"));
            if self.calls.fetch_add(1, Ordering::Relaxed) == 0
                || start == end
                || symbol != "USDCUSDT"
            {
                return Err(FetchFailure::Missing);
            }
            Ok((start..=end)
                .step_by(60)
                .map(|minute| super::super::provider::SpotCandle {
                    open_ms: minute * 1_000,
                    close_ms: minute * 1_000 + 59_999,
                    open: 1.001,
                    close: 1.001,
                })
                .collect())
        }
    }
    /// Record transaction boundaries without capturing test state in the SQLite callback.
    fn trace(event: rusqlite::trace::TraceEvent<'_>) {
        if let rusqlite::trace::TraceEvent::Stmt(statement, _) = event {
            let sql = statement.expanded_sql().unwrap();
            let label = if sql.starts_with("BEGIN") {
                Some("BEGIN")
            } else if sql.starts_with("COMMIT") {
                Some("COMMIT")
            } else {
                None
            };
            if let Some(label) = label {
                EVENTS.with_borrow_mut(|events| events.push(label));
            }
        }
    }

    EVENTS.with_borrow_mut(Vec::clear);
    let source = EventSource {
        calls: AtomicU64::new(0),
    };
    let mut store = super::super::open_store(std::path::Path::new(":memory:")).unwrap();
    store
        .trace_v2(
            rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
            Some(trace),
        )
        .unwrap();
    let first_minute = current_minute_utc() - 600;
    let inputs = (0..8)
        .map(|row_id| TradeInput {
            source: TradeSource::Typed,
            core_uid: 1,
            row_id,
            closedate: first_minute + row_id * 60,
            quote_ordinal: 8,
            profit_quote: 1.0,
            spent_quote: Some(10.0),
        })
        .collect::<Vec<_>>();
    let generation = AtomicU64::new(0);
    let dirty = AtomicBool::new(false);
    let turn = commit_prefetched(
        &store,
        &source,
        &axis(),
        &inputs,
        &generation,
        &dirty,
        |prefetched| {
            let (ready, changed) = prepare_ready_trades(&store, &axis(), &inputs).unwrap();
            assert_eq!(ready.len(), inputs.len());
            BatchTurn {
                changed: prefetched.changed || changed,
                ..BatchTurn::default()
            }
        },
    )
    .unwrap();
    assert!(turn.fault.is_none());
    let events = EVENTS.with_borrow(|events| events.clone());
    let provider = events
        .iter()
        .position(|event| *event == "provider")
        .unwrap();
    let begin = events.iter().position(|event| *event == "BEGIN").unwrap();
    let commit = events.iter().position(|event| *event == "COMMIT").unwrap();
    assert!(provider < begin && begin < commit, "events: {events:?}");
    assert_eq!(events.iter().filter(|event| **event == "BEGIN").count(), 1);
    assert_eq!(events.iter().filter(|event| **event == "COMMIT").count(), 1);
}

/// The indexed transient membership must return exactly the former linear scan's unresolved minutes.
#[test]
fn transient_ready_membership_matches_the_linear_reference() {
    let minutes = (0..1_000).map(|index| index * 60).collect::<Vec<_>>();
    let ready = minutes[..500]
        .iter()
        .map(|minute| super::super::identity_rate(8, *minute))
        .collect::<Vec<_>>();
    let expected = minutes
        .iter()
        .copied()
        .filter(|minute| !ready.iter().any(|rate| rate.minute_utc == *minute))
        .collect::<Vec<_>>();
    assert_eq!(minutes_without_ready(&minutes, &ready), expected);
}

/// Measure 391 report opens with valuation ATTACH against one reader reused for the same pass.
#[test]
#[ignore = "synthetic 391-step reader-open timing probe"]
fn valuation_reader_pass_scale_probe() {
    let dir = std::env::temp_dir().join(format!(
        "moonterminal-reader-pass-{}-{}",
        std::process::id(),
        now_unix_ms_i64()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let reports = dir.join("reports.sqlite");
    let valuation = dir.join("valuation.sqlite");
    Connection::open(&reports).unwrap();
    drop(super::super::open_store(&valuation).unwrap());
    let opens = AtomicU64::new(0);
    let open = || {
        opens.fetch_add(1, Ordering::Relaxed);
        let conn = Connection::open(&reports).unwrap();
        assert!(super::super::attach_store(&conn, &valuation).unwrap());
        Ok(conn)
    };
    for _ in 0..3 {
        opens.store(0, Ordering::Relaxed);
        let started = std::time::Instant::now();
        for _ in 0..391 {
            drop(open().unwrap());
        }
        let reopened = started.elapsed();
        assert_eq!(opens.load(Ordering::Relaxed), 391);

        opens.store(0, Ordering::Relaxed);
        let mut slot = None;
        let started = std::time::Instant::now();
        for _ in 0..391 {
            let _ = pass_reader(&mut slot, open).unwrap();
        }
        let reused = started.elapsed();
        assert_eq!(opens.load(Ordering::Relaxed), 1);
        eprintln!(
            "reader pass 391 steps: reopened {:.3} ms, reused {:.3} ms",
            reopened.as_secs_f64() * 1000.0,
            reused.as_secs_f64() * 1000.0
        );
        drop(slot);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// Measure the former linear transient-ready scan against the indexed helper on 1,000 minutes.
#[test]
#[ignore = "synthetic 1000-minute transient membership timing probe"]
fn transient_ready_membership_scale_probe() {
    let minutes = (0..1_000).map(|index| index * 60).collect::<Vec<_>>();
    let ready = minutes[..500]
        .iter()
        .map(|minute| super::super::identity_rate(8, *minute))
        .collect::<Vec<_>>();
    for _ in 0..3 {
        let started = std::time::Instant::now();
        let linear = minutes
            .iter()
            .copied()
            .filter(|minute| !ready.iter().any(|rate| rate.minute_utc == *minute))
            .collect::<Vec<_>>();
        let linear_time = started.elapsed();
        let started = std::time::Instant::now();
        let indexed = minutes_without_ready(&minutes, &ready);
        let indexed_time = started.elapsed();
        assert_eq!(indexed, linear);
        eprintln!(
            "transient membership 1000 minutes: linear {:.4} ms, indexed {:.4} ms",
            linear_time.as_secs_f64() * 1000.0,
            indexed_time.as_secs_f64() * 1000.0
        );
    }
}
