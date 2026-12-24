//! File names: the ones given here, and what the ones given by Moonbot tell.
//!
//! | file | name | clock |
//! |---|---|---|
//! | a piece cut out of a chart | `Demo_BTC 23-12-2026 14-05.bin` | the chart's |
//! | a chart saved with a deal | `BinanceF_USDT-BTC_23-12-2026 14-05-31_0.bin` | the computer's |
//! | a day of an exchange's archive | `Binance_BTC_futures 23-12-2026.bin` | UTC |

use std::collections::HashSet;

use crate::venue::{MarketKind, Venue, venue};

/// The longest a part of a name taken from outside may get, in characters.
const LONGEST_PART: usize = 80;

/// `text` as part of a file name on any system.
pub(super) fn clean(text: &str) -> String {
    let kept: String = text
        .chars()
        .filter(|c| !c.is_control() && !r#"<>:"/\|?*"#.contains(*c))
        .take(LONGEST_PART)
        .collect();
    kept.trim_matches([' ', '.']).to_owned()
}

/// A moment as Moonbot spells it in a name, UTC.
fn stamp(unix_ms: i64) -> String {
    let at = jiff::Timestamp::from_millisecond(unix_ms).unwrap_or_default();
    let at = jiff::tz::Offset::UTC.to_datetime(at);
    format!(
        "{:02}-{:02}-{:04} {:02}-{:02}",
        at.day(),
        at.month(),
        at.year(),
        at.hour(),
        at.minute()
    )
}

/// The name of one stretch, as Moonbot names a cut piece.
pub(super) fn of_bin(coin: &str, from_ms: i64) -> String {
    format!("Demo_{} {}.bin", clean(coin), stamp(from_ms))
}

/// The name of several, by what they are called or when they are saved.
pub(super) fn of_zip(name: &str, now_ms: i64) -> String {
    let name = clean(name);
    match name.is_empty() {
        true => format!("Tapes {}.zip", stamp(now_ms)),
        false => format!("{name}.zip"),
    }
}

/// `name`, or `name (2)` and on while it is taken. File systems that ignore case are the rule here.
pub(super) fn free(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let (stem, dot) = match name.rsplit_once('.') {
        Some((stem, extension)) => (stem, format!(".{extension}")),
        None => (name, String::new()),
    };
    std::iter::once(name.to_owned())
        .chain((2..).map(|n| format!("{stem} ({n}){dot}")))
        .find(|name| !taken(name))
        .unwrap_or_default()
}

/// The names given so far in one archive.
#[derive(Default)]
pub(super) struct Names(HashSet<String>);

impl Names {
    pub(super) fn free(&mut self, name: &str) -> String {
        let name = free(name, |name| self.0.contains(&name.to_lowercase()));
        self.0.insert(name.to_lowercase());
        name
    }
}

/// What a name says of a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Told {
    /// The platform's ordinal ([`venue`]).
    pub code: Option<u8>,
    /// Converted from an exchange's archive, whose clock is UTC.
    pub converted: bool,
}

/// What Moonbot's own names tell.
pub(super) fn told(name: &str) -> Told {
    let mut parts = name.split('_');
    let (Some(first), Some(_), Some(third)) = (parts.next(), parts.next(), parts.next()) else {
        return Told::default();
    };
    let is = |venue: Venue, name: &str| {
        let slug = venue.brand.slug();
        // Moonbot writes the longest of them short.
        let slug = slug.strip_suffix("liquid").unwrap_or(slug);
        slug.eq_ignore_ascii_case(name)
    };
    let find = |brand: &str, kind: MarketKind| {
        (0..=u8::MAX)
            .find(|&code| venue(code).is_some_and(|venue| venue.kind == kind && is(venue, brand)))
    };
    // An archive's day: the brand alone, and the market's kind after the coin.
    let kind = match third.split(' ').next() {
        Some("spot") => Some(MarketKind::Spot),
        Some("futures") => Some(MarketKind::Futures),
        _ => None,
    };
    if let Some(code) = kind.and_then(|kind| find(first, kind)) {
        return Told {
            code: Some(code),
            converted: true,
        };
    }
    let kinds = [
        ('S', MarketKind::Spot),
        ('F', MarketKind::Futures),
        ('Q', MarketKind::Quarterly),
    ];
    let code =
        (kinds.into_iter()).find_map(|(letter, kind)| find(first.strip_suffix(letter)?, kind));
    Told {
        code,
        converted: false,
    }
}

#[cfg(test)]
mod tests;
