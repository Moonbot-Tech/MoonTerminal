//! THE market-naming module: one place that answers "what coin is this market, and how is it
//! spelled?", for every exchange.
//!
//! A core connects using a single quote currency (USDT/USDC/…) and the UI displays the coin
//! WITHOUT it: `ADAUSDT` → `ADA`. Each exchange spells that differently — `BTC_USDT` on Gate,
//! `BTC-USDT-SWAP` on OKX, `BTCUSD_PERP` on Binance COIN-M — so the rules are per exchange, in
//! [`parse`], dispatched by [`Exchange`]. Nothing outside this module may hand-roll a quote list
//! or a name split; two spellings of the rule is how one panel starts disagreeing with another
//! about which coin an order is on.
//!
//! The exchange is often known at the call site (a panel has the core, and the core has its
//! `ExchangeCode`); pass it through [`Exchange::from_code`] and use the `*_on` variants. Where it
//! is not — a log line, a report row read before any core connected — [`Exchange::Unknown`]
//! recognizes the shape instead.

pub mod coin_list;
mod exchange;
pub mod parse;

pub use exchange::Exchange;
pub use moon_tape_model::coin_key::{CoinMask, coin_match_key, strip_contract_suffix};

use parse::split_market;

/// Recognizes a known quote suffix in any market name, ASCII-case-insensitively.
/// `BTCUSDT` → `USDT`; returns the canonical uppercase quote, or an empty string if unrecognized.
pub fn resolve_quote(market: &str) -> String {
    resolve_quote_on(market, Exchange::Unknown)
}

/// [`resolve_quote`] for a market whose exchange is known.
pub fn resolve_quote_on(market: &str, ex: Exchange) -> String {
    split_market(market, ex).quote.to_ascii_uppercase()
}

/// Whether the currency is a USD stablecoin (its USD rate is approximately 1).
/// This list mirrors `feed::assets`.
pub fn is_usd_stable(currency: &str) -> bool {
    matches!(
        currency.to_ascii_uppercase().as_str(),
        "USDT" | "USDC" | "BUSD" | "USD" | "FDUSD" | "TUSD" | "DAI" | "USDP"
    )
}

/// The CANONICAL market coin for blacklists, matching, and ticker display: strips the DEX
/// prefix, then the quote suffix. `xyz:BIRD` → `BIRD`, `BIRDUSDC` → `BIRD`,
/// `ADAUSDT` → `ADA`, `BEAT-USDT-SWAP` → `BEAT`.
///
/// IMPORTANT: this is NOT a market key. Subscribing, opening, and data lookup require the full
/// market name (`xyz:BIRD`). Search may accept a base-coin query, but returns full market keys.
/// `coin_of_market` only answers "what is this coin called?"; the server compares blacklists
/// against this unprefixed `market_currency`.
///
/// It answers from the NAME alone. Where a core's market catalog is at hand, its `market_currency`
/// is the better answer and the only one that reproduces the core's own foldings
/// (`1000BONKPERP` → `1kBONKPERP`); see [`parse`].
pub fn coin_of_market(market: &str) -> &str {
    coin_of_market_on(market, Exchange::Unknown)
}

/// [`coin_of_market`] for a market whose exchange is known.
pub fn coin_of_market_on(market: &str, ex: Exchange) -> &str {
    split_market(market, ex).base
}

/// A strategy coin list (`"ANC, GALA"` / `"mith,tribe"`) as DISTINCT match keys.
///
/// The separator set and the key both live here so the terminal's coin table, its
/// counters and the per-strategy column cannot each decide for themselves what a list
/// contains — they already have to agree on the number they print.
pub fn parse_coin_list(text: &str) -> std::collections::HashSet<String> {
    split_coin_list(text).map(coin_match_key).collect()
}

/// The list's entries AS WRITTEN — same splitting as [`parse_coin_list`], without the fold.
///
/// Matching a coin needs the folded token; REPRODUCING the field needs the original text.
/// `BTC, BTC_0626, BTC_0925` are three entries that all match the coin `BTC`, so anything
/// that presents the folded form as the field's value silently drops two of them.
pub fn split_coin_list(text: &str) -> impl Iterator<Item = &str> {
    // Brackets and quotes count as separators too: the field is plain text in the strategy,
    // but a core that ever spells it as a JSON array would otherwise yield tokens like
    // `["BTC` that match no coin and inflate every count built on this.
    text.split([',', ';', ' ', '\n', '\r', '\t', '[', ']', '"', '\''])
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// The separator the strategy itself uses, reused verbatim.
///
/// `split_coin_list` accepts commas, semicolons, whitespace and JSON punctuation alike, so
/// picking one unconditionally rewrote every line of a field that happened to use another —
/// the same "one coin edited, the whole field changed" every list edit must avoid. The first
/// run of separator characters between two entries IS the field's convention; a field of one
/// entry or none gets `", "`.
pub fn coin_list_separator(fresh: &str) -> &str {
    const SEP: [char; 6] = [',', ';', ' ', '\t', '\n', '\r'];
    // A LEADING run is skipped first: a field written as `, A, B` would otherwise offer its
    // opening comma as the convention. (JSON brackets and quotes are NOT in `SEP`: in a
    // JSON-shaped value they read as entry text, and the comma between the elements is what
    // comes back.)
    let body = fresh.trim().trim_start_matches(SEP);
    let Some(start) = body.find(SEP) else {
        // One entry, or none: nothing to separate, and a second entry is the caller's first.
        return ", ";
    };
    let end = body[start..]
        .find(|c: char| !SEP.contains(&c))
        .map_or(body.len(), |off| start + off);
    &body[start..end]
}

#[cfg(test)]
mod tests;
