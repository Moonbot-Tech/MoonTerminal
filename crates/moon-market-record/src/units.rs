//! What a stored quantity counts, and the coins it is.
//!
//! `Tick::qty` is the base coin for every reader, but the archive keeps a print as it was
//! answered. A core reports coins on every exchange, the contract ones included: held against the
//! turnover of the exchange's own candles on 2026-12-24, 129 minutes of OKX swaps, 250 of COIN-M
//! and 40 of Gate futures came out one to one. The public trade routes of those three report
//! contracts ([`crate::fetch::venue_caps::tick_qty_is_contracts`]). So the span's source names the
//! unit, and [`to_coins`] is the one place it is applied, on the way out of the archive.
//!
//! A [`TileSource::Station`] span came from a station that did not say which of its own sources
//! answered: about one in seven of the ones held then were in contracts, the rest in coins. There
//! the quantities themselves tell, by the lot they are whole numbers of, or nothing does.

use moon_tape_model::tape::Tick;

use crate::fetch::venue_caps::{TickValue, tick_value};
use crate::store::tiles::TileSource;
use crate::venue::{Brand, MarketKind, Venue, venue_of_key};

/// Fewest prints that show a count of contracts when a contract is a fraction of a coin: coins
/// happen to be whole contracts too in one print of twelve, in 0.2 % of runs of three (3 000 draws
/// from tapes known to be coins). A contract of many coins needs no such floor: coins there come
/// in lots a contract count fits in one print of fifteen, and six stored spans in seven are coins.
const ENOUGH_PRINTS: usize = 3;

/// Whether `value` is a whole number of `lot`s, at least one, as far as the `f32` it came from
/// can tell.
fn whole(value: f64, lot: f64) -> bool {
    let lots = value / lot;
    lots.round() >= 1.0 && (lots - lots.round()).abs() <= 1e-6 + lots * 2e-7
}

/// Whether the quantities of a span nobody named the unit of are coins; `None` when they do not
/// tell.
fn reads_as_coins(ticks: &[Tick], value: TickValue) -> Option<bool> {
    // A print of no size says nothing of the unit.
    let sized = || ticks.iter().filter(|tick| tick.qty > 0.0);
    let fit = |lot: f64| sized().all(|tick| whole(tick.qty.into(), lot));
    match value {
        TickValue::Base => Some(true),
        value if !tells_all(value) => None,
        TickValue::Unknown => None,
        // A contract of many coins: coins come in the coarser lot. Whole tens of contracts are
        // coins too: an exchange changes a contract's size, and those were traded under the
        // smaller one (Gate did it on four of the markets held on 2026-12-24).
        TickValue::LinearContracts {
            coins_per_contract: size,
            step,
        } if size > 1.0 => match (fit(10.0), fit(step)) {
            (true, _) => Some(true),
            (_, false) => Some(false),
            // Where a part of a contract can be ordered, a coin lot may be as fine as a whole
            // contract, and whole contracts are what was traded before the exchange allowed parts.
            (_, true) => (step >= size).then_some(true),
        },
        // A contract that is a fraction of a coin: contracts come in the coarser lot.
        TickValue::LinearContracts {
            coins_per_contract: size,
            step,
        } => match fit(step / size) {
            false => Some(true),
            true => (sized().count() >= ENOUGH_PRINTS).then_some(false),
        },
        // Contracts are whole; coins are whole contracts by their worth, and hardly ever whole
        // themselves.
        TickValue::InverseContracts { usd_per_contract } => {
            let worth = |tick: &Tick| f64::from(tick.qty) * f64::from(tick.price);
            if !fit(1.0) {
                Some(true)
            } else if sized().all(|t| whole(worth(t), usd_per_contract)) {
                None
            } else {
                Some(false)
            }
        }
    }
}

/// What a contract is worth on an exchange, when the core may not have said: an exchange whose
/// public route counts coins needs no core to tell so.
///
/// Args:
///     exchange_key: The exchange as the stores spell it (`"{code}:{dex:08x}"`).
///     told: What a core said, [`TickValue::Unknown`] when none did.
pub fn worth_on(exchange_key: &str, told: TickValue) -> TickValue {
    match told {
        TickValue::Unknown => tick_value(venue_of_key(exchange_key), None),
        told => told,
    }
}

/// The largest power of ten every quantity is a whole number of: the lot a tape shows, where it is
/// a power of ten. `None` without a quantity.
///
/// Taken too fine it costs nothing, too coarse it rounds real prints away: where no power fits, the
/// finest an `f32` tells is returned.
pub fn lot_of(quantities: impl Iterator<Item = f64> + Clone) -> Option<f64> {
    let quantities = quantities.filter(|&quantity| quantity > 0.0);
    let least = quantities.clone().fold(f64::INFINITY, f64::min);
    if !least.is_finite() {
        return None;
    }
    let coarsest = (least * (1.0 + 1e-6)).log10().floor() as i32;
    (coarsest - 8..=coarsest)
        .rev()
        .map(|power| 10f64.powi(power))
        .find(|&step| quantities.clone().all(|quantity| whole(quantity, step)))
        .or(Some(10f64.powi(coarsest - 8)))
}

/// Prints whose common lot is the contract's size and no accident: in 9 700 stored spans of coins,
/// from five prints up, it was the size every time.
const LOT_PRINTS: usize = 5;

/// Whether a market's own tapes can tell its contract ([`worth_by_tapes`]): Gate orders whole
/// contracts, the others that count them take parts of one.
pub fn tapes_tell(exchange_key: &str) -> bool {
    let gate = Venue {
        brand: Brand::Gate,
        kind: MarketKind::Futures,
    };
    venue_of_key(exchange_key) == Some(gate)
}

/// What a contract is worth by the market's own tapes, on an exchange where they can tell
/// ([`tapes_tell`]): for a coin no core lists, taken off the exchange as a rule.
///
/// A span in coins is whole in the contract's size and in nothing coarser. A core's spans are in
/// coins; of a station's, those whole in ones and no more may be contracts and are left aside. Held
/// against the 151 markets of a store that show a lot and are still listed, it was today's size on
/// 144 and an earlier one, since changed by the exchange, on seven.
///
/// Args:
///     spans: Spans of the market with who answered each.
///
/// Returns:
///     [`TickValue::Unknown`] where no span tells, or where two sizes stand side by side: the
///     exchange changed it, and which span was counted under which nobody says.
pub fn worth_by_tapes<'a>(spans: impl IntoIterator<Item = (TileSource, &'a [Tick])>) -> TickValue {
    let (mut cores, mut stations) = (Vec::new(), Vec::new());
    for (source, ticks) in spans {
        let sizes = ticks.iter().map(|tick| f64::from(tick.qty));
        if sizes.clone().filter(|size| *size > 0.0).count() < LOT_PRINTS {
            continue;
        }
        match (source, lot_of(sizes)) {
            (TileSource::Core, Some(lot)) => cores.push(lot),
            (TileSource::Station, Some(lot)) if lot != 1.0 => stations.push(lot),
            _ => {}
        }
    }
    let lots = if cores.is_empty() { stations } else { cores };
    let votes = |of: f64| lots.iter().filter(|lot| **lot == of).count();
    let Some(size) = lots.iter().copied().max_by_key(|&lot| votes(lot)) else {
        return TickValue::Unknown;
    };
    let others = lots.iter().filter(|lot| **lot != size);
    if others.map(|&lot| votes(lot)).any(|n| 4 * n >= votes(size)) {
        return TickValue::Unknown;
    }
    match size == 1.0 {
        true => TickValue::Base,
        false => TickValue::LinearContracts {
            coins_per_contract: size,
            step: size,
        },
    }
}

/// Whether a worth is enough to read a span nobody named the unit of.
pub fn tells_all(value: TickValue) -> bool {
    match value {
        TickValue::Unknown => false,
        TickValue::LinearContracts { step, .. } => step > 0.0,
        TickValue::Base | TickValue::InverseContracts { .. } => true,
    }
}

/// Turn the quantities of one stored span into coins.
///
/// Args:
///     ticks: The span's prints, all from one answer.
///     source: Who answered.
///     value: What a contract of this market's public route is worth.
///
/// Returns:
///     Whether the quantities are coins now. `false` leaves them as they were: their proportions
///     hold inside the span, and no absolute figure may be stated from them ([`clear_sizes`]).
pub fn to_coins(ticks: &mut [Tick], source: TileSource, value: TickValue) -> bool {
    let coins = are_coins(ticks, source, value);
    convert(ticks, coins, value)
}

/// [`to_coins`] for a part of a span: the whole of it tells the unit, so that no cut of it reads
/// otherwise.
///
/// Returns:
///     The prints of the part, and whether they are coins.
pub fn part_in_coins(
    span: &[Tick],
    source: TileSource,
    value: TickValue,
    (from_ms, to_ms): (i64, i64),
) -> (Vec<Tick>, bool) {
    let inside = |tick: &&Tick| (from_ms..=to_ms).contains(&(tick.time_ms as i64));
    let mut part: Vec<Tick> = span.iter().filter(inside).copied().collect();
    let sized = convert(&mut part, are_coins(span, source, value), value);
    (part, sized)
}

/// Whether a span's quantities are coins; `None` when nothing tells.
fn are_coins(span: &[Tick], source: TileSource, value: TickValue) -> Option<bool> {
    match source {
        // A file holds coins too: what is written out goes through here first.
        TileSource::Core | TileSource::File => Some(true),
        TileSource::Venue => Some(value == TickValue::Base),
        TileSource::Station | TileSource::Unknown(_) => reads_as_coins(span, value),
    }
}

/// Turn quantities into coins, given what they are. Nothing is sized as well as anything.
fn convert(ticks: &mut [Tick], coins: Option<bool>, value: TickValue) -> bool {
    if ticks.is_empty() {
        return true;
    }
    match (coins, value) {
        (Some(true), _) => true,
        (None, _) | (_, TickValue::Base | TickValue::Unknown) => false,
        (
            _,
            TickValue::LinearContracts {
                coins_per_contract, ..
            },
        ) => {
            for tick in ticks {
                tick.qty = (f64::from(tick.qty) * coins_per_contract) as f32;
            }
            true
        }
        (_, TickValue::InverseContracts { usd_per_contract }) => {
            for tick in ticks.iter_mut().filter(|tick| tick.price > 0.0) {
                tick.qty = (f64::from(tick.qty) * usd_per_contract / f64::from(tick.price)) as f32;
            }
            true
        }
    }
}

/// Drop quantities that could not be read as coins, for a reader that states or draws them: a print
/// of no size counts for nothing in a sum and keeps its price.
pub fn clear_sizes(ticks: &mut [Tick]) {
    ticks.iter_mut().for_each(|tick| tick.qty = 0.0);
}

#[cfg(test)]
mod tests;
