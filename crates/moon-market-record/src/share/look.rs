//! A look inside given files, before anything is put anywhere.
//!
//! What a `.bin` of Moonbot's leaves out is asked of the user: the exchange, and the clock its
//! moments are on. This is where it is guessed first, and a guess is only ever offered.
//!
//! | file | exchange | clock |
//! |---|---|---|
//! | the terminal's own | stated in it | UTC, stated in it |
//! | a day converted from an archive | in its name | UTC, always |
//! | a chart saved with a deal | in its name | of the computer that saved it |
//! | a piece cut out of a chart | not told | the chart's: mostly of the computer, UTC out of a converted day |
//!
//! Where the terminal holds prices of that market and time, they tell both ([`super::fit`]); where
//! it does not, the clock guessed is this computer's, since most files are one's own, and the
//! exchange is guessed only when a single known one spells its markets so.

use std::path::{Path, PathBuf};

use moon_tape_model::coverage::Coverage;
use moon_tape_model::ticks::deltas::MINUTE_MS;

use super::bin::{BadFile, Chart, checksum, read};
use super::fit::{self, Check, Known, Prices};
use super::name;
use super::pack::Given;
use super::{Step, Stores, Watch, is_key};
use crate::symbol::Exchange;
use crate::symbol::parse::{market_names_for, split_market};
use crate::venue::{Brand, MarketKind, venue_of_key};

/// What the terminal knows that a file may not say.
#[derive(Clone, Copy)]
pub struct Hints<'a> {
    /// The exchanges the terminal knows, by their keys in the stores.
    pub exchanges: &'a [String],
    /// This computer's zone at a moment, Unix ms: minutes east of UTC.
    pub zone: &'a dyn Fn(i64) -> i32,
}

/// Something a file says, or does not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said<T> {
    /// The file says it.
    Known(T),
    /// It does not, and this is the likeliest; the user has to confirm it.
    Guess(T),
    /// It does not, and there is nothing to go by.
    Unknown,
}

impl<T> Said<T> {
    /// Known or guessed.
    pub fn get(&self) -> Option<&T> {
        match self {
            Self::Known(value) | Self::Guess(value) => Some(value),
            Self::Unknown => None,
        }
    }

    /// Guessed.
    pub fn guess(&self) -> Option<&T> {
        match self {
            Self::Guess(value) => Some(value),
            Self::Known(_) | Self::Unknown => None,
        }
    }

    /// Stated by the file.
    pub fn known(&self) -> Option<&T> {
        match self {
            Self::Known(value) => Some(value),
            Self::Guess(_) | Self::Unknown => None,
        }
    }
}

/// Who made a file, and of what.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A terminal.
    Terminal,
    /// Moonbot, with a deal.
    SavedChart,
    /// Moonbot, out of an exchange's archive.
    Archive,
    /// Moonbot, or anyone: prints and little else.
    CutPiece,
}

/// A stretch found in a file.
#[derive(Clone, Debug)]
pub struct Found {
    pub origin: Origin,
    pub coin: String,
    /// The market, as its exchange spells it; quote first in old files, `USDT-BTC`.
    pub market: String,
    pub exchange: Said<String>,
    /// Minutes east of UTC.
    pub clock: Said<i32>,
    /// The first and the last moment of the tape, Unix ms on the file's own clock; see
    /// [`Self::utc`].
    pub from_ms: i64,
    pub to_ms: i64,
    /// How much of it the prints cover.
    pub covered_ms: i64,
    pub prints: usize,
    /// Whether a mark price came along. It is not put in: no run reads it.
    pub mark: bool,
    /// Whether the candles around it came along.
    pub candles: bool,
    /// Rows left out, broken or too far from the others.
    pub left_out: usize,
    /// How much of it the terminal holds already, on the exchange and the clock said or guessed;
    /// `None` without them.
    pub held_ms: Option<i64>,
    /// Whether the prices are that market's at that time, likewise.
    pub check: Check,
}

impl Found {
    /// The bounds in UTC, for a file whose clock is `minutes` east of it.
    pub fn utc(&self, minutes: i32) -> (i64, i64) {
        let shift = i64::from(minutes) * MINUTE_MS;
        (self.from_ms - shift, self.to_ms - shift)
    }
}

/// One file, or one entry of an archive.
#[derive(Clone, Debug)]
pub struct Item {
    /// Its name, to show.
    pub name: String,
    pub found: Result<Found, BadFile>,
    /// Which of the paths, and which chart in it.
    pub(super) at: (usize, usize),
    /// The file's checksum: what is put in is what was looked at.
    pub(super) crc: u32,
}

/// What is inside the files.
#[derive(Clone, Debug)]
pub struct Look {
    /// What an archive is called, the first that is called anything.
    pub name: Option<String>,
    pub items: Vec<Item>,
    pub(super) paths: Vec<PathBuf>,
}

/// Look inside files: `.bin`s and `.zip`s, whatever they are called. Nothing is written, and a bad
/// file is an item like any other.
///
/// Args:
///     paths: The files.
///     hints: What to guess from.
///     stores: What to hold them against.
///     watch: Shown each file; `false` stops.
///
/// Returns:
///     `None` when stopped.
pub fn look(
    paths: &[PathBuf],
    hints: &Hints<'_>,
    stores: &Stores,
    watch: Watch<'_>,
) -> Option<Look> {
    let paths = paths.to_vec();
    let now = crate::clock::now_unix_ms_i64();
    let mut name = None;
    let mut items = Vec::new();
    for (path, file) in paths.iter().enumerate() {
        let shown = shown(file);
        let mut given = match Given::open(file) {
            Ok(given) => given,
            Err(bad) => {
                items.push(Item {
                    name: shown,
                    found: Err(bad),
                    at: (path, 0),
                    crc: 0,
                });
                continue;
            }
        };
        name = name.or_else(|| given.name().map(str::to_owned));
        for at in 0..given.len() {
            // An archive is as many steps as it has charts, the files after it one each.
            let step = Step {
                done: items.len(),
                total: items.len() + (given.len() - at) + (paths.len() - path - 1),
            };
            if !watch(step) {
                return None;
            }
            let name = given.chart_name(at).unwrap_or_else(|| shown.clone());
            let mut sum = 0;
            let found = given.chart(at).and_then(|(bytes, tag)| {
                sum = checksum(&bytes);
                let chart = chart_of(&bytes, tag, now)?;
                Ok(found(&chart, &name, &given, hints, stores))
            });
            items.push(Item {
                name,
                found,
                at: (path, at),
                crc: sum,
            });
        }
    }
    Some(Look { name, items, paths })
}

/// A path's file name, to show.
fn shown(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    name::clean(&name)
}

/// A chart with what is known of it: what it says itself, or the archive it came in.
pub(super) fn chart_of(
    bytes: &[u8],
    described: Option<super::bin::Tag>,
    now_ms: i64,
) -> Result<Chart, BadFile> {
    let mut chart = read(bytes, now_ms)?;
    if chart.market.is_empty() && is_named_by_exchange(&chart) {
        chart.market.clone_from(&chart.name);
    }
    if chart.tag.is_none() {
        chart.tag = described.filter(|tag| {
            // A description is of this file only when it is about these prints.
            chart.covered.hull().is_some_and(|(from_ms, to_ms)| {
                Coverage::one((tag.from, tag.to)).contains((from_ms, to_ms))
            })
        });
    }
    Ok(chart)
}

/// What there is to tell of a chart.
fn found(chart: &Chart, name: &str, given: &Given, hints: &Hints<'_>, stores: &Stores) -> Found {
    let (from_ms, to_ms) = chart.covered.hull().unwrap_or_default();
    let told = name::told(name);
    let origin = if chart.tag.is_some() {
        Origin::Terminal
    } else if chart.saved {
        Origin::SavedChart
    } else if told.converted {
        Origin::Archive
    } else {
        Origin::CutPiece
    };
    let file = Prices::of(&chart.prints, &chart.covered);
    let mut clock = match origin {
        Origin::Terminal | Origin::Archive => Said::Known(0),
        Origin::SavedChart | Origin::CutPiece => Said::Guess((hints.zone)(from_ms)),
    };
    let minutes = clock.get().copied().unwrap_or(0);
    let mut known: Vec<(String, Known)> = Vec::new();
    let mut exchange = Said::Unknown;
    if let Some(tag) = &chart.tag {
        exchange = Said::Known(tag.exchange.clone());
    } else {
        let mut spelled: Vec<String> = (keys(told.code, hints).into_iter())
            .filter(|key| own_market(chart, key).is_some())
            .collect();
        if let [one] = &spelled[..] {
            exchange = match told.code {
                Some(_) => Said::Known(one.clone()),
                None => Said::Guess(one.clone()),
            };
        }
        known.extend(spelled.drain(..).filter_map(|key| {
            let market = own_market(chart, &key)?;
            let known = Known::read(stores, &key, &market, (from_ms, to_ms), minutes)?;
            Some((key, known))
        }));
        let by_price = fit::guess(&file, known.iter().map(|(key, known)| (&**key, known)));
        if let Some((key, minutes)) = by_price {
            if clock.known().is_none_or(|&known| known == minutes) {
                if exchange.known().is_none() {
                    exchange = Said::Guess(key.to_owned());
                }
                if clock.known().is_none() {
                    clock = Said::Guess(minutes);
                }
            }
        }
    }
    let mut held_ms = None;
    let mut check = Check::NotChecked;
    if let (Some(exchange), Some(&minutes)) = (exchange.get(), clock.get()) {
        if let Some(market) = own_market(chart, exchange) {
            check = checked(chart, &file, exchange, &market, minutes, hints, stores)
                .unwrap_or(Check::NotChecked);
            let covered = shifted(&chart.covered, minutes);
            let held = covered
                .hull()
                .and_then(|(from_ms, to_ms)| stores.trades.held(exchange, &market, from_ms, to_ms));
            held_ms = held.map(|held| covered.width_ms() - covered.minus(&held).width_ms());
        }
    }
    Found {
        origin,
        coin: base_and_quote(chart).0,
        market: match chart.market.is_empty() {
            true => chart.name.clone(),
            false => chart.market.clone(),
        },
        candles: exchange.known().is_some_and(|key| given.has_candles(key)),
        exchange,
        clock,
        from_ms,
        to_ms,
        covered_ms: chart.covered.width_ms(),
        prints: chart.prints.len(),
        mark: chart.marks > 0,
        left_out: chart.left_out,
        held_ms,
        check,
    }
}

/// Hold a chart against what the terminal knows, on an exchange and a clock.
///
/// Returns:
///     `None` when a store did not answer.
pub(super) fn check(
    chart: &Chart,
    exchange: &str,
    market: &str,
    minutes: i32,
    hints: &Hints<'_>,
    stores: &Stores,
) -> Option<Check> {
    checked(
        chart,
        &Prices::of(&chart.prints, &chart.covered),
        exchange,
        market,
        minutes,
        hints,
        stores,
    )
}

fn checked(
    chart: &Chart,
    file: &Prices,
    exchange: &str,
    market: &str,
    minutes: i32,
    hints: &Hints<'_>,
    stores: &Stores,
) -> Option<Check> {
    let span = chart.covered.hull()?;
    let known = Known::read(stores, exchange, market, span, minutes)?;
    // A file that names its exchange is wrong or right, and not of another one.
    let others = hints
        .exchanges
        .iter()
        .filter(|key| chart.tag.is_none() && **key != exchange);
    let others = others.filter_map(|key| {
        let market = market_there(chart, key)?;
        Some((
            key.clone(),
            Known::read(stores, key, &market, span, minutes)?,
        ))
    });
    Some(fit::check(file, &known, minutes, others))
}

/// A coverage on UTC, from a clock `minutes` east of it.
pub(super) fn shifted(covered: &Coverage, minutes: i32) -> Coverage {
    let shift = i64::from(minutes) * MINUTE_MS;
    let spans = covered.spans().iter();
    Coverage::from_spans(spans.map(|&(from_ms, to_ms)| (from_ms - shift, to_ms - shift)))
}

/// The exchanges a file may be of: those of a platform when its name tells one, else all known.
fn keys(code: Option<u8>, hints: &Hints<'_>) -> Vec<String> {
    let Some(code) = code else {
        return hints.exchanges.to_vec();
    };
    let of_code = |key: &&String| key.split(':').next() == Some(&*code.to_string());
    let known: Vec<String> = hints.exchanges.iter().filter(of_code).cloned().collect();
    match known.is_empty() {
        // Nothing of that exchange was ever connected here; its main market list has no number.
        true => vec![format!("{code}:{:08x}", 0)],
        false => known,
    }
}

/// Whether what stands for Moonbot's name of the market is the exchange's own: Moonbot's is quote
/// first (`USDT-BTC`), but into a day it converts from an archive it writes the archive's name
/// (`BTCUSDT`, `BTC_USDT`, `BTC-USDT-SWAP`). One whose quote the parser does not know is not told
/// apart.
fn is_named_by_exchange(chart: &Chart) -> bool {
    if split_market(&chart.name, Exchange::Unknown)
        .quote
        .is_empty()
    {
        return false;
    }
    match chart.name.split_once('-') {
        Some((first, _)) => !chart.coin.is_empty() && first == chart.coin,
        None => true,
    }
}

/// The coin and the quote currency of a chart's market.
fn base_and_quote(chart: &Chart) -> (String, String) {
    let parts = split_market(&chart.market, Exchange::Unknown);
    let (quote, coin) = chart.name.split_once('-').unwrap_or(("", &chart.name));
    let pick = |first: &str, second: &str| match first.is_empty() {
        true => second.to_owned(),
        false => first.to_owned(),
    };
    // The coin as the exchange spells it, since Moonbot shortens some (`1kBONK`); but where no quote
    // was told apart from it the parser took the whole name for a coin.
    let base = match parts.quote.is_empty() || parts.is_index() {
        true => pick(&chart.coin, coin),
        false => parts.base.to_owned(),
    };
    (pick(&base, parts.base), pick(parts.quote, quote))
}

/// The naming rules of an exchange's key.
fn naming(exchange: &str) -> Exchange {
    venue_of_key(exchange).map_or(Exchange::Unknown, |venue| venue.naming())
}

/// Whether a key is of a group of its own on its exchange, whose markets carry the group's name
/// (`xyz:BIRD`). The exchange's main list is number zero.
fn is_group(exchange: &str) -> bool {
    let group = exchange.split_once(':').map_or("", |(_, group)| group);
    !group.trim_matches('0').is_empty()
}

/// What a chart's market is called on the exchange it is said to be of; `None` when that exchange
/// calls none so.
pub(super) fn own_market(chart: &Chart, exchange: &str) -> Option<String> {
    if !is_key(exchange) {
        return None;
    }
    // A terminal took both from its stores.
    if !chart.market.is_empty()
        && chart
            .tag
            .as_ref()
            .is_some_and(|tag| tag.exchange == exchange && tag.market == chart.market)
    {
        return Some(chart.market.clone());
    }
    let market = &chart.market;
    if market.is_empty() {
        return market_there(chart, exchange);
    }
    if market.contains(':') != is_group(exchange) {
        return None;
    }
    let rules = naming(exchange);
    let parts = split_market(market, rules);
    let (base, quote) = (parts.base, parts.quote);
    let spelled = match rules {
        // An exchange the directory does not name: whatever it calls them.
        Exchange::Unknown => true,
        Exchange::Hyperliquid => {
            let spot = market.contains(['@', '/']);
            let bare = split_market(market, Exchange::Unknown);
            let is_spot = venue_of_key(exchange).is_some_and(|venue| venue.is_spot());
            spot == is_spot && (spot || (bare.quote.is_empty() && !bare.is_dated()))
        }
        _ if market.contains(['@', '/', ':']) => false,
        Exchange::Bybit if quote.is_empty() => base.ends_with("PERP") && !base.contains(['_', '-']),
        Exchange::Okx => {
            let is_spot =
                venue_of_key(exchange).is_some_and(|venue| venue.kind == MarketKind::Spot);
            !quote.is_empty() && is_spot == (market.matches('-').count() == 1)
        }
        // Dated contracts settled in dollars and in coins differ by nothing else.
        _ if parts.is_dated() => (rules == Exchange::BinanceCoinM) == (quote == "USD"),
        _ => {
            // A quote the parser does not know (`BTCEUR`) Moonbot's own name of the market tells.
            let (told, _) = chart.name.split_once('-').unwrap_or_default();
            let known = [(base, quote), (&*chart.coin, told)];
            known.into_iter().any(|(base, quote)| {
                !quote.is_empty()
                    && market_names_for(base, quote, rules).any(|name| name == *market)
            })
        }
    };
    spelled.then(|| market.clone())
}

/// What the chart's coin is called on another exchange.
fn market_there(chart: &Chart, exchange: &str) -> Option<String> {
    let (base, quote) = base_and_quote(chart);
    if base.is_empty() || is_group(exchange) {
        return None;
    }
    let venue = venue_of_key(exchange);
    let mut names = market_names_for(&base, &quote, naming(exchange));
    let first = names.next()?;
    match venue {
        // Its perpetual is spelled first.
        Some(venue) if venue.brand == Brand::Okx && venue.is_spot() => names.next(),
        // A spot pair there is known by a number.
        Some(venue) if venue.brand == Brand::Hyperliquid && venue.is_spot() => None,
        _ => Some(first),
    }
}

#[cfg(test)]
mod tests;
