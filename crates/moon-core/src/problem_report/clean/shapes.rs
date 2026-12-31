//! Recognizable private values outside named fields.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use super::record::Record;
use super::vocabulary::{COUNTERS, EXTENSIONS, Kind};
use super::{Known, fixed, word};

/// Cover URL and path tails before looking for domains, tokens or monetary values inside them.
pub(super) fn hide(record: &mut Record, known: &Known, code: bool, prose: bool) {
    paths(record);
    alias_paths(record);
    record.addresses();
    people(record, known);
    hosts(record);
    if !code {
        keys(record);
        results(record);
    }
    sums(record, &known.coins, prose);
    if !code {
        // Labelled and currency-only amounts now occupy the same single slot.
        percentages(record, &known.coins);
    }
}

/// A result can follow an amount, including in brackets. Match the sign with the value,
/// before the ordinary quantity pass consumes quotes or a Debug enclosure.
pub(super) fn percentages(record: &mut Record, coins: &HashSet<String>) {
    static PCT_FIELD: LazyLock<Regex> = LazyLock::new(|| fixed(r"(?i-u)%|pct|percent"));
    static HEADING: LazyLock<Regex> =
        LazyLock::new(|| fixed(r"(?i)pnl|profit|roe|loss|result|прибыль|профит|убыток|результат"));
    static RESULT: LazyLock<Regex> = LazyLock::new(|| {
        fixed(concat!(
            r#"(?i)(?:\b|_)(?:(?:[a-z]+)?(?:pnl|profit|roe)|loss|прибыль|профит|убыток|(?:deal|trade|order|position)[ _-]?result|результат (?:сделки|ордера|позиции))"#,
            r#"(?P<pct>[ _-]?(?:pct|percent))?\b["']?[ \t]*[:=]?[ \t]*["']?(?:Some\()?"#,
            r#"(?:[\x00\x01][ \t]*(?:(?P<unit>[\p{L}]+)[ \t]+)?[,;/:=]?[ \t]*)?"#,
            r#"[(\[]?[ \t]*(?P<value>[+−-]?[0-9]+(?:[.,][0-9]+)?(?:[eE][+-]?[0-9]+)?(?:[ \t]*%)?)"#
        ))
    });
    record.edit(|text, out| {
        if !PCT_FIELD.is_match(text) || !HEADING.is_match(text) {
            return;
        }
        for found in RESULT.captures_iter(text) {
            // A lower-case ticker can remain after a masked amount in a quote.
            if found
                .name("unit")
                .is_some_and(|unit| !coins.contains(&unit.as_str().to_uppercase()))
            {
                continue;
            }
            let value = found.name("value").expect("result reading");
            if !value.as_str().ends_with('%') && found.name("pct").is_none() {
                continue;
            }
            let heading = text[..value.start()].trim_end_matches(|c: char| !c.is_alphabetic());
            static PUBLIC: LazyLock<Regex> = LazyLock::new(|| {
                fixed(r"(?i)(?:take|stop|trailing|тейк|стоп|трейлинг|packet|network)[ _-]*(?:profit|loss|профит|убыток)(?:[ _-]?(?:pct|percent))?$")
            });
            if PUBLIC.is_match(heading) {
                continue;
            }
            out.percent(value.range());
        }
    });
}

/// Aggregate performance labels are private even when the value is a percentage.
fn results(record: &mut Record) {
    static RESULT: LazyLock<Regex> = LazyLock::new(|| {
        fixed(concat!(
            r#"(?i)\b(?:win[ _-]?rate|profit[ _-]?factor|pf|recovery[ _-]?factor|(?:max[ _-]?)?drawdown|expectancy|payoff|sharpe|holdout_loses|доля побед|винрейт|просадка)(?:_pct)?\b["']?[ \t]*[:=]?[ \t]*["']?(?:Some\()?"#,
            r"(?P<value>true|false|[+−-]?[0-9]+(?:[.,][0-9]+)?(?:[eE][+-]?[0-9]+)?(?:[ \t]*%)?)"
        ))
    });
    record.edit(|text, out| {
        for found in RESULT.captures_iter(text) {
            out.hide(
                found.name("value").expect("result value").range(),
                "<скрыто>",
            );
        }
    });
}

/// The numeric end of a generated path segment looks like compressed IPv6 on re-export.
fn alias_paths(record: &mut Record) {
    static PATH: LazyLock<Regex> =
        LazyLock::new(|| fixed(r"(?:(?:Ядро|[Сс]тратегия) \??[0-9]+::)+"));
    record.edit(|text, out| {
        for path in PATH.find_iter(text) {
            let tail = &text[path.end()..];
            if tail.is_empty()
                || [
                    "Ядро ",
                    "Стратегия ",
                    "стратегия ",
                    "группа",
                    "свой пресет",
                    "<",
                ]
                .iter()
                .any(|alias| tail.starts_with(alias))
            {
                out.hide(path.range(), path.as_str());
            }
        }
    });
}

/// A dotted folder can contain commas or apostrophes, even inside a JSON string.
fn path_end(tail: &str) -> usize {
    static END: LazyLock<Regex> = LazyLock::new(|| fixed(r#"\.[a-zA-Z0-9]+(?:["'»\s,;:)]|$)"#));
    let tail = tail
        .split_once(['"', '»'])
        .map_or(tail, |(s, _)| s.trim_end_matches('\\'));
    let file = tail.rfind(['/', '\\']).map_or(0, |i| i + 1);
    for m in END.find_iter(tail) {
        if m.as_str().ends_with('\'') && tail[m.end()..].starts_with(char::is_alphabetic) {
            continue;
        }
        let ext = m
            .as_str()
            .trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
        if (m.start() >= file && !m.as_str().ends_with(char::is_whitespace))
            || ((m.start() >= file || m.as_str().ends_with([':', ',', ';']))
                && EXTENSIONS.contains(&ext[1..].to_ascii_lowercase().as_str()))
        {
            return m.start() + ext.len();
        }
    }
    tail.trim_end().len()
}

/// Paths may contain spaces and doubled JSON separators. A UNC root starts at a boundary.
fn paths(record: &mut Record) {
    static START: LazyLock<Regex> = LazyLock::new(|| {
        fixed(
            r"(?i)<(?:home|data|temp)>[\\/]|[a-z][a-z0-9+.-]*://|[a-z]:[\\/]|\\\\|~/|\.\.[\\/]|//[^\s/]|/[\p{L}\p{N}_.-]+/",
        )
    });
    record.edit(|text, out| {
        let mut starts = START
            .find_iter(text)
            .filter(|m| {
                let before = text[..m.start()].chars().next_back();
                if m.as_str() == r"\\" {
                    return before.is_none_or(|c| c.is_whitespace() || "\"'«=([{,;".contains(c))
                        && !text[m.end()..]
                            .trim_start_matches('\\')
                            .starts_with(['"', '\'']);
                }
                !m.as_str().starts_with(['/', '.'])
                    || !before.is_some_and(|c| word(c) || ":/.<>%".contains(c))
            })
            .peekable();
        while let Some(m) = starts.next() {
            if m.start() < out.at {
                continue;
            }
            let prefix = m.as_str();
            if prefix.ends_with("://") && !prefix.eq_ignore_ascii_case("file://") {
                let tail = &text[m.end()..];
                let end = tail
                    .find(|c: char| c.is_whitespace() || "\"'»<>".contains(c))
                    .unwrap_or(tail.len());
                out.hide(m.start()..m.end() + end, "<адрес>");
                continue;
            }
            let limit = starts.peek().map_or(text.len(), |next| next.start());
            let tail = text[m.end()..limit]
                .split(['\r', '\n'])
                .next()
                .unwrap_or_default();
            let end = path_end(tail);
            out.hide(m.start()..m.end() + end, "<путь>");
        }
    });
}

/// A price diagnostic needs both a trading label and a numeric reading.
fn price_field(name: &str, rest: &str) -> bool {
    static PRICE: LazyLock<Regex> = LazyLock::new(|| {
        fixed(
            r"(?i)^(?:min\.|max\.|last|cur|use|best|buy|sell|fast|trade|weighted)?(?:price|ask|bid)$",
        )
    });
    if name.eq_ignore_ascii_case("Avg.Price") || name.eq_ignore_ascii_case("rate") {
        let separator = rest.trim_start_matches(['\\', '"', '\'', ' ', '\t']);
        let Some(tail) = separator.strip_prefix([':', '=']) else {
            return false;
        };
        let value = tail.trim_start_matches(['\\', '"', '\'', ' ', '\t']);
        let fraction = value.trim_start_matches(|c: char| c.is_ascii_digit());
        // A bare, directly attached integer is indistinguishable from a port.
        return value.len() > fraction.len()
            && (value.len() < tail.len()
                || separator.starts_with('=')
                || fraction
                    .strip_prefix(['.', ','])
                    .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit())));
    }
    rest.strip_prefix(':').is_some_and(|tail| {
        tail.trim_start_matches([' ', '\t'])
            .starts_with(|c: char| c.is_ascii_digit())
            && PRICE.is_match(name)
    })
}

/// Only known verbs in API messages and exact exchange hosts in transport
/// diagnostics are public. A port, path or longer domain invalidates either.
fn exchange_diagnostic(host: &str, before: &str, after: &str) -> bool {
    if after.starts_with(['/', '?', '#', '.', '-'])
        || after.starts_with('\\') && !after.trim_start_matches('\\').starts_with('"')
    {
        return false;
    }
    let transport = after.starts_with(": Orders_") || after.starts_with(": wsAPI ws");
    if super::vocabulary::EXCHANGE_HOSTS.contains(&host) {
        return transport || before.ends_with("TimeSync ") && after.starts_with(" Offset");
    }
    if !super::vocabulary::ORDER_METHODS.contains(&host) {
        return false;
    }
    if transport || before.split_ascii_whitespace().next_back() == Some("WS_API") {
        return true;
    }
    let trim = |c: char| matches!(c, ' ' | '\t' | '"' | '\'' | '\\');
    before
        .trim_end_matches(trim)
        .strip_suffix([':', '='])
        .is_some_and(|field| {
            matches!(
                field.trim_end_matches(trim).rsplit(|c| !word(c)).next(),
                Some("op" | "method")
            )
        })
}

/// Dotted keys and client order fields can also use a colon before their masked value.
fn hosts(record: &mut Record) {
    static HOST: LazyLock<Regex> = LazyLock::new(|| {
        fixed(r"(?i-u)<addr>|(?:[a-z0-9-]+\.)+[a-z]{2,}(?::[0-9]+)?|[a-z][a-z0-9_-]*:[0-9]{1,5}")
    });
    record.edit(|text, out| {
        for m in HOST.find_iter(text) {
            let host = m.as_str();
            if host != "<addr>" {
                if text[..m.start()]
                    .chars()
                    .next_back()
                    .is_some_and(|c| word(c) || ".:-".contains(c))
                    || text[m.end()..].starts_with(word)
                {
                    continue;
                }
                let name = host.split(':').next().unwrap_or(host);
                if price_field(name, &text[m.start() + name.len()..])
                    || (name.eq_ignore_ascii_case("rq") && host.ends_with(":0"))
                    || text[m.end()..].starts_with('%')
                        && super::fields::classify(name) == Some(Kind::Sum)
                {
                    continue;
                }
                if let Some((_, ext)) = name.rsplit_once('.') {
                    if exchange_diagnostic(host, &text[..m.start()], &text[m.end()..]) {
                        continue;
                    }
                    let tail =
                        text[m.end()..].trim_start_matches(['\\', '"', '\'', ']', ' ', '\t']);
                    let assignment = tail.starts_with(['=', '＝']);
                    if (!assignment && EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
                        || (assignment && super::fields::classify(name).is_some())
                        || (tail.starts_with([':', '：'])
                            && matches!(
                                super::fields::classify(name),
                                Some(Kind::Key | Kind::ClientOrder)
                            ))
                    {
                        continue;
                    }
                } else if text[m.end()..]
                    .strip_prefix([':', '.'])
                    .is_some_and(|tail| tail.starts_with(|c: char| c.is_ascii_digit()))
                    || COUNTERS.contains(&name.to_ascii_lowercase().as_str())
                {
                    continue;
                }
            }
            out.hide(m.range(), "<адрес>");
        }
    });
}

/// A stream, venue or price print needs a market or a number on its left.
fn public_market(local: &str, domain: &str, known: &Known) -> bool {
    let domain = domain.to_lowercase();
    let symbol = local.to_ascii_uppercase();
    let pair = crate::symbol::parse::split_market(&symbol, crate::symbol::Exchange::Unknown);
    let price = domain.split_once('.').map_or((domain.as_str(), "0"), |p| p);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let market = digits(local)
        || known.coins.contains(&symbol)
        || (!pair.base.is_empty() && !pair.quote.is_empty());
    market
        && (super::vocabulary::STREAMS.contains(&domain.as_str())
            || known.exchanges.contains(&domain)
            || crate::venue::Brand::ALL.iter().any(|b| b.slug() == domain)
            || (domain == "book" && !pair.quote.is_empty() && known.coins.contains(pair.base))
            || (digits(price.0) && digits(price.1)))
}

/// An SSH login is private even after the sink or a previous pass masked its host.
fn people(record: &mut Record, known: &Known) {
    static USER: LazyLock<Regex> = LazyLock::new(|| {
        fixed(
            r"(?i)[\w.+$%\\\x00\x02-]+@(?:[\w.-]+|<addr>|<адрес>|[\x00\x02])(?::[0-9]+)?|@\w{4,}|(?:chat|user|чат)(?:[ _-]?id)?[ \t]+-?[0-9]{5,}",
        )
    });
    record.edit(|text, out| {
        for m in USER.find_iter(text) {
            if let Some((local, domain)) = m.as_str().split_once('@') {
                if !local.is_empty() && public_market(local, domain, known) {
                    continue;
                }
            }
            if text[..m.start()].chars().next_back().is_some_and(word) {
                continue;
            }
            let start = m
                .as_str()
                .rfind([' ', '\t'])
                .map_or(m.start(), |i| m.start() + i + 1);
            out.hide(start..m.end(), "<id>");
        }
    });
}

/// Check both sides of each equals sign, including a padded key glued to another token.
pub(super) fn token_parts<'a>(token: regex::Match<'a>) -> impl Iterator<Item = (usize, &'a str)> {
    let mut start = token.start();
    token.as_str().split('=').map(move |part| {
        let at = start;
        start += part.len() + 1;
        (at, part)
    })
}

/// Only a named build field can vouch for a 64-digit revision.
pub(super) fn diagnostic(value: &str, before: &str) -> bool {
    if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        return hex.len() <= 16 && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    if value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        let Some(field) = before
            .trim_end_matches([' ', '\t', '"', '\''])
            .strip_suffix(['=', ':'])
        else {
            return false;
        };
        let name = field
            .trim_end_matches([' ', '\t', '"', '\''])
            .rsplit(|c| !word(c))
            .next()
            .unwrap_or_default();
        return matches!(
            name.to_ascii_lowercase().as_str(),
            "commit" | "build" | "rev" | "sha" | "sha256" | "hash"
        );
    }
    value.bytes().all(|b| b.is_ascii_digit())
        || (value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit()))
        || (value.len() == 36 && uuid::Uuid::parse_str(value).is_ok())
}

/// Mask from the first suspicious part through any space-separated Base64 blocks.
fn keys(record: &mut Record) {
    static KEY: LazyLock<Regex> = LazyLock::new(|| fixed(r"[A-Za-z0-9+/=_-]{19,}"));
    record.edit(|text, out| {
        for m in KEY.find_iter(text) {
            if m.start() < out.at {
                continue;
            }
            let Some((start, hex)) = token_parts(m).find_map(|(start, token)| {
                let hex = (token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()))
                    || ((token.starts_with("0x") || token.starts_with("0X")) && token.len() > 18);
                let mixed = token.len() >= 24
                    && token.bytes().any(|b| b.is_ascii_digit())
                    && token.bytes().any(|b| b.is_ascii_alphabetic());
                ((hex || mixed)
                    && !diagnostic(token, &text[..start])
                    && !super::leftovers::subscription(token, &text[start + token.len()..]))
                .then_some((start, hex))
            }) else {
                continue;
            };
            let mut end = m.end();
            loop {
                if hex {
                    break;
                }
                let tail = &text[end..];
                let part = tail.trim_start_matches([' ', '\t']);
                if part.len() == tail.len() {
                    break;
                }
                let block = part
                    .split(|c: char| !c.is_ascii_alphanumeric() && !"+/=".contains(c))
                    .next()
                    .unwrap_or_default();
                if block.len() < 4 || !block.bytes().any(|b| !b.is_ascii_lowercase()) {
                    break;
                }
                end += tail.len() - part.len() + block.len();
            }
            out.hide(start..end, "<ключ>");
        }
    });
}

/// Share the grouping and decimal grammar between labelled and free amounts.
pub(super) const NUMBER: &str = r"[+−-]?[0-9]+(?:(?:[.,]|[^\S\r\n]+)[0-9]+)*(?:[eE][+-]?[0-9]+)?";

/// Match the horizontal whitespace in NUMBER without joining two log lines.
fn gap(c: char) -> bool {
    c.is_whitespace() && !matches!(c, '\r' | '\n')
}

/// Apply spelling restrictions only to catalogue tickers. Currencies always match.
fn unit_case(unit: &str, coins: &HashSet<String>, prose: bool) -> bool {
    if !unit.contains(char::is_lowercase) {
        return true;
    }
    if !prose {
        return unit.contains(char::is_uppercase) && coins.contains(unit);
    }
    if unit.chars().filter(|c| c.is_alphabetic()).nth(2).is_none() {
        return false;
    }
    let folded = unit.to_lowercase();
    !super::vocabulary::ORDINARY_UNITS.contains(&folded.as_str())
        && !super::vocabulary::diagnostic_word(&folded)
}

/// Include optional scale and currency. A labelled sum can have a delisted ticker.
fn unit_end(after: &str, coins: &HashSet<String>, labelled: bool, prose: bool) -> Option<usize> {
    static UNIT: LazyLock<Regex> = LazyLock::new(|| fixed(r"^(?:[$€₽£¥\x02]|[\p{L}0-9]+)"));
    let suffix = after.trim_start_matches(gap);
    let scaled = suffix
        .strip_prefix(['k', 'K', 'к', 'К', 'm', 'M', 'м', 'М'])
        .map(|s| s.trim_start_matches(gap));
    for candidate in std::iter::once(suffix).chain(scaled) {
        let Some(unit) = UNIT.find(candidate) else {
            continue;
        };
        let tail = &candidate[unit.end()..];
        let unit = unit.as_str();
        if !tail.starts_with(word)
            && !(tail.starts_with(':') && COUNTERS.contains(&unit.to_ascii_lowercase().as_str()))
            && (!labelled || !tail.starts_with('='))
            && (currency(unit)
                || unit_case(unit, coins, prose) && coins.contains(&unit.to_uppercase())
                || labelled && unit.chars().all(char::is_uppercase))
        {
            return Some(after.len() - tail.len());
        }
    }
    None
}

/// A space before a digit-leading ticker can look like a thousands separator.
fn suffix_len(
    number: &str,
    tail: &str,
    coins: &HashSet<String>,
    labelled: bool,
    prose: bool,
) -> Option<usize> {
    if let Some((_, digits)) = number.rsplit_once(gap) {
        let letters = tail.split(|c: char| !c.is_alphanumeric()).next()?;
        let ticker = format!("{digits}{letters}");
        if !letters.is_empty()
            && unit_case(&ticker, coins, prose)
            && coins.contains(&ticker.to_uppercase())
        {
            return Some(letters.len());
        }
    }
    unit_end(tail, coins, labelled, prose)
}

/// The last group before a percent sign is a separate reading, even after a grouped sum.
fn amount_part<'a>(number: &'a str, tail: &str) -> &'a str {
    if tail.starts_with('%') {
        return number
            .rsplit_once(gap)
            .map_or("", |(amount, _)| amount.trim_end());
    }
    number
}

/// Read a range once. A unit on either endpoint identifies the whole range as money.
fn chain(
    text: &str,
    first: &str,
    coins: &HashSet<String>,
    labelled: bool,
    prose: bool,
) -> (usize, bool) {
    static NEXT: LazyLock<Regex> = LazyLock::new(|| {
        fixed(&format!(
            r"^[^\S\r\n]*(?:/|->|\.\.|→|–|-)[^\S\r\n]*({NUMBER})"
        ))
    });
    let mut end = first.len();
    let mut number = first;
    let mut monetary = labelled;
    loop {
        let tail = &text[end..];
        if let Some(unit) = suffix_len(number, tail, coins, labelled, prose) {
            end += unit;
            monetary = true;
        } else if let Some(rest) = tail.strip_prefix(['k', 'K', 'к', 'К', 'm', 'M', 'м', 'М']) {
            if !rest.starts_with(word) {
                end += tail.len() - rest.len();
            }
        }
        let Some(capture) = NEXT.captures(&text[end..]) else {
            break;
        };
        let endpoint = capture.get(1).expect("range endpoint");
        number = amount_part(endpoint.as_str(), &text[end + endpoint.end()..]);
        if number.is_empty() {
            break;
        }
        end += endpoint.start() + number.len();
    }
    (end, monetary)
}

/// A public level or a masked result may precede the amount under a monetary heading.
pub(super) fn quantity(value: &str, coins: &HashSet<String>) -> Option<std::ops::Range<usize>> {
    static FOLLOWING: LazyLock<Regex> = LazyLock::new(|| fixed(NUMBER));
    if value.starts_with("<сумма>") {
        return Some(0.."<сумма>".len());
    }
    if value
        .strip_prefix("None")
        .is_some_and(|tail| tail.starts_with(" vs ") || tail.starts_with(','))
    {
        return Some(0..0);
    }
    let mut numbers = FOLLOWING.find_iter(value).peekable();
    if value.starts_with(super::record::PERCENT) {
        if numbers.peek().is_none() || value[1..].trim_start().starts_with("<сумма>") {
            return Some(0..0);
        }
    } else if numbers.peek()?.start() != 0 {
        return None;
    }
    for number in numbers {
        let amount = amount_part(number.as_str(), &value[number.end()..]);
        if !amount.is_empty() {
            let start = number.start();
            let (len, _) = chain(&value[start..], amount, coins, true, false);
            let end = start + len;
            let tail = &value[end..];
            return (tail.starts_with("->")
                || !tail.starts_with(|c| word(c) || matches!(c, '-' | '+')))
            .then_some(start..end);
        }
        let rest = &value[number.end() + 1..];
        if rest.trim_start().starts_with("<сумма>") {
            return Some(0..0);
        }
    }
    Some(0..0)
}

/// Stop at punctuation so adjacent scaled amounts never rescan the rest of the line.
fn minute_interval(after: &str) -> bool {
    let word = after
        .trim_start()
        .split(|c: char| !c.is_alphabetic())
        .next()
        .unwrap_or_default();
    matches!(
        word.to_ascii_lowercase().as_str(),
        "candle" | "candles" | "bar" | "bars" | "interval" | "timeframe"
    )
}

/// Hide monetary quantities while retaining market pairs and minute candle intervals.
fn sums(record: &mut Record, coins: &HashSet<String>, prose: bool) {
    // Consume a clock as a whole so its seconds cannot absorb an adjacent amount.
    static AMOUNT: LazyLock<Regex> = LazyLock::new(|| {
        fixed(&format!(
            r"[0-9]{{2}}:[0-9]{{2}}:[0-9]{{2}}(?:\.[0-9]+)?|{NUMBER}"
        ))
    });
    record.edit(|text, out| {
        let mut scanned = 0;
        for m in AMOUNT.find_iter(text) {
            if m.start() < scanned || m.as_str().contains(':') {
                continue;
            }
            let before = &text[..m.start()];
            let number = amount_part(m.as_str(), &text[m.end()..]);
            if number.is_empty() {
                continue;
            }
            let end = m.start() + number.len();
            let after = &text[end..];
            let left = before.trim_end_matches(gap);
            let start = left
                .trim_end_matches(|c: char| c.is_alphabetic() || "$€₽£¥\x02".contains(c))
                .len();
            let prefix = &left[start..];
            let scaled_end = after
                .strip_prefix(['k', 'K', 'к', 'К', 'm', 'M', 'м', 'М'])
                .unwrap_or(after);
            if currency(prefix)
                && !(after.starts_with('m') && minute_interval(scaled_end))
                && !left[..start]
                    .chars()
                    .next_back()
                    .is_some_and(|c| word(c) || "/-".contains(c))
                && !scaled_end.starts_with(|c| word(c) || c == ':')
            {
                scanned = m.start() + chain(&text[m.start()..], number, coins, true, prose).0;
                out.hide(start..scanned, "<сумма>");
                continue;
            }
            let rejected = before
                .chars()
                .next_back()
                .is_some_and(|c| word(c) || c == '.')
                || before
                    .strip_suffix(':')
                    .is_some_and(|s| s.ends_with(|c: char| c.is_ascii_digit()))
                || [
                    "Ядро ",
                    "Ядро ?",
                    "ядро ",
                    "Стратегия ",
                    "стратегия ",
                    "core ",
                ]
                .iter()
                .any(|p| before.ends_with(p));
            // A clock, version or id may have absorbed the next number as a thousands group.
            let mut amount = m.start();
            if rejected {
                let Some(space) = number.find(gap) else {
                    continue;
                };
                let remaining = number[space..].trim_start();
                if !remaining.starts_with(|c: char| c.is_ascii_digit()) {
                    continue;
                }
                amount = end - remaining.len();
            }
            let (len, monetary) = chain(&text[amount..], &text[amount..end], coins, false, prose);
            scanned = amount + len;
            if monetary {
                let end = scanned;
                if !text[amount..end].contains(char::is_whitespace)
                    && coins.contains(&text[amount..end].to_ascii_uppercase())
                {
                    continue;
                }
                out.hide(amount..end, "<сумма>");
            }
        }
    });
}

/// Fiat, stable currencies and private unit slots may appear on either side of an amount.
pub(super) fn currency(unit: &str) -> bool {
    matches!(
        unit.to_uppercase().as_str(),
        "\x02"
            | "$"
            | "€"
            | "₽"
            | "£"
            | "¥"
            | "USD"
            | "USDT"
            | "USDC"
            | "EUR"
            | "RUB"
            | "РУБ"
            | "GBP"
            | "JPY"
            | "CNY"
    )
}
