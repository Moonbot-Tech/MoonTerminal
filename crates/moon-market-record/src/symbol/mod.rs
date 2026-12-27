//! Exchange-specific parsing and quote currency classification.

mod exchange;
pub mod parse;
pub use exchange::Exchange;

/// Whether the currency is a USD stablecoin (its USD rate is approximately 1).
/// This list mirrors `feed::assets`.
pub fn is_usd_stable(currency: &str) -> bool {
    matches!(
        currency.to_ascii_uppercase().as_str(),
        "USDT"
            | "USDC"
            | "BUSD"
            | "USD"
            | "FDUSD"
            | "TUSD"
            | "DAI"
            | "USDP"
            | "USDE"
            | "USDH"
            | "USDD"
    )
}
