//! Classify by field name, then consume the whole value even when it contains spaces or quotes.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use super::record::{LABEL, MASK, Record, UNIT};
use super::vocabulary::{GROUP_ALIAS, Kind, PRESET_ALIAS, SUFFIXES, kind};
use super::{Cleaner, fixed, word};

/// A header of any class, including innocuous fields that terminate preceding values.
struct Header {
    start: usize,
    from: usize,
    kind: Option<Kind>,
    colon: bool,
    counter: bool,
    compact: bool,
    spaced_file: bool,
    assignment: bool,
}

/// Classify the last dotted component, recognizing credential parts even within compound names.
pub(super) fn classify(name: &str) -> Option<Kind> {
    if super::vocabulary::CLIENT_ORDER_FIELDS
        .iter()
        .any(|field| field.eq_ignore_ascii_case(name))
    {
        return Some(Kind::ClientOrder);
    }
    let name = name.rsplit('.').next()?;
    let mut parts = String::new();
    let mut lower = false;
    for c in name.chars() {
        if lower && c.is_uppercase() {
            parts.push('_');
        }
        parts.extend(c.to_lowercase());
        lower = c.is_lowercase();
    }
    if matches!(parts.as_str(), "market_name" | "coin_name") {
        return None;
    }
    if let Some(kind) = super::vocabulary::trade_field(&parts) {
        return Some(kind);
    }
    if super::vocabulary::TURNOVER.contains(&parts.as_str()) {
        return Some(Kind::Sum);
    }
    let mut result = None;
    for part in parts.split(['-', '_']).filter(|p| !p.is_empty()) {
        let class = kind(part);
        if class == Some(Kind::Key) {
            return class;
        }
        if part == "full" && result == Some(Kind::Sum) {
            continue;
        }
        if result.is_none() || !SUFFIXES.contains(&part) {
            result = class;
        }
    }
    result
}

/// Update the nearest diagnostic only over the gap since the last volume.
/// A long signal can contain many readings, but each byte is visited at most once.
fn market_context(gap: &str, previous: bool) -> bool {
    let (line, previous) = gap
        .rsplit_once(['\r', '\n'])
        .map_or((gap, previous), |(_, line)| (line, false));
    line.rsplit(|c: char| !c.is_ascii_alphanumeric())
        .find_map(|s| match s {
            "OrderCheck" | "order" | "Order" | "Balance" | "Position" | "connect" => Some(false),
            "Signal" | "signal" | "SpreadDetection" | "Detected" | "candle" | "MoonStrike"
            | "DetectTime" => Some(true),
            _ => None,
        })
        .unwrap_or(previous)
}

/// A period followed by a space introduces a numeric trade quantity only.
/// Do not let ordinary sentence endings terminate an earlier private field.
fn headers<'a>(
    text: &'a str,
    hidden: &'a HashMap<usize, Kind>,
) -> impl Iterator<Item = Header> + 'a {
    static HEADER: LazyLock<Regex> = LazyLock::new(|| {
        fixed(
            r#"(?:[\p{L}_][\p{L}\p{N}_.-]*|(?i:24vol)|[\x00\x02])(?:\\*["'])?\]?(?:[ \t]*[=:＝：(>][ \t]*|\.[ \t]+)"#,
        )
    });
    static ALIAS: LazyLock<Regex> =
        LazyLock::new(|| fixed(&format!("^{}", super::vocabulary::PLACEHOLDER)));
    let xml_key_end = text.rfind("</ключ>");
    HEADER.find_iter(text).filter_map(move |m| {
        let before = &text[..m.start()];
        let quoted = before.ends_with(['"', '\'']);
        let start = if quoted {
            before[..before.len() - 1].trim_end_matches('\\').len()
        } else {
            m.start()
        };
        let head = m.as_str().trim_end();
        let sep = head.chars().next_back()?;
        let colon = matches!(sep, ':' | '：');
        if before.chars().next_back().is_some_and(|c| {
            word(c) || "./\\".contains(c) || c == ':' && !before.ends_with("OrderCheck:")
        }) || (colon && text[m.end()..].starts_with(':'))
        {
            return None;
        }
        let name =
            head[..head.len() - sep.len_utf8()].trim_end_matches(['\\', '"', '\'', ']', ' ', '\t']);
        let spaced = colon && head.len() < m.len() && !quoted;
        let kind = if name.starts_with([MASK, UNIT]) {
            hidden.get(&m.start()).copied()
        } else if spaced && name.eq_ignore_ascii_case("srv") {
            None
        } else if name.eq_ignore_ascii_case("order")
            && before
                .trim_end_matches([' ', '\t'])
                .rsplit(|c| !word(c))
                .next()
                .is_some_and(|action| {
                    ["Buy", "Sell", "CancelReplace"]
                        .iter()
                        .any(|a| action.eq_ignore_ascii_case(a))
                })
        {
            Some(Kind::OrderSize)
        } else {
            classify(name)
        };
        if sep == '.'
            && (!matches!(
                kind,
                Some(
                    Kind::Sum
                        | Kind::OrderSize
                        | Kind::Remainder
                        | Kind::Volume
                        | Kind::MarketVolume
                )
            ) || !text[m.end()..]
                .trim_start_matches(['+', '-', '−'])
                .starts_with(|c: char| c.is_ascii_digit()))
        {
            return None;
        }
        if matches!(sep, '(' | '>') && kind != Some(Kind::Key) {
            return None;
        }
        if sep == '>'
            && (!before.ends_with('<')
                || (name == "ключ" && xml_key_end.is_none_or(|end| end < m.end())))
        {
            return None;
        }
        Some(Header {
            start,
            from: if sep == '(' {
                m.start() + head.len() - 1
            } else {
                m.end()
            },
            kind,
            colon,
            // A quote on the left alone can start a JSON string containing a host.
            compact: colon
                && head.len() == m.len()
                && !head[..head.len() - sep.len_utf8()]
                    .trim_end()
                    .ends_with(['"', '\'']),
            counter: colon
                && super::vocabulary::COUNTERS.contains(&name.to_ascii_lowercase().as_str()),
            spaced_file: spaced && matches!(name.to_lowercase().as_str(), "file" | "файл"),
            // Only a value directly touching '=' ends a credential. Punctuation
            // after a padded block is never evidence of another assignment.
            assignment: matches!(sep, '=' | '＝')
                && head.len() == m.len()
                && (text[m.end()..].starts_with(char::is_alphanumeric)
                    || kind.is_some() && ALIAS.is_match(&text[m.end()..])),
        })
    })
}

/// Match the opening escape depth, including Debug strings containing JSON containing quotes.
fn enclosure(value: &str) -> Option<(usize, usize)> {
    let value_start = value.strip_prefix("Some(").map_or(0, |_| 4);
    let mut stack = Vec::new();
    let mut quote = None;
    let mut slashes = 0;
    let mut boundary = true;
    for (i, c) in value.char_indices().skip(value_start) {
        if c == '\\' {
            slashes += 1;
            continue;
        }
        let escapes = std::mem::take(&mut slashes);
        if let Some((close, depth)) = quote {
            if c != close
                || !(escapes == depth || (depth == 0 && escapes & 1 == 0))
                || (c == '\'' && value[i + 1..].starts_with(char::is_alphabetic))
            {
                continue;
            }
            quote = None;
            if stack.is_empty() {
                return Some((depth + c.len_utf8(), i + c.len_utf8()));
            }
        } else if boundary && matches!(c, '"' | '\'' | '«') {
            quote = Some((if c == '«' { '»' } else { c }, escapes));
        } else if escapes == 0 {
            match c {
                '(' => stack.push(')'),
                '[' => stack.push(']'),
                '{' => stack.push('}'),
                _ if stack.last() == Some(&c) => {
                    stack.pop();
                    if stack.is_empty() {
                        return Some((usize::from(value_start == 0), i + 1));
                    }
                }
                _ if stack.is_empty() => return None,
                _ => {}
            }
        } else if stack.is_empty() {
            return None;
        }
        boundary = c.is_whitespace() || "([{,:=".contains(c);
    }
    (quote.is_some() || !stack.is_empty()).then_some((0, value.len()))
}

/// Bound one wire scalar independently of the next field. Keep market pairs,
/// JSON quotes and adjacent evidence outside the replacement.
fn wire_scalar(rest: &str, kind: Kind) -> Option<std::ops::Range<usize>> {
    static NUMBER: LazyLock<Regex> =
        LazyLock::new(|| fixed(&format!("^{}", super::shapes::NUMBER)));
    // Ordinary sums already consume their entire Debug enclosure.
    let inner = if kind == Kind::Sum {
        rest
    } else {
        rest.strip_prefix("Some(").unwrap_or(rest)
    };
    let scalar = inner.trim_start_matches('\\');
    let quoted = scalar.starts_with(['"', '\'']);
    if !quoted && kind == Kind::Sum {
        return None;
    }
    let value = if quoted { &scalar[1..] } else { inner };
    let len = if kind == Kind::ClientOrder {
        let len = value
            .bytes()
            .take(37)
            .take_while(|&b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            .count();
        if !(20..=36).contains(&len) {
            return None;
        }
        len
    } else {
        NUMBER.find(value)?.end()
    };
    let tail = &value[len..];
    let complete = if quoted {
        tail.trim_start_matches('\\').starts_with(['"', '\''])
    } else {
        tail.is_empty() || tail.starts_with(|c: char| c.is_whitespace() || ",;]}&)".contains(c))
    };
    let start = rest.len() - value.len();
    complete.then_some(start..start + len)
}

/// Protect only a single public number from the later currency pass. Leave
/// dotted addresses, port-like integers and nonnumeric values for inspection.
fn market_number(rest: &str, compact: bool) -> Option<std::ops::Range<usize>> {
    static DECIMAL: LazyLock<Regex> = LazyLock::new(|| fixed(r"^[0-9]+(?:[.,][0-9]+)?"));
    let value = rest.trim_start_matches(['\\', '"', '\'']);
    let number = DECIMAL.find(value)?;
    let tail = &value[number.end()..];
    if compact && !number.as_str().contains(['.', ','])
        || !tail.is_empty()
            && !tail.starts_with(|c: char| c.is_whitespace() || "$€₽£¥%\"',;)}]".contains(c))
    {
        return None;
    }
    let start = rest.len() - value.len();
    Some(start..start + number.end())
}

/// Yield disjoint private spans. A comma can separate the two halves of a private name,
/// so a following colon needs a recognized heading to end the field.
fn spans<'a>(
    text: &'a str,
    hidden: &'a HashMap<usize, Kind>,
    known: Option<&'a super::Known>,
) -> impl Iterator<Item = (Kind, std::ops::Range<usize>)> + 'a {
    let keys = known.is_none();
    let mut fields = headers(text, hidden).peekable();
    let mut previous_volume = 0;
    let mut market = false;
    std::iter::from_fn(move || {
        while let Some(h) = fields.next() {
            let Some(mut kind) = h.kind else { continue };
            if keys != (kind == Kind::Key) {
                continue;
            }
            let mut from = h.from;
            let mut end = from;
            if matches!(kind, Kind::Volume | Kind::MarketVolume) {
                market = market_context(&text[previous_volume..h.start], market);
                previous_volume = h.from;
                if market || kind == Kind::MarketVolume {
                    if let Some(range) = market_number(&text[from..], h.compact && !market) {
                        return Some((Kind::MarketVolume, from + range.start..from + range.end));
                    }
                    continue;
                }
                kind = Kind::Sum;
            }
            if matches!(
                kind,
                Kind::ClientOrder | Kind::OrderSize | Kind::Remainder | Kind::Sum
            ) {
                let rest = &text[from..];
                let scalar = rest
                    .strip_prefix("Some(")
                    .unwrap_or(rest)
                    .trim_start_matches(['\\', '"', '\'']);
                if scalar.starts_with(super::record::PERCENT)
                    && !rest.starts_with(super::record::PERCENT)
                {
                    // Inside a quoted or Some(...) result the percentage can be followed by
                    // a bare amount. Preserve the marker but keep the enclosure private.
                    if let Some((width, len)) = enclosure(rest) {
                        let start = rest.len() - scalar.len() + 1;
                        let closing = if width == 0 {
                            usize::from(rest.starts_with("Some(") && rest[..len].ends_with(')'))
                        } else {
                            width
                        };
                        let end = len.saturating_sub(closing);
                        if end > start {
                            return Some((kind, from + start..from + end));
                        }
                        if end == start {
                            continue;
                        }
                    }
                }
                if scalar.starts_with(LABEL)
                    || scalar.starts_with("<сумма>")
                    || scalar.starts_with("<процент>")
                {
                    continue;
                }
                if let Some(range) = wire_scalar(rest, kind) {
                    if kind == Kind::Remainder
                        && rest[range.clone()]
                            .bytes()
                            .all(|b| matches!(b, b'0' | b'.' | b','))
                    {
                        continue;
                    }
                    return Some((kind, from + range.start..from + range.end));
                }
                if matches!(kind, Kind::OrderSize | Kind::ClientOrder) {
                    continue;
                }
            }
            let quantity = known
                .filter(|_| matches!(kind, Kind::Sum | Kind::Remainder))
                .and_then(|k| {
                    // An uppercase unit can itself precede a colon and look like a heading.
                    let limit = fields.peek().map_or(text.len(), |next| {
                        if next.colon && next.kind.is_none() && !next.counter {
                            next.from
                        } else {
                            next.start
                        }
                    });
                    let value = text.get(from..limit)?.split(['\r', '\n']).next()?;
                    super::shapes::quantity(value, &k.coins)
                });
            let closed = if let Some(range) = quantity {
                end += range.end;
                from += range.start;
                while fields.next_if(|next| next.start < end).is_some() {}
                true
            } else if let Some((width, len)) = enclosure(&text[from..]) {
                end += len;
                while fields.next_if(|next| next.start < end).is_some() {}
                // Keep the delimiters when stripping them would pull following prose into
                // this value on the next export.
                let after = text[end..].trim_start_matches([' ', '\t']);
                let separated = after.is_empty()
                    || after.starts_with(['\r', '\n'])
                        && !after
                            .trim_start_matches(['\r', '\n'])
                            .starts_with([' ', '\t'])
                    || kind == Kind::Sum
                        && (after.starts_with("vs ")
                            || after.starts_with(',') && text[from..].starts_with("Some("))
                    || after.len() < text.len() - end
                        && fields.peek().is_some_and(|next| {
                            next.start == text.len() - after.len() && (!keys || next.assignment)
                        });
                let closed = separated || !keys && text[end..].starts_with([')', ']', '}', '»']);
                if closed && !separated && width > 0 && len > width * 2 {
                    from += width;
                    end -= width;
                }
                closed
            } else {
                false
            };
            if !closed {
                loop {
                    let limit = fields.peek().map_or(text.len(), |next| next.start);
                    let part = &text[end..limit];
                    // An indented continuation still belongs to the private value.
                    let line = part
                        .match_indices(['\r', '\n'])
                        .find_map(|(i, _)| {
                            let after = &part[i + 1..];
                            (!after
                                .strip_prefix('\n')
                                .unwrap_or(after)
                                .starts_with([' ', '\t']))
                            .then_some(&part[..i])
                        })
                        .unwrap_or(part);
                    let length = match kind {
                        Kind::Sum => line.find(LABEL).filter(|&i| i > 0).unwrap_or(line.len()),
                        _ => line.len(),
                    };
                    if length < part.len() {
                        end += length;
                        break;
                    }
                    end = limit;
                    let Some(next) = fields.peek() else { break };
                    if keys && !next.assignment {
                        fields.next();
                        continue;
                    }
                    let before = part.trim_end();
                    // Padding and assignments inside a credential are part of the same value.
                    let assignment = if keys {
                        next.start > from
                            && text[..next.start].ends_with([' ', '\t', ',', ';'])
                            && !text[from..next.start].trim().eq_ignore_ascii_case("Basic")
                            && !text[from..next.start].trim().eq_ignore_ascii_case("Bearer")
                    } else {
                        next.start > from || next.kind.is_some()
                    };
                    if (!next.colon && assignment)
                        || ((next.kind.is_some() || next.counter)
                            && (before.ends_with([',', ';', '"', '\'', '»'])
                                || before.starts_with('<') && before.ends_with('>')))
                    {
                        break;
                    }
                    fields.next();
                }
                // A wrapped credential owns its padding. Leave one separating space
                // before the next diagnostic, and preserve line and TSV boundaries.
                let value = &text[from..end];
                if keys
                    && value.ends_with(' ')
                    && fields
                        .peek()
                        .is_some_and(|next| next.start == end && next.assignment)
                {
                    end -= 1;
                } else {
                    end = from + value.trim_end().len();
                }
            }
            if end > from && (!h.spaced_file || looks_like_path(&text[from..end])) {
                return Some((kind, from..end));
            }
        }
        None
    })
}

/// A spaced file heading can introduce an OS diagnostic instead of a file.
fn looks_like_path(value: &str) -> bool {
    value.contains(['/', '\\', MASK, UNIT])
        || value.starts_with('<')
        || value.split_whitespace().any(|token| {
            token
                .trim_end_matches([',', ';', ':', ')'])
                .rsplit_once('.')
                .is_some_and(|(_, ext)| !ext.is_empty() && ext.chars().all(char::is_alphanumeric))
        })
}

/// A single foreign word invalidates the entire identification, including any inferred id.
fn resolved(value: &str, kind: Kind) -> Option<&str> {
    static PREFIX: LazyLock<Regex> = LazyLock::new(|| {
        fixed(&format!(
            r"^(?:[\x00-\x02]|{}|{}|(?i:none|true|false)|\?|[0-9]+)",
            super::vocabulary::PLACEHOLDER,
            super::vocabulary::bare_aliases()
        ))
    });
    let head = PREFIX.find(value)?.as_str();
    if kind == Kind::Key && !head.starts_with(['<', MASK]) {
        return None;
    }
    if head.starts_with(|c: char| c.is_ascii_digit())
        && !matches!(kind, Kind::Core | Kind::Strategy)
    {
        return None;
    }
    let tail = &value[head.len()..];
    if kind == Kind::Core
        && (head.starts_with("Ядро ") || head.starts_with(|c: char| c.is_ascii_digit()))
    {
        // The session and tape writers put the numeric uid immediately before the reason.
        static LISTING: LazyLock<Regex> =
            LazyLock::new(|| fixed(r"^: (?:listing stopped after|listed) [0-9]+ rows\b"));
        if matches!(tail, ": no session" | ": no session, retry") || LISTING.is_match(tail) {
            return Some(head);
        }
    }
    if !tail.is_empty() && !tail.starts_with(|c: char| c.is_whitespace() || ":,;.!?".contains(c)) {
        return None;
    }
    let mut number = false;
    for token in tail.split_whitespace() {
        let term = token
            .trim_matches([':', ',', ';', '.', '!', '?'])
            .to_lowercase();
        if term.is_empty() {
            continue;
        }
        if !(super::vocabulary::error_word(&term)
            || number && term.bytes().all(|c| c.is_ascii_digit()))
        {
            return None;
        }
        number = matches!(term.as_str(), "code" | "error");
    }
    Some(head)
}

/// Hide credentials before names or labels can consume their headers.
pub(super) fn keys(record: &mut Record) {
    record.edit(|text, out| {
        for (kind, span) in spans(text, &HashMap::new(), None) {
            if resolved(&text[span.clone()], kind).is_none() {
                out.hide(span, "<ключ>");
            }
        }
    });
}

impl Cleaner {
    /// Resolve whole identities and hide unknown values through the same bounds in every source.
    pub(super) fn fields(
        &mut self,
        record: &mut Record,
        slots: &super::known::Slots,
        core: Option<u64>,
        prose: bool,
    ) {
        record.edit(|text, out| {
            for (kind, span) in spans(text, &slots.headers, Some(&self.known)) {
                let raw = &text[span.clone()];
                let value = raw
                    .trim_end_matches(['}', ']', ',', ' ', '\t'])
                    .trim_matches(['"', '\'', '«', '»', ',', '.', ';', '!'])
                    .trim();
                if let Some(head) = resolved(raw, kind) {
                    if kind == Kind::Strategy && head.starts_with([MASK, UNIT]) {
                        if let Some(alias) = slots.strategies.get(&span.start) {
                            out.hide(span.start..span.start + 1, alias);
                        }
                    }
                    if head.starts_with(|c: char| c.is_ascii_digit()) {
                        let alias = if kind == Kind::Core {
                            self.core_number(head)
                        } else {
                            self.strategy_label(core, head, prose)
                        };
                        out.hide(span.start..span.start + head.len(), &alias);
                    }
                    continue;
                }
                if value.len() == 1 && value.starts_with([MASK, LABEL, UNIT]) {
                    let offset = span.start + raw.find(value).unwrap_or_default();
                    if kind == Kind::Strategy {
                        if let Some(alias) = slots.strategies.get(&offset) {
                            out.hide(span, alias);
                            continue;
                        }
                    }
                    out.hide(span.start..offset, "");
                    out.hide(offset + 1..span.end, "");
                    continue;
                }
                let alias = match kind {
                    Kind::Core => self.known.core(value),
                    Kind::Strategy => self.known.strategy(value, core),
                    Kind::Group => GROUP_ALIAS.into(),
                    Kind::Preset if self.known.shipped.contains(&value.to_lowercase()) => {
                        value.into()
                    }
                    Kind::Preset => PRESET_ALIAS.into(),
                    Kind::Name => "<имя>".into(),
                    Kind::Address => "<адрес>".into(),
                    Kind::Path => "<путь>".into(),
                    Kind::Id => "<id>".into(),
                    Kind::ClientOrder => self.known.history.order_alias(raw),
                    Kind::MarketVolume => {
                        out.hide(span, raw);
                        continue;
                    }
                    Kind::Volume | Kind::Sum | Kind::OrderSize | Kind::Remainder => {
                        "<сумма>".into()
                    }
                    Kind::Key => continue,
                };
                out.hide(span, &alias);
            }
        });
    }
}
