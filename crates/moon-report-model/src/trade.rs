//! Closed-trade facts shared by Automation filters and statistics.

use serde::Deserialize;

/// Why a trade closed, folded from the core's free text.
///
/// Checked on a year of a real replica (221 728 rows): eight classes cover every text, and a new
/// text from a newer core lands in `Other`, where its row count shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    AutoPriceDown,
    Stoploss,
    SellPrice,
    TrailingStop,
    Manual,
    Funding,
    Liquidation,
    Other,
}

impl Reason {
    /// The class of one stored `sellreason`.
    pub fn classify(text: &str) -> Self {
        let text = text.trim();
        if text.eq_ignore_ascii_case("Auto Price Down") {
            Reason::AutoPriceDown
        } else if text.starts_with("StopLoss") {
            Reason::Stoploss
        } else if text.eq_ignore_ascii_case("Sell Price") {
            Reason::SellPrice
        } else if text.starts_with("TrailingStop") {
            Reason::TrailingStop
        } else if ["Manual PanicSell", "Manual Sell", "Global PanicSell"]
            .iter()
            .any(|manual| text.eq_ignore_ascii_case(manual))
        {
            Reason::Manual
        } else if text.eq_ignore_ascii_case("Funding") {
            Reason::Funding
        } else if text.eq_ignore_ascii_case("LIQUIDATION") {
            Reason::Liquidation
        } else {
            Reason::Other
        }
    }

    /// The class as the answers name it.
    pub fn name(self) -> &'static str {
        match self {
            Reason::AutoPriceDown => "auto_price_down",
            Reason::Stoploss => "stoploss",
            Reason::SellPrice => "sell_price",
            Reason::TrailingStop => "trailing_stop",
            Reason::Manual => "manual",
            Reason::Funding => "funding",
            Reason::Liquidation => "liquidation",
            Reason::Other => "other",
        }
    }
}

/// Data required to filter and aggregate a closed trade.
pub trait ClosedTrade {
    /// Effective strategy id.
    fn sid(&self) -> u64;
    /// Raw market symbol.
    fn coin(&self) -> &str;
    /// Contract-independent matching key.
    fn coin_key(&self) -> &str;
    /// Whether the trade opened a short position.
    fn short(&self) -> bool;
    /// Reported leverage.
    fn lev(&self) -> f64;
    /// Entry time in UTC milliseconds, when known.
    fn open_ms(&self) -> Option<i64>;
    /// Close time in UTC milliseconds.
    fn close_ms(&self) -> i64;
    /// Recorded holding time in whole seconds, when known.
    fn hold_sec(&self) -> Option<i64>;
    /// Effective native quote ticker.
    fn currency(&self) -> Option<&'static str>;
    /// Settled profit in the native quote.
    fn profit_native(&self) -> Option<f64>;
    /// USDT-valued profit when available.
    fn profit_usdt(&self) -> Option<f64>;
    /// Reported percentage return.
    fn profit_pct(&self) -> Option<f64>;
    /// Valued entry notional when available.
    fn volume_usdt(&self) -> Option<f64>;
    /// Normalized reason the trade closed.
    fn reason(&self) -> Reason;
    /// Current strategy name or its fallback.
    fn name(&self) -> &str;
    /// Historical strategy name recorded with the trade.
    fn name_at_trade(&self) -> Option<&str>;
    /// Raw sell reason, if projected.
    fn sell_reason(&self) -> Option<&str>;
    /// Raw strategy channel, if projected.
    fn channel_name(&self) -> Option<&str>;
    /// Raw comment, if projected.
    fn comment(&self) -> Option<&str>;
    /// Optional entry-condition values in projection order.
    fn entry(&self) -> &[Option<f64>];

    /// Recorded interval between entry completion and close. A funding stamp describes creation.
    fn hold_ms(&self) -> Option<i64> {
        (self.reason() != Reason::Funding)
            .then(|| self.close_ms().checked_sub(self.open_ms()?))
            .flatten()
            .filter(|ms| *ms >= 0)
    }
}

/// Owned closed-trade facts for callers that do not already carry a trade type.
#[derive(Clone, Debug)]
pub struct TradeFacts {
    /// Core id used to break close-time ties.
    pub core: u64,
    /// Recorder id used to break ties within a core.
    pub rec: i64,
    /// Effective strategy id.
    pub sid: u64,
    /// Raw market symbol.
    pub coin: String,
    /// Contract-independent matching key.
    pub coin_key: String,
    /// Whether the trade opened a short position.
    pub short: bool,
    /// Reported leverage.
    pub lev: f64,
    /// Entry time in UTC milliseconds, when known.
    pub open_ms: Option<i64>,
    /// Close time in UTC milliseconds.
    pub close_ms: i64,
    /// Recorded holding time in whole seconds, when known.
    pub hold_sec: Option<i64>,
    /// Effective native quote ticker.
    pub currency: Option<&'static str>,
    /// Settled profit in the native quote.
    pub profit_native: Option<f64>,
    /// USDT-valued profit when available.
    pub profit_usdt: Option<f64>,
    /// Reported percentage return.
    pub profit_pct: Option<f64>,
    /// Valued entry notional when available.
    pub volume_usdt: Option<f64>,
    /// Normalized reason the trade closed.
    pub reason: Reason,
    /// Current strategy name or its fallback.
    pub name: String,
    /// Historical strategy name recorded with the trade.
    pub name_at_trade: Option<String>,
    /// Raw sell reason, if projected.
    pub sell_reason: Option<String>,
    /// Raw strategy channel, if projected.
    pub channel_name: Option<String>,
    /// Raw comment, if projected.
    pub comment: Option<String>,
    /// Optional entry-condition values in projection order.
    pub entry: Vec<Option<f64>>,
}

impl ClosedTrade for TradeFacts {
    fn sid(&self) -> u64 {
        self.sid
    }

    fn coin(&self) -> &str {
        &self.coin
    }

    fn coin_key(&self) -> &str {
        &self.coin_key
    }

    fn short(&self) -> bool {
        self.short
    }

    fn lev(&self) -> f64 {
        self.lev
    }

    fn open_ms(&self) -> Option<i64> {
        self.open_ms
    }

    fn close_ms(&self) -> i64 {
        self.close_ms
    }

    fn hold_sec(&self) -> Option<i64> {
        self.hold_sec
    }

    fn currency(&self) -> Option<&'static str> {
        self.currency
    }

    fn profit_native(&self) -> Option<f64> {
        self.profit_native
    }

    fn profit_usdt(&self) -> Option<f64> {
        self.profit_usdt
    }

    fn profit_pct(&self) -> Option<f64> {
        self.profit_pct
    }

    fn volume_usdt(&self) -> Option<f64> {
        self.volume_usdt
    }

    fn reason(&self) -> Reason {
        self.reason
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn name_at_trade(&self) -> Option<&str> {
        self.name_at_trade.as_deref()
    }

    fn sell_reason(&self) -> Option<&str> {
        self.sell_reason.as_deref()
    }

    fn channel_name(&self) -> Option<&str> {
        self.channel_name.as_deref()
    }

    fn comment(&self) -> Option<&str> {
        self.comment.as_deref()
    }

    fn entry(&self) -> &[Option<f64>] {
        &self.entry
    }
}

#[cfg(test)]
impl TradeFacts {
    /// A valued long trade used by the pure filter and statistics tests.
    pub(crate) fn sample(core: u64, sid: u64, coin: &str, close_ms: i64, profit: f64) -> Self {
        Self {
            core,
            rec: close_ms,
            sid,
            coin: coin.to_owned(),
            coin_key: moon_tape_model::coin_key::coin_match_key(coin),
            short: false,
            lev: 1.0,
            open_ms: Some(close_ms - 30_000),
            close_ms,
            hold_sec: Some(30),
            currency: Some("USDT"),
            profit_native: Some(profit),
            profit_usdt: Some(profit),
            profit_pct: Some(profit),
            volume_usdt: Some(100.0),
            reason: Reason::SellPrice,
            name: format!("#{sid}"),
            name_at_trade: None,
            sell_reason: None,
            channel_name: None,
            comment: None,
            entry: Vec::new(),
        }
    }
}
