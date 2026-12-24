//! Writing stretches out: one as a `.bin`, several as a `.zip`.
//!
//! What is written goes beside its target under a name of its own and takes the target's name when
//! it is whole, so a file that is there is a file that is finished. One stretch is in memory at a
//! time.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::Tick;

use super::bin::{Sheet, Tag, write};
use super::name;
use super::pack::{LARGEST_BIN, LARGEST_WHOLE, MOST_FILES, Pack};
use super::{Step, Stores, Stretch, Watch, clip};
use crate::fetch::venue_caps::TickValue;
use crate::symbol::Exchange;
use crate::symbol::parse::split_market;
use crate::units::{to_coins, worth_on};

/// What to write.
pub struct Save<'a> {
    /// What the stretches are called together; empty for nothing.
    pub name: &'a str,
    pub stretches: &'a [Stretch],
    /// What a contract of the market is worth, for the exchanges whose prints count contracts.
    /// [`TickValue::Unknown`] when nobody can tell: such a stretch is left out, unless its prints
    /// are known to be in coins.
    pub worth: &'a dyn Fn(&Stretch) -> TickValue,
    /// BTC's market on an exchange, by its key.
    pub btc: &'a dyn Fn(&str) -> Option<String>,
}

/// Where to.
#[derive(Clone, Copy, Debug)]
pub enum To<'a> {
    /// Into this folder, under a name of the file's own, beside what is there.
    Folder(&'a Path),
    /// This file, which the user chose: one that is there is replaced.
    File(&'a Path),
}

/// Why a stretch was left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lacking {
    /// The store does not hold all of its prints.
    Tape {
        /// How much of it is held.
        held_ms: i64,
        of_ms: i64,
    },
    /// It is held, and nothing was traded in it.
    Quiet,
    /// Its prints count contracts, or may, and it is not known what one is worth: a connected core of
    /// the exchange tells.
    ContractSize,
    /// It holds more prints than a file is read with, or than are left for this archive.
    TooLarge,
    /// The store did not answer.
    Busy,
}

/// A file that was written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub path: PathBuf,
    /// How many stretches are in it.
    pub written: usize,
    /// Those that are not, by their place in [`Save::stretches`].
    pub left_out: Vec<(usize, Lacking)>,
    /// Whether the candles went along: a `.bin` has no place for them, and the candle store may not
    /// have answered.
    pub candles: bool,
    pub bytes: u64,
}

/// Why no file was written.
#[derive(Debug)]
pub enum SaveError {
    /// None of the stretches can be written.
    Nothing(Vec<(usize, Lacking)>),
    /// More stretches than an archive is read with: how many it may hold.
    TooMany(usize),
    /// It was stopped.
    Stopped,
    /// The disk refused.
    Disk(io::Error),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Nothing(_) => f.write_str("none of the stretches can be written"),
            Self::TooMany(most) => write!(f, "one file takes {most} stretches at most"),
            Self::Stopped => f.write_str("stopped"),
            Self::Disk(error) => write!(f, "the file cannot be written: {error}"),
        }
    }
}

impl std::error::Error for SaveError {}

impl From<io::Error> for SaveError {
    fn from(error: io::Error) -> Self {
        Self::Disk(error)
    }
}

impl Save<'_> {
    /// The name the file gets in a folder, and the one to offer the user.
    pub fn file_name(&self) -> String {
        match self.stretches {
            [one] => name::of_bin(coin(one).0, one.from_ms),
            _ => name::of_zip(self.name, crate::clock::now_unix_ms_i64()),
        }
    }
}

/// A market's coin and its quote currency, as far as its name tells.
fn coin(stretch: &Stretch) -> (&str, &str) {
    let code = stretch.exchange.split(':').next();
    let code = code.and_then(|code| code.parse().ok()).unwrap_or(u8::MAX);
    let parts = split_market(&stretch.market, Exchange::from_code(code));
    let quote = match parts.quote {
        // A Hyperliquid perpetual does not name it.
        "" => "USDC",
        quote => quote,
    };
    (parts.base, quote)
}

/// A file under a name of its own until it is whole; what is not kept is removed.
struct Draft(Option<PathBuf>);

impl Draft {
    fn in_folder(folder: &Path) -> io::Result<(Self, File)> {
        static DRAFTS: AtomicU32 = AtomicU32::new(0);
        let draft = DRAFTS.fetch_add(1, Ordering::Relaxed);
        let path = folder.join(format!("tapes-{}-{draft}.part", std::process::id()));
        let file = File::create(&path)?;
        Ok((Self(Some(path)), file))
    }

    fn keep_as(mut self, target: &Path) -> io::Result<()> {
        if let Some(path) = &self.0 {
            std::fs::rename(path, target)?;
        }
        self.0 = None;
        Ok(())
    }
}

impl Drop for Draft {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Write one stretch as a `.bin`, several as a `.zip`.
///
/// Args:
///     save: What.
///     to: Where to.
///     stores: Where from.
///     watch: Shown each stretch; `false` stops, and nothing is left behind.
pub fn save(
    save: &Save<'_>,
    to: To<'_>,
    stores: &Stores,
    watch: Watch<'_>,
) -> Result<Saved, SaveError> {
    if save.stretches.len() > MOST_FILES {
        return Err(SaveError::TooMany(MOST_FILES));
    }
    let folder = match to {
        To::File(path) => path.parent().unwrap_or(Path::new("")),
        To::Folder(folder) => folder,
    };
    std::fs::create_dir_all(folder)?;
    let (draft, file) = Draft::in_folder(folder)?;
    let mut left_out = Vec::new();
    let (file, written, candles) = match save.stretches {
        [one] => {
            let mut file = BufWriter::new(file);
            if !watch(Step { done: 0, total: 1 }) {
                return Err(SaveError::Stopped);
            }
            match Content::of(one, stores, save, LARGEST_BIN) {
                Ok(content) => content.write(one, &mut file)?,
                Err(lacking) => left_out.push((0, lacking)),
            }
            (file, 1 - left_out.len(), false)
        }
        several => {
            // The candles of an exchange are one file, so its stretches come together.
            let mut order: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
            for (at, stretch) in several.iter().enumerate() {
                order.entry(&stretch.exchange).or_default().push(at);
            }
            let mut pack = Pack::new(BufWriter::new(file), save.name);
            let (mut done, mut written, mut candles) = (0, 0, true);
            // An eighth is left for the candles.
            let mut room = LARGEST_WHOLE / 8 * 7;
            for (exchange, places) in order {
                let mut packed = Vec::new();
                for at in places {
                    let stretch = &several[at];
                    let total = several.len();
                    if !watch(Step { done, total }) {
                        return Err(SaveError::Stopped);
                    }
                    done += 1;
                    match Content::of(stretch, stores, save, room.min(LARGEST_BIN)) {
                        Ok(content) => {
                            room = room.saturating_sub(content.bytes());
                            let (coin, _) = coin(stretch);
                            let name = name::of_bin(coin, stretch.from_ms);
                            let tag = Tag::of(stretch, coin);
                            pack.chart(&name, tag, |out| content.write(stretch, out))?;
                            packed.push(stretch);
                        }
                        Err(lacking) => left_out.push((at, lacking)),
                    }
                }
                if !packed.is_empty() {
                    written += packed.len();
                    let now = crate::clock::now_unix_ms_i64();
                    let btc = (save.btc)(exchange);
                    candles &= pack.candles(stores, exchange, btc, &packed, now)?;
                }
            }
            (pack.finish()?, written, candles && stores.klines.is_some())
        }
    };
    left_out.sort_by_key(|&(at, _)| at);
    if written == 0 {
        return Err(SaveError::Nothing(left_out));
    }
    let mut file = file;
    file.flush()?;
    let bytes = file.get_ref().metadata()?.len();
    drop(file);
    let target = match to {
        To::File(path) => path.to_owned(),
        // Named now, when it is there to be seen by the next one.
        To::Folder(folder) => folder.join(name::free(&save.file_name(), |name| {
            folder.join(name).exists()
        })),
    };
    draft.keep_as(&target)?;
    log::info!(
        "tapes saved: {written} of {} stretch(es), {bytes} bytes",
        save.stretches.len()
    );
    Ok(Saved {
        path: target,
        written,
        left_out,
        candles,
        bytes,
    })
}

/// What of a stretch goes into its file.
struct Content {
    prints: Vec<Tick>,
    marks: Vec<(i64, f32)>,
}

impl Content {
    fn of(
        stretch: &Stretch,
        stores: &Stores,
        save: &Save<'_>,
        most_bytes: u64,
    ) -> Result<Self, Lacking> {
        let spans = stores.spans(stretch).ok_or(Lacking::Busy)?;
        let mut covered = Coverage::none();
        let mut prints = Vec::new();
        let worth = worth_on(&stretch.exchange, (save.worth)(stretch));
        for span in spans {
            // The whole span tells its unit, a cut of it may not.
            let mut span = span;
            let sized = to_coins(&mut span.ticks, span.source, worth);
            let (inside, mut ticks) = clip(span, stretch);
            if !sized && !ticks.is_empty() {
                return Err(Lacking::ContractSize);
            }
            // A print of nothing is none, and no player takes one.
            ticks.retain(|tick| tick.qty > 0.0 && tick.price > 0.0);
            prints.append(&mut ticks);
            for &span in inside.spans() {
                covered.add(span);
            }
        }
        let whole = (stretch.from_ms, stretch.to_ms);
        if !covered.contains(whole) {
            return Err(Lacking::Tape {
                held_ms: covered.width_ms(),
                of_ms: Coverage::one(whole).width_ms(),
            });
        }
        if prints.is_empty() {
            return Err(Lacking::Quiet);
        }
        let content = Self {
            prints,
            marks: marks(stretch, stores),
        };
        match content.bytes() > most_bytes {
            true => Err(Lacking::TooLarge),
            false => Ok(content),
        }
    }

    /// The size of the file it makes, but for a few hundred bytes counted as a few thousand.
    fn bytes(&self) -> u64 {
        16 * self.prints.len() as u64 + 12 * self.marks.len() as u64 + 8_192
    }

    fn write(&self, stretch: &Stretch, out: &mut impl Write) -> io::Result<()> {
        let (coin, quote) = coin(stretch);
        let sheet = Sheet {
            stretch,
            coin,
            quote,
            prints: &self.prints,
            marks: &self.marks,
        };
        write(out, &sheet)
    }
}

/// The recorded mark price of a stretch: the one it begins with, and every one it changed to.
/// Nothing where none is recorded: a tape without a mark is a tape.
fn marks(stretch: &Stretch, stores: &Stores) -> Vec<(i64, f32)> {
    let Some(path) = &stores.prices else {
        return Vec::new();
    };
    let Stretch {
        exchange,
        market,
        from_ms,
        to_ms,
    } = stretch;
    let read = crate::price::read_at(path, exchange, market, *from_ms, *to_ms);
    let spans = read.unwrap_or_else(|error| {
        log::warn!("tapes: the mark price of {market} cannot be read: {error}");
        Vec::new()
    });
    let mut marks: Vec<(i64, f32)> = Vec::new();
    for sample in spans.iter().flat_map(|span| &span.samples) {
        let (at, mark) = (sample.t_ms.max(*from_ms), sample.mark as f32);
        if at > *to_ms || !mark.is_finite() || mark <= 0.0 {
            continue;
        }
        match marks.last_mut() {
            // Of what came before the stretch, the last holds as it begins.
            Some(last) if last.0 == at => last.1 = mark,
            Some(last) if last.1 == mark => {}
            _ => marks.push((at, mark)),
        }
    }
    marks
}

#[cfg(test)]
mod tests;
