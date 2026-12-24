//! What the library says of a run, in the page's words: why a tape has no answer ([`refusal`]) and
//! what the run went without ([`remarks`]).
//!
//! The library speaks English and names the strategy in its remarks; the phrases it is known to
//! use are translated here, anything else is quoted.

use moon_backtest::tuner::{Missing, Note, Refused, Remark};
use rust_i18n::t;

#[cfg(test)]
mod tests;

/// Why a tape could not be run, as a sentence.
pub(super) fn refusal(cause: &Refused) -> String {
    let key = match cause {
        // A stopped run answers nothing and is never kept; a store that could not be read may
        // answer the next press.
        Refused::Cancelled | Refused::Missing(Missing::Candles) => {
            "analytics.backtest.refused.store"
        }
        Refused::Missing(Missing::Kind) => "analytics.backtest.refused.kind",
        Refused::Missing(Missing::Settings) => "analytics.backtest.refused.settings",
        Refused::Missing(Missing::WholeTape) => "analytics.backtest.refused.whole_tape",
        Refused::Missing(Missing::PriceStep) => "analytics.backtest.refused.price_step",
        Refused::Missing(Missing::Quantities) => "analytics.backtest.refused.quantities",
        Refused::Missing(Missing::ContractSize) => "analytics.backtest.refused.contract_size",
        Refused::Missing(Missing::Exchange) => "analytics.backtest.refused.exchange",
        Refused::Library(text) if text.contains("below one lot") => {
            "analytics.backtest.refused.lot"
        }
        Refused::Library(text) => {
            return t!("analytics.backtest.refused.library", text = text).to_string();
        }
    };
    t!(key).to_string()
}

/// The remarks true of almost every run whatever the tape: the page says them once, for all of
/// them (`analytics.backtest.assumptions`).
const OF_EVERY_RUN: [&str; 2] = [
    "bid and ask modelled from past trades",
    "Leverage reserves margin",
];

/// The remarks worth telling, one line each.
pub(super) fn remarks<'a>(remarks: impl IntoIterator<Item = &'a Remark>) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for remark in remarks {
        let said = match remark {
            Remark::Run(note) => note_line(note),
            Remark::NoMarketDeltas => Some(t!("analytics.backtest.note.no_market").to_string()),
            Remark::NoTicker => Some(t!("analytics.backtest.note.no_ticker").to_string()),
            Remark::NoRoundTrip => Some(t!("analytics.backtest.note.no_round_trip").to_string()),
            Remark::UsualTerms => Some(t!("analytics.backtest.note.usual_terms").to_string()),
        };
        if let Some(line) = said.filter(|line| !lines.contains(line)) {
            lines.push(line);
        }
    }
    lines
}

/// One note of a run.
fn note_line(note: &Note) -> Option<String> {
    let no_btc = || t!("analytics.backtest.note.no_btc").to_string();
    Some(match note {
        Note::ShortHistory { candles } => t!(
            "analytics.backtest.note.short_history",
            hours = candles / 12
        )
        .to_string(),
        Note::NoBtc => no_btc(),
        Note::Library(text) if OF_EVERY_RUN.iter().any(|known| text.contains(known)) => {
            return None;
        }
        Note::Library(text) if text.contains("missing BTC deltas") => no_btc(),
        Note::Library(text) if text.contains("missing exchange") => {
            t!("analytics.backtest.note.no_market").to_string()
        }
        Note::Library(text) => {
            // "<strategy>: <remark>", and the name says nothing here.
            let remark = text
                .split_once(": ")
                .map_or(text.as_str(), |(_, rest)| rest);
            let lacking = (remark.strip_prefix("incomplete data for "))
                .or_else(|| remark.strip_suffix(" had incomplete data"));
            if let Some(fields) = lacking {
                t!("analytics.backtest.note.incomplete", fields = fields).to_string()
            } else if let Some(fields) = text.strip_prefix("Ignored strategy fields: ") {
                t!("backtest_facts.ignored", fields = fields).to_string()
            } else {
                t!("analytics.backtest.note.library", text = remark).to_string()
            }
        }
    })
}
