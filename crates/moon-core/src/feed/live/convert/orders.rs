//! Order rows, protective prices and captured-event overlays.

use super::news_trace::{
    moon_time_to_unix_millis_f64, trace_point, valid_trace_point, valid_trace_tmp_point,
};
use super::*;
use crate::automation::order_trace::OrderFinal;

/// Builds the chart's server-provided trace from the core's own polyline.
///
/// `points[0]` opens the trace at the leg's RAW `create_time` (moonproto
/// `state/orders/apply_helpers.rs`), while every later point (`points[1..]`) is corrected there
/// against `ServerTimeDelta`. That asymmetry now matters on our side too:
/// `session::clock_skew::CoreClockSkew::correct` shifts ONLY `points[0]` for exactly this reason —
/// shifting an already-corrected `points[1..]` again would double-correct it.
fn order_trace(line: &OrderTraceLine) -> Option<OrderTrace> {
    let points: Vec<OrderTracePoint> = line.points.iter().copied().map(trace_point).collect();
    if !points.iter().any(valid_trace_point) {
        return None;
    }
    Some(OrderTrace {
        points,
        tmp_point: line.tmp_point.and_then(valid_trace_tmp_point),
        stop_price: line.stop_price.filter(|p| p.is_finite() && *p > 0.0),
        stop_time_ms: line
            .stop_time
            .map(|time| time.unix_millis() as f64)
            .filter(|time_ms| *time_ms > 1.0),
    })
}

/// Resolve the chart price of an order's stop-loss line from the wire field `sl_level`.
///
/// `sl_level` carries two different quantities depending on who wrote it last, and the wire does
/// not say which. When the CORE applies the stop it stores the resolved trigger PRICE — its log
/// reads `StopLoss applied (buyPrice 0.89100 stop -3.00% => 0.91856)`, and that 0.91856 is what
/// arrives. When the stop is set by a COMMAND — the terminal enabling it, which sends
/// `with_stop_loss_percent` — the field keeps the PERCENT, and the core is content to hold it
/// (`OrderCommand op=3 … applied`, no recalculation) until something makes it apply the stop.
///
/// Drawing a percent as a price is what put a stop-loss 10.65 on a 0.00010458 chart: a line at
/// `+10183491%` that also dragged the auto-Y range with it, flattening the whole pane
/// (`10kSATS`, BB1, 2026-08-11 17:18). So the value is read against the entry before it is
/// believed, and a percent is converted the way the core would: a long is
/// `entry * (1 - p/100)` and a short is `entry / (1 - p/100)`.
///
/// An UNFIXED stop is normally not read from here at all: [`armed_unfixed_stop_price`] draws it
/// where the core arms it, from the fill and the general drop level. This reading is what is left
/// for a fixed stop, for an order before its fill whose strategy owns the stop (`UseStopLoss`, or
/// a strategy not loaded yet), and for a core whose client settings have not arrived or carry a
/// zero or positive drop level.
///
/// Args:
///     entry: Order entry price; `0` or non-finite when the order has none yet.
///     is_short: Whether the position is short, which flips the stop's side.
///     fixed: The wire's `sl_fixed` flag — an absolute price the trader chose.
///     level: The wire's `sl_level`, either a price or a percent.
///
/// Returns:
///     Chart price for the stop line, or `None` when nothing usable can be derived.
pub(super) fn stop_loss_line_price(
    entry: f64,
    is_short: bool,
    fixed: bool,
    level: f64,
    entry_filled: bool,
) -> Option<f64> {
    if !level.is_finite() || level <= 0.0 {
        return None;
    }
    // A fixed level is an absolute price the trader chose, and may sit on either side on purpose.
    // With no entry to compare against there is nothing to reason with either, so the reported value
    // is drawn as-is rather than dropping the line of a stop that IS enabled.
    if fixed || !entry.is_finite() || entry <= 0.0 {
        return Some(level);
    }
    // Before the fill the field is ALWAYS a percent, with no guessing involved: the core resolves a
    // stop into a price at the fill and not before. Every unfilled order carrying a stop in the
    // 2026-08-11 diagnostic held its plain percentage there (10.65 against entries from 0.0049 to
    // 0.22), so an unfilled order needs no plausibility test at all.
    if !entry_filled {
        return percentage_stop_price(entry, level, is_short);
    }
    // The side of the entry is what separates the two meanings, not the distance: a percentage stop
    // protects the position, so its price is BELOW a long's entry and ABOVE a short's. A percent
    // that lands on the protected side cannot be that price. The distance still matters at the far
    // end, where a percent can fall on the correct side by coincidence — 10.65 under a $1000 entry
    // reads as a price 99% away, which no stop is. A twentieth of the entry is the cut: it leaves
    // room for a -90% catastrophe stop while excluding a two-digit percent on any market priced
    // above a few hundred.
    let price_side = if is_short {
        level > entry && level <= entry * 20.0
    } else {
        level < entry && level >= entry / 20.0
    };
    if !price_side {
        // The core quirk from the 2026-07-17 report: a SHORT's percentage stop can arrive already
        // resolved but computed with the long formula, ending up just below the entry, on the
        // profit side. Close to the entry it is that price, restated with the core's division;
        // far below it is a percent.
        if is_short && level >= entry / 2.0 && level < entry {
            // `level = entry * (1 - pct/100)` encodes the percent. The core's short stop for
            // that percent is `entry / (1 - pct/100)`, which is `entry^2 / level`. The symmetric
            // mirror `2 * entry - level` is the long product flipped, and it sits inside the
            // trigger the core actually arms.
            let pct = (1.0 - level / entry) * 100.0;
            return percentage_stop_price(entry, pct, true);
        }
        return percentage_stop_price(entry, level, is_short);
    }
    Some(level)
}

/// The stop the core actually arms for an order whose stop is NOT fixed.
///
/// The core triggers an unfixed stop at a price it recomputes every time from the fill: the
/// average entry moved by the general settings' `PriceDropLevel` (`NextStopPrice`: a long
/// `entry * (1 - p)`, a short `entry / (1 - p)`). The wire's `sl_level` for such a stop is not that
/// price. For an order placed from a click it is a placeholder computed once at creation — the
/// ORDER price times `1 + PriceDropLevel/100`, the long's formula even for a short — and never
/// updated; for a stop the terminal switched on it is the commanded percent, which the trigger
/// does not read either. Drawing the placeholder put the stop wherever the book was clicked: a
/// short filled at 0.015053 was drawn at 0.016037 (-6.5%) where the core held 0.015615 (-3.6%),
/// a long at -3.21% instead of -3.6% (BB1 FIGHTUSDT, 2026-12-01).
///
/// Before the fill there is no trigger yet, and the stop the order will get depends on who owns
/// it: a strategy with `UseStopLoss` FIXES its own stop from the fill when the sell is placed, and
/// that one is drawn from the wire as before. Any other order will be armed by this same rule,
/// measured from its limit price, which is where it fills.
///
/// Args:
///     entry: The order's average entry, or its limit before the fill.
///     is_short: Whether the position is short.
///     fixed: The wire's `sl_fixed` — a resolved price, drawn as reported.
///     filled: Whether the entry has filled.
///     strategy_fixes_stop: Whether the order's effective strategy (its own or the core's manual
///         one) has `UseStopLoss` on, so it will fix the stop at the fill.
///     general_pct: The core's `price_drop_level` from its client settings: a NEGATIVE percent.
///
/// Returns:
///     The armed stop price, or `None` when this rule does not apply or cannot be computed.
pub(super) fn armed_unfixed_stop_price(
    entry: f64,
    is_short: bool,
    fixed: bool,
    filled: bool,
    strategy_fixes_stop: bool,
    general_pct: Option<f32>,
) -> Option<f64> {
    if fixed || (!filled && strategy_fixes_stop) {
        return None;
    }
    let pct = f64::from(general_pct?);
    // A drop level is a loss distance, stored negative. A positive one is not a setting the core
    // turns into a protective price (its trigger collapses onto the entry), so it is left to the
    // wire's own reading rather than drawn as a loss-side stop it is not.
    if !pct.is_finite() || pct >= 0.0 {
        return None;
    }
    percentage_stop_price(entry, pct, is_short)
}

/// The core's round-trip commission in percent, read off its filled orders.
///
/// The core stores a filled order's `buy_price` as the BREAK-EVEN price — the average fill moved by
/// the commission of both legs — while the entry leg's `mean_price` stays the raw average. Their
/// ratio is therefore the round trip Moonbot's chart subtracts from every line caption
/// (`(Comission - 1) * 100 * 2`): 0.11% on a Bybit core (BB1, 2026-12-01: 0.013339844 against
/// 0.013325186), whatever side the order is.
///
/// Args:
///     snap: The core's snapshot.
///
/// Returns:
///     The commission in percent, or `None` while no filled order shows a plausible one.
pub(in crate::feed::live) fn round_trip_fee_pct(
    snap: &moonproto::MoonStateSnapshot,
) -> Option<f64> {
    // Only an entry the core has COMPLETED, its sell placed: `buy_price` is rewritten to the
    // break-even on that status change and not before, so a partly filled or still working entry
    // carries its placement price and the ratio would be a price gap, not a commission.
    let mut fees: Vec<f64> = snap
        .orders()
        .iter()
        .filter(|o| {
            matches!(
                o.status,
                moonproto::OrderWorkerStatus::SellSet
                    | moonproto::OrderWorkerStatus::SellAlmostDone
            )
        })
        .filter_map(|o| {
            let mean = o.buy_order.mean_price;
            let breakeven = o.buy_price;
            (mean.is_finite() && mean > 0.0 && breakeven.is_finite() && breakeven > 0.0)
                .then(|| (breakeven / mean - 1.0).abs() * 100.0)
                // Above a couple of percent it is not a commission but a price the core moved.
                .filter(|fee| *fee > 0.0 && *fee < 2.0)
        })
        .collect();
    // The median, so the value holds still while orders come and go instead of following
    // whichever one the snapshot lists first.
    fees.sort_by(f64::total_cmp);
    fees.get(fees.len() / 2).copied()
}

/// Absolute price of a percentage stop-loss, the way the core resolves `StopLoss = -pct`.
///
/// A long is `entry * (1 - pct/100)`. A short is `entry / (1 - pct/100)`: the long's product
/// mirrored (`entry * (1 + pct/100)`) sits closer to the entry than the trigger the core arms.
/// `pct` is a distance; the sign is ignored. Zero is the entry itself. A distance of 100 or
/// more leaves no positive price, which for a short is a divisor that is not positive.
///
/// Args:
///     entry: Price the stop is measured from.
///     pct: Stop distance in percent, signed or not.
///     short: Whether the position is short.
///
/// Returns:
///     The stop price, or `None` when the inputs are not finite and positive or the distance
///     is 100 percent or more.
pub fn percentage_stop_price(entry: f64, pct: f64, short: bool) -> Option<f64> {
    if !(entry.is_finite() && entry > 0.0 && pct.is_finite()) {
        return None;
    }
    let pct = pct.abs();
    if pct >= 100.0 {
        return None;
    }
    let keep = 1.0 - pct / 100.0;
    let price = if short { entry / keep } else { entry * keep };
    (price.is_finite() && price > 0.0).then_some(price)
}

/// Absolute price of a percentage take-profit, the way the core resolves `SellPrice = pct`.
///
/// A long is `entry * (1 + pct/100)`. A short is `entry / (1 + pct/100)`: every per cent of a
/// short off the buy divides (the core developer, 2026-09-24), so the long's product mirrored
/// (`entry * (1 - pct/100)`) sits farther from the entry than the target the core places.
///
/// Args:
///     entry: Price the take is measured from.
///     pct: Take distance in percent; must be positive.
///     short: Whether the position is short.
///
/// Returns:
///     The take price, or `None` when the inputs are not finite and positive.
pub fn percentage_take_price(entry: f64, pct: f64, short: bool) -> Option<f64> {
    if !(entry.is_finite() && entry > 0.0 && pct.is_finite() && pct > 0.0) {
        return None;
    }
    let gain = 1.0 + pct / 100.0;
    let price = if short { entry / gain } else { entry * gain };
    (price.is_finite() && price > 0.0).then_some(price)
}

/// The stop flags an order inherits from its strategy: `UseStopLoss`, `UseTrailing` and
/// `UseBV_SV_Stop`, in that order.
///
/// Args:
///     snap: The snapshot the batch is built from.
///     strat_id: The order's own strategy id; `0` is a manual order.
///
/// Returns:
///     The three flags — read from the effective strategy, from the ClientSettings defaults for a
///     manual order without one, or all off.
fn strategy_stop_flags(snap: &moonproto::MoonStateSnapshot, strat_id: u64) -> (bool, bool, bool) {
    let eff_strat_id = crate::feed::strategies::effective_strat_id(snap, strat_id);
    let strat_snapshot = snap.strats().snapshot(eff_strat_id);
    let strat_schema = snap.strats().strategy_schema();
    // The strategy serializer (mirrored in Delphi and moonproto) DOES NOT send fields whose value
    // equals the SCHEMA DEFAULT, because the writer skips defaults. A missing snapshot field means
    // "equals the schema default", NOT "disabled", so fall back to the schema's own default value.
    // Field names are Moonbot Delphi names, confirmed against strings in MoonBot.exe.
    let strat_flag = |name: &str| -> bool {
        let Some(s) = strat_snapshot else {
            return false;
        };
        if let Some(v) = s.fields.get_bool(name) {
            return v;
        }
        strat_schema
            .and_then(|sc| sc.field(name))
            .and_then(|f| f.default_value.as_ref())
            .is_some_and(|v| matches!(v, moonproto::FieldValue::Bool(true)))
    };
    // The effective strategy is the order's own or the core settings' manual strategy, which governs
    // manual orders with strat_id=0. A manual order with no strategy snapshot falls back to the
    // ClientSettings stop defaults, whose "drop" percentages are NEGATIVE (price_drop_level=-1.1
    // means SL 1.1%), so nonzero means enabled — not "> 0".
    if strat_snapshot.is_some() {
        (
            strat_flag("UseStopLoss"),
            strat_flag("UseTrailing"),
            strat_flag("UseBV_SV_Stop"),
        )
    } else if strat_id == 0 {
        snap.settings()
            .client_settings
            .as_ref()
            .map(|c| {
                (
                    c.price_drop_level != 0.0,
                    c.trailing_drop != 0.0,
                    c.vol_drop_level != 0,
                )
            })
            .unwrap_or((false, false, false))
    } else {
        (false, false, false)
    }
}

/// Convert a leg quantity the core reports into coins.
///
/// Coin-margined (inverse) futures report quantity in CONTRACTS rather than the base coin; each
/// contract is a fixed quote/USD amount (BTCUSD = $100, other *USD contracts = $10), so the coin
/// size is `contracts * contract_size / price`. That lets the size label (coins) and its USD
/// notional (coins * price = contracts * contract_size) share one formula with linear markets.
///
/// `contract_size != 1` alone does NOT mean inverse. On LINEAR quanto futures on Gate
/// (ASTEROID_USDT: 10000 coins per contract) the core already reports legs IN COINS; dividing by
/// the tiny price inflated a quantity to 7e14 and a PnL to -71 million for an actual -$1 result.
/// A true coin-margined contract is denominated in USD and reports an EMPTY quote currency, which
/// is how `build_assets` tells them apart too, so only that case converts.
///
/// Args:
///     qty: The quantity as the wire reports it.
///     price: The price to convert at; a non-positive or non-finite one leaves `qty` as is.
///     contract_size: The market's contract size; `1` means linear or spot.
///     quote_is_empty: The market reports no quote currency.
///
/// Returns:
///     The quantity in coins.
pub(super) fn contract_qty_in_coins(
    qty: f64,
    price: f64,
    contract_size: f64,
    quote_is_empty: bool,
) -> f64 {
    if quote_is_empty
        && contract_size != 1.0
        && contract_size > 0.0
        && price.is_finite()
        && price > 0.0
    {
        qty * contract_size / price
    } else {
        qty
    }
}

/// The price an order's remaining exit leg is converted from contracts into coins at.
///
/// The ENTRY, as for the entry leg and as the Assets panel converts a position (#1593): every PnL
/// reader multiplies `remaining_size` by a price move from the entry, and on an inverse contract
/// `(mark - entry) * contracts * contract_size / entry` is the inverse PnL in USD. Converting at the
/// take-profit instead made the Orders panel, the chart's PnL summary and the Mini App read the
/// open PnL low by `entry / take` against Assets. Only an order whose entry is not known yet falls
/// back to the take-profit, which still gives the leg a coin size.
///
/// Args:
///     entry: The order's resolved entry price.
///     sell_price: The take-profit price the core reports.
///
/// Returns:
///     The price to hand to [`contract_qty_in_coins`].
pub(super) fn exit_leg_conversion_price(entry: f64, sell_price: f64) -> f64 {
    if entry.is_finite() && entry > 0.0 {
        entry
    } else {
        sell_price
    }
}

/// Project one retained MoonProto order into a UI row.
///
/// This conversion has no report-database side effects; protocol-v4 reports are
/// replicated independently through `Event::Report`.
///
/// Args:
///     server_id: The core the order belongs to.
///     snap: The snapshot the batch is built from.
///     o: The order.
///     strat_flags: [`strategy_stop_flags`] per strategy id, shared by one batch's rows and valid
///         only for `snap`.
///     stop_overrides: This core's stop choices copied once for this build.
fn build_order_row(
    server_id: u64,
    snap: &moonproto::MoonStateSnapshot,
    o: &Order,
    strat_flags: &mut HashMap<u64, (bool, bool, bool)>,
    stop_overrides: &HashMap<u64, [Option<bool>; 3]>,
) -> OrderRow {
    // Display name for the market. Hyperliquid spot names pairs by INDEX ("@206"); moonproto
    // provides the human-readable name in `market_name_mb_classic` ("UENAUSDT"). Store the classic
    // name in the order/report so `coin_of_market` yields "UENA", not "@206". Gate this on the
    // "@" prefix so ordinary markets such as BTCUSDT remain unchanged. INTERNAL catalog lookups
    // below (price/snapshot/liquidation) keep the RAW `o.market_name`, which the core uses as its
    // key. Fall back to the raw name when mb_classic is empty or also starts with "@".
    let indexed = o.market_name.starts_with('@');
    // One catalog lookup serves every read below: the coin and quote, the contract size and the
    // liquidation prices all come from this handle.
    let handle = snap.markets().get(&o.market_name);
    let catalog = handle.as_ref().map(|h| {
        h.with(|m| {
            // `market_currency`, NOT `market_currency_canonic`. The two answer different
            // questions, measured on live cores: for Bybit's `1000BONKPERP` the catalog holds
            // currency=`1kBONKPERP` / canonic=`BONKPERP`, and for COIN-M's `AAVEUSD_PERP`
            // currency=`AAVE_RP` / canonic=`AAVE`. The core matches its coin lists against
            // `market_currency` by exact text, and the report writes that same spelling, so it is
            // the token to show and to write back. `canonic` is the contract-free WALLET identity,
            // which is why `feed::assets` deliberately prefers it when deduplicating holdings.
            let coin = m.market_currency.trim();
            // The classic spelling is only ever needed for an indexed name, so an ordinary market
            // does not pay for a String it would discard.
            let classic = indexed.then(|| m.market_name_mb_classic.clone());
            (
                classic,
                coin.to_string(),
                m.base_currency.trim().to_ascii_uppercase(),
            )
        })
    });
    let market_display = if indexed {
        classic_or_raw(
            catalog.as_ref().and_then(|(classic, ..)| classic.clone()),
            &o.market_name,
        )
    } else {
        o.market_name.clone()
    };
    // `strat` is the strategy TYPE (kind), `strat_name` its user-assigned `StrategyName`. Both come
    // from one snapshot lookup; a manual order or an unknown snapshot leaves the name empty.
    //
    // These are captured at row-build time. `strat` (kind) is immutable for a strategy's lifetime,
    // but `StrategyName` is user-editable, so a rename does not refresh the Orders panel's Name
    // column until that core's next order event bumps `orders_table_rev`. This is deliberate: the
    // panel signature keys on order revisions, not strategy revisions, to avoid rebuilding the table
    // on every unrelated strategy edit. The stale name self-heals on the next order tick.
    let (strat, strat_name) = match snap.strats().snapshot(o.strat_id) {
        Some(s) => (
            strat_kind_name(s.kind().ordinal()).to_string(),
            s.strategy_name().unwrap_or_default().to_string(),
        ),
        None => (o.strat_id.to_string(), String::new()),
    };
    // The entry leg is ALWAYS `buy_order`, for both longs and shorts. The state machine is phased:
    // entry is `Buy*`, exit is `Sell*`; a short's entry also lives in buy_order/buy_price, while
    // sell_order is the empty exit leg. The old short path used sell_order and produced fill_pct=0.
    let leg = &o.buy_order;
    let fill_pct = if leg.quantity > 0.0 {
        ((leg.quantity - leg.quantity_remaining) / leg.quantity * 100.0) as f32
    } else {
        0.0
    };
    let pick = |qb: f64, q: f64, qr: f64| {
        if qb != 0.0 {
            qb
        } else if q != 0.0 {
            q
        } else {
            qr
        }
    };
    let bs = pick(
        o.buy_order.quantity_base,
        o.buy_order.quantity,
        o.buy_order.quantity_remaining,
    );
    let ss = pick(
        o.sell_order.quantity_base,
        o.sell_order.quantity,
        o.sell_order.quantity_remaining,
    );
    let raw_size = if bs.abs() >= ss.abs() { bs } else { ss };

    // What `MarketsState::price` reads, off the handle already in hand.
    let mkt = handle.as_ref().map(|h| h.with(|m| m.price));
    let last = mkt.as_ref().map(|p| p.p_last as f32).unwrap_or(0.0);
    // Entry price for the entry line and stop/take-profit level calculations.
    //
    // IMPORTANT (the "line above the actual buy" bug): after execution the core stores the
    // BREAK-EVEN price — the fill plus round-trip commission, some 0.03–0.1% off — in BOTH
    // `buy_price` and `buy_order.actual_price`. The leg's `mean_price` is the raw average fill, and
    // that is what the core itself measures from: a stop it resolved on a filled short came out at
    // exactly -0.200000% of `mean_price` and at -0.240% of `buy_price` (order diagnostic, BB1
    // 2026-08-11). Measuring from the break-even price is what made every stop and take-profit
    // label read a few hundredths of a percent off what Moonbot shows for the same order.
    //
    // `mean_price` also tracks a WORKING order's cancel-replace, so it stays correct before the
    // fill too — the fallbacks below only cover an order so fresh it has no fill data at all.
    //
    // This deliberately no longer consults the market's average POSITION price. That is a per-COIN
    // number shared by every order on it, and it never arrives anyway: `pos_price` was zero in all
    // 56060 diagnostic samples across 21 cores, since the balance record only carries it when the
    // core sets its flag.
    // Read in place: `MarketHandle::snapshot` would copy the whole market, ten strings of it, for
    // every order of every batch just to learn these two facts.
    let (contract_size, quote_is_empty) = handle
        .as_ref()
        .map(|h| h.with(|m| (m.contract_size(), m.base_currency.trim().is_empty())))
        .unwrap_or((1.0, false));
    // "In position" means holding a position for which PnL and lines are rendered. The signal is
    // the authoritative moonproto worker PHASE, not an inference from `sell_order.quantity`:
    // - `fill_pct > 0` means the ENTRY leg (`buy_order`) has at least some fill. This covers every
    //   case with a buy leg: partial entry (BuySet while filling), BuyDone, and short entry (which
    //   also uses buy_order). A partially filled entry already holds part of the position, and PnL
    //   for that part is valid because quantity comes from the remaining exit leg.
    // - `status == SellSet` means the exit/take-profit IS PLACED. The only case fill_pct misses is
    //   selling an already-held spot asset (listing-sell/MoonHook): there is no buy leg, so
    //   fill_pct=0, but the order is in the Sell phase. Do NOT trigger on BuySet: the entry is still
    //   waiting and fill_pct=0 means there is no position, so PnL/lines correctly stay absent until
    //   the first fill.
    // The sell line is additionally gated by `sell_price > 0` below, so it cannot be drawn too
    // early: until the core sets a sell price, there is no exit line even when `in_position`.
    let in_position = crate::feed::order_holds_position(o);
    // moonproto updates the top-level `o.buy_price`/`o.sell_price` ONLY when the worker status
    // changes or on a LOCAL move_order. Server-side cancel-replace (the core follows the market
    // with its limit order) changes only `*_order.actual_price`. Therefore, the line price for a
    // WORKING (unfilled) order is the leg's `actual_price`; otherwise the line freezes at its
    // placement price. In the 2026-07-17 report, a short buy stayed where the order book had long
    // since moved and was "fixed" only by dragging it, which locally rewrites buy_price.
    let live = |p: f64| (p.is_finite() && p > 0.0).then_some(p);
    let entry = live(o.buy_order.mean_price)
        .or_else(|| live(o.buy_order.actual_price))
        .unwrap_or(o.buy_price);
    let valid_entry = entry.is_finite() && entry > 0.0;

    // Coin-margined (inverse) contracts become coins at the entry; see `contract_qty_in_coins` for
    // which markets count as inverse.
    let convert_contract_qty =
        |qty: f64, price: f64| contract_qty_in_coins(qty, price, contract_size, quote_is_empty);
    let size = if valid_entry {
        convert_contract_qty(raw_size, entry)
    } else {
        raw_size
    };
    // The inbound half of the contracts<->coins rule, printed for the followed markets only: an
    // order whose size is NOT converted reaches the chart label as a contract count multiplied by
    // a coin price, which is the same figure wrong by the contract size — $4.99K where the order
    // is $500. The three inputs that decide it are invisible from outside otherwise.
    // `enabled` first: the label is a fresh String, and with the channel off `follows` would
    // allocate it for every order only to answer false.
    if crate::order_diag::enabled()
        && crate::order_diag::follows(
            &crate::feed::core_label(server_id).to_string(),
            &o.market_name,
        )
    {
        crate::order_diag::line(&format!(
            "core {} uid={} market={} size {raw_size} -> {size} (quote_is_empty={quote_is_empty}, \
             contract_size={contract_size}, entry={entry}, valid_entry={valid_entry})",
            crate::feed::core_label(server_id),
            o.uid,
            o.market_name,
        ));
    }
    let sell_remaining_raw = if o.sell_order.quantity_remaining != 0.0 {
        o.sell_order.quantity_remaining
    } else if ss != 0.0 {
        ss
    } else {
        raw_size
    };
    let remaining_price = exit_leg_conversion_price(entry, o.sell_price);
    let remaining_size = if sell_remaining_raw.is_finite() && sell_remaining_raw > 0.0 {
        convert_contract_qty(sell_remaining_raw, remaining_price)
    } else {
        size
    };
    let fin = |v: f64| (v.is_finite() && v > 0.0).then_some(v);
    // Trailing-stop calculation: a fixed value is an absolute level; otherwise, when entry is
    // valid, the percentage is the same stop the core would arm. Disabled or missing-entry
    // cases return `None`.
    let stop = |enabled: bool, fixed: bool, level: f64| {
        if !enabled {
            None
        } else if fixed {
            fin(level)
        } else if valid_entry {
            percentage_stop_price(entry, level, o.is_short)
        } else {
            None
        }
    };
    let stop_loss = o
        .stops
        .stop_loss_enabled()
        .then(|| {
            // An unfixed stop is drawn where the core ARMS it, not from the wire's placeholder;
            // see `armed_unfixed_stop_price`. Whether a strategy will fix it instead matters only
            // before the fill, so its flags are read only then. The effective strategy includes the
            // core's own manual one, which a zero `strat_id` hands the order to.
            let filled = crate::feed::order_entry_filled(o);
            let fixed = o.stops.stop_loss_fixed();
            // A strategy whose snapshot has not arrived (or with strategies not followed) counts
            // as owning the stop: nothing says it will NOT fix one, and the wire's reading is what
            // such an order was drawn with before this rule existed.
            let strategy_fixes_stop = !filled && !fixed && {
                let eff = crate::feed::strategies::effective_strat_id(snap, o.strat_id);
                eff != 0
                    && (snap.strats().snapshot(eff).is_none()
                        || strategy_stop_flags(snap, o.strat_id).0)
            };
            let general_pct = snap
                .settings()
                .client_settings
                .as_ref()
                .map(|c| c.price_drop_level);
            armed_unfixed_stop_price(
                entry,
                o.is_short,
                fixed,
                filled,
                strategy_fixes_stop,
                general_pct,
            )
            .or_else(|| {
                stop_loss_line_price(
                    entry,
                    o.is_short,
                    o.stops.stop_loss_fixed(),
                    o.stops.stop_loss_level(),
                    crate::feed::order_entry_filled(o),
                )
            })
        })
        .flatten();
    let trailing = stop(
        o.stops.trailing_enabled(),
        o.stops.trailing_fixed(),
        o.stops.trailing_level(),
    );
    let take_profit = o
        .stops
        .take_profit_enabled()
        .then(|| fin(o.stops.take_profit()))
        .flatten();
    let vstop = o.vstop_on.then(|| fin(o.vstop_level)).flatten();
    let pending_cond = o.pending_buy_cond_price.and_then(fin);
    let liq = handle.as_ref().and_then(|h| {
        let bp = h.balance_position();
        let v = if o.is_short {
            bp.short_liq_price
        } else {
            bp.long_liq_price
        };
        fin(v).or_else(|| fin(bp.liq_price))
    });
    let pending = o.pending_buy_cond_price.is_some();
    // `filled`, which means a position is held and gates the sell line, stops, TP, liquidation,
    // and PnL, equals `in_position` — one reading of `order_holds_position`, shared with the packet
    // assembly so that "the core owns this order's stops" cannot mean one thing on screen and
    // another inside a command. Without it, a sale from an already-held asset (no buy leg at all)
    // showed neither lines nor PnL even though Moonbot displayed both.
    let filled = in_position;
    let create_time_ms = moon_time_to_unix_millis_f64(o.buy_order.create_time());
    // Line starts that only the WIRE knows. The retained line store can otherwise date a line no
    // earlier than the first snapshot this process received, which is the terminal's launch for
    // every position that predates it. Both legs carry their own times in the canonical PLACEMENT
    // sections, so they arrive with the very first snapshot after a restart.
    //
    // These are absolute UTC milliseconds off the wire (`i64` into `MoonTime::from_unix_millis`),
    // but that does NOT mean they need no correction: they are read off the CORE's own clock, and a
    // core running ahead of or behind true UTC ships them raw. moonproto's own `ServerTimeDelta`
    // correction cannot reach this path at all — its accessor is `#[cfg(test)] pub(crate)` — so
    // `session::clock_skew::CoreClockSkew` estimates the same skew from these very fields
    // (creation and close on both legs) and corrects them once they
    // reach `CoreData::apply`, before the retained line store or the chart ever sees them raw.
    let sell_create_time_ms = moon_time_to_unix_millis_f64(o.sell_order.create_time());
    let entry_fill_time_ms = moon_time_to_unix_millis_f64(o.buy_order.close_time());
    let exit_close_time_ms = moon_time_to_unix_millis_f64(o.sell_order.close_time());
    // EFFECTIVE stop flags: the order's own flag from the wire, plus — only while the order has no
    // position — the stop its strategy is going to give it.
    //
    // `stops` carries the core's own state for this order: moonproto applies section OSEC_STOPS
    // straight into it, and that section sits in `ORDER_RECONCILE_MASK`, so the library keeps it
    // repaired against the core's catalog rather than leaving it at whatever last arrived.
    //
    // The position is what divides the two readings. Moonbot materializes a stop INTO the order
    // when the entry fills — the core logs `StopLoss applied (buyPrice … => …)` from
    // `BOrderWorker.CheckBuyOrder`, taking the level from the strategy or, failing that, from the
    // general settings (`StopLoss taken from general settings`). Before that the order holds no stop
    // and the strategy's flag is the honest answer; after it, the order's own flag is, and switching
    // a stop off is a state of the ORDER which the core keeps and reports. Inheriting past the fill
    // is what redrew a hand-disabled SL as ON one frame after the strategy snapshot arrived, and
    // again on every restart. The same rule gates the outgoing StopSettings in `feed::trade`, so a
    // row and a packet cannot disagree about who owns this order's stops.
    //
    // An explicit terminal click still wins over an INHERITED stop: the wire cannot spell "the
    // trader declined the stop his strategy is about to give this order", so without the override
    // switching a working order's stop off would redraw as ON on the very next frame. The override
    // expires as soon as the wire disagrees, so a stop the core arms anyway comes back on its own.
    let stop_eff = |kind, wire: bool, strat_on: bool| -> bool {
        stop_overrides
            .get(&o.uid)
            .and_then(|flags| flags[crate::feed::trade::stop_kind_tag(kind) as usize])
            .filter(|on| *on == wire)
            .unwrap_or(
                wire || crate::feed::stop_inherited_from_strategy(
                    crate::feed::order_entry_filled(o),
                    strat_on,
                ),
            )
    };
    // A function of the snapshot and the strategy id alone, so one answer serves every order of the
    // batch that carries this id.
    let (sl_strat, ts_strat, vstop_strat) = *strat_flags
        .entry(o.strat_id)
        .or_insert_with(|| strategy_stop_flags(snap, o.strat_id));
    // The coin token, from the CATALOG. It is not a display convenience: it is what the coin
    // context menu writes into the core's and the strategy's blacklists, and the core matches
    // those against this very field. `market_currency_canonic`/`market_currency` also carry the
    // core's own foldings — `1000BONKPERP` is reported as `1kBONKPERP`, `AAVEUSD_PERP` as
    // `AAVE_RP` — which no rule applied to the market name can reconstruct. `feed::assets` reads
    // the same pair of fields for the same reason.
    //
    // The name-based rules answer only when the catalog does not hold this market: a market
    // delisted while an order is still open. There the exchange's rules apply to the EXCHANGE's
    // spelling, so to the raw `market_name` — except for a Hyperliquid spot index, whose raw name
    // (`@206`) carries no coin at all while the classic display spelling (`UENAUSDT`) does. With
    // no catalog entry there is no classic spelling either, so an index falls back to itself:
    // nothing outside the catalog can say which coin `@206` is.
    let (coin, quote) = match catalog {
        Some((_, coin, quote)) if !coin.is_empty() => {
            // A COIN-M contract reports no base currency, so its quote comes from the name
            // (`BTCUSD_PERP` → `USD`); otherwise the order dialog would show a bare coin.
            let quote = if quote.is_empty() {
                crate::symbol::parse::split_market(&o.market_name, exchange_of(snap))
                    .quote
                    .to_ascii_uppercase()
            } else {
                quote
            };
            (coin, quote)
        }
        _ => {
            let parts = crate::symbol::parse::split_market(&o.market_name, exchange_of(snap));
            let coin = if parts.is_index() {
                crate::symbol::coin_of_market(&market_display).to_string()
            } else {
                parts.base.to_string()
            };
            (coin, parts.quote.to_ascii_uppercase())
        }
    };
    OrderRow {
        // The data KEY is the raw name used by the core; display uses the resolved mb_classic name.
        market: o.market_name.clone(),
        market_display,
        coin,
        quote,
        is_short: o.is_short,
        size,
        remaining_size,
        sl_on: stop_eff(
            crate::feed::OrderStopKind::StopLoss,
            o.stops.stop_loss_enabled(),
            sl_strat,
        ),
        ts_on: stop_eff(
            crate::feed::OrderStopKind::Trailing,
            o.stops.trailing_enabled(),
            ts_strat,
        ),
        vstop_on: stop_eff(crate::feed::OrderStopKind::VStop, o.vstop_on, vstop_strat),
        sl_fixed: o.stops.stop_loss_fixed(),
        ts_fixed: o.stops.trailing_fixed(),
        vstop_fixed: o.vstop_fixed,
        vstop_level: o.vstop_level,
        vstop_vol: o.vstop_vol,
        buy_price: entry,
        // As with entry, the live price of a WORKING sell order is `sell_order.actual_price`;
        // server-side take-profit moves do not update `o.sell_price` until status changes.
        sell_price: if o.sell_order.actual_price.is_finite() && o.sell_order.actual_price > 0.0 {
            o.sell_order.actual_price
        } else {
            o.sell_price
        },
        create_time_ms,
        sell_create_time_ms,
        entry_fill_time_ms,
        exit_close_time_ms,
        price: last,
        fill_pct,
        strat,
        strat_name,
        strat_id: o.strat_id,
        status: o.status.name().to_string(),
        uid: o.uid,
        target: o.into(),
        emulator: o.emulator_mode,
        job_is_done: o.job_is_done,
        pending,
        filled,
        stop_loss,
        trailing,
        take_profit,
        vstop,
        pending_cond,
        liq,
        panic_sell: o.panic_sell,
        immune_for_clicks: o.immune_for_clicks,
        is_moon_shot: o.is_moon_shot,
        corridor_price_down: o.corridor_price_down,
        corridor_price_up: o.corridor_price_up,
        buy_trace: o.buy_trace_line.as_ref().and_then(order_trace),
        sell_trace: o.sell_trace_line.as_ref().and_then(order_trace),
    }
}

/// The classic spelling of an indexed market, or its raw name when the catalog holds no usable one.
fn classic_or_raw(classic: Option<String>, raw: &str) -> String {
    classic
        .filter(|s| !s.is_empty() && !s.starts_with('@'))
        .unwrap_or_else(|| raw.to_string())
}

/// The name an order's market is shown under, by the rule [`OrderRow::market_display`] follows, for
/// a message about an order that is not being converted into a row.
pub(in crate::feed) fn order_market_display(
    snap: &moonproto::MoonStateSnapshot,
    market: &str,
) -> String {
    if !market.starts_with('@') {
        return market.to_string();
    }
    let handle = snap.markets().get(market);
    classic_or_raw(
        handle.map(|h| h.with(|m| m.market_name_mb_classic.clone())),
        market,
    )
}

/// The naming family of the core this snapshot belongs to.
///
/// `BaseCheck` reports the exchange ordinal; before it arrives the snapshot has none and the
/// parser recognizes the name's shape instead, which lands on the same coin for every market
/// these cores actually list.
fn exchange_of(snap: &moonproto::MoonStateSnapshot) -> crate::symbol::Exchange {
    snap.server_info()
        .exchange_code
        .map(|code| crate::symbol::Exchange::from_code(code.stable_id()))
        .unwrap_or_default()
}

/// Reports one order batch to the order channel, and only when it changed.
///
/// Answers the question static reading cannot: an order the core says it published either reaches
/// `snapshot().orders()` or it does not, and the moonproto client drops exactly one class silently —
/// one whose MARKET it has not seen yet stays parked with no log line. So this prints both sides:
/// which followed markets the catalog holds, and which orders on them actually arrived. A followed
/// market present with zero orders on it is the parked case; orders present here while the panels
/// show none puts the loss in our own UI.
///
/// Gated by a per-core signature so an idle terminal writes nothing at the table's 4 Hz.
fn diag_order_batch(server_id: u64, snap: &moonproto::MoonStateSnapshot, rows: &[OrderRow]) {
    if !crate::order_diag::enabled() {
        return;
    }
    let core = crate::feed::core_label(server_id).to_string();
    let markets: Vec<String> = snap
        .markets()
        .iter()
        .map(|h| h.name().to_string())
        .filter(|n| crate::order_diag::follows(&core, n))
        .collect();
    if markets.is_empty() && !crate::order_diag::follows(&core, "") {
        return;
    }
    let matched: Vec<&OrderRow> = rows
        .iter()
        .filter(|r| crate::order_diag::follows(&core, &r.market))
        .collect();
    let mut sig = std::collections::hash_map::DefaultHasher::new();
    {
        use std::hash::Hash;
        rows.len().hash(&mut sig);
        markets.hash(&mut sig);
        for r in &matched {
            (
                r.uid,
                &r.status,
                r.pending,
                r.pending_cond.map(f64::to_bits),
            )
                .hash(&mut sig);
        }
    }
    let sig = {
        use std::hash::Hasher;
        sig.finish()
    };
    static LAST: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<u64, u64>>> =
        std::sync::OnceLock::new();
    let mut last = LAST.get_or_init(Default::default).lock().unwrap();
    if last.insert(server_id, sig) == Some(sig) {
        return;
    }
    drop(last);
    crate::order_diag::line(&format!(
        "core {} orders={} followed_markets={:?} matched_orders={}",
        crate::feed::core_label(server_id),
        rows.len(),
        markets,
        matched.len()
    ));
    for r in matched {
        // The three leg times decide where the chart STARTS each line. A zero here is the whole
        // reason an exit or a stop would date itself to the terminal's launch instead of to the
        // trade, so print them beside the state that produced them.
        crate::order_diag::line(&format!(
            "core {} uid={} market={} status={} pending={} cond={:?} buy={} filled={} short={} \
             size={} remaining={} t_create={} t_sell_create={} t_entry_fill={}",
            crate::feed::core_label(server_id),
            r.uid,
            r.market,
            r.status,
            r.pending,
            r.pending_cond,
            r.buy_price,
            r.filled,
            r.is_short,
            // The size the order came back with, beside the one that was sent: on a coin-margined
            // market these two are in different units (contracts out, coins back through
            // `convert_contract_qty`), and comparing them is the only way to establish from
            // outside what the core did with the number.
            r.size,
            r.remaining_size,
            r.create_time_ms,
            r.sell_create_time_ms,
            r.entry_fill_time_ms
        ));
        diag_order_prices(server_id, snap, r);
    }
}

/// Reports the candidate entry prices of one order, with the stop distance each of them implies.
///
/// "Why does the chart label say -5.80% where Moonbot says -6.0%?" is a question about the BASE the
/// percentage is measured from, and the wire offers four of them: the market's average position
/// price (shared by every order on that coin), the order's `buy_price` and its leg's `actual_price`
/// (both carrying the core's break-even markup after a fill), and the leg's own `mean_price`. The
/// terminal currently draws from the first; Moonbot's own log measures from the order's `buyPrice`
/// (`StopLoss applied (buyPrice 1684.90 stop -3.50% => 1625.93)`).
///
/// Printing all four beside the resulting percentages settles which one this build should use
/// instead of arguing from the field names. Written for the 2026-08-11 stop-label mismatch.
///
/// Args:
///     server_id: Core the order belongs to, for the log prefix.
///     snap: Live snapshot holding the raw order and its market.
///     row: Projected row whose `stop_loss`/`take_profit` prices are being explained.
fn diag_order_prices(server_id: u64, snap: &moonproto::MoonStateSnapshot, row: &OrderRow) {
    // Only orders that actually carry a protective level have a base to argue about, and skipping
    // the rest keeps a `channels.orders = "1"` run over twenty cores down to the lines worth reading.
    if row.stop_loss.is_none() && row.take_profit.is_none() {
        return;
    }
    let Some(o) = snap.orders().iter().find(|o| o.uid == row.uid) else {
        return;
    };
    let pos_price = snap
        .markets()
        .get(&o.market_name)
        .map(|h| h.snapshot().pos_price)
        .unwrap_or(0.0);
    let leg = &o.buy_order;
    let pct = |level: Option<f64>, base: f64| stop_distance_pct(level, base, row.is_short);
    crate::order_diag::line(&format!(
        "core {} uid={} strat={} wire_sl: on={} fixed={} level={} | prices pos={pos_price} buy={} \
         actual={} mean={} sell_mean={} fill={}% stop={:?} tp={:?} | stop%: pos={:?} buy={:?} \
         actual={:?} mean={:?}",
        crate::feed::core_label(server_id),
        row.uid,
        // The raw stop as the wire carries it, beside the line drawn from it: whether a resolved
        // stop arrives FIXED decides which of the field's two meanings applies.
        o.strat_id,
        o.stops.stop_loss_enabled(),
        o.stops.stop_loss_fixed(),
        o.stops.stop_loss_level(),
        o.buy_price,
        leg.actual_price,
        leg.mean_price,
        o.sell_order.mean_price,
        row.fill_pct,
        row.stop_loss,
        row.take_profit,
        pct(row.stop_loss, pos_price),
        pct(row.stop_loss, o.buy_price),
        pct(row.stop_loss, leg.actual_price),
        pct(row.stop_loss, leg.mean_price),
    ));
}

/// Signed distance from `base` to a stop level, in percent, with the order's side applied.
///
/// Mirrors the chart label's own `signed_pct` so the diagnostic prints the number the chart would
/// print if it measured from that base: a long's stop below entry reads negative, and a short's
/// stop above entry reads negative too.
///
/// Args:
///     level: Stop price, when the order has one.
///     base: Candidate entry price to measure from.
///     is_short: Whether the position is short, which flips the sign.
///
/// Returns:
///     Percentage distance, or `None` without a usable level or base.
pub(super) fn stop_distance_pct(level: Option<f64>, base: f64, is_short: bool) -> Option<f64> {
    let level = level?;
    if !base.is_finite() || base <= 0.0 {
        return None;
    }
    let raw = (level - base) / base * 100.0;
    Some(if is_short { -raw } else { raw })
}

/// Builds the complete retained snapshot only when a publication is due.
pub(in crate::feed::live) fn build_snapshot_rows(
    server_id: u64,
    snap: &moonproto::MoonStateSnapshot,
) -> Vec<OrderRow> {
    crate::feed::trade::reconcile_stop_orders(
        server_id,
        snap.orders()
            .iter()
            .map(|order| (order.uid, order.job_is_done)),
    );
    let mut strat_flags = HashMap::new();
    let stop_overrides = crate::feed::trade::stop_overrides_for(server_id);
    let mut order_rows = Vec::with_capacity(snap.orders().len());
    for o in snap.orders().iter() {
        order_rows.push(build_order_row(
            server_id,
            snap,
            o,
            &mut strat_flags,
            &stop_overrides,
        ));
    }
    diag_order_batch(server_id, snap, &order_rows);
    order_rows
}

/// Projects this turn's captured orders before their terminal states leave the snapshot.
pub(in crate::feed::live) fn build_captured_rows(
    server_id: u64,
    snap: &moonproto::MoonStateSnapshot,
    events: &[Event],
) -> Vec<OrderRow> {
    let mut strat_flags = HashMap::new();
    let stop_overrides = crate::feed::trade::stop_overrides_for(server_id);
    let mut captured = Vec::new();
    for ev in events {
        let Event::Order(order_event) = ev else {
            continue;
        };
        let Some(order) = order_event.order() else {
            continue;
        };
        captured.push(build_order_row(
            server_id,
            snap,
            order,
            &mut strat_flags,
            &stop_overrides,
        ));
    }
    captured
}

/// The final states among this turn's removals. Only the removal follows a state the client proved
/// complete, so an earlier terminal update is not taken for one.
pub(in crate::feed::live) fn order_finals(
    events: &[Event],
    seen_ms: i64,
) -> impl Iterator<Item = OrderFinal> + '_ {
    events.iter().filter_map(move |event| match event {
        Event::Order(moonproto::state::OrderEvent::Removed(order)) => {
            OrderFinal::of(order, seen_ms)
        }
        _ => None,
    })
}

/// Replaces the first matching snapshot row or appends an absent captured UID.
pub(in crate::feed::live) fn overlay_captured_rows(
    rows: &mut Vec<OrderRow>,
    captured: impl IntoIterator<Item = OrderRow>,
) {
    let mut indices = HashMap::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        // Match the first duplicate snapshot row, as the linear search did.
        indices.entry(row.uid).or_insert(i);
    }
    for row in captured {
        if let Some(&i) = indices.get(&row.uid) {
            rows[i] = row;
        } else {
            let uid = row.uid;
            rows.push(row);
            indices.insert(uid, rows.len() - 1);
        }
    }
}
