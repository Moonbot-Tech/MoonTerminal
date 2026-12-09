//! COIN-M denomination rules and the typed interpretation of report money.

use std::collections::BTreeSet;

use super::QuoteCurrency;

/// Proven COIN-M core ids in signed replica order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CoinMCores(BTreeSet<i64>);

impl CoinMCores {
    /// Start with no proven cores.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether there are any proven cores to put in a SQL predicate.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Check whether this signed id is proven to own COIN-M rows.
    pub fn contains(&self, core: &i64) -> bool {
        self.0.contains(core)
    }

    /// Borrow proven core ids in signed ascending order.
    pub fn iter(&self) -> impl Iterator<Item = &i64> {
        self.0.iter()
    }

    /// Record one newly proven core.
    pub fn insert(&mut self, core: i64) -> bool {
        self.0.insert(core)
    }

    /// Forget a core whose replica proof was invalidated.
    pub fn remove(&mut self, core: &i64) {
        self.0.remove(core);
    }

    /// Retain the proven cores whose replica proof is still valid.
    pub fn retain(&mut self, predicate: impl FnMut(&i64) -> bool) {
        self.0.retain(predicate);
    }

    /// Merge cores proven by another source.
    pub fn extend(&mut self, other: Self) {
        self.0.extend(other.0);
    }
}

impl<const N: usize> From<[i64; N]> for CoinMCores {
    /// Build a known set from signed replica ids.
    fn from(cores: [i64; N]) -> Self {
        Self(BTreeSet::from(cores))
    }
}

/// Instant separating the old USD-margin and restored BTC-margin liquidation representations.
///
/// The last observed row of the old shape closed on 2023-08-31 and the first row of the new
/// shape on 2024-03-29. The cutoff falls inside that gap.
pub const LIQUIDATION_ERA_SWITCH: i64 = 1_704_067_200; // 2024-01-01 00:00 UTC

/// The contract spelling required alongside one filename marker.
#[derive(Clone, Copy)]
pub enum ContractShape {
    /// A perpetual contract whose coin ends in `_RP`.
    Perpetual,
    /// A dated contract whose coin ends in an underscore and four ASCII digits.
    Dated,
}

impl ContractShape {
    /// The SQL GLOB spelling of this contract shape.
    pub const fn glob(self) -> &'static str {
        match self {
            Self::Perpetual => "*_RP",
            Self::Dated => "*_[0-9][0-9][0-9][0-9]",
        }
    }

    /// Match the exact, case-sensitive contract suffix used by SQLite's GLOB.
    fn matches(self, coin: &[u8]) -> bool {
        let coin = sqlite_pattern_text(coin);
        match self {
            Self::Perpetual => coin.ends_with(b"_RP"),
            Self::Dated => coin
                .get(coin.len().saturating_sub(5)..)
                .is_some_and(|tail| {
                    tail.len() == 5 && tail[0] == b'_' && tail[1..].iter().all(u8::is_ascii_digit)
                }),
        }
    }
}

/// One market family's mismatch between a stored quote label and its actual settlement.
pub struct DenominationRule {
    /// ASCII substrings that identify the filename's market spelling.
    ///
    /// The marker also matches rotated market spellings such as `TUSD-DO`. Contract shapes and
    /// vetoes supply the precision an anchored prefix would otherwise provide.
    pub market_markers: &'static [&'static str],
    /// ASCII substrings proving a direct market even if the strategy name matched a marker.
    ///
    /// The veto distinguishes dated linear contracts whose coin has the same suffix and whose
    /// strategy name can contain a marker, like `USD-hedge`.
    pub excluded_markers: &'static [&'static str],
    /// Contract shapes that can prove the mismatch with a filename marker.
    pub contract_shapes: &'static [ContractShape],
    /// Ordinal the core writes for this market family.
    pub labeled: QuoteCurrency,
    /// Currency of the row's stored money.
    pub denominated: QuoteCurrency,
}

/// Every known label-versus-denomination mismatch in precedence order.
///
/// A Binance COIN-M contract quotes in USD while its settled report money is normalized to BTC.
/// The filename marker and the contract shape together identify the mislabeled rows.
pub const DENOMINATION_RULES: &[DenominationRule] = &[DenominationRule {
    market_markers: &["USD-"],
    excluded_markers: &["USDT-"],
    contract_shapes: &[ContractShape::Perpetual, ContractShape::Dated],
    labeled: QuoteCurrency::usdt(),
    denominated: QuoteCurrency::btc(),
}];

/// A fact from the source schema and row, retaining missing columns separately from NULL.
#[derive(Clone, Copy, Default)]
pub enum Fact<T> {
    /// The source does not have the column.
    #[default]
    Missing,
    /// The source has the column and the row stores NULL.
    Null,
    /// The cell's storage class cannot represent this fact.
    Invalid,
    /// The row provides a typed fact.
    Value(T),
}

impl<T: Copy> Fact<T> {
    /// Extract only the known value.
    fn value(self) -> Option<T> {
        if let Self::Value(value) = self {
            Some(value)
        } else {
            None
        }
    }

    /// Test whether a predicate can name the source column.
    fn present(self) -> bool {
        !matches!(self, Self::Missing)
    }
}

/// Numeric evidence from a replica column compared to a numeric SQL literal.
#[derive(Clone, Copy, Default)]
pub enum NumericFact {
    /// Missing column or NULL cell. Neither can prove a comparison.
    #[default]
    Absent,
    /// Numeric storage and its comparison value.
    Number(f64),
    /// Non-numeric storage, which sorts after numbers, with its arithmetic coercion.
    ///
    /// The reader supplies the arithmetic value (zero for ordinary non-numeric text).
    NonNumeric(f64),
}

impl NumericFact {
    /// Whether this cell meets the inclusive era boundary.
    fn at_least(self, bound: i64) -> bool {
        match self {
            Self::Absent => false,
            Self::Number(value) => value >= bound as f64,
            Self::NonNumeric(_) => true,
        }
    }

    /// Return the multiplier when the cell satisfies the source's positive-price comparison.
    fn positive_multiplier(self) -> Option<f64> {
        match self {
            Self::Absent => None,
            Self::Number(value) => (value > 0.0).then_some(value),
            Self::NonNumeric(coercion) => Some(coercion),
        }
    }
}

/// A core id that compares equal to a signed integer replica id.
#[derive(Clone, Copy)]
pub struct CoreIdentity {
    /// Signed replica id used for the known-core membership check.
    pub id: i64,
    /// Whether the source actually stored the id as an integer.
    pub integer_storage: bool,
}

/// Byte strings used by SQLite text functions, with storage retained for direct equality.
#[derive(Clone, Copy)]
pub enum TextFact<'a> {
    /// A cell stored as SQL TEXT.
    Text(&'a [u8]),
    /// A cell stored as SQL BLOB.
    Blob(&'a [u8]),
}

impl<'a> TextFact<'a> {
    /// SQLite's built-in text and pattern functions read both storage classes as bytes.
    fn bytes(self) -> &'a [u8] {
        match self {
            Self::Text(bytes) | Self::Blob(bytes) => bytes,
        }
    }

    /// Direct comparison against a text literal requires TEXT storage.
    fn equals_text(self, expected: &[u8]) -> bool {
        matches!(self, Self::Text(bytes) if bytes == expected)
    }
}

/// Typed source facts for evaluating one report row's denomination.
#[derive(Default)]
pub struct DenominationRow<'a> {
    /// Persisted quote ordinal, accepted only from integer storage.
    pub quote: Fact<i64>,
    /// Market-bearing report filename.
    pub filename: Fact<TextFact<'a>>,
    /// Raw market contract spelling.
    pub coin: Fact<TextFact<'a>>,
    /// Raw sell reason.
    pub sell_reason: Fact<TextFact<'a>>,
    /// Core membership key, when the row has one.
    pub core: Option<CoreIdentity>,
    /// Close time on the same axis as the stored liquidation era.
    pub closed_at: NumericFact,
    /// Entry price used to restore a newer liquidation.
    pub buy_price: NumericFact,
}

/// Row-level effective quote, amount correction, and volume eligibility.
pub struct Denomination {
    /// Trusted effective quote ordinal, including explicit unknown ordinals.
    pub ordinal: Option<i64>,
    /// Whether quantity times price is expressed in the row's money quote.
    pub prices_share_money_quote: bool,
    /// SQL truth of the separate liquidation-specific volume exclusion.
    pub unpriceable_liquidation: Option<bool>,
    /// Entry multiplier when the row's settlement must be restored.
    liquidation_price: Option<f64>,
}

impl Denomination {
    /// Restore a numeric profit or spend without changing absent amounts.
    pub fn settled_amount(&self, stored: Option<f64>) -> Option<f64> {
        match self.liquidation_price {
            Some(price) => stored
                .map(|amount| amount * price)
                .filter(|amount| !amount.is_nan()),
            None => stored,
        }
    }
}

/// Evaluate the denomination and volume guards using row facts and proven core membership.
pub fn evaluate_denomination(row: &DenominationRow<'_>, cores: &CoinMCores) -> Denomination {
    let contract = row
        .coin
        .value()
        .is_some_and(|coin| has_contract_shape(coin.bytes()));
    let known_core = row.core.is_some_and(|core| cores.contains(&core.id));
    let nameless = matches!(row.filename, Fact::Null)
        || row
            .filename
            .value()
            .is_some_and(|name| name.equals_text(b""));
    let restore_liquidation = contract
        && known_core
        && nameless
        && row
            .sell_reason
            .value()
            .is_some_and(|reason| reason.equals_text(b"LIQUIDATION"))
        && row.closed_at.at_least(LIQUIDATION_ERA_SWITCH);
    let liquidation_price = if restore_liquidation {
        row.buy_price.positive_multiplier()
    } else {
        None
    };

    let raw = row.quote.value();
    let direct = |rule: &DenominationRule| {
        row.filename
            .value()
            .is_some_and(|filename| matches_marker(filename.bytes(), rule.excluded_markers))
    };
    let market_ordinal = DENOMINATION_RULES
        .iter()
        .find(|rule| {
            row.filename.present()
                && row.coin.present()
                && raw == Some(i64::from(rule.labeled.ordinal()))
                && (rule.market_markers.is_empty()
                    || row.filename.value().is_some_and(|filename| {
                        matches_marker(filename.bytes(), rule.market_markers)
                    }))
                && (rule.excluded_markers.is_empty()
                    || (!matches!(row.filename, Fact::Null) && !direct(rule)))
                && (rule.contract_shapes.is_empty()
                    || row.coin.value().is_some_and(|coin| {
                        rule.contract_shapes
                            .iter()
                            .any(|shape| shape.matches(coin.bytes()))
                    }))
        })
        .map(|rule| i64::from(rule.denominated.ordinal()));
    let ordinal = market_ordinal.or_else(|| {
        if raw == Some(i64::from(QuoteCurrency::usdt().ordinal())) && liquidation_price.is_some() {
            Some(i64::from(QuoteCurrency::btc().ordinal()))
        } else {
            raw
        }
    });

    let same_label = match row.quote {
        Fact::Missing | Fact::Null => true,
        Fact::Invalid => false,
        Fact::Value(ordinal_raw) => ordinal == Some(ordinal_raw),
    };
    let ambiguous = known_core
        && row.core.is_some_and(|core| core.integer_storage)
        && DENOMINATION_RULES
            .iter()
            .any(|rule| raw == Some(i64::from(rule.labeled.ordinal())) && !direct(rule));
    let prices_share_money_quote = same_label && !ambiguous;

    let unpriceable_liquidation = match row.sell_reason {
        Fact::Missing | Fact::Invalid => Some(false),
        Fact::Null => None,
        Fact::Value(reason) => Some(reason.bytes().eq_ignore_ascii_case(b"LIQUIDATION")),
    };
    let unpriceable_liquidation = match (unpriceable_liquidation, row.coin) {
        (Some(false), _) => Some(false),
        (flag, Fact::Missing) => flag,
        (_, Fact::Null) => None,
        (_, _) if !contract => Some(false),
        (flag, _) => flag,
    };

    Denomination {
        ordinal,
        prices_share_money_quote,
        unpriceable_liquidation,
        liquidation_price,
    }
}

/// Whether any known COIN-M family recognizes the raw contract suffix.
fn has_contract_shape(coin: &[u8]) -> bool {
    DENOMINATION_RULES
        .iter()
        .flat_map(|rule| rule.contract_shapes)
        .any(|shape| shape.matches(coin))
}

/// Match one unanchored ASCII marker with the same case folding as SQLite LIKE.
fn matches_marker(filename: &[u8], markers: &[&str]) -> bool {
    let bytes = sqlite_pattern_text(filename);
    markers.iter().any(|marker| {
        marker.is_empty()
            || bytes
                .windows(marker.len())
                .any(|window| window.eq_ignore_ascii_case(marker.as_bytes()))
    })
}

/// SQLite's LIKE and GLOB pattern functions stop at the first embedded NUL.
fn sqlite_pattern_text(text: &[u8]) -> &[u8] {
    text.split(|&byte| byte == 0).next().unwrap_or_default()
}
