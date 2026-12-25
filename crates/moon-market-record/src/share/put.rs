//! Putting what was found in files into the stores: the one way in, whatever the files came by.
//!
//! The file's cover less what the store holds is what is added, cut at the millisecond beside it,
//! so that a joined tape has no print twice and no millisecond missing; what is held stays as it
//! is. Prints are never compared one by one: a [`Tick`] has no number
//! of the exchange's.
//!
//! Everything is weighed first, against the terminal's own prices ([`super::fit`]) and against the
//! room there is, and only then is the first print written. Then a stretch at a time: its prints in
//! one transaction, its candles in another. Stopped or broken off, whole stretches are left, and the
//! same files again add only what is missing.

use std::collections::HashMap;

use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::Tick;

use super::bin::{BadFile, Chart, checksum};
use super::fit::Check;
use super::fold;
use super::look::{Found, Hints, Look, chart_of, check, own_market, shifted};
use super::pack::Given;
use super::{Step, Stores, Stretch, Watch, patient};
use crate::candles::ChartCandle;
use crate::kline::cache::{KIND_5M_MS, KlineCache, MergeItem, RING_5M_KIND};
use crate::store::tiles::TileSource;
use crate::store::trade::{AddError, CleaningHold, packed_bytes};

/// What the user said of an item whose file does not say it itself: whatever [`Found`] has as
/// [`Said::Known`](super::Said::Known) needs no word here, and none is looked at.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// Its place in [`Look::items`]. An item without an answer is not put in.
    pub item: usize,
    /// The exchange, by its key.
    pub exchange: Option<String>,
    /// The file's clock, minutes east of UTC.
    pub clock: Option<i32>,
}

/// Why a stretch is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// The file cannot be read.
    File(BadFile),
    /// The exchange has to be told.
    NoExchange,
    /// The clock has to be told.
    NoClock,
    /// No zone is so far from UTC, or such a part of an hour.
    BadClock,
    /// That exchange calls no market so.
    OtherExchange,
    /// On that clock the tape is from the future.
    Future,
    /// The prices are not that market's of that time.
    Differs(Option<super::Better>),
    /// A store refused it or did not answer.
    Store(String),
}

/// What became of a stretch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing of it was held.
    New,
    /// A part of it was held; this much was added.
    Completed { added_ms: i64 },
    /// All of it was held.
    AlreadyThere,
    /// It was not put in.
    Refused(Why),
}

/// One item with what became of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    /// Its place in [`Look::items`].
    pub item: usize,
    pub outcome: Outcome,
    /// What the tape is now, by the file's own bounds: one stretch, more of a file with a silence
    /// nobody can vouch for, none of one refused.
    pub stretches: Vec<Stretch>,
    /// Prints added.
    pub prints: usize,
    /// Whether the prices were held against the terminal's own.
    pub checked: bool,
    /// Whether candles came with it and the store has all of them now. A tape without them is a tape, but
    /// a run over it starts without a history.
    pub candles: bool,
}

/// What putting files in would do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Weighed {
    /// As [`Put::placed`], of what is not done yet.
    pub placed: Vec<Placed>,
    /// Bytes the tape store would grow by.
    pub adds_bytes: i64,
    /// Bytes it can grow by before older tapes would have to go.
    pub room_bytes: i64,
}

/// What was put in.
///
/// Until a saved collection names the stretches nothing else does, and the next cleaning of the
/// tape store would take them for nobody's. So the cleaning is held off for as long as
/// [`Self::cleaning`] lives: save the collection first, then let go of it.
#[must_use = "the tapes are safe from the store's cleaning only while this lives"]
#[derive(Debug)]
pub struct Put {
    pub placed: Vec<Placed>,
    /// Bytes the tape store was to grow by.
    pub adds_bytes: i64,
    /// Whether it was stopped before the last one.
    pub stopped: bool,
    /// Holds every cleaning of the tape store off, its size ceiling included.
    pub cleaning: CleaningHold,
}

/// The items by what became of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub new: usize,
    pub completed: usize,
    pub already_there: usize,
    pub refused: usize,
    /// Prints added in all.
    pub prints: usize,
}

/// Why nothing was put in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PutError {
    /// It does not fit without dropping older tapes.
    NoRoom { adds_bytes: i64, room_bytes: i64 },
    /// It was stopped before the first was written.
    Stopped,
    /// The tape store does not answer.
    NoStore,
}

impl std::fmt::Display for PutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoRoom {
                adds_bytes,
                room_bytes,
            } => write!(
                f,
                "the files take {adds_bytes} bytes and there is room for {room_bytes}"
            ),
            Self::Stopped => f.write_str("stopped"),
            Self::NoStore => f.write_str("the tape store does not answer"),
        }
    }
}

impl std::error::Error for PutError {}

impl Put {
    /// The stretches as they now stand, each once.
    pub fn stretches(&self) -> Vec<Stretch> {
        let mut seen = std::collections::HashSet::new();
        let all = self.placed.iter().flat_map(|placed| &placed.stretches);
        all.filter(|stretch| seen.insert(*stretch))
            .cloned()
            .collect()
    }

    /// The items counted, for one sentence.
    pub fn totals(&self) -> Totals {
        let mut totals = Totals::default();
        for placed in &self.placed {
            *match placed.outcome {
                Outcome::New => &mut totals.new,
                Outcome::Completed { .. } => &mut totals.completed,
                Outcome::AlreadyThere => &mut totals.already_there,
                Outcome::Refused(_) => &mut totals.refused,
            } += 1;
            totals.prints += placed.prints;
        }
        totals
    }
}

/// Where a chart belongs, by its own word or the user's.
struct Place {
    exchange: String,
    market: String,
    /// Its clock, minutes east of UTC.
    minutes: i32,
}

impl Place {
    fn of(chart: &Chart, found: &Found, answer: &Answer) -> Result<Self, Why> {
        let exchange = found.exchange.known().or(answer.exchange.as_ref());
        let exchange = exchange.cloned().ok_or(Why::NoExchange)?;
        let minutes = found.clock.known().copied().or(answer.clock);
        let minutes = minutes.ok_or(Why::NoClock)?;
        if minutes.abs() > 14 * 60 || minutes % 15 != 0 {
            return Err(Why::BadClock);
        }
        let market = own_market(chart, &exchange).ok_or(Why::OtherExchange)?;
        Ok(Self {
            exchange,
            market,
            minutes,
        })
    }
}

/// A chart in its place and in UTC, ready to be filed.
struct Ready {
    exchange: String,
    market: String,
    covered: Coverage,
    prints: Vec<Tick>,
}

impl Ready {
    fn new(chart: Chart, place: Place, now_ms: i64) -> Result<Self, Why> {
        // Two computers' clocks differ, and the store must not hold a second that has not come.
        const CLOCKS_DIFFER_MS: i64 = 5 * 60_000;
        let covered = shifted(&chart.covered, place.minutes);
        if covered
            .hull()
            .is_none_or(|(_, to_ms)| to_ms > now_ms + CLOCKS_DIFFER_MS)
        {
            return Err(Why::Future);
        }
        let mut prints = chart.prints;
        for tick in &mut prints {
            tick.time_ms -= f64::from(place.minutes) * 60_000.0;
        }
        Ok(Self {
            exchange: place.exchange,
            market: place.market,
            covered: covered.clip(&Coverage::one((i64::MIN, now_ms))),
            prints,
        })
    }

    fn stretches(&self) -> Vec<Stretch> {
        (self.covered.spans().iter())
            .map(|&(from_ms, to_ms)| Stretch {
                exchange: self.exchange.clone(),
                market: self.market.clone(),
                from_ms,
                to_ms,
            })
            .collect()
    }

    fn outcome(&self, added: &Coverage) -> Outcome {
        if added.is_empty() {
            Outcome::AlreadyThere
        } else if *added == self.covered {
            Outcome::New
        } else {
            Outcome::Completed {
                added_ms: added.width_ms(),
            }
        }
    }
}

/// Reads the charts of a look one after another, each file opened once for its charts in a row.
struct Reader<'a> {
    look: &'a Look,
    now_ms: i64,
    open: Option<(usize, Given)>,
}

impl<'a> Reader<'a> {
    fn new(look: &'a Look) -> Self {
        Self {
            look,
            now_ms: crate::clock::now_unix_ms_i64(),
            open: None,
        }
    }

    /// The chart that was looked at, and no other that lies in its place since, with what was found
    /// of it.
    fn chart(&mut self, item: usize) -> Result<(Chart, &'a Found), BadFile> {
        let item = self.look.items.get(item).ok_or(BadFile::Changed)?;
        let found = item.found.as_ref().map_err(BadFile::clone)?;
        let (path, at) = item.at;
        if self.open.as_ref().is_none_or(|&(open, _)| open != path) {
            self.open = None;
            self.open = Some((path, Given::open(&self.look.paths[path])?));
        }
        let given = self.open.as_mut().map(|(_, given)| given);
        let given = given
            .filter(|given| at < given.len())
            .ok_or(BadFile::Changed)?;
        let (bytes, tag) = given.chart(at)?;
        if checksum(&bytes) != item.crc {
            return Err(BadFile::Changed);
        }
        Ok((chart_of(&bytes, tag, self.now_ms)?, found))
    }

    /// The candles that came with the last chart, for a stretch of it.
    fn candles(&mut self, stretch: &Stretch) -> Vec<(String, u32, Vec<ChartCandle>)> {
        let given = self.open.as_mut().map(|(_, given)| given);
        given
            .and_then(|given| given.candles(&stretch.exchange, self.now_ms))
            .map(|candles| candles.of(stretch))
            .unwrap_or_default()
    }
}

fn refused(item: usize, why: Why) -> Placed {
    Placed {
        item,
        outcome: Outcome::Refused(why),
        stretches: Vec::new(),
        prints: 0,
        checked: false,
        candles: false,
    }
}

/// Say what putting files in would do, without doing it.
///
/// Args:
///     look: What was found.
///     answers: What the user said, an answer an item that is to be put in.
///     hints: What to offer where the prices do not fit.
///     stores: Where it would go.
///     watch: Shown each item; `false` stops.
pub fn weigh(
    look: &Look,
    answers: &[Answer],
    hints: &Hints<'_>,
    stores: &Stores,
    watch: Watch<'_>,
) -> Result<Weighed, PutError> {
    let room_bytes = stores.trades.room().ok_or(PutError::NoStore)?;
    let mut reader = Reader::new(look);
    let mut placed = Vec::with_capacity(answers.len());
    let mut adds_bytes = 0;
    // What the items before one bring is there for it, as it will be when they are put in.
    let mut brought = Brought::new();
    for (done, answer) in answers.iter().enumerate() {
        let total = answers.len();
        if !watch(Step { done, total }) {
            return Err(PutError::Stopped);
        }
        let weighed = (reader.chart(answer.item).map_err(Why::File)).and_then(|(chart, found)| {
            let place = Place::of(&chart, found, answer)?;
            weigh_one(
                chart,
                place,
                answer.item,
                &mut brought,
                reader.now_ms,
                hints,
                stores,
            )
        });
        placed.push(match weighed {
            Ok((bytes, weighed)) => {
                adds_bytes += bytes;
                weighed
            }
            Err(why) => refused(answer.item, why),
        });
    }
    Ok(Weighed {
        placed,
        adds_bytes,
        room_bytes,
    })
}

/// The cover the items weighed so far bring, by exchange and market.
type Brought = HashMap<(String, String), Coverage>;

/// One item: the bytes it adds, and what would become of it.
fn weigh_one(
    chart: Chart,
    place: Place,
    item: usize,
    brought: &mut Brought,
    now_ms: i64,
    hints: &Hints<'_>,
    stores: &Stores,
) -> Result<(i64, Placed), Why> {
    let silent = || Why::Store("no answer".into());
    let (exchange, market) = (&place.exchange, &place.market);
    let check = check(&chart, exchange, market, place.minutes, hints, stores);
    let check = check.ok_or_else(silent)?;
    if let Check::Differs(better) = check {
        return Err(Why::Differs(better));
    }
    let ready = Ready::new(chart, place, now_ms)?;
    let (exchange, market) = (&ready.exchange, &ready.market);
    let (from_ms, to_ms) = ready.covered.hull().ok_or(Why::Future)?;
    let held = stores
        .trades
        .held(exchange, market, from_ms, to_ms)
        .ok_or_else(silent)?;
    let brought = brought
        .entry((exchange.clone(), market.clone()))
        .or_default();
    let added = ready.covered.minus(&held).minus(brought);
    ready
        .covered
        .spans()
        .iter()
        .for_each(|&span| brought.add(span));
    let inside = |tick: &&Tick| added.contains_ms(tick.time_ms as i64);
    let placed = Placed {
        item,
        outcome: ready.outcome(&added),
        stretches: ready.stretches(),
        prints: ready.prints.iter().filter(inside).count(),
        checked: check == Check::Agrees,
        candles: false,
    };
    Ok((packed_bytes(&ready.prints, &added), placed))
}

/// Put files into the stores: only what is missing there, and nothing where they would not fit.
///
/// A collection is made of [`Put::stretches`] after this has returned, and the answer is kept until
/// the collection is saved ([`Put::cleaning`]).
///
/// Args:
///     As [`weigh`]; the items are shown twice, weighed and then written. Stopped among the first,
///     nothing is written; among the second, what is written stays.
pub fn put(
    look: &Look,
    answers: &[Answer],
    hints: &Hints<'_>,
    stores: &Stores,
    watch: Watch<'_>,
) -> Result<Put, PutError> {
    // Before anything is asked of the store: what it says it holds, it goes on holding.
    let cleaning = stores.trades.hold_cleaning();
    let total = answers.len() * 2;
    let weighed = weigh(look, answers, hints, stores, &|step| {
        watch(Step {
            done: step.done,
            total,
        })
    })?;
    let Weighed {
        placed,
        adds_bytes,
        room_bytes,
    } = weighed;
    // With the cleaning held off nothing keeps the store under its ceiling but this.
    if adds_bytes > room_bytes.max(0) {
        return Err(PutError::NoRoom {
            adds_bytes,
            room_bytes,
        });
    }
    let mut reader = Reader::new(look);
    let mut put = Put {
        placed: Vec::with_capacity(answers.len()),
        adds_bytes,
        stopped: false,
        cleaning,
    };
    for (at, (answer, weighed)) in answers.iter().zip(placed).enumerate() {
        if matches!(weighed.outcome, Outcome::Refused(_)) {
            put.placed.push(weighed);
            continue;
        }
        let done = answers.len() + at;
        if !watch(Step { done, total }) {
            put.stopped = true;
            break;
        }
        let placed = put_one(&mut reader, answer, &weighed, stores);
        put.placed
            .push(placed.unwrap_or_else(|why| refused(answer.item, why)));
    }
    let totals = put.totals();
    log::info!(
        "tapes put in: {} new, {} completed, {} already there, {} refused, {} print(s), {adds_bytes} bytes{}",
        totals.new,
        totals.completed,
        totals.already_there,
        totals.refused,
        totals.prints,
        if put.stopped { ", stopped" } else { "" }
    );
    Ok(put)
}

/// One item: its prints, then its candles: those that came with it and, where neither they nor the
/// store have one, those its prints make ([`fold`]).
fn put_one(
    reader: &mut Reader<'_>,
    answer: &Answer,
    weighed: &Placed,
    stores: &Stores,
) -> Result<Placed, Why> {
    let (chart, found) = reader.chart(answer.item).map_err(Why::File)?;
    let place = Place::of(&chart, found, answer)?;
    let lost = chart.lost;
    let mut ready = Ready::new(chart, place, reader.now_ms)?;
    let stretches = ready.stretches();
    let mut placed = Placed {
        stretches: stretches.clone(),
        prints: 0,
        ..weighed.clone()
    };
    // Also of one weighed as there already: another item may have been to bring it, and did not.
    let covered = ready.covered.clone();
    let prints = std::mem::take(&mut ready.prints);
    let (exchange, market) = (&*ready.exchange, &*ready.market);
    let folded = (stores.klines.as_ref()).map(|klines| {
        let whole = fold::whole(found.origin, lost, exchange, &covered, &prints);
        fold::fives(&prints, &whole, |ms| {
            close_before(klines, exchange, market, ms)
        })
    });
    let added = (stores.trades).add(exchange, market, covered, prints, TileSource::File);
    let added = added.map_err(|error: AddError| Why::Store(error.to_string()))?;
    placed.outcome = ready.outcome(&added.covered);
    placed.prints = added.prints;
    if let Some(klines) = &stores.klines {
        let mut items = Vec::new();
        let mut is_whole = true;
        for stretch in &stretches {
            for (market, kind_min, rows) in reader.candles(stretch) {
                if !may_fill(klines, &stretch.exchange, &market, kind_min, &rows) {
                    is_whole = false;
                    continue;
                }
                items.push(MergeItem {
                    exchange: stretch.exchange.clone(),
                    market,
                    kind_min,
                    rows,
                });
            }
        }
        let given = items.len();
        let rows = folded.unwrap_or_default();
        if !rows.is_empty() && may_fill(klines, exchange, market, 5, &rows) {
            items.push(MergeItem {
                exchange: exchange.to_owned(),
                market: market.to_owned(),
                kind_min: 5,
                rows,
            });
        }
        // The tape is in; without its candles it is a tape without candles, as many are. The given
        // ones go first: what is there is not written over.
        let stored = klines.fill_missing_confirmed(items);
        if stored.contains(&false) {
            log::warn!("tapes: the candles around a stretch were not stored");
        }
        placed.candles = given > 0 && is_whole && !stored[..given].contains(&false);
    }
    Ok(placed)
}

/// The last price of the five minutes that end at a moment, where the store has their candle.
fn close_before(klines: &KlineCache, exchange: &str, market: &str, ms: i64) -> Option<f32> {
    let read = || klines.read_range(exchange, market, 5, ms - KIND_5M_MS, ms - 1);
    patient(read)?.last().map(|row| row.close)
}

/// Whether candles may fill the store's holes ([`are_known`]). Why not goes to the log.
fn may_fill(
    klines: &KlineCache,
    exchange: &str,
    market: &str,
    kind_min: u32,
    rows: &[ChartCandle],
) -> bool {
    let why = match are_known(klines, exchange, market, kind_min, rows) {
        Some(true) => return true,
        Some(false) => "not its own",
        None => "not checked, the store did not answer",
    };
    log::warn!("tapes: the candles of {market} left out: {why}");
    false
}

/// Whether candles that came along are the market's, by those the store has at the same moments.
/// With none there is nothing to tell by, and they are taken as the tape was.
///
/// The core's ring is not asked: two cores fold it at other moments.
///
/// Returns:
///     `None` when the store did not answer.
fn are_known(
    klines: &KlineCache,
    exchange: &str,
    market: &str,
    kind_min: u32,
    rows: &[ChartCandle],
) -> Option<bool> {
    /// How far apart the ends of one candle may be: either may lack a print.
    const APART: f32 = 0.002;
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
        return Some(true);
    };
    if kind_min == RING_5M_KIND {
        return Some(true);
    }
    let (from, to) = (first.t_open_ms as i64, last.t_open_ms as i64);
    let read = || klines.read_range(exchange, market, kind_min, from, to);
    let own = patient(read)?;
    let near = |a: f32, b: f32| (a - b).abs() <= a.max(b) * APART;
    let (mut both, mut apart) = (0, 0);
    for row in rows {
        let at = own.partition_point(|own| own.t_open_ms < row.t_open_ms);
        if let Some(own) = own.get(at).filter(|own| own.t_open_ms == row.t_open_ms) {
            both += 1;
            apart += usize::from(!(near(own.high, row.high) && near(own.low, row.low)));
        }
    }
    Some(apart < 2 || apart * 5 <= both)
}

#[cfg(test)]
mod tests;
