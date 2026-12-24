//! Several charts in one `.zip`, with what a `.bin` has no place for.
//!
//! ```text
//! Demo_BTC 23-12-2026 14-05.bin     the charts, `super::bin`, one a stretch
//! Demo_BTC 23-12-2026 14-05 (2).bin
//! tapes.json                        what they are
//! candles 4-00000000.csv            the candles of an exchange around its stretches
//! ```
//!
//! `tapes.json`:
//!
//! ```json
//! {
//!   "format": "moonterminal-tapes",
//!   "version": 1,
//!   "name": "Shots of December",
//!   "clock": "UTC",
//!   "files": [{"file": "Demo_BTC 23-12-2026 14-05.bin", "version": 1, "exchange": "4:00000000",
//!              "market": "BTCUSDT", "coin": "BTC", "from": 1798034700000, "to": 1798035900000}],
//!   "candles": [{"file": "candles 4-00000000.csv", "exchange": "4:00000000", "btc": "BTCUSDT"}]
//! }
//! ```
//!
//! Moments are Unix milliseconds. A candle's row is `market,kind,open time,open,high,low,close,
//! volume,quote volume`; the kind is the timeframe in minutes, or the kline store's code of the
//! core's own ring, whose rows have no open and close ([`RING_5M_KIND`]). A zip of bare `.bin`s,
//! with no `tapes.json` in it, is read too.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use moon_tape_model::coverage::Coverage;
use moon_tape_model::ticks::deltas::{CANDLE_MS, LOOKBACK_MS, MINUTE_MS};
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use super::bin::{BadFile, TAG_VERSION, Tag};
use super::name::{Names, clean};
use super::{Stores, Stretch, patient};
use crate::candles::{BasePart, ChartCandle, merge_bases};
use crate::kline::cache::RING_5M_KIND;

/// The description's name in the archive.
const DESCRIPTION: &str = "tapes.json";
/// What the description calls itself.
const FORMAT: &str = "moonterminal-tapes";

/// The most charts one archive is read for.
pub(super) const MOST_FILES: usize = 5_000;
/// The largest chart. An exchange's busiest day is ten million prints, 160 MB.
pub(super) const LARGEST_BIN: u64 = 512 * 1024 * 1024;
/// The largest description and the largest candle file: five thousand stretches of coins all
/// different take half of it.
const LARGEST_TEXT: u64 = 512 * 1024 * 1024;
/// The most one archive may unpack to in all.
pub(super) const LARGEST_WHOLE: u64 = 4 * 1024 * 1024 * 1024;
/// How many times larger than packed an entry may get. Prints pack to a quarter, candles to a
/// fifth; a file of one repeated byte, to a thousandth.
const MOST_RATIO: u64 = 100;
/// What is unpacked before the ratio is looked at: a small entry may well be mostly the same.
const RATIO_FROM: u64 = 1024 * 1024;

/// What an archive says of itself.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Description {
    format: String,
    version: u32,
    #[serde(default)]
    name: String,
    clock: String,
    files: Vec<Described>,
    #[serde(default)]
    candles: Vec<CandleFile>,
}

/// One chart of the archive.
#[derive(Debug, Serialize, Deserialize)]
struct Described {
    file: String,
    #[serde(flatten)]
    tag: Tag,
}

/// The candles of one exchange.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct CandleFile {
    file: String,
    exchange: String,
    /// BTC's market there, when it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    btc: Option<String>,
}

/// Where the market of a run over a tape starts: the five-minute boundary at or before it.
fn boundary(from_ms: i64) -> i64 {
    from_ms.div_euclid(CANDLE_MS) * CANDLE_MS
}

/// The candles a run over a stretch reads: what of which market, by kind.
///
/// The coin's five minutes of the 25 h 5 min before the tape; BTC's of the same and through the
/// tape, and its minutes from where the run's market starts.
fn needs(stretch: &Stretch, btc: Option<&str>) -> Vec<(String, u32, (i64, i64))> {
    let boundary = boundary(stretch.from_ms);
    let before = boundary - LOOKBACK_MS;
    let mut needs = vec![(stretch.market.clone(), 5, (before, boundary - 1))];
    if let Some(btc) = btc.filter(|&btc| btc != stretch.market) {
        needs.push((btc.to_owned(), 5, (before, stretch.to_ms)));
        needs.push((btc.to_owned(), 1, (boundary, stretch.to_ms)));
    }
    needs
}

/// An archive being written.
pub(super) struct Pack<W: Write + Seek> {
    zip: ZipWriter<W>,
    given: Names,
    description: Description,
}

impl<W: Write + Seek> Pack<W> {
    pub(super) fn new(out: W, name: &str) -> Self {
        Self {
            zip: ZipWriter::new(out),
            given: Names::default(),
            description: Description {
                format: FORMAT.into(),
                version: TAG_VERSION,
                name: name.into(),
                clock: "UTC".into(),
                ..Description::default()
            },
        }
    }

    /// Begin an entry; what is written to the answer goes into it.
    fn start(&mut self, name: &str) -> std::io::Result<&mut ZipWriter<W>> {
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        self.zip.start_file(name, options)?;
        Ok(&mut self.zip)
    }

    /// Put a chart in; two of one name get a number.
    pub(super) fn chart(
        &mut self,
        name: &str,
        tag: Tag,
        write: impl FnOnce(&mut ZipWriter<W>) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let file = self.given.free(name);
        write(self.start(&file)?)?;
        self.description.files.push(Described { file, tag });
        Ok(())
    }

    /// Put in the candles of an exchange, everything its stretches need once, however many of them
    /// need it.
    ///
    /// Returns:
    ///     `false` when the candle store did not answer.
    pub(super) fn candles(
        &mut self,
        stores: &Stores,
        exchange: &str,
        btc: Option<String>,
        stretches: &[&Stretch],
        now_ms: i64,
    ) -> std::io::Result<bool> {
        let mut wanted: BTreeMap<(String, u32), Coverage> = BTreeMap::new();
        for (market, kind, span) in stretches.iter().flat_map(|s| needs(s, btc.as_deref())) {
            wanted.entry((market, kind)).or_default().add(span);
        }
        let file = self.given.free(&format!(
            "candles {}.csv",
            clean(&exchange.replace(':', "-"))
        ));
        let out = self.start(&file)?;
        writeln!(out, "{HEAD}")?;
        for ((market, kind), spans) in &wanted {
            for &span in spans.spans() {
                let Some(rows) = closed(stores, exchange, market, *kind, span, now_ms) else {
                    return Ok(false);
                };
                for (kind, row) in rows {
                    writeln!(
                        out,
                        "{market},{kind},{},{},{},{},{},{},{}",
                        row.t_open_ms as i64,
                        row.open,
                        row.high,
                        row.low,
                        row.close,
                        row.volume,
                        row.quote_volume
                    )?;
                }
            }
        }
        self.description.candles.push(CandleFile {
            file,
            exchange: exchange.to_owned(),
            btc,
        });
        Ok(true)
    }

    /// Write the description and end the archive.
    pub(super) fn finish(mut self) -> std::io::Result<W> {
        let description = serde_json::to_vec_pretty(&self.description)?;
        self.start(DESCRIPTION)?.write_all(&description)?;
        Ok(self.zip.finish()?)
    }
}

/// The first line of a candle file.
const HEAD: &str = "market,kind,open_time,open,high,low,close,volume,quote_volume";

/// The closed candles of a market the terminal holds over a span, each with its kind.
///
/// Five minutes are the exchange's own, or five whole minutes of its minutes. The core's ring goes
/// beside them under its own kind, whole: which way a row of it is drawn its neighbours decide.
///
/// Returns:
///     `None` when the store did not answer.
fn closed(
    stores: &Stores,
    exchange: &str,
    market: &str,
    kind: u32,
    (from_ms, to_ms): (i64, i64),
    now_ms: i64,
) -> Option<Vec<(u32, ChartCandle)>> {
    let Some(klines) = &stores.klines else {
        return Some(Vec::new());
    };
    let read = |kind: u32, span_ms: i64| {
        let mut rows = patient(|| klines.read_range(exchange, market, kind, from_ms, to_ms))?;
        rows.retain(|row| is_candle(row, span_ms) && row.t_open_ms as i64 + span_ms <= now_ms);
        Some(rows)
    };
    let minutes = read(1, MINUTE_MS)?;
    if kind == 1 {
        return Some(minutes.into_iter().map(|row| (1, row)).collect());
    }
    let bucket = |row: &ChartCandle| boundary(row.t_open_ms as i64);
    let whole: Vec<ChartCandle> = minutes
        .chunk_by(|a, b| bucket(a) == bucket(b))
        .filter(|rows| rows.len() as i64 == CANDLE_MS / MINUTE_MS)
        .flatten()
        .copied()
        .collect();
    let own = read(5, CANDLE_MS)?;
    let parts = [(&whole, MINUTE_MS), (&own, CANDLE_MS)];
    let mut fives = Vec::new();
    merge_bases(
        CANDLE_MS,
        &parts.map(|(rows, tf_ms)| BasePart { rows, tf_ms }),
        &mut fives,
    );
    let ring = read(RING_5M_KIND, CANDLE_MS)?;
    let ring = ring.into_iter().map(|row| (RING_5M_KIND, row));
    Some(fives.into_iter().map(|row| (5, row)).chain(ring).collect())
}

/// Whether a row is a candle of `span_ms`: on its bucket, of prices, the high the highest.
fn is_candle(row: &ChartCandle, span_ms: i64) -> bool {
    let prices = [row.open, row.high, row.low, row.close];
    let volumes = [row.volume, row.quote_volume];
    row.t_open_ms > 0.0
        && row.t_open_ms < i64::MAX as f64
        && (row.t_open_ms as i64) % span_ms == 0
        && prices
            .iter()
            .all(|price| price.is_finite() && *price > 0.0 && (row.low..=row.high).contains(price))
        && volumes
            .iter()
            .all(|volume| volume.is_finite() && *volume >= 0.0)
}

/// The candles an archive brings for one exchange.
#[derive(Debug, Default)]
pub(super) struct Candles {
    btc: Option<String>,
    /// By market and kind, ascending.
    rows: HashMap<(String, u32), Vec<ChartCandle>>,
}

impl Candles {
    /// Those of a stretch: what a run over it reads.
    pub(super) fn of(&self, stretch: &Stretch) -> Vec<(String, u32, Vec<ChartCandle>)> {
        let mut out = Vec::new();
        for (market, kind, (from_ms, to_ms)) in needs(stretch, self.btc.as_deref()) {
            let kinds = if kind == 5 {
                &[5, RING_5M_KIND][..]
            } else {
                &[1]
            };
            for &kind in kinds {
                let Some(rows) = self.rows.get(&(market.clone(), kind)) else {
                    continue;
                };
                let from = rows.partition_point(|row| (row.t_open_ms as i64) < from_ms);
                let to = rows.partition_point(|row| (row.t_open_ms as i64) <= to_ms);
                if from < to {
                    out.push((market.clone(), kind, rows[from..to].to_vec()));
                }
            }
        }
        out
    }

    /// Read a candle file, leaving out rows that are no closed candles.
    fn read(text: impl BufRead, btc: Option<String>, now_ms: i64) -> Self {
        let mut candles = Self {
            btc,
            ..Self::default()
        };
        for line in text.lines().map_while(Result::ok) {
            let Some((market, kind, row)) = parsed(&line) else {
                continue;
            };
            let span_ms = match kind {
                1 => MINUTE_MS,
                5 | RING_5M_KIND => CANDLE_MS,
                _ => continue,
            };
            if is_candle(&row, span_ms) && row.t_open_ms + span_ms as f64 <= now_ms as f64 {
                let key = (market.to_owned(), kind);
                candles.rows.entry(key).or_default().push(row);
            }
        }
        for rows in candles.rows.values_mut() {
            rows.sort_by(|a, b| a.t_open_ms.total_cmp(&b.t_open_ms));
        }
        candles
    }
}

/// One line of a candle file.
fn parsed(line: &str) -> Option<(&str, u32, ChartCandle)> {
    // From the right: a market's name is the only thing that could hold a comma.
    let mut cells = line.rsplitn(9, ',');
    let mut number = || cells.next()?.parse::<f32>().ok();
    let (quote_volume, volume) = (number()?, number()?);
    let (close, low, high, open) = (number()?, number()?, number()?, number()?);
    let t_open_ms = cells.next()?.parse::<i64>().ok()? as f64;
    let kind = cells.next()?.parse().ok()?;
    let row = ChartCandle {
        t_open_ms,
        open,
        high,
        low,
        close,
        volume,
        quote_volume,
    };
    Some((cells.next()?, kind, row))
}

/// A file somebody gave: a chart, or an archive of them.
pub(super) enum Given {
    Bin(File),
    Zip(Box<Archive>),
}

/// An archive opened for reading.
pub(super) struct Archive {
    zip: ZipArchive<BufReader<File>>,
    /// The charts in it, by their index.
    charts: Vec<usize>,
    description: Option<Description>,
    /// What may still be unpacked.
    left: u64,
    /// The candles of the exchange asked for last.
    candles: Option<(String, Candles)>,
}

fn unreadable(error: std::io::Error) -> BadFile {
    BadFile::Unreadable(error.to_string())
}

impl Given {
    /// Open a file. What it is its first bytes say, not its name.
    pub(super) fn open(path: &Path) -> Result<Self, BadFile> {
        let mut file = File::open(path).map_err(unreadable)?;
        let mut head = [0; 4];
        let read = (&mut file).take(4).read(&mut head).map_err(unreadable)?;
        file.seek(SeekFrom::Start(0)).map_err(unreadable)?;
        match &head[..read] {
            b"PK\x03\x04" => Archive::open(file).map(|zip| Self::Zip(Box::new(zip))),
            _ => Ok(Self::Bin(file)),
        }
    }

    /// How many charts there are.
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Bin(_) => 1,
            Self::Zip(zip) => zip.charts.len(),
        }
    }

    /// What the archive is called.
    pub(super) fn name(&self) -> Option<&str> {
        match self {
            Self::Bin(_) => None,
            Self::Zip(zip) => (zip.description.as_ref())
                .map(|description| description.name.as_str())
                .filter(|name| !name.is_empty()),
        }
    }

    /// The name of a chart inside an archive, to be shown and never to be opened.
    pub(super) fn chart_name(&mut self, at: usize) -> Option<String> {
        match self {
            Self::Bin(_) => None,
            Self::Zip(zip) => zip.entry_name(zip.charts[at]),
        }
    }

    /// The bytes of a chart, and what the archive says of it.
    pub(super) fn chart(&mut self, at: usize) -> Result<(Vec<u8>, Option<Tag>), BadFile> {
        match self {
            Self::Bin(file) => {
                file.seek(SeekFrom::Start(0)).map_err(unreadable)?;
                let mut bytes = Vec::new();
                let read = file.take(LARGEST_BIN + 1).read_to_end(&mut bytes);
                if read.map_err(unreadable)? as u64 > LARGEST_BIN {
                    return Err(BadFile::TooLarge);
                }
                Ok((bytes, None))
            }
            Self::Zip(zip) => {
                let index = zip.charts[at];
                let tag = zip.raw_name(index).and_then(|name| {
                    let mut files = zip.description.as_ref()?.files.iter();
                    files
                        .find(|file| file.file == name)
                        .map(|file| file.tag.clone())
                });
                Ok((zip.unpack(index, LARGEST_BIN)?, tag))
            }
        }
    }

    /// The candles the archive brings for an exchange. The last one's stay in memory, so stretches
    /// are best asked about exchange by exchange, the order they are written in.
    pub(super) fn candles(&mut self, exchange: &str, now_ms: i64) -> Option<&Candles> {
        let Self::Zip(zip) = self else {
            return None;
        };
        if zip
            .candles
            .as_ref()
            .is_none_or(|(held, _)| held != exchange)
        {
            zip.candles = None;
            let mut files = zip.description.as_ref()?.candles.iter();
            let file = files.find(|file| file.exchange == exchange)?.clone();
            let index =
                (0..zip.zip.len()).find(|&at| zip.raw_name(at).as_deref() == Some(&*file.file));
            let text = index
                .ok_or(BadFile::BadZip)
                .and_then(|at| zip.unpack(at, LARGEST_TEXT));
            let candles = match text {
                Ok(text) => Candles::read(&*text, file.btc, now_ms),
                // Kept as none: the next stretch need not unpack it again.
                Err(bad) => {
                    log::warn!("tapes: the candles of {exchange} cannot be read: {bad}");
                    Candles::default()
                }
            };
            zip.candles = Some((exchange.to_owned(), candles));
        }
        zip.candles.as_ref().map(|(_, candles)| candles)
    }

    /// Whether the archive has candles of an exchange, without unpacking them.
    pub(super) fn has_candles(&self, exchange: &str) -> bool {
        let Self::Zip(zip) = self else {
            return false;
        };
        let mut candles = zip.description.iter().flat_map(|d| &d.candles);
        candles.any(|file| file.exchange == exchange)
    }
}

impl Archive {
    fn open(mut file: File) -> Result<Self, BadFile> {
        let len = check_directory(&mut file)?;
        let zip = ZipArchive::new(BufReader::new(file)).map_err(|_| BadFile::BadZip)?;
        let mut archive = Self {
            zip,
            charts: Vec::new(),
            description: None,
            left: LARGEST_WHOLE,
            candles: None,
        };
        // Charts that share their bytes, or claim more than the file has, are a bomb's.
        let mut packed = 0_u64;
        for index in 0..archive.zip.len() {
            let entry = archive.zip.by_index_raw(index);
            packed = packed.saturating_add(entry.map_or(0, |entry| entry.compressed_size()));
        }
        if packed > len || archive.zip.len() > MOST_FILES * 2 {
            return Err(BadFile::TooLarge);
        }
        for index in 0..archive.zip.len() {
            let Some(name) = archive.raw_name(index) else {
                continue;
            };
            if name == DESCRIPTION {
                archive.description = Some(archive.described(index)?);
            } else if name.to_lowercase().ends_with(".bin") {
                archive.charts.push(index);
            }
        }
        if archive.charts.len() > MOST_FILES {
            return Err(BadFile::TooLarge);
        }
        if archive.charts.is_empty() {
            return Err(BadFile::NoPrints);
        }
        Ok(archive)
    }

    fn raw_name(&mut self, index: usize) -> Option<String> {
        let entry = self.zip.by_index_raw(index).ok()?;
        entry.name().ok().map(|name| name.into_owned())
    }

    /// The last part of an entry's name, without what a line of text cannot show.
    fn entry_name(&mut self, index: usize) -> Option<String> {
        let name = self.raw_name(index)?;
        name.rsplit(['/', '\\']).next().map(clean)
    }

    fn described(&mut self, index: usize) -> Result<Description, BadFile> {
        let text = self.unpack(index, LARGEST_TEXT)?;
        let json: serde_json::Value =
            serde_json::from_slice(&text).map_err(|_| BadFile::Damaged)?;
        if json["version"].as_u64() > Some(u64::from(TAG_VERSION)) {
            return Err(BadFile::NewerTerminal);
        }
        let mut read: Description = serde_json::from_value(json).map_err(|_| BadFile::Damaged)?;
        if read.format != FORMAT || read.clock != "UTC" {
            return Err(BadFile::Damaged);
        }
        read.name = clean(&read.name);
        Ok(read)
    }

    /// Unpack an entry, no more of it than `most` and than the archive may in all, and not when it
    /// grows as only a bomb does. The sizes the archive states are not relied on.
    fn unpack(&mut self, index: usize, most: u64) -> Result<Vec<u8>, BadFile> {
        let most = most.min(self.left);
        let mut entry = self.zip.by_index(index).map_err(|_| BadFile::BadZip)?;
        let packed = entry.compressed_size();
        let most = most.min(RATIO_FROM.max(packed.saturating_mul(MOST_RATIO)));
        let mut bytes = Vec::new();
        // The end of an entry is where its checksum is held against it.
        let read = (&mut entry).take(most + 1).read_to_end(&mut bytes);
        // Unpacked in vain is unpacked too.
        self.left = self.left.saturating_sub(bytes.len() as u64);
        read.map_err(|_| BadFile::Damaged)?;
        if bytes.len() as u64 > most {
            return Err(BadFile::TooLarge);
        }
        Ok(bytes)
    }
}

/// Refuse an archive whose directory alone would fill the memory, before it is read: the count of
/// its entries is in the last bytes of the file. The large form of the directory, which has a count
/// without a bound, is for more than this build takes.
///
/// Returns:
///     The length of the file.
fn check_directory(file: &mut File) -> Result<u64, BadFile> {
    /// The directory's last record, and the longest comment after it.
    const TAIL: u64 = 22 + u16::MAX as u64;
    const LAST_RECORD: &[u8] = b"PK\x05\x06";
    const LARGE_FORM: &[u8] = b"PK\x06\x07";
    let len = file.seek(SeekFrom::End(0)).map_err(unreadable)?;
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL)))
        .map_err(unreadable)?;
    let mut tail = Vec::new();
    file.take(TAIL).read_to_end(&mut tail).map_err(unreadable)?;
    file.seek(SeekFrom::Start(0)).map_err(unreadable)?;
    let records: Vec<&[u8]> = tail.windows(4).collect();
    let last = records.iter().rposition(|&record| record == LAST_RECORD);
    let last = last.ok_or(BadFile::BadZip)?;
    let count = tail.get(last + 10..last + 12).ok_or(BadFile::BadZip)?;
    let count = u16::from_le_bytes([count[0], count[1]]);
    // The charts, their description, a candle file an exchange, and whatever else came along.
    if records.contains(&LARGE_FORM) || usize::from(count) > MOST_FILES * 2 {
        return Err(BadFile::TooLarge);
    }
    Ok(len)
}

#[cfg(test)]
mod tests;
