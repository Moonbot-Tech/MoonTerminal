//! Report coin keys and strategy list masks.

/// The token a strategy's coin list (`CoinsBlackList` / `CoinsWhiteList`) uses for
/// a coin, derived from the coin name as the REPORT writes it.
///
/// The report names a coin together with its contract (`BTC_RP` perpetual,
/// `LTC_1230` quarterly), while the strategy lists hold bare tokens (`ANC, GALA`,
/// `mith,tribe`). Without stripping the tail no futures coin would ever match its
/// own list. Case is left alone — the comparison is case-insensitive anyway, and
/// the report legitimately holds `kFLOKI` / `10kSATS`.
///
/// Only KNOWN tails are stripped (`_RP` and a 4-digit `_MMDD`), so a coin genuinely
/// named `FOO_BAR` — or `FOO_2` — stays itself instead of collapsing to `FOO`.
pub fn strip_contract_suffix(coin: &str) -> &str {
    let Some((base, suffix)) = coin.rsplit_once('_') else {
        return coin;
    };
    if base.is_empty() {
        return coin;
    }
    let known = suffix.eq_ignore_ascii_case("RP")
        || (suffix.len() == 4 && suffix.bytes().all(|b| b.is_ascii_digit()));
    if known { base } else { coin }
}

/// THE comparison key for "is this coin the one that list names?".
///
/// Both sides of a strategy coin list go through this: the report's name (which carries a
/// contract) and the list's own token (bare, in whatever case the user typed). Callers must
/// not hand-roll the comparison — two spellings of the rule is how one screen starts
/// disagreeing with another about whether a coin is blacklisted.
pub fn coin_match_key(coin: &str) -> String {
    strip_contract_suffix(coin.trim()).to_ascii_uppercase()
}

/// The list's entries AS WRITTEN before applying any match-key folding.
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

/// Strategy coin-list membership after contract and case normalization.
/// Source: https://moonbot.pro/documentation/filters-tab/filters-tab-parameters
/// CoinsWhiteList/CoinsBlackList use the support KB's mask form: `*` at the start or end.
#[derive(Debug, Default)]
pub struct CoinMask {
    exact: std::collections::HashSet<String>,
    prefixes: Vec<String>,
    suffixes: Vec<String>,
}

impl CoinMask {
    /// Compile list tokens once; unsupported star forms remain exact literals matching no real coin.
    pub fn new(tokens: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        let mut out = Self::default();
        for token in tokens {
            let token = coin_match_key(token.as_ref());
            if let Some(prefix) = token
                .strip_suffix('*')
                .filter(|s| !s.is_empty() && !s.contains('*'))
            {
                out.prefixes.push(prefix.to_string());
            } else if let Some(suffix) = token
                .strip_prefix('*')
                .filter(|s| !s.is_empty() && !s.contains('*'))
            {
                out.suffixes.push(suffix.to_string());
            } else {
                // Bare `*`, stars at both ends, and middle stars are undocumented, not wildcards.
                out.exact.insert(token);
            }
        }
        out
    }

    /// Whether the report coin matches an exact entry or a supported prefix/suffix mask.
    pub fn matches(&self, token: &str) -> bool {
        let token = coin_match_key(token);
        self.exact.contains(&token)
            || self.prefixes.iter().any(|prefix| token.starts_with(prefix))
            || self.suffixes.iter().any(|suffix| token.ends_with(suffix))
    }

    /// Whether the list imposes no restriction; an unsupported literal still makes it nonempty.
    pub fn is_empty(&self) -> bool {
        self.exact.is_empty() && self.prefixes.is_empty() && self.suffixes.is_empty()
    }
}

#[cfg(test)]
mod tests;
