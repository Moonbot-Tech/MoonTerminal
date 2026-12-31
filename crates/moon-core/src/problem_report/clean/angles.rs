//! Angle-bracket strategy names survive in core files long after the strategy is deleted.

use std::sync::LazyLock;

use regex::Regex;

use super::{Known, Source, fixed, record::Record, vocabulary::PLACEHOLDER, word};

/// A terminal record can also contain unrelated Rust types and comparison operators.
fn strategy_prefix(prefix: &str) -> bool {
    let head = prefix.trim_end_matches([' ', '\t']);
    if head.len() == prefix.len() {
        return false;
    }
    if let Some(kind) = head.strip_suffix(':') {
        return kind.ends_with(word);
    }
    head.rsplit(|c| !word(c))
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("strategy"))
}

/// Match a whole wire field so a longer label cannot grant its value the same exemption.
fn worker_id(prefix: &str) -> bool {
    matches!(
        prefix
            .strip_suffix('=')
            .and_then(|s| s.rsplit(|c| !word(c)).next()),
        Some("OrderID" | "CorrelationTag" | "WorkerTag")
    )
}

/// Known market spellings are public outside strategy and worker id slots.
fn market(name: &str, known: &Known) -> bool {
    let symbol = name.to_ascii_uppercase();
    let pair = crate::symbol::parse::split_market(&symbol, crate::symbol::Exchange::Unknown);
    known.coins.contains(&symbol)
        || (pair.dex.is_none()
            && pair.contract.is_none()
            && known.coins.contains(pair.base)
            && (super::shapes::currency(pair.quote) || known.coins.contains(pair.quote)))
        || symbol.split_once(['-', '_']).is_some_and(|(quote, coin)| {
            (super::shapes::currency(quote) || known.coins.contains(quote))
                && known.coins.contains(coin)
        })
}

/// A wrapped explicit slot can contain comparisons. Only a new slot starts another name.
fn explicit_name<'a>(tail: &'a str, known: &Known) -> &'a str {
    if let Some(end) = known.strategy_end(tail) {
        return &tail[..end];
    }
    let limit = tail
        .match_indices(['<', '\r', '\n'])
        .find_map(|(i, sign)| {
            let stop = match sign {
                "<" => strategy_prefix(&tail[..i]),
                _ => {
                    let after = &tail[i + 1..];
                    !after
                        .strip_prefix('\n')
                        .unwrap_or(after)
                        .starts_with([' ', '\t'])
                }
            };
            stop.then_some(i)
        })
        .unwrap_or(tail.len());
    let segment = &tail[..limit];
    let end = segment
        .rfind(">)")
        .filter(|&i| {
            let rest = &segment[i + 2..];
            // The same punctuation inside a deleted name can precede its real closing sign.
            !rest
                .split('<')
                .next()
                .unwrap_or_default()
                .match_indices('>')
                .any(|(at, _)| rest[..at].ends_with(word))
        })
        .or_else(|| segment.rfind('>'))
        .unwrap_or(limit);
    &segment[..end]
}

/// The exchange error writer wraps a method in the same delimiters as a strategy.
fn api_tag(tail: &str) -> Option<&str> {
    let method = tail.strip_prefix("<WS_API/")?;
    let rest = super::vocabulary::ORDER_METHODS
        .iter()
        .find_map(|op| method.strip_prefix(op)?.strip_prefix('>'))?;
    Some(&tail[..tail.len() - rest.len()])
}

/// Protect wire ids and complete API tags and mask even truncated strategy names.
pub(super) fn hide(record: &mut Record, source: Source, known: &Known, core: Option<u64>) {
    static MARKER: LazyLock<Regex> = LazyLock::new(|| fixed(&format!("^{PLACEHOLDER}")));
    record.edit(|text, out| {
        let mut embedded = known.embedded_angles(text).peekable();
        for (start, _) in text.match_indices('<') {
            let tail = &text[start..];
            if start < out.at {
                continue;
            }
            if tail.starts_with("<Short>") && text[..start].ends_with(word) {
                out.hide(start..start + "<Short>".len(), "<Short>");
                continue;
            }
            let prefix = &text[..start];
            let explicit = strategy_prefix(prefix);
            let id = source != Source::Own && worker_id(prefix);
            if let Some(tag) = api_tag(tail).filter(|_| !id && !explicit) {
                out.hide(start..start + tag.len(), tag);
                continue;
            }
            if (!explicit && !id && (source == Source::Own || tail.starts_with("< ")))
                || MARKER.is_match(tail)
            {
                continue;
            }
            let from = start + 1;
            if explicit {
                let name = explicit_name(&text[from..], known);
                out.hide(from..from + name.len(), &known.strategy(name, core));
                continue;
            }
            while embedded.next_if(|span| span.end <= start).is_some() {}
            if embedded.peek().is_some_and(|span| span.contains(&start)) {
                continue;
            }
            let segment = text[from..]
                .split(['<', '\r', '\n'])
                .next()
                .unwrap_or_default();
            if let Some((value, _)) = segment.split_once('>') {
                let number = value.parse::<f64>().is_ok_and(f64::is_finite);
                if id && (number || value == "not assigned") {
                    // A real strategy can share the sentinel's spelling. Keep this occurrence
                    // out of the dictionary pass so it cannot reserve a strategy number.
                    out.hide(from..from + value.len(), value);
                    continue;
                }
                if !id && (number || market(value, known)) {
                    continue;
                }
            }
            let end = known.strategy_end(segment).or_else(|| bare_end(segment));
            let name = &segment[..end.unwrap_or(segment.len())];
            out.hide(from..from + name.len(), &known.strategy(name, core));
        }
    });
}

/// A spaced comparison after an assignment is not a closing bracket. Without
/// a closing bracket, stop before the field following a bare comparison.
fn bare_end(segment: &str) -> Option<usize> {
    let Some((before, _)) = segment.split_once('=') else {
        return segment.rfind('>');
    };
    segment
        .rmatch_indices('>')
        .find_map(|(i, _)| {
            let comparison = segment[..i].ends_with(char::is_whitespace)
                && segment[i + 1..].starts_with(char::is_whitespace);
            (!comparison).then_some(i)
        })
        .or_else(|| before.rfind(char::is_whitespace))
}
