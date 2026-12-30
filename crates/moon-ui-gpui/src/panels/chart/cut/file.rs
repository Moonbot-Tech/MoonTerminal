//! What every place that saves tapes to a file shares: the stores it is written off, and what is
//! said of it. The Backtest page and the cut on a live chart write the same file and say the same.

use std::path::Path;

use moon_core::config::paths;
use moon_core::market::MarketDataSource;
use moon_core::market::share::{Lacking, Save, SaveError, Saved, Stores, Stretch};
use moon_core::market::trade_replay::trade_cache;
use moon_core::market::trade_replay::venue_caps::TickValue;
use rust_i18n::t;

/// The stores files are written from and put into; `None` without the tape store.
pub(crate) fn stores(source: &MarketDataSource) -> Option<Stores> {
    Some(Stores {
        trades: trade_cache::handle()?,
        klines: source.kline_cache(),
        prices: Some(paths::market_prices_db_path_no_create()).filter(|path| path.exists()),
    })
}

/// The name a file of these stretches is offered under.
pub(crate) fn offered(name: &str, stretches: &[Stretch]) -> String {
    let save = Save {
        name,
        stretches,
        worth: &|_| TickValue::Unknown,
        btc: &|_| None,
    };
    save.file_name()
}

/// Causes counted, the most common first, a line each.
pub(crate) fn counted(causes: impl Iterator<Item = String>) -> String {
    let mut told: Vec<(String, usize)> = Vec::new();
    for cause in causes {
        match told.iter_mut().find(|(known, _)| *known == cause) {
            Some((_, n)) => *n += 1,
            None => told.push((cause, 1)),
        }
    }
    told.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let lines: Vec<String> = (told.into_iter())
        .map(|(cause, n)| t!("backtest_files.left_out", n = n, why = cause).to_string())
        .collect();
    lines.join("\n")
}

fn lacking(why: &Lacking) -> String {
    let key = match why {
        Lacking::Tape { .. } => "backtest_files.lacking.tape",
        Lacking::Quiet => "backtest_files.lacking.quiet",
        Lacking::ContractSize => "backtest_files.lacking.contract",
        Lacking::TooLarge => "backtest_files.lacking.large",
        Lacking::Busy => "backtest_files.lacking.busy",
    };
    t!(key).to_string()
}

fn left_out(of: &[(usize, Lacking)]) -> String {
    counted(of.iter().map(|(_, why)| lacking(why)))
}

fn is_zip(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ending| ending.eq_ignore_ascii_case("zip"))
}

/// What is said of a file that was written, and of what is not in it, a line each.
pub(crate) fn saved(saved: &Saved) -> (String, String) {
    let name = saved.path.file_name().unwrap_or_default().to_string_lossy();
    let size = moon_tg::size_text(saved.bytes);
    let mut text = t!(
        "backtest_files.saved",
        n = saved.written,
        name = name,
        size = size
    )
    .to_string();
    // A .bin has no place for them, and that is said where it is offered.
    if is_zip(&saved.path) && !saved.candles {
        text = format!("{text} · {}", t!("backtest_files.saved_bare"));
    }
    (text, left_out(&saved.left_out))
}

/// Why no file was written, and what of each stretch, a line each.
pub(crate) fn unsaved(cause: &SaveError) -> (String, String) {
    let text = match cause {
        SaveError::Nothing(why) => {
            return (t!("backtest_files.nothing").to_string(), left_out(why));
        }
        SaveError::TooMany(most) => t!("backtest_files.too_many", n = most),
        SaveError::Stopped => t!("backtest_files.save_stopped"),
        SaveError::Disk(error) => t!("backtest_files.disk", error = error),
    };
    (text.to_string(), String::new())
}
