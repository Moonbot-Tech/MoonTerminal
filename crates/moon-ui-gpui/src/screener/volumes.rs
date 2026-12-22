//! The least 24-hour volume a coin needs to be shown, by exchange: one set of numbers for every tab.
//!
//! The numbers live in the layout ([`ScreenerVolumes`]), and nowhere else: a tab reads them as it
//! filters, and the button both tabs have ([`popup`]) reads them again when its tab is back on
//! screen. Until the trader edits one there is no set, and each tab filters by the one number it had
//! before there were several ([`Volumes::untouched`]); the first edit, on either tab, starts the set
//! from that tab's number, and the older numbers have no say any more.
//!
//! The coin table compares the number with the turnover in the quote currency of the market, the
//! Levels tab with the turnover in dollars, each as it always did.

use moon_core::config::WindowLayout;
use moon_core::config::layout::ScreenerVolumes;
use moon_core::config::trade_sounds::exchange_key;
use moon_core::util::fmt::{DecimalPolicy, fixed_trimmed, parse_decimal};
use moon_core::venue::CoreVenue;

mod popup;

pub(super) use popup::{Home, VolumePopup, VolumesChanged, trigger_px};

/// What [`exchange_of`] gives for an exchange without a name.
const NAMELESS: &str = "other";
/// The numbers the slider snaps to, evenly spaced on it.
const TICKS: [f64; 10] = [0.0, 1e5, 5e5, 1e6, 5e6, 1e7, 5e7, 1e8, 5e8, 1e9];
/// The units a number is written in, largest first.
const UNITS: [(f64, &str); 3] = [(1e9, "b"), (1e6, "m"), (1e3, "k")];
/// The longest number the button prints as it is, in characters; a longer one keeps three digits.
const CAPTION_CHARS: usize = 5;

/// The floors a tab filters by.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Volumes {
    /// The tab's own number, for as long as the trader has not edited any.
    untouched: f64,
    shared: Option<ScreenerVolumes>,
}

impl Volumes {
    /// The floors as the layout holds them now, for a tab whose own number is `untouched`. A box took
    /// any text for that one: below zero, or not a number, it always was no floor.
    pub(super) fn saved(layout: &WindowLayout, untouched: f64) -> Self {
        let levels = layout.screener_levels.as_deref();
        Self {
            untouched: untouched.max(0.0),
            shared: levels.and_then(|levels| levels.volumes.clone()),
        }
    }

    /// The floor of an exchange ([`exchange_of`]). Zero is no floor.
    pub(super) fn floor(&self, exchange: &str) -> f64 {
        let shared = self.shared.as_ref();
        shared.map_or(self.untouched, |shared| shared.floor(exchange))
    }

    /// The floor of an exchange never seen before.
    pub(super) fn common(&self) -> f64 {
        let shared = self.shared.as_ref();
        shared.map_or(self.untouched, ScreenerVolumes::common)
    }

    /// Whether `self` and `next` hold a coin to the same floors: on the exchange `only`, on every one
    /// for `None`. The lock and the order of the edits do not count.
    pub(super) fn filter_alike(&self, next: &Self, only: Option<&str>) -> bool {
        let same = |exchange| self.floor(exchange) == next.floor(exchange);
        if let Some(only) = only {
            return same(only);
        }
        let named = [&self.shared, &next.shared].into_iter().flatten();
        self.common() == next.common() && named.flat_map(ScreenerVolumes::named).all(same)
    }

    /// The tab's own number.
    pub(super) fn untouched(&self) -> f64 {
        self.untouched
    }

    /// Whether each exchange may have a number of its own.
    fn unlocked(&self) -> bool {
        self.shared.as_ref().is_some_and(ScreenerVolumes::unlocked)
    }
}

/// The key the floor of a core's exchange goes by: `trade_sounds::exchange_key`, and one for all the
/// exchanges neither this build nor their cores have a name for, which share a line of the popup.
pub(super) fn exchange_of(venue: Option<&CoreVenue>) -> String {
    venue
        .filter(|venue| venue.is_nameable())
        .map_or_else(|| NAMELESS.to_string(), |venue| exchange_key(venue.id))
}

/// Change the shared floors in the layout, starting them from `untouched` when there are none yet.
fn edit(layout: &mut WindowLayout, untouched: f64, change: impl FnOnce(&mut ScreenerVolumes)) {
    let levels = layout.screener_levels.get_or_insert_default();
    change(
        levels
            .volumes
            .get_or_insert_with(|| ScreenerVolumes::starting(untouched)),
    );
}

/// What several exchanges have for a floor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Spread {
    /// One number, zero for none.
    Same(f64),
    /// Several, and the least of them.
    Differ(f64),
}

impl Spread {
    /// What `floors` come to; `Same(none)` when there are none of them.
    pub(super) fn of(floors: impl IntoIterator<Item = f64>, none: f64) -> Self {
        let mut floors = floors.into_iter();
        let first = floors.next().unwrap_or(none);
        floors.fold(Self::Same(first), |spread, floor| match spread {
            Self::Same(all) if all == floor => spread,
            Self::Same(least) | Self::Differ(least) => Self::Differ(least.min(floor)),
        })
    }

    /// What the button prints after its title.
    fn caption(self) -> String {
        match self {
            Self::Same(floor) => format!("≥ {}", caption_text(floor)),
            Self::Differ(least) => format!(">{} ≠", caption_text(least)),
        }
    }
}

/// The floor a field holds: `500`, `500k`, `1.5m`, `2b`, an empty one for none. `None` for a text
/// that is no number.
fn parse_floor(text: &str) -> Option<f64> {
    let text: String = text.to_lowercase().split_whitespace().collect();
    if text.is_empty() {
        return Some(0.0);
    }
    let units = [(['k', 'к'], 1e3), (['m', 'м'], 1e6), (['b', 'б'], 1e9)];
    let (digits, unit) = units
        .into_iter()
        .find_map(|(marks, unit)| Some((text.strip_suffix(marks)?, unit)))
        .unwrap_or((&text, 1.0));
    // The parser alone would take a sign, an exponent and "inf".
    if !digits
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b','))
    {
        return None;
    }
    parse_decimal(digits, DecimalPolicy::Finite)
        .map(|v| v * unit)
        .filter(|v| v.is_finite())
}

/// `floor` as a field holds it: [`parse_floor`] reads the very same number back.
pub(super) fn floor_text(floor: f64) -> String {
    UNITS
        .into_iter()
        .filter(|(unit, _)| floor >= *unit)
        .map(|(unit, mark)| format!("{}{mark}", fixed_trimmed(floor / unit, 2)))
        .find(|text| parse_floor(text) == Some(floor))
        .unwrap_or_else(|| format!("{floor}"))
}

/// `floor` as the button prints it: rounded when the number is a long one, the tooltip has it whole.
fn caption_text(floor: f64) -> String {
    let whole = floor_text(floor);
    if whole.len() <= CAPTION_CHARS {
        return whole;
    }
    let (unit, mark) = UNITS
        .into_iter()
        .find(|(unit, _)| floor >= *unit)
        .unwrap_or((1.0, ""));
    let decimals = match floor / unit {
        v if v >= 100.0 => 0,
        v if v >= 10.0 => 1,
        _ => 2,
    };
    format!("{}{mark}", fixed_trimmed(floor / unit, decimals))
}

/// Where `floor` stands on the slider, in ticks from its left end. One between two ticks stands
/// between them, by its logarithm; under the first number, which has none, by its share of it.
fn place_of(floor: f64) -> f32 {
    let last = TICKS.len() - 1;
    let passed = TICKS.partition_point(|tick| *tick <= floor).max(1) - 1;
    if passed == last {
        return last as f32;
    }
    let (low, high) = (TICKS[passed], TICKS[passed + 1]);
    let share = match low > 0.0 {
        true => (floor / low).ln() / (high / low).ln(),
        false => floor / high,
    };
    (passed as f64 + share) as f32
}

/// The tick a slider standing at `was` goes to when it reports `place`; `None` when it did not move. A
/// drag reports ticks. A notch of the wheel is a whole tick from where the slider stood, and from
/// between two of them the next tick is the one it passed.
fn tick_reached(was: f32, place: f32) -> Option<f32> {
    // The slider keeps a number of its own precision.
    let same = |a: f32, b: f32| (a - b).abs() < 1e-3;
    if same(was, place) {
        None
    } else if same(place, place.round()) {
        Some(place.round())
    } else if place > was {
        Some(place.floor())
    } else {
        Some(place.ceil())
    }
}

/// The number of the tick nearest to `place`.
fn floor_at(place: f32) -> f64 {
    let tick = place.round().clamp(0.0, (TICKS.len() - 1) as f32);
    TICKS[tick as usize]
}

#[cfg(test)]
mod tests;
