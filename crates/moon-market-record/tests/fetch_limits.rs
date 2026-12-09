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

/// Read the private constant initializers without making them production API.
fn constants(source: &str) -> impl Iterator<Item = (&str, String)> {
    source.lines().filter_map(|line| {
        let (prefix, declaration) = line.trim().split_once("const ")?;
        if !prefix.is_empty() && prefix != "pub " && !prefix.starts_with("pub(") {
            return None;
        }
        let (name, value) = declaration.split_once(':')?;
        if !name
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
        {
            return None;
        }
        let (_, value) = value.split_once('=')?;
        let normalized = value
            .strip_suffix(';')?
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        Some((name, normalized))
    })
}

/// Read one multiline constant's expression, including helpers shared with the host.
fn expression(source: &str, name: &str) -> String {
    let (_, declaration) = source
        .split_once(&format!("const {name}:"))
        .unwrap_or_else(|| panic!("missing {name}"));
    let (_, expression) = declaration.split_once('=').unwrap();
    let (value, _) = expression.split_once(';').unwrap();
    value.chars().filter(|c| !c.is_whitespace()).collect()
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
    ] {
        let rows: Vec<_> = constants(source).collect();
        assert!(!rows.is_empty(), "expected limits in {scope}");
        for (name, val) in rows {
            writeln!(out, "{scope} | {name} | {val}").unwrap();
        }
    }
    writeln!(
        out,
        "host_replay | THIN_LADDER_MS | {}",
        expression(HOST_REPLAY, "THIN_LADDER_MS")
    )
    .unwrap();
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
