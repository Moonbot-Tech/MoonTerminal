//! What the files' side says, in the page's words.

use moon_core::market::share::{
    BadFile, Better, Look, Outcome, Placed, PutError, SaveError, Saved, Why,
};
use rust_i18n::t;

use super::super::card::exchange_label;
use super::{Landed, Told};
use crate::panels::chart::cut::file::{self, counted};

/// A clock by how far east of UTC it is.
pub(super) fn clock_label(minutes: i32) -> String {
    let (hours, rest) = (minutes.abs() / 60, minutes.abs() % 60);
    let sign = if minutes < 0 { '−' } else { '+' };
    match (minutes, rest) {
        (0, _) => "UTC".to_string(),
        (_, 0) => format!("UTC{sign}{hours}"),
        _ => format!("UTC{sign}{hours}:{rest:02}"),
    }
}

/// A file was written.
pub(super) fn saved(saved: Saved) -> Told {
    let (text, more) = file::saved(&saved);
    Told {
        text,
        more,
        bad: false,
        path: Some(saved.path),
    }
}

/// No file was written.
pub(super) fn unsaved(cause: SaveError) -> Told {
    let (text, more) = file::unsaved(&cause);
    Told {
        more,
        ..Told::bad(text)
    }
}

/// Why a file cannot be read.
pub(super) fn bad_file(why: &BadFile) -> String {
    let key = match why {
        BadFile::NotATape => "backtest_files.bad.not_a_tape",
        BadFile::NewerMoonbot(_) => "backtest_files.bad.newer_moonbot",
        BadFile::NewerTerminal => "backtest_files.bad.newer_terminal",
        BadFile::CutShort => "backtest_files.bad.cut_short",
        BadFile::Damaged => "backtest_files.bad.damaged",
        BadFile::NoPrints => "backtest_files.bad.no_prints",
        BadFile::TooLarge => "backtest_files.bad.too_large",
        BadFile::BadZip => "backtest_files.bad.zip",
        BadFile::Changed => "backtest_files.bad.changed",
        BadFile::Unreadable(cause) => {
            return t!("backtest_files.bad.unreadable", cause = cause).to_string();
        }
    };
    t!(key).to_string()
}

/// Why a stretch is refused.
pub(super) fn why(why: &Why) -> String {
    let key = match why {
        Why::File(bad) => return bad_file(bad),
        Why::NoExchange => "backtest_files.why.no_exchange",
        Why::NoClock => "backtest_files.why.no_clock",
        Why::BadClock => "backtest_files.why.bad_clock",
        Why::OtherExchange => "backtest_files.why.other_exchange",
        Why::Future => "backtest_files.why.future",
        Why::Differs(None) => "backtest_files.why.differs",
        Why::Differs(Some(better)) => {
            let fits = better_label(better);
            return t!("backtest_files.why.differs_fits", fits = fits).to_string();
        }
        Why::Store(cause) => {
            return t!("backtest_files.why.store", cause = cause).to_string();
        }
    };
    t!(key).to_string()
}

/// What would fit: a clock or an exchange, by its name.
pub(super) fn better_label(better: &Better) -> String {
    match better {
        Better::Clock(minutes) => clock_label(*minutes),
        Better::Exchange(exchange) => exchange_label(exchange),
    }
}

/// Everything that is not put in and why: the files nobody could read among it.
pub(super) fn refused(look: &Look, placed: &[Placed]) -> String {
    let unread = look
        .items
        .iter()
        .filter_map(|item| item.found.as_ref().err());
    let refused = placed.iter().filter_map(|placed| match &placed.outcome {
        Outcome::Refused(cause) => Some(why(cause)),
        _ => None,
    });
    counted(unread.map(bad_file).chain(refused))
}

/// Nothing was put in.
pub(super) fn not_put(cause: PutError) -> String {
    match cause {
        PutError::NoRoom {
            adds_bytes,
            room_bytes,
        } => no_room(adds_bytes, room_bytes),
        PutError::Stopped => t!("backtest_files.insert_stopped").to_string(),
        PutError::NoStore => t!("backtest_files.no_store").to_string(),
    }
}

/// The files do not fit.
pub(super) fn no_room(adds_bytes: i64, room_bytes: i64) -> String {
    let size = |bytes: i64| moon_tg::size_text(bytes.max(0) as u64);
    t!(
        "backtest_files.no_room",
        need = size(adds_bytes),
        room = size(room_bytes)
    )
    .to_string()
}

/// Files were put in, all of them or a part.
pub(super) fn landed(of: &Landed) -> Told {
    let (totals, mut parts) = (of.totals, Vec::new());
    if of.stopped {
        parts.push(t!("backtest_files.landed.stopped").to_string());
    }
    let counts = [
        ("backtest_files.landed.new", totals.new),
        ("backtest_files.landed.completed", totals.completed),
        ("backtest_files.landed.there", totals.already_there),
    ];
    for (key, n) in counts {
        if n > 0 {
            parts.push(t!(key, n = n).to_string());
        }
    }
    let what = parts.join(" · ");
    let text = match &of.set {
        None => t!("backtest_files.landed.none"),
        Some(set) => match &set.instead_of {
            None => t!("backtest_files.landed", name = set.name, what = what),
            Some((asked, error)) => t!(
                "backtest_files.landed.instead",
                asked = asked,
                error = error,
                name = set.name,
                what = what
            ),
        },
    };
    Told {
        text: text.to_string(),
        more: of.refused.clone(),
        bad: (of.set.as_ref()).is_none_or(|set| set.instead_of.is_some()),
        path: None,
    }
}
