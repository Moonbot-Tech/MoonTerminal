//! What the window says of an exchange's reach, of an order's weight and of what did not come.

use gpui::*;
use moon_core::market::cut::Conditions;
use moon_core::market::tape_download::{Coin, CoinState, Estimate, NoEstimate, Reach, Reason};
use moon_tg::size_text;
use moon_ui::MoonPalette;
use rust_i18n::t;

use super::period;
use crate::design::moon;
use crate::panels::common::text_tooltip;

/// How many coins a sentence names before the rest are left to its tooltip.
const NAMES: usize = 6;

/// A sentence, whether it warns, and what is behind it.
pub(super) struct Told {
    pub(super) text: String,
    pub(super) tip: Option<String>,
    pub(super) warns: bool,
}

impl Told {
    pub(super) fn plain(text: String) -> Self {
        let (tip, warns) = (None, false);
        Self { text, tip, warns }
    }

    pub(super) fn warning(text: String, tip: Option<String>) -> Self {
        let warns = true;
        Self { text, tip, warns }
    }
}

/// A sentence on screen.
pub(super) fn line(text: String, tip: Option<String>, warns: bool, p: MoonPalette) -> Div {
    let ink = if warns { p.amber } else { p.text_soft };
    let id = SharedString::from(text.clone());
    let said = div().id(id).min_w_0().text_color(moon(ink)).child(text);
    let said = match tip {
        Some(tip) => said.tooltip(text_tooltip(tip)),
        None => said,
    };
    // The tooltip hangs on the words and not on the empty end of the line.
    div().w_full().min_w_0().flex().child(said)
}

/// Since when an exchange gives trades, and which of them come slowly.
pub(super) fn reach(of: &Reach) -> String {
    let (from, to) = period::within(of);
    let from = from.strftime("%d.%m.%Y");
    let to = to.strftime("%d.%m.%Y");
    match period::last_filed(of) {
        None => t!("backtest_download.reach.pages", from = from),
        Some(_) if of.files_to_ms == of.to_ms => {
            t!("backtest_download.reach.files", from = from, to = to)
        }
        Some(filed) => {
            let filed = filed.strftime("%d.%m.%Y");
            t!("backtest_download.reach.both", from = from, filed = filed)
        }
    }
    .to_string()
}

/// Whether there is less room than the tapes would take, if they take all they may. What comes page by
/// page has no weight beforehand, but it has some.
pub(super) fn lacks_room(of: &Estimate) -> bool {
    of.stored > of.room || (of.room == 0 && of.pages_ms > 0)
}

/// Whether they will not fit. With conditions the weight is only the most it may come to, and what a
/// tenth of it would fill is not refused; no room at all is.
fn is_sure_to_lack(of: &Estimate, by: &Conditions) -> bool {
    lacks_room(of) && (by.keeps_all() || of.room == 0)
}

fn no_room(of: &Estimate) -> String {
    if of.stored == 0 {
        return t!("backtest_download.weigh.no_room_left").to_string();
    }
    t!(
        "backtest_download.weigh.no_room",
        lack = size_text(of.stored.saturating_sub(of.room)),
        need = size_text(of.stored),
        room = size_text(of.room)
    )
    .to_string()
}

/// Why an order of so many coins with this weight cannot be given.
pub(super) fn held_back(of: &Estimate, coins: usize, by: &Conditions) -> Option<String> {
    if of.missing.len() >= coins {
        return Some(t!("backtest_download.weigh.nothing").to_string());
    }
    (is_sure_to_lack(of, by)).then(|| no_room(of))
}

pub(super) fn no_estimate(why: &NoEstimate) -> String {
    match why {
        NoEstimate::Offline(why) => t!("backtest_download.weigh.offline", why = why),
        NoEstimate::Store => t!("backtest_download.weigh.store"),
        NoEstimate::NoExchange => t!("backtest_download.missing.exchange"),
        NoEstimate::Cancelled => t!("backtest_download.weigh.cancelled"),
    }
    .to_string()
}

/// What an order takes.
///
/// Args:
///     coins: How many it is of.
///     by: Its conditions.
pub(super) fn estimate(of: &Estimate, coins: usize, by: &Conditions) -> Vec<Told> {
    let mut out = Vec::new();
    let missing = of
        .missing
        .iter()
        .map(|(market, why)| (market.as_str(), why));
    let missing = by_reason(missing);
    if of.missing.len() >= coins {
        return missing;
    }
    if of.held + of.missing.len() >= coins {
        let key = match by.keeps_all() {
            true => "backtest_download.weigh.held",
            false => "backtest_download.weigh.held_cut",
        };
        out.push(Told::plain(t!(key).to_string()));
    } else {
        let mut parts = Vec::new();
        if of.download > 0 {
            let key = match of.is_exact {
                true => "backtest_download.weigh.download",
                false => "backtest_download.weigh.download_about",
            };
            parts.push(t!(key, size = size_text(of.download)).to_string());
            let key = match by.keeps_all() {
                true => "backtest_download.weigh.stored",
                false => "backtest_download.weigh.stored_most",
            };
            parts.push(t!(key, size = size_text(of.stored)).to_string());
        }
        if of.held > 0 {
            parts.push(t!("backtest_download.weigh.held_n", n = of.held).to_string());
        }
        parts.push(t!("backtest_download.weigh.room", size = size_text(of.room)).to_string());
        // It is less than what the disk is said to have free, and nothing at all with a tenth left.
        let tip = Some(t!("backtest_download.weigh.room_tip").to_string());
        out.push(Told {
            tip,
            ..Told::plain(sentence(&parts))
        });
    }
    if of.pages_ms > 0 {
        let key = match of.download {
            0 => "backtest_download.weigh.pages",
            _ => "backtest_download.weigh.pages_too",
        };
        out.push(Told::plain(t!(key).to_string()));
    }
    if lacks_room(of) {
        let tip = t!("backtest_download.weigh.room_tip").to_string();
        let text = match is_sure_to_lack(of, by) {
            true => no_room(of),
            false => t!("backtest_download.weigh.may_lack_room").to_string(),
        };
        out.push(Told::warning(text, Some(tip)));
    }
    out.extend(missing);
    out
}

/// The parts begin small, for any of them may come first.
fn sentence(parts: &[String]) -> String {
    let text = parts.join(" · ");
    let mut chars = text.chars();
    let first: String = chars
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .collect();
    first + chars.as_str()
}

/// Why trades did not come, in a trader's words.
fn reason(of: &Reason) -> String {
    match of {
        Reason::NoTrades => t!("backtest_download.reason.no_trades"),
        Reason::TooOld => t!("backtest_download.reason.too_old"),
        Reason::NoSource => t!("backtest_download.reason.no_source"),
        Reason::NotYet => t!("backtest_download.reason.not_yet"),
        Reason::NoContractSize => t!("backtest_download.reason.no_contract"),
        Reason::NoCandles => t!("backtest_download.reason.no_candles"),
        Reason::Refused(why) => t!("backtest_download.reason.refused", why = why),
        Reason::Damaged(why) => t!("backtest_download.reason.damaged", why = why),
        Reason::Cleaned => t!("backtest_download.reason.cleaned"),
        Reason::Other(why) => return why.clone(),
    }
    .to_string()
}

/// A line for every reason with the coins it is of: a few by name, all of them behind it.
fn by_reason<'a>(of: impl Iterator<Item = (&'a str, &'a Reason)>) -> Vec<Told> {
    let mut groups: Vec<(&Reason, Vec<&str>)> = Vec::new();
    for (market, why) in of {
        match groups.iter_mut().find(|(known, _)| *known == why) {
            Some((_, markets)) => markets.push(market),
            None => groups.push((why, vec![market])),
        }
    }
    let told = groups.into_iter().map(|(why, markets)| {
        let named = markets.iter().take(NAMES).copied().collect::<Vec<_>>();
        let named = named.join(", ");
        let more = markets.len().saturating_sub(NAMES);
        let named = match more {
            0 => named,
            more => t!("backtest_download.coins.more", names = named, n = more).to_string(),
        };
        let tip = (more > 0).then(|| markets.join(", "));
        Told::warning(format!("{}: {named}", reason(why)), tip)
    });
    told.collect()
}

/// The coins of a job that did not come, by the reason.
pub(super) fn failures(coins: &[Coin]) -> Vec<Told> {
    by_reason(coins.iter().filter_map(|coin| match &coin.state {
        CoinState::Failed(why) => Some((&*coin.market, why)),
        _ => None,
    }))
}

#[cfg(test)]
mod tests;
