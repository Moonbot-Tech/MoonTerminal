use std::collections::HashMap;
use std::io::{Cursor, Read, Write};
use std::sync::{Arc, Mutex};

use super::web::{Answer, Ask, Line, Web};
use super::*;
use crate::fetch::gate::ReplayGate;
use crate::fetch::rest::{FetchError, TradeCursor, TradePage};
use crate::venue::{Brand, MarketKind};
use moon_tape_model::tape::Side;

pub(super) type Pages =
    dyn Fn((i64, i64), Option<TradeCursor>) -> Result<TradePage, FetchError> + Send + Sync;

/// An archive and an exchange in memory, with their troubles to come.
#[derive(Default)]
pub(super) struct Fake {
    pub files: HashMap<String, Vec<u8>>,
    /// What the next requests get instead of an answer: a status, or a body cut after so many
    /// bytes, or no connection.
    pub troubles: Mutex<Vec<Trouble>>,
    pub asked: Mutex<Vec<(String, Ask)>>,
    pub pages: Option<Box<Pages>>,
}

#[derive(Clone, Copy)]
pub(super) enum Trouble {
    Status(u16, Option<u32>),
    Cut(usize),
    NoLine,
}

impl Web for Fake {
    fn ask(&self, url: &str, ask: Ask) -> Result<Answer, String> {
        self.asked.lock().unwrap().push((url.to_owned(), ask));
        let mut troubles = self.troubles.lock().unwrap();
        let trouble = (!troubles.is_empty()).then(|| troubles.remove(0));
        let answer = |status, retry_after_s, size, body| Answer {
            status,
            retry_after_s,
            size,
            body: Box::new(Cursor::new(body)),
        };
        let cut = match trouble {
            Some(Trouble::Status(status, wait)) => {
                return Ok(answer(status, wait, None, Vec::new()));
            }
            Some(Trouble::NoLine) => return Err("no line".into()),
            Some(Trouble::Cut(bytes)) => bytes,
            None => usize::MAX,
        };
        let Some(file) = self.files.get(url) else {
            return Ok(answer(404, None, None, Vec::new()));
        };
        let (status, mut body) = match ask {
            Ask::Size => (200, Vec::new()),
            Ask::Whole => (200, file.clone()),
            Ask::Range(from, to) => {
                let to = file.len().min(to as usize + 1);
                (206, file[from as usize..to].to_vec())
            }
        };
        body.truncate(cut);
        Ok(answer(status, None, Some(file.len() as u64), body))
    }

    fn page(
        &self,
        _: TradeRoute,
        _: &str,
        span: (i64, i64),
        cursor: Option<TradeCursor>,
    ) -> Result<TradePage, FetchError> {
        self.pages.as_ref().expect("no pages were expected")(span, cursor)
    }
}

/// A line to it, with three tries and no waiting.
pub(super) fn line(fake: Fake) -> (Line, Arc<Fake>) {
    let fake = Arc::new(fake);
    let line = Line {
        web: fake.clone(),
        gate: Box::leak(Box::new(ReplayGate::new())),
        waits: &[std::time::Duration::ZERO; 2],
        pages: 8,
        troubles: Default::default(),
    };
    (line, fake)
}

pub(super) fn venue(brand: Brand, kind: MarketKind) -> Venue {
    Venue { brand, kind }
}

/// Unix ms of a UTC moment written as in an address.
pub(super) fn at(text: &str) -> i64 {
    text.parse::<jiff::Timestamp>().unwrap().as_millisecond()
}

pub(super) fn tick(ms: i64) -> Tick {
    Tick {
        time_ms: ms as f64,
        price: 1.5,
        qty: 2.0,
        side: Side::Buy,
    }
}

pub(super) fn zip(text: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("trades.csv", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(text.as_bytes()).unwrap();
    zip.finish().unwrap().into_inner()
}

pub(super) fn gz(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    flate2::read::GzEncoder::new(text.as_bytes(), flate2::Compression::fast())
        .read_to_end(&mut out)
        .unwrap();
    out
}

/// Sizes that were not asked about are taken by the time: a month is no day.
#[test]
fn an_unknown_size_counts_by_its_time() {
    let file = |days: i64, bytes| Piece {
        from_ms: 0,
        to_ms: 0,
        source: Source::File(File {
            url: String::new(),
            from_ms: 0,
            to_ms: days * 86_400_000 - 1,
            bytes,
        }),
    };
    let plan = |pieces| Plan {
        venue: venue(Brand::Bybit, MarketKind::Spot),
        market: "SYNUSDT".into(),
        pieces,
    };
    let some = plan(vec![
        file(30, Some(300)),
        file(1, None),
        file(2, Some(20)),
        file(30, None),
    ]);
    assert_eq!((some.weight().bytes, some.weight().exact), (630, false));
    let all = plan(vec![file(30, Some(300)), file(1, Some(77))]);
    assert_eq!((all.weight().bytes, all.weight().exact), (377, true));
}
