//! Only project complete, recognized order acknowledgements from already cleaned text.
use serde::{Deserialize, de::IgnoredAny};
use serde_json::Value;
use std::collections::BTreeMap;

/// A protocol error or a second result field disqualifies the whole envelope.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WebSocket<'a> {
    id: Option<Value>,
    status: u16,
    #[serde(borrow)]
    result: Outcome<'a>,
    #[serde(rename = "rateLimits")]
    _limits: Option<IgnoredAny>,
}

/// A replacement succeeded only when the exchange acknowledges both legs.
#[derive(Deserialize)]
#[serde(untagged)]
enum Outcome<'a> {
    Single(#[serde(borrow)] Order<'a>),
    Replaced(#[serde(borrow)] Box<Replacement<'a>>),
}

/// Keep both sets of order identifiers, prices and states.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Replacement<'a> {
    cancel_result: &'a str,
    new_order_result: &'a str,
    #[serde(borrow)]
    cancel_response: Order<'a>,
    #[serde(borrow)]
    new_order_response: Order<'a>,
}

/// Require both success indicators. A transport success alone says nothing about the order.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Api<'a> {
    code: &'a str,
    msg: &'a str,
    #[serde(borrow)]
    data: Order<'a>,
    #[serde(rename = "requestTime")]
    _time: Option<u64>,
}

/// Keep identifiers and exact quoted prices. Unknown fields can carry partial failures.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Order<'a> {
    order_id: Value,
    #[serde(alias = "clientOid", alias = "orderLinkId")]
    client_order_id: Option<&'a str>,
    price: Option<Value>,
    #[serde(alias = "state")]
    status: Option<&'a str>,
    #[serde(flatten)]
    other: BTreeMap<&'a str, IgnoredAny>,
}

/// Exchange ids can be wire integers or strings of digits.
fn number(value: &Value) -> Option<String> {
    match value {
        Value::Number(n) if n.is_u64() => Some(n.to_string()),
        Value::String(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
            Some(s.clone())
        }
        _ => None,
    }
}

/// Keep unfamiliar states, non-order payloads and anything outside the JSON intact.
pub(super) fn success(message: &str) -> Option<String> {
    let (mut line, outcome) = if let Some(reply) = message.strip_prefix("WS_API ") {
        let (id, body) = reply.split_once(" => ")?;
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return None;
        }
        let ws: WebSocket = serde_json::from_str(body).ok()?;
        if ws.status != 200
            || ws
                .id
                .as_ref()
                .is_some_and(|v| v.as_str() != Some(id) && number(v).as_deref() != Some(id))
        {
            return None;
        }
        (format!("WS_API {id} => 200"), ws.result)
    } else {
        let api: Api = serde_json::from_str(message.strip_prefix("==> ")?).ok()?;
        if api.code != "00000" || api.msg != "success" {
            return None;
        }
        ("==> 00000".into(), Outcome::Single(api.data))
    };
    match outcome {
        Outcome::Single(order) => append(&mut line, order)?,
        Outcome::Replaced(pair) => {
            if pair.cancel_result != "SUCCESS" || pair.new_order_result != "SUCCESS" {
                return None;
            }
            line.push_str(" cancel");
            append(&mut line, pair.cancel_response)?;
            line.push_str(" new");
            append(&mut line, pair.new_order_response)?;
        }
    }
    Some(line)
}

/// Unknown fields may describe a partial failure. Only omit recognized order metadata.
fn append(line: &mut String, order: Order<'_>) -> Option<()> {
    if !order.other.keys().all(|key| {
        matches!(
            *key,
            "symbol"
                | "side"
                | "type"
                | "orderType"
                | "orderListId"
                | "timeInForce"
                | "transactTime"
                | "updateTime"
                | "workingTime"
                | "origQty"
                | "executedQty"
                | "origQuoteOrderQty"
                | "cummulativeQuoteQty"
                | "selfTradePreventionMode"
                | "size"
                | "force"
                | "cTime"
                | "uTime"
                | "avgPrice"
                | "cumQty"
                | "cumQuote"
                | "reduceOnly"
                | "closePosition"
                | "positionSide"
                | "stopPrice"
                | "workingType"
                | "priceProtect"
                | "origType"
                | "priceMatch"
                | "goodTillDate"
                | "fills"
        )
    }) {
        return None;
    }
    line.push_str(" orderId=");
    line.push_str(&number(&order.order_id)?);
    if let Some(price) = order.price {
        let price = match price {
            Value::String(s) if s.parse::<f64>().is_ok_and(f64::is_finite) => s,
            Value::Number(n) => n.to_string(),
            _ => return None,
        };
        line.push_str(" price=");
        line.push_str(&price);
    }
    if let Some(state) = order.status {
        if !matches!(
            state,
            "NEW"
                | "FILLED"
                | "PARTIALLY_FILLED"
                | "CANCELED"
                | "live"
                | "filled"
                | "partially_filled"
                | "cancelled"
        ) {
            return None;
        }
        line.push(' ');
        line.push_str(state);
    }
    if let Some(alias) = order.client_order_id {
        if !alias.starts_with("<ордер ") || !alias.ends_with('>') {
            return None;
        }
        line.push(' ');
        line.push_str(alias);
    }
    Some(())
}
