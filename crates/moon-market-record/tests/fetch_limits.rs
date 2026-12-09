//! Pin the pre-extraction exchange and pager limits in one read-only snapshot.

use std::fmt::Write as _;

use moon_market_record::fetch::venue_caps::{kline_route, reach_table};

/// Record the effective limits for each venue in production directory order.
fn venue_limits(out: &mut String) {
    for entry in reach_table() {
        let venue = format!("{:?}/{:?}", entry.venue.brand, entry.venue.kind);
        if let Some(route) = kline_route(entry.venue) {
            writeln!(
                out,
                "{venue} | kline | {route:?}, host={}, rows={}, weight={}, depth_bars={:?}",
                route.host(),
                route.max_rows(),
                route.request_weight(),
                route.depth_bars(),
            )
            .unwrap();
        } else {
            writeln!(out, "{venue} | kline | None").unwrap();
        }
        if let Some(route) = entry.rest {
            writeln!(
                out,
                "{venue} | trade | {route:?}, host={}, rows={}, weight={}, interval_ms={}, query_ms={:?}, retention_ms={:?}",
                route.host(),
                route.max_rows(),
                route.request_weight(),
                route.page_interval().as_millis(),
                route.max_query_ms(),
                entry.rest_retention_ms,
            )
            .unwrap();
        } else {
            writeln!(out, "{venue} | trade | None").unwrap();
        }
        if let Some(route) = entry.archive {
            writeln!(
                out,
                "{venue} | archive | {route:?}, host={}, interval_ms={}, publish_lag_ms={}, format={:?}, linear_only={}",
                route.host(),
                route.page_interval().as_millis(),
                route.publish_lag_ms(),
                route.format(),
                entry.archive_linear_only,
            )
            .unwrap();
        } else {
            writeln!(out, "{venue} | archive | None").unwrap();
        }
    }
}

/// Find the start of each named constant, excluding const functions and anonymous blocks.
fn declarations(source: &str) -> impl Iterator<Item = &str> {
    source
        .match_indices("const ")
        .filter_map(|(offset, token)| {
            let prefix = source[..offset]
                .rsplit_once('\n')
                .map_or(&source[..offset], |(_, line)| line)
                .trim();
            if !prefix.is_empty()
                && prefix != "pub"
                && !(prefix.starts_with("pub(") && prefix.ends_with(')'))
            {
                return None;
            }
            let tail = &source[offset + token.len()..];
            let first = tail
                .split(|c: char| c.is_whitespace() || c == ':')
                .find(|word| !word.is_empty())?;
            (first != "fn" && first != "{" && first != "unsafe" && first != "async").then_some(tail)
        })
}

/// Read a constant expression through its outer terminator, including multiline arrays.
fn initializer(declaration: &str) -> Option<(&str, String)> {
    let (name, declaration) = declaration.split_once(':')?;
    let (_, value) = declaration.split_once('=')?;
    let mut depth = 0usize;
    let mut quote = false;
    let mut escaped = false;
    let mut normalized = String::new();
    for c in value.chars() {
        if quote {
            normalized.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                quote = false;
            }
            continue;
        }
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.checked_sub(1)?,
            '"' => quote = true,
            ';' if depth == 0 => return Some((name.trim(), normalized)),
            _ => {}
        }
        if !c.is_whitespace() {
            normalized.push(c);
        }
    }
    None
}

/// Require a parsed row for every named constant before filtering for the limits table.
fn constants<'a>(scope: &str, source: &'a str) -> Vec<(&'a str, String)> {
    let count = declarations(source).count();
    let rows: Vec<_> = declarations(source).filter_map(initializer).collect();
    assert!(count > 0, "expected limits in {scope}");
    assert_eq!(rows.len(), count, "unparsed constant in {scope}");
    rows
}

/// Capture the private step table of a limit whose public routes only use some of its entries.
fn policy(source: &str, name: &str) -> String {
    let (_, declaration) = source
        .split_once(&format!("fn {name}("))
        .unwrap_or_else(|| panic!("missing {name}"));
    let (_, body) = declaration.split_once('{').unwrap();
    let (body, _) = body.split_once("\n}").unwrap();
    body.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Keep snapshot generation pure so running the test cannot rewrite its oracle.
fn limits() -> String {
    const ROUTES: &str = include_str!("../src/fetch/venue_caps.rs");
    const GATE: &str = include_str!("../src/fetch/gate.rs");
    const ARCHIVE: &str = include_str!("../src/fetch/archive.rs");
    const HOST_WORKER: &str =
        include_str!("../../moon-core/src/market/trade_replay/worker/types.rs");
    const HOST_REPLAY: &str = include_str!("../../moon-core/src/market/trade_replay/mod.rs");
    const WINDOW: &str = include_str!("../../moon-tape-model/src/window.rs");

    let mut out = String::from("scope | limit | value\n");
    venue_limits(&mut out);
    for (scope, source) in [
        ("route", ROUTES),
        ("gate", GATE),
        ("rest", include_str!("../src/fetch/rest/mod.rs")),
        ("archive", ARCHIVE),
        ("fill", include_str!("../src/kline/fill.rs")),
        ("paging", include_str!("../src/fetch/paging.rs")),
        ("host_worker", HOST_WORKER),
        ("window", WINDOW),
        ("host_replay", HOST_REPLAY),
    ] {
        for (name, val) in constants(scope, source) {
            // The host replay file also holds FNV constants unrelated to paging.
            if scope != "host_replay" || name == "THIN_LADDER_MS" {
                writeln!(out, "{scope} | {name} | {val}").unwrap();
            }
        }
    }
    writeln!(
        out,
        "route | futures_kline_weight tiers | {}",
        policy(ROUTES, "futures_kline_weight")
    )
    .unwrap();
    writeln!(
        out,
        "gate | Binance IP limits | {}",
        policy(GATE, "binance_weight_limit")
    )
    .unwrap();
    writeln!(
        out,
        "gate | refusal steps | {}",
        policy(GATE, "next_delay_s")
    )
    .unwrap();
    writeln!(
        out,
        "archive | missing-day cutoff | {}",
        policy(ARCHIVE, "missing_day")
    )
    .unwrap();
    out
}

/// The current executable policy must match the captured pre-extraction limits.
#[test]
fn limits_match_the_base_snapshot() {
    assert_eq!(limits(), include_str!("data/fetch_limits.txt"));
}

/// A multiline budget and a nested semicolon must both survive the snapshot inventory.
#[test]
fn multiline_constants_are_counted_and_parsed() {
    let source = r#"
const ROWS: [usize; 3] =
    [2; 3];
pub(crate) const WINDOW: u64 =
    60 * 1_000;
pub const fn unrelated() {}
static ANONYMOUS: usize = const { 1 };
"#;
    assert_eq!(
        constants("fixture", source),
        [("ROWS", "[2;3]".into()), ("WINDOW", "60*1_000".into())]
    );
}
