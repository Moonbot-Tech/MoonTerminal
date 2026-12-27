//! Automation reads distinguish core intent, exchange facts and incomplete valuations.

use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

use crate::session::SessionManager;

pub mod markets;

/// One core's market names for a report, read later and elsewhere than the session is owned.
pub struct ReportMarketCatalog {
    core: u64,
    client: Arc<moonproto::MoonClient>,
    origin: super::ConnectionOrigin,
    source: crate::market::MarketDataSource,
}

impl ReportMarketCatalog {
    /// The venue, and each name of each market as `(alias, quote, native)`. `None` when the core's
    /// connection changed meanwhile. Listing membership is unknown.
    pub fn read(&self) -> Option<(Option<String>, Vec<(String, String, String)>)> {
        let snapshot = self.client.snapshot()?;
        if !snapshot.identity_is_current() || !snapshot.markets().indexes_synchronized() {
            return None;
        }
        let mut rows = Vec::new();
        for handle in snapshot.markets().iter() {
            handle.with(|market| {
                let quote = &market.base_currency;
                if quote.is_empty() {
                    return;
                }
                let native = handle.name();
                let aliases = [
                    native,
                    market.market_name_mb_classic.as_str(),
                    market.market_currency.as_str(),
                    market.market_currency_canonic.as_str(),
                ];
                rows.extend(
                    aliases
                        .into_iter()
                        .enumerate()
                        .filter(|(index, alias)| {
                            !alias.is_empty()
                                && !aliases[..*index]
                                    .iter()
                                    .any(|prev| prev.eq_ignore_ascii_case(alias))
                        })
                        .map(|(_, alias)| (alias.to_owned(), quote.clone(), native.to_owned())),
                );
            });
        }
        let venue = snapshot.markets().iter().next().and_then(|market| {
            self.source
                .recorded_market_exchange(self.core, market.name())
        });
        self.origin.current(&self.client).then_some((venue, rows))
    }
}

impl SessionManager {
    /// Return every open position, preserving both hedge legs even when their net size is zero.
    pub fn automation_positions(&self, core: u64, offset: usize) -> Result<Value> {
        let client = self.automation_client(core)?;
        let snapshot = client.snapshot().context("snapshot unavailable")?;
        let mut positions = snapshot
            .markets()
            .iter()
            .filter_map(|market| {
                let position = market.balance_position();
                (position.pos_size != 0.0
                    || position.long_pos_size != 0.0
                    || position.short_pos_size != 0.0)
                    .then(|| (market.name(), position))
            })
            .skip(offset);
        let page: Vec<_> = positions.by_ref().take(100).collect();
        let has_more = positions.next().is_some();
        let next = offset.saturating_add(page.len());
        let rows: Vec<_> = page
            .iter()
            .map(|(market, value)| json!({"market":market,"position":position(value)}))
            .collect();
        let mut answer = json!({"hedge_mode":snapshot.account().hedge_mode(),"rows":rows,
            "next_offset":next,"has_more":has_more,"read_at_ms":crate::util::now_unix_ms_i64(),
            "coverage":{"source":"retained account per-market balance positions","includes_emulator_workers":false,
                "source_at_ms":null,"meaning":"An empty list means no nonzero position fields observed in this account snapshot. Emulator workers are visible in section orders. The account snapshot supplies no per-UID position reconciliation."},
            "units":"Native per-market position quantities; inverse contracts are not base-asset quantities."});
        if has_more {
            answer["next_page"] = json!({"tool":"core_state","arguments":{"core":core.to_string(),"section":"positions","offset":next}});
        }
        Ok(answer)
    }

    /// Read a market in one handle guard: live market handles are not frozen by snapshot revision.
    ///
    /// When the feed holds a connection proof for this core, the read is bound to it: the
    /// catalogue must be the current process's and synchronized, and the proof must still hold
    /// after the read. A core that reports no exchange code never gets a proof; it is read as
    /// before, unbound, with `archive_exchange` null.
    pub fn automation_market(&self, core: u64, name: &str) -> Result<Value> {
        let client = self.automation_client(core)?;
        let origin = self.automation_origin(core, &client);
        let snapshot = client.snapshot().context("snapshot unavailable")?;
        if origin.is_some() {
            ensure!(
                snapshot.identity_is_current() && snapshot.markets().indexes_synchronized(),
                "current core market catalogue is still refreshing"
            );
        }
        let compact = self.automation_compact(core) == Some(true);
        let market = snapshot.markets().get(name).with_context(|| {
            super::missing_market(
                compact,
                "market not found; use the exact native market from core_state orders or the qualified market field in reports_query",
            )
        })?;
        let exchange = self.market_source().recorded_market_exchange(core, name);
        let mut answer = markets::market_snapshot(&market, exchange.as_deref());
        answer["analytics"] = markets::market_analytics(&snapshot, &market);
        ensure!(
            origin.is_none_or(|origin| origin.current(&client)),
            "core connection changed during the market read"
        );
        Ok(answer)
    }

    /// One core's existing detect ring, with an ingestion cursor and explicit coverage.
    pub fn automation_market_detects(
        &self,
        core: u64,
        market: Option<&str>,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Value> {
        anyhow::ensure!((1..=50).contains(&limit), "detects limit must be 1..=50");
        let data = self.store().core(core).context("core unavailable")?;
        let generation = detect_generation()?;
        let identity = data.incarnation;
        let cursor = |seq| format!("{generation}:{core}:{identity}:{seq}");
        let first = data.detects.front().map(|d| d.seq);
        let last = data.detects.back().map(|d| d.seq);
        let (start, gap) = detect_page_start(after, generation, core, identity, first, last)?;
        let mut matching = data
            .detects
            .iter()
            .filter(|d| d.seq > start && detect_selected(d, market));
        let rows: Vec<_> = matching
            .by_ref()
            .take(limit)
            .filter_map(|row| native_detect_view(row, cursor(row.seq)))
            .collect();
        let more = matching.next().is_some();
        let next = if more {
            rows.last()
                .and_then(|row| row["cursor"].as_str())
                .map(str::to_owned)
        } else {
            last.map(cursor)
        };
        Ok(json!({"core":core.to_string(),"market":market,"rows":rows,
            "next_cursor":next,"has_more":more,"gap":gap,"data_is_untrusted":true,
            "next_page":next.as_ref().map(|cursor| json!({"tool":"market_detects","arguments":detect_arguments(core, market, cursor, limit)})),
            "connection_epoch":data.conn_epoch.to_string(),"connected":data.status==crate::feed::ConnStatus::Ready,
            "coverage":"Retained native detects observed by this Station process. Producer coverage and event source time are unknown. Detects and trigger execution are separate facts.","trigger_execution":null}))
    }

    /// The read of one core's retained native names and exact aliases on a ready venue, to be run
    /// off this thread: it copies every market of the core, and a report can cover all cores.
    pub fn automation_report_market_catalog(&self, core: u64) -> Option<ReportMarketCatalog> {
        let client = self.automation_client(core).ok()?;
        Some(ReportMarketCatalog {
            core,
            origin: self.automation_origin(core, &client)?,
            client,
            source: self.market_source(),
        })
    }

    /// One bounded page from this call's active-order snapshot. Exchange order values are
    /// separate from optimistic target prices in the core's order model.
    pub fn automation_orders_page(&self, core: u64, offset: usize, limit: usize) -> Result<Value> {
        let client = self.automation_client(core)?;
        let snapshot = client.snapshot().context("snapshot unavailable")?;
        let limit = limit.clamp(1, 100);
        let mut active = snapshot
            .orders()
            .iter()
            .filter(|order| !order.job_is_done)
            .skip(offset);
        let rows: Vec<_> = active.by_ref().take(limit).map(order).collect();
        let has_more = active.next().is_some();
        let next = offset.saturating_add(rows.len());
        let mut answer = json!({"orders":rows,"next_offset":next,"has_more":has_more,"read_at_ms":crate::util::now_unix_ms_i64(),
            "pagination":"Each call reads the current active orders. Offsets can omit or repeat UIDs when the list changes.",
            "buy_size_unit":"Raw core pending-order size. The order model supplies no unit discriminator; do not infer base quantity or quote notional from its magnitude. exchange_buy.quantity and exchange_sell.quantity are exchange order quantities.",
            "correlation":"Leg values come from the retained core order model, simulated for emulator workers. Target prices and panic flags can include local optimistic edits."});
        if has_more {
            answer["next_page"] = json!({"tool":"core_state","arguments":{"core":core.to_string(),"section":"orders","offset":next,"limit":limit}});
        }
        if let Some(uid) = answer["orders"].get(0).and_then(|row| row["uid"].as_str()) {
            answer["review_first_order"] = json!({"tool":"core_state","arguments":{"core":core.to_string(),"section":"orders","order_uid":uid}});
        }
        Ok(answer)
    }

    /// One exact active UID, without joining reports, positions, or chart-line history.
    pub fn automation_order_review(&self, core: u64, uid: u64) -> Result<Value> {
        let client = self.automation_client(core)?;
        // Bound to the feed's connection proof when the core has one; a core that reports no
        // exchange code is read unbound, as its other reads are.
        let origin = self.automation_origin(core, &client);
        let snapshot = client.snapshot().context("snapshot unavailable")?;
        ensure!(
            origin.is_none() || snapshot.identity_is_current(),
            "current core identity is still refreshing"
        );
        let row = snapshot
            .orders()
            .get(uid)
            .filter(|row| !row.job_is_done)
            .context("active order UID unavailable; refresh core_state section=orders")?;
        let mut detail = order(row);
        detail["review"] = order_review(row);
        if snapshot.markets().get(&row.market_name).is_some() {
            detail["quote_read"] = json!({"tool":"market_read","arguments":{"core":core.to_string(),"market":row.market_name}});
        }
        ensure!(
            origin.is_none_or(|origin| origin.current(&client)),
            "core connection changed during the order read"
        );
        Ok(json!({"orders":[detail],"has_more":false,"read_at_ms":crate::util::now_unix_ms_i64()}))
    }
}

/// The per-leg review of one active order: phase, leg timestamps, remainders and protection,
/// with every fact the order model cannot establish left null.
pub(super) fn order_review(order: &moonproto::state::Order) -> Value {
    use moonproto::OrderWorkerStatus as Status;
    let entry = order.buy_order;
    let exit = order.sell_order;
    let time = |time: moonproto::MoonTime| (time.unix_millis() > 0).then(|| time.unix_millis());
    let entry_closed = time(entry.close_time());
    let entry_completed = entry_completion(entry, entry_closed);
    let last_leg_event = [
        time(entry.create_time()),
        time(entry.open_time()),
        entry_closed,
        time(exit.create_time()),
        time(exit.open_time()),
        time(exit.close_time()),
    ]
    .into_iter()
    .flatten()
    .max();
    let phase = match order.status {
        Status::None => Some("pending"),
        Status::BuyFail | Status::BuySet | Status::BuyCancel | Status::BuyDone => Some("entry"),
        Status::SellFail
        | Status::SellSet
        | Status::SellCancel
        | Status::SellDone
        | Status::SellAlmostDone => Some("exit"),
        _ => None,
    };
    json!({
        "worker_phase":phase,"leg_source":if order.emulator_mode {"core_emulator"} else {"core_reported_exchange_legs"},
        "entry_leg":{"created_at_ms":time(entry.create_time()),"opened_at_ms":time(entry.open_time()),
            "closed_at_ms":entry_closed,"completed_at_ms":entry_completed,"remaining_quantity":leg_remaining(entry),
            "details":exchange_detail(&entry)},
        "exit_leg":{"created_at_ms":time(exit.create_time()),"opened_at_ms":time(exit.open_time()),
            "closed_at_ms":time(exit.close_time()),"remaining_quantity":leg_remaining(exit),
            "details":exchange_detail(&exit)},
        "moon_shot_corridor":(order.is_moon_shot && order.corridor_price_down.is_finite()
            && order.corridor_price_up.is_finite() && order.corridor_price_down>0.0
            && order.corridor_price_up>=order.corridor_price_down).then(||json!({
                "lower":order.corridor_price_down,"upper":order.corridor_price_up})),
        "bulk_replace_buy":order.bulk_replace_buy,"bulk_replace_sell":order.bulk_replace_sell,
        "planned_sell_price":(order.planned_sell_price.is_finite() && order.planned_sell_price>0.0).then_some(order.planned_sell_price),
        "sell_reason":(order.sell_reason()!=moonproto::state::SellReason::Unknown
            && order.sell_reason().is_known()).then(||order.sell_reason().description()),
        "worker_detail_basis":"Retained SDK worker fields. Replacement flags, untyped native partial counter and planned prices are not evidence of fills.",
        "last_leg_event_at_ms":last_leg_event,"worker_last_change_at_ms":null,
        "open_age_ms":null,"locally_observed_duration_ms":null,"position_remaining_quantity":null,
        "protection":order_protection(order.stops, order.use_market_stop, order.vstop_on, order.vstop_fixed, order.vstop_level, order.vstop_vol),
        "time_basis":"Positive leg timestamps are the retained core wire values in Unix milliseconds. Clock alignment and worker start/last-change times are unknown. Creation/opening are placement evidence; completion needs a closed, uncanceled leg with positive quantity and zero remainder. The newest leg timestamp can predate later worker changes.",
        "quantity_basis":"Remaining quantity is the corresponding positive-sized leg's reported native remainder. A working exit leg, including SellSet, cannot establish total position remaining.",
        "panic_basis":"panic_sell and panic_sell_auto are retained ActiveLib order flags. ActiveLib can set them optimistically before a core echo. They do not prove submission, triggering or execution."
    })
}

/// When the entry leg completed: closed, not canceled, positive size and nothing remaining.
fn entry_completion(leg: moonproto::ExchangeOrder, close: Option<i64>) -> Option<i64> {
    (leg_remaining(leg) == Some(0.0) && leg.is_closed() && !leg.canceled())
        .then_some(close)
        .flatten()
}

/// A positive-sized leg's reported remainder, when it lies within the leg's size.
fn leg_remaining(leg: moonproto::ExchangeOrder) -> Option<f64> {
    (leg.quantity.is_finite()
        && leg.quantity > 0.0
        && (0.0..=leg.quantity).contains(&leg.quantity_remaining))
    .then_some(leg.quantity_remaining)
}

/// The order's retained stop, trailing, take-profit and VStop settings, labelled as settings,
/// not as armed or confirmed protection.
fn order_protection(
    stops: moonproto::StopSettings,
    use_market_stop: bool,
    vstop_on: bool,
    vstop_fixed: bool,
    vstop_level: f64,
    vstop_volume: f64,
) -> Value {
    let fixed_price = (stops.stop_loss_enabled()
        && stops.stop_loss_fixed()
        && stops.stop_loss_level().is_finite()
        && stops.stop_loss_level() > 0.0)
        .then(|| stops.stop_loss_level());
    json!({
        "source":"ActiveLib retained order (canonical stops, vstop and planned sections, with possible local optimistic changes)",
        "stop_loss":{"enabled":stops.stop_loss_enabled(),"fixed":stops.stop_loss_fixed(),
            "reported_level":stops.stop_loss_level(),"spread_pct":stops.stop_loss_spread(),
            "reported_fixed_price":fixed_price},
        "trailing":{"enabled":stops.trailing_enabled(),"fixed":stops.trailing_fixed(),
            "reported_level":stops.trailing_level(),"spread_pct":stops.trailing_spread()},
        "take_profit":{"enabled":stops.take_profit_enabled(),"reported_price":stops.take_profit()},
        "vstop":{"enabled":vstop_on,"fixed":vstop_fixed,"reported_level":vstop_level,"reported_volume":vstop_volume},
        "use_market_stop":use_market_stop,"core_confirmation":null,"effective_trigger_price":null,
        "meaning":"Order settings can differ from saved strategy settings. Fixed levels use the market price unit. Non-fixed stop-loss level can be a percent or a core-materialized price; its unit is unresolved here. VStop volume is the retained raw value. A flag or level does not establish a core echo, an armed exchange stop, a trigger or execution."
    })
}

/// Continue the same selector, including on an empty page with a latest cursor.
fn detect_arguments(core: u64, market: Option<&str>, cursor: &str, limit: usize) -> Value {
    let mut args = json!({"core":core.to_string(),"after":cursor,"limit":limit});
    if let Some(market) = market {
        args["market"] = json!(market);
    }
    args
}

fn detect_selected(row: &crate::feed::DetectRow, market: Option<&str>) -> bool {
    row.native.is_some() && market.is_none_or(|market| market == row.market)
}

/// Resolve the normalized SDK fact without evaluating a detector or trigger.
fn native_detect_view(row: &crate::feed::DetectRow, cursor: String) -> Option<Value> {
    let native = row.native?;
    let linked = native.strategy_id != 0;
    let kind = (linked && !row.strat_name.is_empty()).then_some(row.kind);
    // Kept for compatibility: `strategy_kind_at_ingest` already names the kind. Drop it with the next
    // format change.
    let chart_wall = kind.map(|kind| kind == moonproto::StrategyKind::CHART_WALL.ordinal());
    Some(
        json!({"cursor":cursor,"market":row.market,"receipt_at_ms":row.time_ms,
        "strategy_id":linked.then(|| native.strategy_id.to_string()),"strategy_name":(!row.strat_name.is_empty()).then_some(&row.strat_name),
        "strategy_kind_at_ingest":kind,"strategy_kind_source":kind.map(|_| "matching strategy ID in the retained SDK snapshot at ingestion"),
        "strategy_link":if linked { "native_strategy_id" } else { "no_native_strategy_id" },
        "chart_wall_attribution":chart_wall,
        "side":if native.is_short { "short" } else { "long" },"kind_bits":native.kind_bits,"regular":native.kind_bits==0,
        "watcher":native.watcher,"chart_only":native.chart_only,"alert":row.is_alert,
        "alert_uid":native.alert_uid.map(|uid|uid.to_string()),"message":row.msg,
        "message_truncated":row.msg.len() < native.message_original_bytes,
        "message_original_bytes":native.message_original_bytes}),
    )
}

/// Distinguish a Station process restart from a sequence reused by a new process.
fn detect_generation() -> Result<&'static str> {
    static GENERATION: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    GENERATION
        .get_or_init(|| {
            let mut bytes = [0; 16];
            getrandom::getrandom(&mut bytes).ok()?;
            Some(format!("{:032x}", u128::from_le_bytes(bytes)))
        })
        .as_deref()
        .context("detect cursor generation unavailable")
}

/// Decode a cursor scoped to one core and retained ring incarnation.
fn detect_page_start(
    after: Option<&str>,
    generation: &str,
    core: u64,
    incarnation: u64,
    first: Option<u64>,
    last: Option<u64>,
) -> Result<(u64, bool)> {
    let Some(after) = after else {
        return Ok((0, false));
    };
    let mut parts = after.split(':');
    let observed = parts
        .next()
        .filter(|v| v.len() == 32 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("invalid detect cursor generation")?;
    let cursor_core: u64 = parts
        .next()
        .context("invalid detect cursor core")?
        .parse()?;
    let observed_incarnation: u64 = parts
        .next()
        .context("invalid detect cursor incarnation")?
        .parse()?;
    let seq: u64 = parts
        .next()
        .context("invalid detect cursor sequence")?
        .parse()?;
    anyhow::ensure!(
        parts.next().is_none() && cursor_core == core,
        "detect cursor belongs to another core or is malformed"
    );
    if observed != generation
        || observed_incarnation != incarnation
        || last.is_none_or(|last| seq > last)
    {
        return Ok((0, true));
    }
    Ok((
        seq,
        first.is_some_and(|first| seq.saturating_add(1) < first),
    ))
}

/// Share the same factual order representation between reads and mutation preconditions.
pub(super) fn order(order: &moonproto::state::Order) -> Value {
    json!({"uid":order.uid.to_string(),"local_incarnation":order.guard().incarnation().to_string(),"market":order.market_name,"status":order.status.name(),"strategy_id":order.strat_id.to_string(),
        "short":order.is_short,"emulator":order.emulator_mode,"job_is_done":order.job_is_done,
        "target_buy_price":order.buy_price,"target_sell_price":order.sell_price,"buy_size":order.buy_size,
        "pending_trigger_price":order.pending_buy_cond_price,
        "panic_sell":order.panic_sell,"panic_sell_auto":order.panic_sell_auto,
        "pending_cancel":order.pending_cancel,"exchange_buy":exchange_order(&order.buy_order),"exchange_sell":exchange_order(&order.sell_order)})
}

/// Keep the exchange's one-way fields and both hedge legs distinct; never choose a dominant leg.
pub(super) fn position(value: &moonproto::state::MarketBalancePosition) -> Value {
    json!({"size":value.pos_size,"entry":value.pos_price,"direction":format!("{:?}",value.pos_dir),
        "liquidation_price":value.liq_price,"leverage":value.leverage_x,
        "long":{"size":value.long_pos_size,"entry":value.long_pos_price,"liquidation_price":value.long_liq_price},
        "short":{"size":value.short_pos_size,"entry":value.short_pos_price,"liquidation_price":value.short_liq_price}})
}

/// Preserve exchange-confirmed quantities and lifecycle flags without internal protocol ordinals.
fn exchange_order(order: &moonproto::ExchangeOrder) -> Value {
    json!({"exchange_id":order.int_id.to_string(),"actual_price":order.actual_price,"mean_price":order.mean_price,"quantity":order.quantity,
        "quantity_remaining":order.quantity_remaining,"opened":order.is_opened(),"closed":order.is_closed(),"canceled":order.canceled()})
}

/// Optional native metadata for an identified leg.
fn exchange_detail(order: &moonproto::ExchangeOrder) -> Value {
    if order.int_id == 0 {
        return Value::Null;
    }
    json!({"leverage_x":(order.leverage>0).then_some(order.leverage),
        "type":order.order_type.name(),"subtype":order.sub_type.name(),
        "partial_done_native":order.partial_done})
}

#[cfg(test)]
mod tests;
