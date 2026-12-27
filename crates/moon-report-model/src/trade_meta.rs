//! Plain trade metadata and the detect text stored in report comments.

/// Split the final strategy group off a detect line or stored channel name.
/// Callers decide what to do with an empty name and with the source's punctuation.
pub fn strategy_tail(line: &str) -> Option<(&str, &str)> {
    let (source, tail) = line.rsplit_once("(strategy <")?;
    let name = tail.strip_suffix(">)")?;
    (!name.contains(['<', '>'])).then_some((source, name))
}

/// Everything a chart can state about ONE closed trade that its prices do not already say.
///
/// Every field is optional at the SOURCE and therefore possibly empty here: a replica whose table
/// predates a column, a core that wrote nothing into it, and a legacy source that never had it all
/// arrive as the same absence. A caption prints nothing rather than a placeholder, which is what
/// makes "this trade carried no detect line" and "this build cannot read one" look the same to the
/// reader — deliberately, because neither is something they can act on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TradeMeta {
    /// The detect line as the core wrote it, with its diagnostic tail removed.
    pub detect: String,
    /// Why the position closed, as the core stated it: `Auto Price Down`, `StopLoss …`, `Sell Price`.
    pub sell_reason: String,
}

impl TradeMeta {
    /// Whether this carries nothing worth printing.
    ///
    /// The reader's own continue-or-stop test: a source that HOLDS the trade but predates these
    /// columns answers all-empty, and stopping there would leave the source that does carry the
    /// prose unasked.
    ///
    /// Returns:
    ///     `true` when every field is absent.
    pub fn is_empty(&self) -> bool {
        self.detect.is_empty() && self.sell_reason.is_empty()
    }
}

/// Prefixes of the DIAGNOSTIC lines the core appends under its detect line.
///
/// The core writes its own health beside every trade — CPU load, API budget, latency, ping — and it
/// is a fact about the BOT at that moment, not about the trade. Over candles it is two lines of
/// noise around one line of signal, so it is dropped here, where the rule is stated once, rather
/// than in the caption that draws it.
///
/// Exactly TWO prefixes, and both measured rather than guessed: over 40 000 real comments the core
/// starts a line with `CPU:` or `Latency:` and with nothing else — the API budget and the ping ride
/// INSIDE those two lines. Matching more (`API `, `Ping:`) would buy nothing and would silently
/// swallow a detect line that happens to begin with one of those words.
///
/// Matched after trimming the line's leading spaces, because the core indents them by one.
const DIAGNOSTIC_PREFIXES: [&str; 2] = ["CPU:", "Latency:"];

/// Reduce a raw `comment` to the detect line a chart prints.
///
/// NOT "the first line": most detects are one line, but a handful are two, and taking only the
/// first would silently halve them. Every line that is not diagnostic is kept, joined by a single
/// space so the result is one caption — the drawing pass wraps prose itself and a hard newline
/// would fight its own wrapping.
///
/// A DIFFERENT rule from the terminal's own `detect_line`, which trims a trailing
/// `(strategy <NAME>)` off a LIVE detect line. That tail is trimmed there because the strategy is
/// printed beside it; here it is frequently the whole of what the core wrote — `MoonShot: (strategy
/// <LTC_2l>)` is a complete comment — and trimming it would leave the caption saying `MoonShot:`.
///
/// Args:
///     comment: Raw comment column, as the core wrote it.
///
/// Returns:
///     The detect text, or an empty string when the comment holds nothing but diagnostics.
pub fn detect_text(comment: &str) -> String {
    let mut out = String::new();
    // `lines` handles the core's CRLF as well as a hand-edited LF, and drops the terminators.
    for line in comment.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if DIAGNOSTIC_PREFIXES
            .iter()
            .any(|prefix| line.starts_with(prefix))
        {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(line);
    }
    out
}

#[cfg(test)]
mod tests;
