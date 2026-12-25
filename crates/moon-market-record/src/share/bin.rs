//! One market's chart as a `.bin` file.
//!
//! # The layout
//!
//! Little-endian and packed. A *text* is a `u16` count of UTF-16 units and the units; a *series* is
//! an `i32` count of rows and the rows. A *moment* is an `f64`: days since 1899-12-30, the time of
//! day in the fraction. The file does not say which zone its moments are in.
//!
//! | since | field | row, bytes |
//! |---|---|---|
//! | 1 | text: the market, quote first (`USDT-BTC`) | |
//! | 1 | `i32`: the version | |
//! | 10 | text: the coin | |
//! | 1 | series: tops of the book | 144 |
//! | 3 | series: the ticker's middle, about every two seconds | *price row* |
//! | 1 | series: the bot's own orders | 224 |
//! | 1 | two moments: the bounds of what the file is about | |
//! | 31 | `u8` 4: the bytes of a price in a print | |
//! | 1 | series: **prints**, in the order they came | 16: moment, `f32` price, `f32` quantity, negative for a sale; before 31, 32: moment, `f64` price, `f64` quantity, five bytes, `u8` 0 for a sale, two bytes |
//! | 2 | text: a channel | |
//! | 4…27 | the market's figures at one moment, 184 bytes in version 33 | |
//! | 12 | series: liquidations | 16, before 32: 40 |
//! | 14 | series: open interest | 16 |
//! | 19 | text: the exchange's own name of the market (`BTCUSDT`) | |
//! | 22 | `u8`, and if it is not 0, `i32` and, if that is above 1, 4600 bytes of averages | |
//! | 23 | two series: the average price, an unused one | *price row* |
//! | 24 | series: five-second buckets of what the prints no longer reach back to | 28, before 31: 48 |
//! | 26 | series: large orders | 24 |
//! | 28 | series: the mark price | *price row* |
//! | 29 | figures drawn on the chart | |
//! | 33 | prices of the coin elsewhere | |
//!
//! A *price row* is `f32` and a moment; before version 31 `f64` and a moment, before 9 40 bytes, the
//! moment last. Quantities are in coins.
//!
//! Only the prints are a tape. The buckets have no prints left in them, so the time they cover is
//! not covered by the file.
//!
//! # What the terminal adds
//!
//! After the last field the terminal appends a [`Tag`], which other readers never get to: which
//! exchange, which stretch exactly, that the clock is UTC, and a checksum. A file with one needs no
//! questions asked.

use std::io::{self, Write};

use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::{Side, Tick};
use serde::{Deserialize, Serialize};

use super::Stretch;

/// The newest version of the layout this build reads, and the one it writes.
const VERSION: i32 = 33;

/// The moment 1970-01-01 is.
const UNIX_EPOCH_DAY: f64 = 25_569.0;
const DAY_MS: f64 = 86_400_000.0;

/// No print is older than this, 2009-01-01: a moment before it is a broken one.
const EARLIEST_MS: i64 = 1_230_768_000_000;
/// How far ahead of now a moment may be: a zone is at most fourteen hours away, and clocks differ.
const AHEAD_MS: i64 = 48 * 3_600_000;

/// How far back a print may be stamped behind one that came before it. Prints of one market come
/// over several connections, seconds apart at worst; a moment further back is a broken one.
const BEHIND_MS: i64 = 60_000;

/// How far from the others the moment of a row left out is still believed.
const HOLE_MS: i64 = 3_600_000;

/// A silence longer than this is not taken for a quiet market: nobody can tell it from a bot that
/// was off, and a stretch that is called covered is never asked of the exchange again.
const SILENCE_MS: i64 = 6 * 3_600_000;

/// The ticker comes about every two seconds while the bot listens; a hole in it longer than this
/// is the bot not listening.
const DEAF_MS: i64 = 60_000;

/// Fewer prints than this in one piece are no tape: a player has nothing to play.
const FEWEST_PRINTS: usize = 10;

/// The longest text the layout is believed to hold: a market's name, a channel's.
const LONGEST_TEXT: usize = 256;

/// What ends a file with a [`Tag`], after the tag's length and the CRC-32 of everything before that.
const TAG_END: &[u8; 8] = b"MTTAPE\r\n";
/// The most bytes a tag takes.
const LONGEST_TAG: usize = 4096;

/// Why a file could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BadFile {
    /// Not a chart at all.
    NotATape,
    /// Written by a newer Moonbot, in a layout of this version.
    NewerMoonbot(i32),
    /// Written by a newer terminal.
    NewerTerminal,
    /// The file ends before its data do.
    CutShort,
    /// The data contradict themselves: broken rows, or not the bytes that were written.
    Damaged,
    /// Nothing in it is a tape: no prints, or too few in one piece.
    NoPrints,
    /// Larger than this build takes.
    TooLarge,
    /// A zip that is not readable as one.
    BadZip,
    /// The file is no longer the one that was looked at.
    Changed,
    /// The system could not read it.
    Unreadable(String),
}

impl std::fmt::Display for BadFile {
    /// Say it in a log; a page has its own words for each.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotATape => f.write_str("not a Moonbot chart"),
            Self::NewerMoonbot(version) => {
                write!(f, "written by a newer Moonbot (layout {version})")
            }
            Self::NewerTerminal => f.write_str("written by a newer terminal"),
            Self::CutShort => f.write_str("the file ends before its data do"),
            Self::Damaged => f.write_str("the file is damaged"),
            Self::NoPrints => f.write_str("there is no tape in it"),
            Self::TooLarge => f.write_str("the file is too large"),
            Self::BadZip => f.write_str("the zip cannot be read"),
            Self::Changed => f.write_str("the file changed since it was looked at"),
            Self::Unreadable(cause) => write!(f, "the file cannot be read: {cause}"),
        }
    }
}

impl std::error::Error for BadFile {}

/// What a stretch is: the terminal's own words at the end of a `.bin`, and a file's entry in the
/// description of a `.zip`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Tag {
    /// The layout of this record.
    pub version: u32,
    pub exchange: String,
    pub market: String,
    pub coin: String,
    /// First and last millisecond the prints are exhaustive over, Unix ms UTC.
    pub from: i64,
    pub to: i64,
}

/// The layout [`Tag`] and the zip's description are written in.
pub(super) const TAG_VERSION: u32 = 1;

/// One chart to be written.
pub(super) struct Sheet<'a> {
    pub stretch: &'a Stretch,
    pub coin: &'a str,
    /// The quote currency, for the market's name.
    pub quote: &'a str,
    /// Ascending, inside the stretch, quantities in coins.
    pub prints: &'a [Tick],
    /// The mark price where it changed, Unix ms.
    pub marks: &'a [(i64, f32)],
}

/// The CRC-32 of some bytes.
pub(super) fn checksum(bytes: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum()
}

/// Sums what goes through it.
struct Summed<'a, W> {
    out: &'a mut W,
    crc: flate2::Crc,
}

impl<W: Write> Write for Summed<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.out.write(bytes)?;
        self.crc.update(&bytes[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

fn put_text(out: &mut impl Write, text: &str) -> io::Result<()> {
    let units: Vec<u16> = text.encode_utf16().take(LONGEST_TEXT).collect();
    out.write_all(&(units.len() as u16).to_le_bytes())?;
    units
        .iter()
        .try_for_each(|unit| out.write_all(&unit.to_le_bytes()))
}

fn put_count(out: &mut impl Write, rows: usize) -> io::Result<()> {
    let rows = i32::try_from(rows).map_err(|_| io::ErrorKind::FileTooLarge)?;
    out.write_all(&rows.to_le_bytes())
}

/// A moment of the layout, on the clock `unix_ms` is on.
fn moment(unix_ms: f64) -> [u8; 8] {
    (UNIX_EPOCH_DAY + unix_ms / DAY_MS).to_le_bytes()
}

/// Write a chart, all of its moments in UTC, and the tag after it.
pub(super) fn write(out: &mut impl Write, sheet: &Sheet<'_>) -> io::Result<()> {
    let Sheet { stretch, coin, .. } = *sheet;
    let mut summed = Summed {
        out,
        crc: flate2::Crc::new(),
    };
    let to = &mut summed;
    put_text(to, &format!("{}-{coin}", sheet.quote))?;
    to.write_all(&VERSION.to_le_bytes())?;
    put_text(to, coin)?;
    // The book, the ticker, the orders: a player draws the ticker from the prints itself.
    (0..3).try_for_each(|_| put_count(to, 0))?;
    to.write_all(&moment(stretch.from_ms as f64))?;
    to.write_all(&moment(stretch.to_ms as f64))?;
    to.write_all(&[4])?;
    put_count(to, sheet.prints.len())?;
    for print in sheet.prints {
        let qty = match print.side {
            Side::Buy => print.qty,
            Side::Sell => -print.qty,
        };
        to.write_all(&moment(print.time_ms))?;
        to.write_all(&print.price.to_le_bytes())?;
        to.write_all(&qty.to_le_bytes())?;
    }
    put_text(to, "")?;
    to.write_all(&[0; 184])?;
    (0..2).try_for_each(|_| put_count(to, 0))?;
    put_text(to, &stretch.market)?;
    to.write_all(&[0])?;
    (0..4).try_for_each(|_| put_count(to, 0))?;
    put_count(to, sheet.marks.len())?;
    for &(unix_ms, price) in sheet.marks {
        to.write_all(&price.to_le_bytes())?;
        to.write_all(&moment(unix_ms as f64))?;
    }
    // Figures: their own version, and none of them. Prices elsewhere: a range, and none.
    to.write_all(&1_i32.to_le_bytes())?;
    put_count(to, 0)?;
    to.write_all(&[0; 4])?;
    put_count(to, 0)?;
    let tag = serde_json::to_vec(&Tag::of(stretch, coin))?;
    to.write_all(&tag)?;
    let crc = summed.crc.sum();
    out.write_all(&(tag.len() as u32).to_le_bytes())?;
    out.write_all(&crc.to_le_bytes())?;
    out.write_all(TAG_END)
}

impl Tag {
    /// What there is to say of a stretch.
    pub(super) fn of(stretch: &Stretch, coin: &str) -> Self {
        Self {
            version: TAG_VERSION,
            exchange: stretch.exchange.clone(),
            market: stretch.market.clone(),
            coin: coin.to_owned(),
            from: stretch.from_ms,
            to: stretch.to_ms,
        }
    }

    /// The tag at the end of a file, held against the bytes before it.
    ///
    /// Returns:
    ///     The tag with the length of what it is about, `None` for a file without one.
    fn read(file: &[u8]) -> Result<Option<(Self, usize)>, BadFile> {
        let Some(rest) = file.strip_suffix(TAG_END) else {
            return Ok(None);
        };
        let (rest, crc) = rest.split_last_chunk::<4>().ok_or(BadFile::Damaged)?;
        let (rest, len) = rest.split_last_chunk::<4>().ok_or(BadFile::Damaged)?;
        let len = u32::from_le_bytes(*len) as usize;
        let body = rest.len().checked_sub(len).filter(|_| len <= LONGEST_TAG);
        let body = body.ok_or(BadFile::Damaged)?;
        let tag: serde_json::Value =
            serde_json::from_slice(&rest[body..]).map_err(|_| BadFile::Damaged)?;
        if tag["version"].as_u64() > Some(u64::from(TAG_VERSION)) {
            return Err(BadFile::NewerTerminal);
        }
        let tag: Self = serde_json::from_value(tag).map_err(|_| BadFile::Damaged)?;
        if checksum(rest) != u32::from_le_bytes(*crc) {
            return Err(BadFile::Damaged);
        }
        Ok(Some((tag, body)))
    }
}

/// A chart as it was read, its moments on the file's own clock as if that were UTC.
#[derive(Clone, Debug)]
pub(super) struct Chart {
    /// The coin; empty before version 10.
    pub coin: String,
    /// The market, quote first.
    pub name: String,
    /// The exchange's own name of it; empty before version 19.
    pub market: String,
    /// What the file says of itself, when the terminal wrote it.
    pub tag: Option<Tag>,
    /// Whether it is a chart saved with a deal, and not a piece cut out of one.
    pub saved: bool,
    /// Ascending, all of them inside `covered`.
    pub prints: Vec<Tick>,
    /// Where the prints are all there were.
    pub covered: Coverage,
    /// How many points of the mark price there are.
    pub marks: usize,
    /// Rows left out: broken ones, and prints too few or too far apart to be a tape.
    pub left_out: usize,
    /// Whether prints are missing among those left out: any but the last moment's, which no file
    /// without a word of its bounds vouches for.
    pub lost: bool,
}

/// What is left of a file.
struct Rest<'a>(&'a [u8]);

/// The rows of a series.
struct Rows<'a> {
    bytes: &'a [u8],
    size: usize,
}

impl<'a> Rows<'a> {
    fn iter(&self) -> impl Iterator<Item = Rest<'a>> + use<'a> {
        self.bytes.chunks_exact(self.size).map(Rest)
    }

    fn len(&self) -> usize {
        self.bytes.len() / self.size
    }
}

impl<'a> Rest<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], BadFile> {
        let (taken, rest) = self.0.split_at_checked(count).ok_or(BadFile::CutShort)?;
        self.0 = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], BadFile> {
        let (taken, rest) = self.0.split_first_chunk().ok_or(BadFile::CutShort)?;
        self.0 = rest;
        Ok(*taken)
    }

    fn i32(&mut self) -> Result<i32, BadFile> {
        self.array().map(i32::from_le_bytes)
    }

    fn f32(&mut self) -> Result<f32, BadFile> {
        self.array().map(f32::from_le_bytes)
    }

    fn f64(&mut self) -> Result<f64, BadFile> {
        self.array().map(f64::from_le_bytes)
    }

    fn text(&mut self) -> Result<String, BadFile> {
        let units = usize::from(u16::from_le_bytes(self.array()?));
        if units > LONGEST_TEXT {
            return Err(BadFile::Damaged);
        }
        let units: Vec<u16> = (self.take(units * 2)?.chunks_exact(2))
            .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
            .collect();
        let text = String::from_utf16(&units).map_err(|_| BadFile::Damaged)?;
        if text.chars().any(char::is_control) {
            return Err(BadFile::Damaged);
        }
        Ok(text)
    }

    fn rows(&mut self, size: usize) -> Result<Rows<'a>, BadFile> {
        let count = usize::try_from(self.i32()?).map_err(|_| BadFile::Damaged)?;
        let bytes = count.checked_mul(size).ok_or(BadFile::CutShort)?;
        let bytes = self.take(bytes)?;
        Ok(Rows { bytes, size })
    }
}

/// Read a chart.
///
/// Args:
///     file: The whole file.
///     now_ms: The present, Unix ms: no print is from after it.
pub(super) fn read(file: &[u8], now_ms: i64) -> Result<Chart, BadFile> {
    let tag = Tag::read(file)?;
    let body = tag.as_ref().map_or(file, |&(_, body)| &file[..body]);
    let mut rest = Rest(body);
    // Up to the version anything may be anything: what does not look like a chart is none.
    let name = rest.text().map_err(|_| BadFile::NotATape)?;
    let version = rest.i32().map_err(|_| BadFile::NotATape)?;
    match version {
        1..=VERSION => {}
        // Moonbot has counted to thirty-three in ten years.
        34..=999 => return Err(BadFile::NewerMoonbot(version)),
        _ => return Err(BadFile::NotATape),
    }
    let since = |first: i32| version >= first;
    let coin = if since(10) {
        rest.text()?
    } else {
        String::new()
    };
    rest.rows(144)?;
    let price_row = if since(31) {
        12
    } else if since(9) {
        16
    } else {
        40
    };
    let ticker = if since(3) {
        Some(rest.rows(price_row)?)
    } else {
        None
    };
    let orders = rest.rows(224)?.len();
    rest.take(16)?;
    if since(31) && rest.array()? != [4_u8] {
        return Err(BadFile::Damaged);
    }
    let prints = rest.rows(if since(31) { 16 } else { 32 })?;
    if since(2) {
        rest.text()?;
    }
    let figures = [
        (4, 20),
        (5, 21),
        (6, 44),
        (7, 24),
        (8, 8),
        (11, 8),
        (15, 8),
        (20, 8),
        (21, 8),
        (25, 17),
        (27, 8),
        (16, 2),
        (17, 8),
    ];
    for (first, bytes) in figures {
        if since(first) {
            rest.take(bytes)?;
        }
    }
    if since(12) {
        rest.rows(if since(32) { 16 } else { 40 })?;
    }
    if since(14) {
        rest.rows(16)?;
    }
    let market = if since(19) {
        rest.text()?
    } else {
        String::new()
    };
    if since(22) && rest.array()? != [0_u8] && rest.i32()? > 1 {
        rest.take(4600)?;
    }
    if since(23) {
        rest.rows(price_row)?;
        rest.rows(price_row)?;
    }
    if since(24) {
        rest.rows(if since(31) { 28 } else { 48 })?;
    }
    if since(26) {
        rest.rows(24)?;
    }
    let marks = if since(28) {
        rest.rows(price_row)?.len()
    } else {
        0
    };
    // What is drawn on the chart and the prices elsewhere are nobody's tape.

    let latest_ms = now_ms.saturating_add(AHEAD_MS);
    let unix_ms = |moment: f64| {
        let unix_ms = ((moment - UNIX_EPOCH_DAY) * DAY_MS).round();
        (unix_ms >= EARLIEST_MS as f64 && unix_ms <= latest_ms as f64).then_some(unix_ms)
    };
    let mut ticks = Vec::with_capacity(prints.len());
    let mut newest = f64::NEG_INFINITY;
    // Where a broken row was: a print of that time is missing, so the time is not covered. A run of
    // them is one hole, by the moments they have; one without says only that the print was somewhere
    // between its neighbours.
    let mut holes = Vec::new();
    let mut run: Option<(f64, f64)> = None;
    let mut is_between = false;
    for mut row in prints.iter() {
        let moment = row.f64()?;
        let (price, qty) = if since(31) {
            (row.f32()?, row.f32()?)
        } else {
            let (price, qty) = (row.f64()? as f32, row.f64()? as f32);
            row.take(5)?;
            let sold = row.array()? == [0_u8];
            (price, if sold { -qty } else { qty })
        };
        // A print of nothing is none, and nothing is lost with it.
        if qty == 0.0 {
            continue;
        }
        let usable = price.is_finite() && price > 0.0 && qty.is_finite();
        let time_ms = unix_ms(moment).filter(|&at| usable && at >= newest - BEHIND_MS as f64);
        let Some(time_ms) = time_ms else {
            let near = newest - HOLE_MS as f64..=newest + HOLE_MS as f64;
            match unix_ms(moment).filter(|at| near.contains(at)) {
                Some(at) => {
                    let (from, to) = run.unwrap_or((at, at));
                    run = Some((from.min(at), to.max(at)));
                }
                None => is_between = true,
            }
            continue;
        };
        holes.extend(run.take().map(|(from, to)| (from as i64, to as i64)));
        if std::mem::take(&mut is_between) {
            holes.push((newest as i64 + 1, time_ms as i64 - 1));
        }
        newest = newest.max(time_ms);
        ticks.push(Tick {
            time_ms,
            price,
            qty: qty.abs(),
            side: if qty < 0.0 { Side::Sell } else { Side::Buy },
        });
    }
    let broken = prints.len() - ticks.len();
    // A row or two of nothing happens; a file where every hundredth is broken is a broken file.
    if broken * 100 > prints.len() {
        return Err(BadFile::Damaged);
    }
    ticks.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));

    let covered = match &tag {
        Some((tag, _)) => {
            let stretch = (tag.from, tag.to);
            if tag.from < EARLIEST_MS || tag.to > latest_ms {
                return Err(BadFile::Damaged);
            }
            let inside = |tick: &Tick| Coverage::one(stretch).contains_ms(tick.time_ms as i64);
            let ends = [ticks.first(), ticks.last()];
            if broken > 0 || !ends.into_iter().flatten().all(inside) || tag.market != market {
                return Err(BadFile::Damaged);
            }
            vouched_within(&ticks, stretch)
        }
        None => {
            let mut heard = Vec::new();
            for mut row in ticker.iter().flat_map(Rows::iter) {
                // The moment is the last eight bytes of a row in every version.
                row.take(price_row - 8)?;
                heard.extend(unix_ms(row.f64()?).map(|ms| ms as i64));
            }
            heard.sort_unstable();
            vouched(&ticks, &heard).minus(&Coverage::from_spans(holes))
        }
    };
    let read = ticks.len();
    let last = ticks.last().map_or(0.0, |tick| tick.time_ms);
    let before_last = ticks.partition_point(|tick| tick.time_ms < last);
    // A stretch the terminal states may be as quiet as it is; a piece of anything else is a tape or
    // it is not.
    let fewest = if tag.is_some() { 1 } else { FEWEST_PRINTS };
    let (covered, ticks) = pieces(&ticks, &covered, fewest);
    if ticks.is_empty() {
        return Err(BadFile::NoPrints);
    }
    Ok(Chart {
        coin,
        name,
        market,
        saved: orders > 0 || ticker.is_some_and(|ticker| ticker.len() > 0),
        left_out: broken + (read - ticks.len()),
        lost: broken > 0 || ticks.len() < before_last,
        prints: ticks,
        covered,
        marks,
        tag: tag.map(|(tag, _)| tag),
    })
}

/// The pieces of a cover that have prints enough, and their prints.
fn pieces(ticks: &[Tick], covered: &Coverage, fewest: usize) -> (Coverage, Vec<Tick>) {
    let mut kept = (Coverage::none(), Vec::with_capacity(ticks.len()));
    for &(from_ms, to_ms) in covered.spans() {
        let from = ticks.partition_point(|tick| (tick.time_ms as i64) < from_ms);
        let to = ticks.partition_point(|tick| (tick.time_ms as i64) <= to_ms);
        if to - from >= fewest {
            kept.0.add((from_ms, to_ms));
            kept.1.extend_from_slice(&ticks[from..to]);
        }
    }
    kept
}

/// A stated stretch without the silences nobody can vouch for, whoever states them: anyone can write
/// a tag, and a market that is called quiet for years is not asked about them again.
fn vouched_within(ticks: &[Tick], (from_ms, to_ms): (i64, i64)) -> Coverage {
    let mut covered = Coverage::one((from_ms, to_ms));
    let times = ticks.iter().map(|tick| tick.time_ms as i64);
    let mut before = from_ms;
    for at in times.chain([to_ms]) {
        if at - before > SILENCE_MS {
            covered = covered.minus(&Coverage::one((before + 1, at - 1)));
        }
        before = at;
    }
    covered
}

/// Where prints without a word of their bounds are all there were: from the first to the last, but
/// for the silences nobody can vouch for.
///
/// The last millisecond is left out: a file ends on a print, whatever else came with it. And that
/// print vouches for a minute before it at most: nothing after it tells whether its moment is right.
///
/// Args:
///     ticks: Ascending.
///     heard: When the ticker came, ascending; empty for a file without one.
fn vouched(ticks: &[Tick], heard: &[i64]) -> Coverage {
    let deaf: Vec<(i64, i64)> = (heard.windows(2))
        .map(|pair| (pair[0], pair[1]))
        .filter(|(from, to)| to - from > DEAF_MS)
        .collect();
    let was_deaf = |(from, to): (i64, i64)| {
        let next = deaf.partition_point(|&(_, back)| back <= from);
        to - from > DEAF_MS && deaf.get(next).is_some_and(|&(gone, _)| gone < to)
    };
    let mut covered = Coverage::none();
    let Some(last) = ticks.last().map(|tick| tick.time_ms as i64) else {
        return covered;
    };
    let ticks = &ticks[..ticks.partition_point(|tick| (tick.time_ms as i64) < last)];
    let mut start = 0;
    for at in 0..ticks.len() {
        let here = ticks[at].time_ms as i64;
        let next = (ticks.get(at + 1)).map_or(last, |tick| tick.time_ms as i64);
        let longest = if at + 1 == ticks.len() {
            DEAF_MS
        } else {
            SILENCE_MS
        };
        let silent = next - here > longest || was_deaf((here, next));
        if silent || at + 1 == ticks.len() {
            let to = if silent { here } else { last - 1 };
            covered.add((ticks[start].time_ms as i64, to));
            start = at + 1;
        }
    }
    covered
}

#[cfg(test)]
pub(super) mod tests;
