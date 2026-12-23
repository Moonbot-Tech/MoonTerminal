//! What an order placement preview says about the order's size: the request and the market's
//! advertised limits, and the increase an emulated core applies to a small order.
//!
//! The two live apart on purpose. The first is made of facts that hold until the order is applied,
//! and the feed compares them again at that moment. The second follows the market's price, so it
//! is shown to the client and never compared.

use anyhow::{Context, Result};
use moonproto::{ExchangeCode, MoonClient, StrategyKind};
use serde_json::{Map, Value, json};

use super::Action;
use crate::util::fmt::fixed_trimmed;

/// The preview field that tells a client the core will, or may, place more than was asked for.
const AMOUNT_WARNING: &str = "amount_warning";

/// An emulated order is never smaller than this many minimum lots. Real trading has no such rule.
const EMULATOR_MIN_LOTS: f64 = 1.5;

/// Share of balance times leverage a raised futures order is trusted to get. A core keeps a small
/// reserve back, and an order past it can be cut again, so its size is not promised.
const BALANCE_SHARE: f64 = 0.94;

/// Decimals of a stated quantity or amount, the finest step the venues use. Enough to drop the
/// float tail of `129 x 0.058`.
const SHOWN_DECIMALS: usize = 8;

/// The market and account figures that move between a preview and its apply.
struct Live {
    /// Smallest order in the quote currency, `0` until the first price. Wrong on an inverse
    /// market, where it multiplies a contract count by a coin price.
    min_lot_size: f64,
    last_price: f64,
    /// Available balance times the market's leverage, in the balance currency.
    buying_power: f64,
}

/// Put `amount_warning` ahead of an order placement preview when the core's emulator will, or may,
/// place more than the preview's own amount; return any other preview as it came.
///
/// Args:
///     client: The core the preview was taken from.
///     action: The previewed action.
///     preview: The facts [`super::preview`] returned.
pub(super) fn with_amount_warning(
    client: &MoonClient,
    action: &Action,
    preview: Value,
) -> Result<Value> {
    let Action::OrderPlace { market, price, .. } = action else {
        return Ok(preview);
    };
    let snapshot = client.snapshot().context("snapshot unavailable")?;
    let exchange = snapshot
        .server_info()
        .exchange_code
        .context("exchange unavailable")?;
    let handle = snapshot
        .markets()
        .get(market)
        .context("market not found; preview again")?;
    let balance = snapshot.balances().global().btc_balance_total;
    let live = handle.with(|market| Live {
        min_lot_size: market.price.min_lot_size,
        last_price: market.price.p_last,
        buying_power: balance * f64::from(market.leverage_x.max(1)),
    });
    Ok(match emulator_raise(exchange, *price, &preview, &live) {
        Some(warning) => prepend(warning, preview),
        None => preview,
    })
}

/// Take the warning off a retained preview, leaving the facts the feed compares at apply time.
pub(super) fn drop_amount_warning(expected: &mut Value) {
    if let Some(facts) = expected.as_object_mut() {
        facts.remove(AMOUNT_WARNING);
    }
}

/// The preview with the warning ahead of the figures it corrects. A build whose JSON maps sort
/// their keys shows it second, after `action`.
fn prepend(warning: Value, preview: Value) -> Value {
    let mut out = Map::new();
    out.insert(AMOUNT_WARNING.into(), warning);
    if let Value::Object(facts) = preview {
        out.extend(facts);
    }
    Value::Object(out)
}

/// The increase the core's emulator will apply to this order, worded for the client.
///
/// Args:
///     exchange: The core's venue.
///     price: The requested price.
///     preview: The preview's facts: emulation, amount, currency, limits and strategy.
///     live: The market and account figures now.
///
/// Returns:
///     `None` for a real order and for one the emulator does not enlarge. `will_be_raised` states
///     the size to expect, with a quantity where the core's rounding is certain. `can_be_raised`
///     states none: the minimum lot is unknown, or rounding or the balance can undo the increase.
fn emulator_raise(
    exchange: ExchangeCode,
    price: f64,
    preview: &Value,
    live: &Live,
) -> Option<Value> {
    if preview["core_emulator"] != true && preview["strategy_emulator"] != true {
        return None;
    }
    let amount = preview["initial_order_balance_amount"].as_f64()?;
    let limits = &preview["market_limits"];
    let minimum = emulator_minimum(exchange, limits, live);
    if minimum.is_some_and(|minimum| amount >= minimum) {
        return None;
    }
    // Any other kind chooses its own entry price, and the quantity with it. An inverse order is one
    // contract at either price.
    let strategy = &preview["strategy"];
    let at_requested_price =
        strategy.is_null() || strategy["kind"] == StrategyKind::MANUAL.ordinal();
    let rounded = minimum.and_then(|minimum| match exchange {
        ExchangeCode::FBinance if at_requested_price => {
            binance_futures_order(minimum, price, limits, live)
        }
        ExchangeCode::QBinance => inverse_order(minimum, price, limits),
        _ => None,
    });
    if rounded.is_some_and(|(_, placed)| placed <= amount) {
        return None;
    }
    // Without the exact order, an increase is certain only when it outlasts the loss of a whole
    // quantity step to rounding and the balance covers it. An inverse core holds its balance per
    // coin, which is not read here.
    let step = limits["quantity_step"].as_f64().filter(|step| *step > 0.0);
    let raised = minimum.filter(|minimum| {
        exchange != ExchangeCode::QBinance
            && step.is_some_and(|step| minimum - step * price > amount)
            && *minimum <= live.buying_power * BALANCE_SHARE
    });

    let currency = preview["balance_currency"].as_str().unwrap_or_default();
    let shown = |value: f64| fixed_trimmed(value, SHOWN_DECIMALS);
    let asked = if preview["size_source"] == "strategy.OrderSize" {
        "The strategy's OrderSize asks for"
    } else {
        "Requested"
    };
    let rounding = match step {
        _ if exchange == ExchangeCode::QBinance => "rounded down to whole contracts".to_string(),
        Some(step) => format!(
            "rounded to steps of {} worth {} {currency} each",
            shown(step),
            shown(step * price)
        ),
        None => "rounded".to_string(),
    };
    let unit = if exchange == ExchangeCode::QBinance {
        "contracts"
    } else {
        "base-asset units"
    };
    let expected = match (rounded, raised, minimum) {
        (Some((quantity, placed)), _, _) => format!(
            "expected {} {unit} for {} {currency}",
            shown(quantity),
            shown(placed)
        ),
        (None, Some(raised), _) => format!(
            "expected about {} {currency} before the quantity is {rounding}",
            shown(raised)
        ),
        (None, None, Some(minimum)) => format!(
            "but the order can be larger: it is raised to {} {currency}, then limited by the available balance and {rounding}",
            shown(minimum)
        ),
        (None, None, None) => {
            "but a small order is raised; this market's minimum lot is not known here, so neither is the raised amount"
                .into()
        }
    };
    let further = if strategy.is_null() {
        ""
    } else {
        " Every further order of the strategy is raised on its own."
    };
    let number = |value: Option<f64>| value.and_then(|value| shown(value).parse::<f64>().ok());
    Some(json!({
        "status":if rounded.is_some() || raised.is_some() { "will_be_raised" } else { "can_be_raised" },
        "message":format!(
            "{asked} {} {currency}, {expected}. This order is emulated, and the core's emulator raises an order below {EMULATOR_MIN_LOTS} minimum lots to {EMULATOR_MIN_LOTS} minimum lots before rounding the quantity. Real trading has no such multiplier. Tell the user this before applying.{further} The figures follow the market price and can change before the order is placed.",
            shown(amount)
        ),
        "requested_balance_amount":amount,
        "expected_quantity":number(rounded.map(|(quantity, _)| quantity)),
        "expected_balance_amount":number(rounded.map(|(_, placed)| placed).or(raised)),
        "expected_before_rounding":rounded.is_none() && raised.is_some(),
        "emulator_minimum_balance_amount":number(minimum),
        "balance_currency":currency,
        "quantity_unit":preview["quantity_unit"],
    }))
}

/// The smallest balance amount the emulator places on this market, `None` when it is not known.
///
/// Hyperliquid's own minimum is absent from the market row, whose lot value then understates it.
/// An inverse lot is one contract, worth its size divided by the coin's price.
fn emulator_minimum(exchange: ExchangeCode, limits: &Value, live: &Live) -> Option<f64> {
    let lot = match exchange {
        ExchangeCode::Hyper | ExchangeCode::FHyper => return None,
        ExchangeCode::QBinance => limits["contract_size"].as_f64()? / live.last_price,
        _ => live.min_lot_size,
    };
    (lot.is_finite() && lot > 0.0).then_some(lot * EMULATOR_MIN_LOTS)
}

/// The order a Binance USDⓈ-M core places for the emulator's minimum.
///
/// The price goes to its tick and the quantity to the nearest step, both counted from the
/// market's minimums. The minimum notional needs no top-up: the amount is one and a half minimum
/// lots, and one rounding cannot take a third of it off.
///
/// Args:
///     amount: The emulator's minimum in the balance currency.
///     price: The requested price.
///     limits: The market's advertised limits.
///     live: The market and account figures now.
///
/// Returns:
///     The quantity and its value. `None` when either could come out differently: the minimum is
///     the smallest quantity at a moving price rather than a fixed notional, the quantity lies
///     halfway between two steps, or the balance does not cover the order.
fn binance_futures_order(
    amount: f64,
    price: f64,
    limits: &Value,
    live: &Live,
) -> Option<(f64, f64)> {
    let limit = |name: &str| limits[name].as_f64().filter(|value| *value > 0.0);
    if limit("min_notional")? < live.min_lot_size {
        return None;
    }
    let step = limit("quantity_step")?;
    let min_quantity = limit("min_quantity").unwrap_or(0.0);
    let price = match limit("tick_size") {
        Some(tick) => {
            let from = limit("min_price").unwrap_or(0.0);
            ((price - from) / tick).round() * tick + from
        }
        None => price,
    };
    let steps = ((amount / price).max(min_quantity) - min_quantity) / step;
    if (steps.fract() - 0.5).abs() < 1e-6 {
        return None;
    }
    let quantity = steps.round() * step + min_quantity;
    let placed = quantity * price;
    (placed > 0.0 && placed.max(amount) <= live.buying_power * BALANCE_SHARE)
        .then_some((quantity, placed))
}

/// The order an inverse core places for the emulator's minimum: one and a half contracts cut to
/// the smallest order, which no balance reduces further.
///
/// Returns:
///     The contracts and their value in the settlement coin. `None` when the requested price is
///     far enough above the market for a further contract, which the balance can then take away.
fn inverse_order(amount: f64, price: f64, limits: &Value) -> Option<(f64, f64)> {
    let contract_size = limits["contract_size"].as_f64()?;
    let contracts = limits["min_quantity"].as_f64().filter(|v| *v > 0.0)?;
    let step = limits["quantity_step"].as_f64().filter(|v| *v > 0.0)?;
    (amount * price / contract_size < contracts + step)
        .then_some((contracts, contracts * contract_size / price))
}

/// Order sizing in the preview is arithmetic over the request and advertised market metadata.
/// The SDK supplies no guarded native-effective size or executable upper bound. Only label a
/// catalogue minimum when its venue's filter denomination and the native quote are known.
pub(super) fn catalogue(
    exchange: ExchangeCode,
    currency: &str,
    requested: f64,
    initial: f64,
    unrounded_quantity: f64,
    limits: &Value,
    quote_currency: &str,
) -> Value {
    let hl = matches!(exchange, ExchangeCode::Hyper | ExchangeCode::FHyper);
    let min_notional = limits["min_notional"].as_f64().filter(|v| *v > 0.0);
    // The verified Binance USDⓈ-M filter is a quote amount. Other venues' native floors
    // and inverse settlement are separate, and the SDK carries no filter-specific unit.
    let notional_currency = (exchange == ExchangeCode::FBinance
        && min_notional.is_some()
        && !quote_currency.trim().is_empty())
    .then_some(quote_currency);
    let min_qty = limits["min_quantity"].as_f64().filter(|v| *v > 0.0);
    let qty_step = limits["quantity_step"].as_f64().filter(|v| *v > 0.0);
    json!({"requested_balance_amount":requested,"balance_currency":currency,
        "initial_balance_amount_estimate":initial,"unrounded_quantity_estimate":unrounded_quantity,
        "catalogue_constraints":{"source":"SDK native market row","minimum_quantity":min_qty,
            "quantity_step":qty_step,"minimum_notional":min_notional,"notional_currency":notional_currency,
            "unrounded_below_minimum_quantity":min_qty.map(|min| unrounded_quantity < min)},
        "effective_rounded_quantity":null,"effective_balance_amount":null,"native_execution_floor":null,
        "executable_upper_bound":null,"native_floor_coverage":if hl {
            "Hyperliquid native minimum and emulator size can exceed a zero or missing catalogue minimum. This SDK does not supply the effective size; treat the request as unbounded by this preview."
        } else { "Catalogue constraints and request arithmetic do not specify the final native rounding and size." }})
}

#[cfg(test)]
mod tests;
