//! Current-rate values and the shared freshness cutoff.

use std::collections::{BTreeMap, BTreeSet};

/// How long a fetched rate keeps counting as "current".
///
/// Ten minutes survives a short provider outage without ever letting a half-hour-old number render
/// under a label that claims otherwise. The worker refreshes at half this interval, so a healthy
/// session never approaches the bound and a single failed pass cannot reach it; reaching it means
/// the provider has been unreachable across consecutive passes.
pub const FRESHNESS_MS: i64 = 600_000;

/// Which conversion a report or Analytics read applies to quote-denominated money.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ValuationMode {
    /// Convert each trade at the spot rate of the minute it closed.
    #[default]
    Historical,
    /// Convert every trade at the latest known spot rate.
    Current,
}

impl ValuationMode {
    /// Stable persistence and diagnostic code.
    ///
    /// Returns:
    ///     A machine identifier that never changes with translation.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Historical => "historical",
            Self::Current => "current",
        }
    }

    /// Pick the localization key naming this conversion, from a historical/current pair.
    ///
    /// The mapping lives here rather than as a `match` at each rendering site: a current-rate
    /// figure wearing the historical sentence is the one mislabeling this whole feature exists to
    /// avoid, and five copies of the choice is five places to miss when a key is renamed.
    ///
    /// Args:
    ///     historical: Key for the at-trade-time conversion.
    ///     current: Key for the latest-rate conversion.
    ///
    /// Returns:
    ///     The key this mode renders under.
    pub const fn key(self, historical: &'static str, current: &'static str) -> &'static str {
        match self {
            Self::Historical => historical,
            Self::Current => current,
        }
    }

    /// Decode a persisted mode code.
    ///
    /// Args:
    ///     code: Value read back from `settings.toml`.
    ///
    /// Returns:
    ///     The named mode, or `None` for an unrecognized value so the caller can keep its default.
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "historical" => Some(Self::Historical),
            "current" => Some(Self::Current),
            _ => None,
        }
    }
}

impl serde::Serialize for ValuationMode {
    /// Write the stable code rather than the variant name, so a rename cannot move the file format.
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.code())
    }
}

impl<'de> serde::Deserialize<'de> for ValuationMode {
    /// Map an unknown code, a scalar of the wrong type, a sequence, or a map to the default.
    ///
    /// This field decides how money is CONVERTED, but it is one enum among many in
    /// `settings.toml`: rejecting the whole file over it would leave the application holding
    /// defaults for every other setting and forbidden to write them back (see
    /// `AppConfig::settings_unreadable`). Falling back to `Historical` costs the user one
    /// re-selection of an opt-in mode; failing the parse costs them their configuration.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        /// Visitor accepting every TOML form that has a safe default valuation mode.
        struct AnyScalar;

        impl<'de> serde::de::Visitor<'de> for AnyScalar {
            type Value = ValuationMode;

            /// Describe the accepted codes for serde diagnostics.
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a valuation mode (historical / current)")
            }

            /// Parse a code, mapping an unknown one to the default.
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(ValuationMode::from_code(v).unwrap_or_default())
            }

            /// Map a signed integer to the default.
            fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(ValuationMode::default())
            }

            /// Map an unsigned integer to the default.
            fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(ValuationMode::default())
            }

            /// Map a floating-point value to the default.
            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(ValuationMode::default())
            }

            /// Map a Boolean to the default.
            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(ValuationMode::default())
            }

            /// Map unit/null to the default.
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(ValuationMode::default())
            }

            /// Consume an entire sequence, keeping deserialization synchronized, and default.
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(ValuationMode::default())
            }

            /// Consume an entire map, keeping deserialization synchronized, and default.
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                while map
                    .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
                    .is_some()
                {}
                Ok(ValuationMode::default())
            }
        }

        d.deserialize_any(AnyScalar)
    }
}

/// One quote currency's latest known USDT price.
#[derive(Clone, Debug, PartialEq)]
pub struct CurrentRate {
    /// USDT paid for one unit of the quote currency.
    pub rate_usdt: f64,
    /// Provider that answered.
    pub provider: String,
    /// Exchange symbol the price came from.
    pub symbol: String,
    /// When this rate was fetched, for the freshness cutoff.
    pub fetched_at_ms: i64,
}

impl CurrentRate {
    /// Whether two rates would render the same figure and the same provenance.
    ///
    /// `fetched_at_ms` is excluded on purpose: it moves on every refresh and drives only the
    /// freshness cutoff, so including it would make every re-fetch look like a new number. Exact
    /// bit equality rather than a tolerance — a threshold here would decide, silently and for
    /// everyone, how wrong a displayed total is allowed to be.
    ///
    /// Args:
    ///     other: Rate to compare against.
    ///
    /// Returns:
    ///     `true` when price, provider, and symbol are all identical.
    pub fn renders_same(&self, other: &Self) -> bool {
        self.rate_usdt.to_bits() == other.rate_usdt.to_bits()
            && self.provider == other.provider
            && self.symbol == other.symbol
    }

    /// Whether this rate still counts as current.
    ///
    /// The one statement of the cutoff. Three callers ask it — the projection builder, the
    /// worker's expiry sweep, and its change detection — and a rule copied into each of them is a
    /// rule that can be changed in one and not the others.
    ///
    /// Args:
    ///     now_ms: Instant to judge against, in Unix milliseconds.
    ///
    /// Returns:
    ///     `true` while the fetch is younger than [`FRESHNESS_MS`].
    pub fn is_fresh(&self, now_ms: i64) -> bool {
        now_ms.saturating_sub(self.fetched_at_ms) < FRESHNESS_MS
    }
}

/// The worker's published current-rate snapshot.
///
/// Two maps rather than one: a quote with no rate yet is still being worked on, while a quote whose
/// routes were all classified as permanently absent on the latest attempt is unavailable until a
/// later pass resolves one. Collapsing them would either report a permanent gap as perpetual
/// progress or flash "unavailable" while the first refresh pass is still running.
#[derive(Clone, Debug, Default)]
pub struct CurrentRates {
    /// Latest price per quote ordinal; USDT itself is never stored, it is an identity.
    rates: BTreeMap<i64, CurrentRate>,
    /// Quote ordinals whose direct and inverse routes were all last classified as permanently
    /// absent.
    missing: BTreeSet<i64>,
}

impl CurrentRates {
    /// Build a snapshot from the worker's accumulated results.
    ///
    /// Args:
    ///     rates: Latest price per quote ordinal.
    ///     missing: Ordinals whose routes are permanently absent.
    ///
    /// Returns:
    ///     A snapshot ready to publish.
    pub fn new(rates: BTreeMap<i64, CurrentRate>, missing: BTreeSet<i64>) -> Self {
        Self { rates, missing }
    }

    /// Borrow the rates still inside the freshness window.
    ///
    /// Args:
    ///     now_ms: Current wall clock in Unix milliseconds.
    ///
    /// Returns:
    ///     Ordinal and rate pairs a projection may apply.
    pub fn fresh(&self, now_ms: i64) -> impl Iterator<Item = (i64, &CurrentRate)> {
        self.rates
            .iter()
            .filter(move |(_, rate)| rate.is_fresh(now_ms))
            .map(|(ordinal, rate)| (*ordinal, rate))
    }

    /// Borrow the permanently unroutable quote ordinals.
    ///
    /// Returns:
    ///     Ordinals currently classified as permanently unroutable.
    pub fn missing(&self) -> impl Iterator<Item = i64> + '_ {
        self.missing.iter().copied()
    }
}

#[cfg(test)]
mod tests;
