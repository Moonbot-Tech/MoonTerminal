//! Compact reads over one core's native, retained market catalogue.

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, Weak, mpsc},
    time::Instant,
};

use anyhow::{Context, Result, ensure};
use moonproto::state::{MarketHandle, OrderBookKind, PositionProtectionSide, TradeVolumeTotals};
use moonproto::{
    MarketStats, MoonClient, MoonStateSnapshot, PositionType, StartupState, TokenTags,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::market::funding_from_wire;
use crate::session::SessionManager;

mod book;
pub use book::{BookLease, BookNotice, BookRequest};

pub const MAX_MARKET_PAGE: usize = 50;
pub const MAX_MARKET_COLUMNS: usize = 8;
pub const MAX_BOOK_DEPTH: usize = 20;
pub const STAT_COLUMNS: &[&str] = &[
    "volume_1m",
    "volume_3m",
    "volume_5m",
    "volume_1h",
    "volume_24h",
    "delta_1m",
    "delta_15m",
    "delta_1h",
    "delta_3h",
    "delta_24h",
    "delta_72h",
];

#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct MarketCatalogueQuery {
    pub search: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
    pub columns: Vec<String>,
    /// Native name ascending by default; a core-stat column sorts descending, unknown last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort_dir: Option<SortDirection>,
    /// Inclusive bounds on sort_by. Missing values are excluded only when applying a bound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    pub offset: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Pass the previous page's revision with the same query to detect a changed ranking.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_revision: Option<String>,
}

/// Explicit rank direction, with native-name ties and unknown values last.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SortDirection {
    Asc,
    Desc,
}

/// Explicit, finite SDK reads that run on the core's feed.
#[derive(Clone, Debug)]
pub enum MarketProbeKind {
    Stats,
    ChartText(String),
}

/// What the feed established by the diagnostic deadline.
#[derive(Debug, PartialEq)]
pub enum MarketProbeReceipt {
    Ready(Value),
    Failed(String),
    Unknown(String),
    StatsBusy,
}

/// Transport and identity evidence held only for the lifetime of a bounded probe.
#[derive(Clone)]
struct ProbeConnection {
    client: Weak<MoonClient>,
    identity: Arc<MoonStateSnapshot>,
    reconnects: u32,
    port_changes: u32,
}

impl ProbeConnection {
    /// Does this snapshot still belong to the ready client and process selected at submission?
    fn current(&self, client: &MoonClient) -> bool {
        let status = client.startup_status();
        std::ptr::eq(self.client.as_ptr(), client)
            && status.state == StartupState::Ready
            && status.reconnect_count == self.reconnects
            && status.local_port_change_count == self.port_changes
            && client.snapshot().is_some_and(|snapshot| {
                snapshot.identity_is_current()
                    && std::ptr::eq(snapshot.server_info(), self.identity.server_info())
            })
    }
}

/// Opaque receipt scope. A removed/recreated core can have the same ID and connection epoch.
pub struct MarketProbeScope {
    incarnation: u64,
    epoch: u64,
    connection: ProbeConnection,
}

/// Bounded, process-local diagnostic dispatch to the feed that owns SDK events.
#[derive(Clone)]
pub struct MarketProbe {
    pub(crate) kind: MarketProbeKind,
    pub(crate) deadline: Instant,
    connection: ProbeConnection,
    pub(crate) reply: mpsc::SyncSender<MarketProbeReceipt>,
}

impl std::fmt::Debug for MarketProbe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MarketProbe")
            .field("kind", &self.kind)
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

impl MarketProbe {
    /// Recheck the selected process on the feed after the command leaves the owner queue.
    pub(crate) fn connection_current(&self, client: &MoonClient) -> bool {
        self.connection.current(client)
    }
}

impl SessionManager {
    /// Queue a read on the core's existing feed; retain its exact connection and reply channel.
    pub fn automation_market_probe(
        &self,
        core: u64,
        kind: MarketProbeKind,
        deadline: Instant,
    ) -> Result<(MarketProbeScope, mpsc::Receiver<MarketProbeReceipt>)> {
        ensure!(
            crate::feed::ai_access::enabled(),
            "market diagnostics require AI access to be on"
        );
        let client = self.automation_client(core)?;
        let identity = client.snapshot().context("snapshot unavailable")?;
        let status = client.startup_status();
        let data = self.store().core(core).context("core unavailable")?;
        let connection = ProbeConnection {
            client: Arc::downgrade(&client),
            identity,
            reconnects: status.reconnect_count,
            port_changes: status.local_port_change_count,
        };
        ensure!(
            connection.current(&client),
            "current core identity is still refreshing"
        );
        if let MarketProbeKind::ChartText(market) = &kind {
            require_market_snapshot(
                &connection.identity,
                self.automation_origin(core, &client).as_ref(),
            )?;
            ensure!(
                connection.identity.markets().get(market).is_some(),
                "market not retained; use an exact native market name"
            );
        }
        let (reply, result) = mpsc::sync_channel(1);
        self.send_core_cmd(
            core,
            crate::feed::CoreCmd::MarketProbe(MarketProbe {
                kind,
                deadline,
                connection: connection.clone(),
                reply,
            }),
            "market diagnostic",
        )?;
        Ok((
            MarketProbeScope {
                incarnation: data.incarnation,
                epoch: data.conn_epoch,
                connection,
            },
            result,
        ))
    }

    /// Check whether an existing receipt's evidence can still be attributed to this connection.
    pub fn automation_market_probe_current(&self, core: u64, scope: &MarketProbeScope) -> bool {
        self.store().core(core).is_some_and(|data| {
            data.incarnation == scope.incarnation && data.conn_epoch == scope.epoch
        }) && self
            .automation_client(core)
            .is_ok_and(|client| scope.connection.current(&client))
    }

    /// Rank and page the one core's current retained catalogue without requesting a stats refresh.
    pub fn automation_market_catalogue(
        &self,
        core: u64,
        query: MarketCatalogueQuery,
    ) -> Result<Value> {
        let client = self.automation_client(core)?;
        let snapshot = client.snapshot().context("snapshot unavailable")?;
        let markets = snapshot.markets();
        let origin = self.automation_origin(core, &client);
        require_market_snapshot(&snapshot, origin.as_ref())?;
        let data = self.store().core(core).context("core unavailable")?;
        let mut page = catalogue(
            markets.iter(),
            &query,
            (
                super::detect_generation()?,
                core,
                data.incarnation,
                data.conn_epoch,
                markets.markets_version(),
            ),
        )?;
        ensure!(
            origin.is_none_or(|origin| origin.current(&client)),
            "core connection changed during the catalogue read"
        );
        if let Some(next) = page["next_offset"].as_u64() {
            let mut arguments = serde_json::to_value(&query)?;
            arguments["core"] = json!(core.to_string());
            arguments["offset"] = json!(next);
            arguments["page_revision"] = page["page_revision"].clone();
            page["next_page"] = json!({"tool":"market_catalogue","arguments":arguments});
        }
        page["core"] = json!(core.to_string());
        page["catalogue_revision"] = json!(markets.markets_version().to_string());
        page["compact"] = json!(self.automation_compact(core));
        page["read_at_ms"] = json!(crate::util::now_unix_ms_i64());
        Ok(page)
    }

    /// No depth subscription is acquired. Unknown/empty are separate.
    pub fn automation_market_book(
        &self,
        core: u64,
        name: &str,
        depth: usize,
        spot: bool,
    ) -> Result<Value> {
        ensure!((1..=MAX_BOOK_DEPTH).contains(&depth), "invalid book depth");
        let client = self.automation_client(core)?;
        let origin = self.automation_origin(core, &client);
        let snapshot = client.snapshot().context("snapshot unavailable")?;
        require_market_snapshot(&snapshot, origin.as_ref())?;
        let market = snapshot.markets().get(name).with_context(|| {
            super::super::missing_market(
                self.automation_compact(core) == Some(true),
                "market not found; use its exact core name",
            )
        })?;
        let (kind, kind_name) = if spot {
            (OrderBookKind::Spot, "spot")
        } else {
            (OrderBookKind::Futures, "futures")
        };
        let book = retained_book(&snapshot, &market, kind, depth);
        ensure!(
            origin.is_none_or(|origin| origin.current(&client)),
            "core connection changed during the book read"
        );
        Ok(
            json!({"core":core.to_string(), "market":market.name(), "kind":kind_name, "book":book,
            "availability":if book.is_some() {"retained"} else {"unavailable"},
            "coverage":"Retained SDK snapshot only. The Station profile does not acquire depth here. Source time and continuity are unknown.",
            "read_at_ms":crate::util::now_unix_ms_i64()}),
        )
    }
}

/// Project an existing SDK book without requesting market data.
pub(crate) fn retained_book(
    snapshot: &MoonStateSnapshot,
    market: &MarketHandle,
    kind: OrderBookKind,
    depth: usize,
) -> Option<Value> {
    snapshot.order_book_for(market, kind).map(|book| {
        let top = book.top();
        let level = |level: moonproto::state::OrderBookLevel| json!([level.rate, level.quantity]);
        json!({"revision":book.revision().to_string(),
                "top_bid":top.bid.map(level), "top_ask":top.ask.map(level),
                "bids":book.buys.iter().take(depth).copied().map(level).collect::<Vec<_>>(),
                "asks":book.sells.iter().take(depth).copied().map(level).collect::<Vec<_>>(),
                "retained_bid_levels":book.buys.len(), "retained_ask_levels":book.sells.len(),
                "depth_truncated":book.buys.len()>depth || book.sells.len()>depth})
    })
}

/// Keep the same feed proof policy as the existing market_read path.
fn require_market_snapshot(
    snapshot: &moonproto::MoonStateSnapshot,
    origin: Option<&super::super::ConnectionOrigin>,
) -> Result<()> {
    ensure!(
        origin.is_none()
            || (snapshot.identity_is_current() && snapshot.markets().indexes_synchronized()),
        "current core market catalogue is still refreshing"
    );
    Ok(())
}

struct Row {
    name: String,
    base: String,
    quote: String,
    classic_name: String,
    stats: Option<MarketStats>,
    rank: Option<f64>,
}

fn catalogue<'a>(
    markets: impl Iterator<Item = &'a MarketHandle>,
    query: &MarketCatalogueQuery,
    scope: impl Hash,
) -> Result<Value> {
    ensure!(
        query.search.len() <= 64 && query.columns.len() <= MAX_MARKET_COLUMNS,
        "catalogue search or column limit exceeded"
    );
    let limit = query.limit.unwrap_or(30);
    ensure!(
        (1..=MAX_MARKET_PAGE).contains(&limit),
        "invalid catalogue page limit"
    );
    let sort_by = query.sort_by.as_deref().unwrap_or("market");
    ensure!(
        sort_by == "market" || STAT_COLUMNS.contains(&sort_by),
        "unknown sort column"
    );
    ensure!(
        query
            .columns
            .iter()
            .all(|c| STAT_COLUMNS.contains(&c.as_str())),
        "unknown stats column"
    );
    let numeric_filter = query.min.is_some() || query.max.is_some();
    ensure!(
        !numeric_filter || sort_by != "market",
        "numeric bounds require a stats sort column"
    );
    ensure!(
        query.min.into_iter().chain(query.max).all(f64::is_finite)
            && !matches!((query.min, query.max), (Some(min), Some(max)) if min > max),
        "invalid numeric range"
    );
    let search = query.search.trim().to_ascii_lowercase();
    let quote = query.quote.as_deref();
    ensure!(
        quote.is_none_or(|v| !v.is_empty() && v.len() <= 16),
        "quote must be the exact retained quote currency"
    );
    let mut total = 0;
    let mut matched = 0usize;
    let mut stats_known = 0usize;
    let mut rank_known = 0usize;
    let mut rows = Vec::new();
    for market in markets {
        total += 1;
        market.with(|m| {
            if quote.is_some_and(|wanted| !m.base_currency.eq_ignore_ascii_case(wanted)) {
                return;
            }
            if !search.is_empty()
                && ![
                    market.name(),
                    &m.market_name,
                    &m.market_name_mb_classic,
                    &m.market_currency,
                    &m.market_currency_canonic,
                ]
                .iter()
                .any(|name| name.to_ascii_lowercase().contains(&search))
            {
                return;
            }
            matched += 1;
            stats_known += usize::from(m.stats.is_some());
            let rank = m.stats.and_then(|s| metric(s, sort_by));
            rank_known += usize::from(rank.is_some());
            if numeric_filter
                && !rank.is_some_and(|v| {
                    query.min.is_none_or(|min| v >= min) && query.max.is_none_or(|max| v <= max)
                })
            {
                return;
            }
            rows.push(Row {
                name: market.name().to_owned(),
                base: m.market_currency.clone(),
                quote: m.base_currency.clone(),
                classic_name: m.market_name_mb_classic.clone(),
                stats: m.stats,
                rank,
            });
        });
    }
    let coverage = json!({"retained_markets":total,"search_matches":matched,"matches_with_stats":stats_known,
        "matches_with_sort_value":(sort_by!="market").then_some(rank_known),
        "unknown_excluded_by_range":if numeric_filter { matched-rank_known } else { 0 }});
    page(rows, query, sort_by, &search, limit, coverage, scope)
}

fn page(
    mut rows: Vec<Row>,
    query: &MarketCatalogueQuery,
    sort_by: &str,
    search: &str,
    limit: usize,
    coverage: Value,
    scope: impl Hash,
) -> Result<Value> {
    let direction = query.sort_dir.unwrap_or(if sort_by == "market" {
        SortDirection::Asc
    } else {
        SortDirection::Desc
    });
    rows.sort_unstable_by(|a, b| {
        if sort_by == "market" && direction == SortDirection::Desc {
            return b.name.cmp(&a.name);
        }
        let rank = match (a.rank, b.rank) {
            (Some(a), Some(b)) if direction == SortDirection::Asc => a.total_cmp(&b),
            (Some(a), Some(b)) => b.total_cmp(&a),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        };
        rank.then_with(|| a.name.cmp(&b.name))
    });
    let mut hasher = DefaultHasher::new();
    scope.hash(&mut hasher);
    (
        sort_by,
        search,
        &query.quote,
        direction,
        query.min.map(f64::to_bits),
        query.max.map(f64::to_bits),
        &query.columns,
    )
        .hash(&mut hasher);
    for row in &rows {
        (&row.name, row.rank.map(f64::to_bits)).hash(&mut hasher);
    }
    let revision = format!("{:016x}", hasher.finish());
    ensure!(
        query.offset == 0 || query.page_revision.is_some(),
        "a nonzero offset requires the previous page_revision"
    );
    ensure!(
        query
            .page_revision
            .as_ref()
            .is_none_or(|expected| *expected == revision),
        "catalogue ranking changed; restart from offset 0 without page_revision"
    );
    let count = rows.len();
    let rows: Vec<_> = rows.into_iter().skip(query.offset).take(limit).map(|r| {
        let stats: serde_json::Map<String, Value> = query.columns.iter().map(|column|
            (column.clone(), json!(r.stats.and_then(|s| metric(s, column))))).collect();
        json!({"market":r.name,"market_currency":r.base,"quote_currency":(!r.quote.is_empty()).then_some(r.quote),
            "classic_name":(!r.classic_name.is_empty()).then_some(r.classic_name),
            "sort_value":r.rank,"stats":stats})
    }).collect();
    let end = query.offset.saturating_add(rows.len());
    Ok(
        json!({"rows":rows,"page_revision":revision,"matching_rows":count,
        "next_offset":(end<count).then_some(end),
        "coverage":coverage,"universe":"retained_core_catalogue",
        "stats_source":"last retained core refresh per market, no atomic sample or source time",
        "stats_units":"volume in market quote currency; delta in core-defined percent"}),
    )
}

fn metric(s: MarketStats, name: &str) -> Option<f64> {
    let v = match name {
        "volume_1m" => f64::from(s.volume_1m),
        "volume_3m" => f64::from(s.volume_3m),
        "volume_5m" => f64::from(s.volume_5m),
        "volume_1h" => s.volume_1h,
        "volume_24h" => s.volume_24h,
        "delta_1m" => s.delta_1m,
        "delta_15m" => s.delta_15m,
        "delta_1h" => s.delta_1h,
        "delta_3h" => s.delta_3h,
        "delta_24h" => s.delta_24h,
        "delta_72h" => f64::from(s.delta_72h),
        _ => return None,
    };
    v.is_finite().then_some(if v == 0.0 { 0.0 } else { v })
}

fn positive(v: f64) -> Option<f64> {
    (v.is_finite() && v > 0.0).then_some(v)
}

// SDK initializes signed deltas to zero before it has a qualified computed sample.
fn retained_signed_delta(value: f64) -> Option<f64> {
    (value.is_finite() && value != 0.0).then_some(value)
}

fn balance_leverage(leverage: i32) -> Value {
    // The pinned SDK initializes this to 1 and also substitutes 1 for an absent wire field.
    let provenance = match leverage {
        2.. => "retained_nondefault_sdk_balance",
        1 => "sdk_default_or_reported_balance",
        _ => "unknown",
    };
    json!({"retained_value":(leverage>0).then_some(leverage),
        "provenance":provenance,"source_at_ms":null})
}

fn margin_type(value: PositionType) -> Option<&'static str> {
    match value {
        PositionType::Cross => Some("cross"),
        PositionType::Isolated => Some("isolated"),
        _ => None,
    }
}

/// The funding pair as the answer states it: the rate as a fraction and the next charge in UTC.
///
/// The retained price row carries neither in that form: its rate is already a percentage and its time
/// is on this machine's clock ([`funding_from_wire`], which the chart reads the same pair through).
///
/// Args:
///     rate: `funding_rate` as the price row carries it.
///     client_local_ms: The row's `funding_time` in milliseconds.
///     local_offset_ms: This machine's offset from UTC, from `util::time::local_utc_offset_ms`.
///
/// Returns:
///     `(fraction, next charge)`; no next charge where the venue charges no funding.
fn funding_answer(rate: f64, client_local_ms: i64, local_offset_ms: i64) -> (f64, Option<i64>) {
    let (_, next_ms) = funding_from_wire(rate, client_local_ms, local_offset_ms);
    (rate / 100.0, next_ms)
}

/// Project quote and market metadata from the same retained market guard.
pub(super) fn market_snapshot(market: &MarketHandle, exchange: Option<&str>) -> Value {
    // Read before the guard: once a minute this looks the machine's zone up.
    let local_offset_ms = crate::util::time::local_utc_offset_ms();
    market.with(|m| {
        let (funding_rate, funding) = funding_answer(
            m.price.funding_rate,
            m.price.funding_time().unix_millis(),
            local_offset_ms,
        );
        let delta = m.delta_state;
        let tail = m.trade_tail;
        let retained = json!({
        "market_currency":m.market_currency,
        "quote_currency":(!m.base_currency.is_empty()).then_some(&m.base_currency),
        "classic_name":(!m.market_name_mb_classic.is_empty()).then_some(&m.market_name_mb_classic),
        "next_funding_at_ms":funding,
        "funding_time_source":funding.map(|_|"sdk_retained_market_price_field"),
        "funding_source_updated_at_ms":null,
        "limits":{"max_leverage":(m.max_leverage>0).then_some(m.max_leverage),
            "configured_max_pos_limit":(m.max_pos_limit()>0).then_some(m.max_pos_limit()),
            "retained_max_value":positive(m.max_value()),
            "max_pos_limit_source":"lev_control market or wildcard; global fallback may apply"},
        "trading_hints":{
            "exchange_status":(!m.exchange_status().is_empty()).then_some(m.exchange_status()),
            "market_status_trading":m.status_trading,"market_status_source":"SDK native market row status_trading",
            "core_status_trading":m.status_trading,"core_status_trading_meaning":"Compatibility alias of market_status_trading. See core_state/status for the strategy engine state.",
            "exchange_only_isolated":m.only_isolated(),
            "placement_eligibility":null},
        "balance":{
            "leverage_x":balance_leverage(m.leverage_x),
            "retained_position_margin_type":margin_type(m.position_type),
            "retained_long_margin_type":margin_type(m.long_position_type),
            "retained_short_margin_type":margin_type(m.short_position_type),
            "margin_type_provenance":"retained SDK enum; cross is also the SDK default"},
        "signed_coin_deltas_pct":{
            "coverage":"retained SDK signals; zero and computation readiness are unqualified",
            "coin_1h":(positive(delta.coin_1h_avg).is_some() && positive(delta.last_price_ema).is_some()).then(|| retained_signed_delta(delta.coin_1h_delta)).flatten(),
            "coin_1h_ema":(positive(delta.coin_1h_avg).is_some() && positive(delta.last_price_ema).is_some()).then(|| retained_signed_delta(delta.coin_1h_delta_ema)).flatten(),
            "coin_24h":(positive(delta.coin_24h_avg).is_some() && positive(delta.last_price_ema).is_some()).then(|| retained_signed_delta(delta.coin_24h_delta)).flatten(),
            "coin_24h_ema":(positive(delta.coin_24h_avg).is_some() && positive(delta.last_price_ema).is_some()).then(|| retained_signed_delta(delta.coin_24h_delta_ema)).flatten()},
        "last_trade":positive(tail.last_trade_price).map(|p|json!({
            "price":p,"reported_side":if tail.last_trade_was_sell {"sell"} else {"buy"},
            "last_buy_tail_price":positive(tail.last_buy_price),
            "last_sell_tail_price":positive(tail.last_sell_price),
            "source_at_ms":null}))
    });
        json!({"market":market.name(),"archive_exchange":exchange,
            "market_basis":"retained_native_catalogue","active_listing":null,"tradable":null,
            "bid":m.price.bid,"ask":m.price.ask,"midpoint":m.price.p_last,
            "mark_price":m.price.mark_price,"mark_price_known":m.price.mark_price_found,
            "tick_size":m.tick_size(),"quantity_step":m.step_size(),"min_quantity":m.min_qty(),"max_quantity":m.max_qty(),
            "min_notional":m.min_notional(),"max_notional":m.max_notional(),"min_price":m.min_price(),"max_price":m.max_price(),
            "quote_source_at_ms":Value::Null,"quote_age_ms":Value::Null,
            "quote_time_basis":"The retained MoonProto price row supplies no bid/ask source timestamp. read_at_ms is Station response time.",
            "units":{"funding_rate":"fraction (0.0001 = 0.01%); zero can also mean the update omitted funding","funding_period_hours":Value::Null,
                "max_notional":"quote currency; zero means no positive stated cap in this field. Other limits may still apply."},
            "contract_size":m.contract_size(),"funding_rate":funding_rate,"retained":retained,"read_at_ms":crate::util::now_unix_ms_i64()})
    })
}

pub(super) fn market_analytics(
    snapshot: &moonproto::MoonStateSnapshot,
    market: &MarketHandle,
) -> Value {
    let global = snapshot.markets().global_deltas();
    let tags = snapshot.markets().tags(market.name());
    let tag_names: Vec<_> = [
        (TokenTags::NONE, "none"),
        (TokenTags::MONITORING, "monitoring"),
        (TokenTags::FAN, "fan"),
        (TokenTags::SEED, "seed"),
        (TokenTags::LAUNCH, "launch"),
        (TokenTags::GAMING, "gaming"),
        (TokenTags::NEW, "new"),
        (TokenTags::OLD, "old"),
        (TokenTags::BNB, "bnb"),
        (TokenTags::ALPHA, "alpha"),
        (TokenTags::OI_CAPPED, "oi_capped"),
        (TokenTags::TRAD_FI, "trad_fi"),
    ]
    .into_iter()
    .filter_map(|(flag, name)| tags.contains(flag).then_some(name))
    .collect();
    let profit = snapshot.session_profit_for(market);
    let protection = snapshot.position_protection_for(market);
    let side = |s: PositionProtectionSide| {
        json!({"position_quantity":s.position_size,
        "closing_order_quantity":s.closing_sell_quantity,"difference":s.difference,
        "missing_quantity":s.missing_quantity,"warning":s.has_warning})
    };
    let derived = snapshot.market_history_derived_snapshot_now_for(market).map(|d| {
        let v = d.trade_volumes;
        let trades = |t: TradeVolumeTotals| json!({
            "buy_value":(t.trade_count>0).then_some(t.buy_value),
            "sell_value":(t.trade_count>0).then_some(t.sell_value), "retained_trade_count":t.trade_count,
            "min_price":positive(f64::from(t.min_price)), "max_price":positive(f64::from(t.max_price)),
            "range_pct":(t.min_price>0.0 && t.max_price>=t.min_price).then(||t.price_delta_percent())});
        let range = d.deltas;
        json!({"rolling_trades":{"1m":trades(v.one_minute),"3m":trades(v.three_minutes),"5m":trades(v.five_minutes)},
            "combined_retained_range_pct":{"1m":positive(range.one_minute),
                "5m":positive(range.five_minutes),"15m":positive(range.fifteen_minutes),
                "30m":positive(range.thirty_minutes),"1h":positive(range.one_hour),
                "2h":positive(range.two_hours),"3h":positive(range.three_hours),
                "24h":positive(range.twenty_four_hours),"72h":positive(range.seventy_two_hours)},
            "combined_range_coverage":"SDK maximum by source; zero means unavailable or flat; nominal 72h uses at most the last 500 sealed 5m candles",
            "current_5m":d.current_candle.map(|c|json!({
                "first_trade_at_ms":c.time().unix_millis(),"open":c.open(),"high":c.high(),
                "low":c.low(),"close":c.close(),"volume":c.volume()})),
            "coverage":"retained SDK futures trade buckets; full window coverage unknown",
            "rolling_value_units":"price times SDK adjusted quantity, quote value; local clock windows with 5-second buckets"})
    });
    json!({
        "tags":(!tags.is_empty()).then_some(tag_names),
        "tags_bits":(!tags.is_empty()).then_some(tags.bits()),
        "signed_global_deltas_pct":{
            "btc_1h":positive(global.btc_1h_avg).and_then(|_|retained_signed_delta(global.btc_1h_delta)),
            "btc_24h":positive(global.btc_24h_avg).and_then(|_|retained_signed_delta(global.btc_24h_delta)),
            "btc_72h":positive(global.btc_72h_avg).and_then(|_|retained_signed_delta(global.btc_72h_delta)),
            "exchange_1h":(global.exchange_market_count>0).then(||retained_signed_delta(global.exchange_1h_delta)).flatten(),
            "exchange_24h":(global.exchange_market_count>0).then(||retained_signed_delta(global.exchange_24h_delta)).flatten(),
            "exchange_eligible_market_count":global.exchange_market_count,
            "coverage":"retained SDK signals; eligibility count does not establish a computed sample; zero is unqualified",
            "source_at_ms":null},
        "history":derived,
        "history_basis":"Existing SDK futures history only. Station does not acquire rolling trades or depth from this read; missing local history stays unavailable.",
        "core_session_profit":{"base":market.session_profit(),"usd":profit.map(|p|p.usd),
            "coverage":"Retained core session profit, distinct from emulator or per-strategy PnL."},
        "position_protection":((protection.both.position_size != 0.0) ||
            (protection.long.position_size != 0.0) || (protection.short.position_size != 0.0))
            .then(||json!({"both":side(protection.both),"long":side(protection.long),"short":side(protection.short),
                "coverage":"non-emulator retained closing orders; no stop or fill assurance"}))
    })
}

#[cfg(test)]
mod tests;
