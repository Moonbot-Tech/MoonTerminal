//! What the status bar says of the downloads, and the words its window shares with it.

use std::time::Duration;

use gpui::SharedString;
use moon_core::feed::ExchangeId;
use moon_core::market::tape_download::{CoinState, Flowing, JobView, Snapshot, Stage, Why};
use rust_i18n::t;

/// How many coins a sentence names.
const NAMES: usize = 4;

/// The status bar's entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Bar {
    pub(crate) text: String,
    /// The share, or what is the matter instead: for a window too narrow for the words.
    pub(crate) short: String,
    pub(crate) tooltip: SharedString,
    /// It stands, and will not go on by itself.
    pub(crate) is_halted: bool,
}

/// What to show, if there is anything: the job under way, or one the terminal has paused itself. One
/// the user paused, and one an earlier run has left, are for the page of the collections alone.
pub(crate) fn bar(snapshot: &Snapshot) -> Option<Bar> {
    if let Some(job) = snapshot.under_way() {
        let share = format!("{}%", percent(job));
        let (text, short) = match job.stage {
            Stage::Offline(_) => (
                t!("tape_download.bar_offline").to_string(),
                t!("tape_download.offline").to_string(),
            ),
            _ => (t!("tape_download.bar", value = share).to_string(), share),
        };
        return Some(Bar {
            text,
            short,
            tooltip: under_way(job, snapshot).into(),
            is_halted: false,
        });
    }
    let halted = snapshot.jobs.iter().rev().find_map(|job| match &job.stage {
        Stage::Paused(Some(why)) => Some((job, why)),
        _ => None,
    });
    halted.map(|(job, why)| Bar {
        text: t!("tape_download.bar_paused").to_string(),
        short: t!("tape_download.paused").to_string(),
        tooltip: format!("{}\n{}", head(job), halt_text(why)).into(),
        is_halted: true,
    })
}

/// Whole per cent, never a hundred before the end.
pub(crate) fn percent(job: &JobView) -> u32 {
    ((job.done * 100.0) as u32).min(99)
}

fn head(job: &JobView) -> String {
    t!(
        "tape_download.head",
        exchange = exchange_name(&job.order.exchange),
        percent = percent(job)
    )
    .to_string()
}

/// An exchange as the terminal calls it, by its key.
pub(crate) fn exchange_name(key: &str) -> String {
    let id = key.split_once(':').and_then(|(code, dex)| {
        Some(ExchangeId {
            code: code.parse().ok()?,
            dex: u32::from_str_radix(dex, 16).ok()?,
        })
    });
    id.map_or_else(|| key.to_owned(), crate::controls::venue_id_label)
}

fn under_way(job: &JobView, snapshot: &Snapshot) -> String {
    let mut lines = vec![head(job)];
    match &job.stage {
        Stage::Offline(why) => lines.push(t!("tape_download.offline_tip", why = why).to_string()),
        Stage::Planning => lines.push(t!("tape_download.planning").to_string()),
        Stage::Candles => lines.push(t!("tape_download.candles").to_string()),
        _ => {}
    }
    let reading = job
        .coins
        .iter()
        .filter(|coin| matches!(coin.state, CoinState::Reading(_)));
    let reading: Vec<&str> = reading.map(|coin| &*coin.market).take(NAMES).collect();
    if !reading.is_empty() {
        lines.push(t!("tape_download.now", coins = reading.join(", ")).to_string());
    }
    let over = |coin: &&_| matches!(state(coin), CoinState::Done | CoinState::Failed(_));
    let (over, all) = (job.coins.iter().filter(over).count(), job.coins.len());
    lines.push(t!("tape_download.coins", done = over, all = all).to_string());
    if let Some(flowing) = &job.flowing {
        lines.extend(flowing_text(flowing));
    }
    let failed = job
        .coins
        .iter()
        .filter(|coin| matches!(coin.state, CoinState::Failed(_)))
        .count();
    if failed > 0 {
        lines.push(t!("tape_download.failed", n = failed).to_string());
    }
    let queued = snapshot
        .jobs
        .iter()
        .filter(|job| job.stage == Stage::Queued)
        .count();
    if queued > 0 {
        lines.push(t!("tape_download.queued", n = queued).to_string());
    }
    lines.join("\n")
}

fn state(coin: &moon_core::market::tape_download::Coin) -> &CoinState {
    &coin.state
}

/// Files and bytes, then how fast and how long yet.
pub(crate) fn flowing_text(of: &Flowing) -> Vec<String> {
    let mut lines = Vec::new();
    if of.files.1 > 0 {
        lines.push(
            t!(
                "tape_download.files",
                done = of.files.0,
                all = of.files.1,
                come = moon_tg::size_text(of.bytes.0),
                bytes = moon_tg::size_text(of.bytes.1)
            )
            .to_string(),
        );
    }
    if of.speed > 0 {
        let speed = moon_tg::size_text(of.speed);
        lines.push(match of.left {
            Some(left) => t!(
                "tape_download.speed_left",
                speed = speed,
                time = time_text(left)
            )
            .to_string(),
            None => t!("tape_download.speed", speed = speed).to_string(),
        });
    }
    lines
}

fn time_text(time: Duration) -> String {
    let minutes = time.as_secs().div_ceil(60).max(1);
    match minutes < 60 {
        true => t!("analytics.ticks.dur_m", m = minutes).to_string(),
        false => t!("analytics.ticks.dur_hm", h = minutes / 60, m = minutes % 60).to_string(),
    }
}

/// Why the terminal paused a job.
pub(crate) fn halt_text(why: &Why) -> String {
    match why {
        Why::NoRoom { needs, room } => t!(
            "tape_download.halt.no_room",
            need = moon_tg::size_text(*needs),
            room = moon_tg::size_text(*room)
        ),
        Why::Store(why) => t!("tape_download.halt.store", why = why),
        Why::Sets(why) => t!("tape_download.halt.sets", why = why),
        Why::Temp(why) => t!("tape_download.halt.temp", why = why),
        Why::Broken => t!("tape_download.halt.broken"),
    }
    .to_string()
}

#[cfg(test)]
mod tests;
