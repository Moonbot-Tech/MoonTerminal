//! The station's mode, pinned in source (`docs-internal/STATION.md` §3.1).
//!
//! What the station may ask a core is decided by which calls exist in its code, so the guard reads
//! the code: the station crate itself, the AI access service it runs (`moon-ai`), the bot and Mini
//! App (`moon-tg`, shared with the terminal), the tape recorder, and the narrow client that recorder owns. A red test here is a
//! station that can now do something it was never meant to — subscribe to every market, trade
//! outside the Mini App's commands or the MCP authorization bridge, or hold a raw `MoonClient`.
//!
//! Comments are stripped before anything is searched, so a doc line that NAMES a forbidden call
//! (explaining why it is forbidden) is not a violation.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Moving capability dispatch after normal startup would create station state or reject a first push.
#[test]
fn capabilities_are_available_without_config_credentials_or_a_running_service() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_moon-station"))
        .arg("capabilities")
        .output()
        .expect("run the stateless capability query");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "core_endpoint_override=yes\nmcp_https=yes\nmcp_tunnel=yes\nmcp_stdio=yes\nlanguages=ru,en,es,uk,tr,pt,vi,zh"
    );
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the station crate sits at crates/moon-station")
        .to_path_buf()
}

/// Every `.rs` file under `dir`, recursively, sorted.
fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("cannot list {}: {e}", dir.display()));
        for entry in entries {
            let path = entry.expect("directory entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// A file's code with every `//` comment removed — line, doc and trailing ones. A `//` inside a
/// string literal would be cut too; none of the files read here has one that matters.
fn code(path: &Path) -> String {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    text.lines()
        .map(|line| match line.find("//") {
            Some(at) => &line[..at],
            None => line,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether `code` names `ident` as a whole word — `unsubscribe_all_trades` does not name
/// `subscribe_all_trades`.
fn names(code: &str, ident: &str) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    code.match_indices(ident).any(|(at, _)| {
        let before = code[..at].chars().next_back();
        let after = code[at + ident.len()..].chars().next();
        !before.is_some_and(is_word) && !after.is_some_and(is_word)
    })
}

/// `code` with every line break and indent before a `.` removed, so a method chain rustfmt
/// spreads over several lines reads as one `self.client.streams()`.
fn join_chains(code: &str) -> String {
    let mut out = String::with_capacity(code.len());
    let mut pending = String::new();
    for c in code.chars() {
        if c.is_whitespace() {
            pending.push(c);
            continue;
        }
        if c != '.' {
            out.push_str(&pending);
        }
        pending.clear();
        out.push(c);
    }
    out
}

/// Every identifier that follows `receiver.` in `code` — `session.drain()` gives `drain`.
///
/// With `standalone`, `receiver` must be a whole name: `self.session.` or `my_session.` is another
/// receiver and is skipped. Without it, `receiver` may end a longer chain (`streams()`).
fn methods_called_on(code: &str, receiver: &str, standalone: bool) -> BTreeSet<String> {
    let code = join_chains(code);
    let needle = format!("{receiver}.");
    let mut out = BTreeSet::new();
    let mut rest = code.as_str();
    while let Some(at) = rest.find(&needle) {
        let before = rest[..at].chars().next_back();
        rest = &rest[at + needle.len()..];
        if standalone && before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
            continue;
        }
        let name: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if !name.is_empty() {
            out.insert(name);
        }
    }
    out
}

fn sources(dir: &str) -> Vec<(PathBuf, String)> {
    rust_files(&workspace().join(dir))
        .into_iter()
        .map(|path| {
            let code = code(&path);
            (path, code)
        })
        .collect()
}

/// The station's own crate and the AI access service it hosts: one reach to the cores between them,
/// so every rule on the station's code holds in both.
fn station_sources() -> Vec<(PathBuf, String)> {
    let mut all = sources("crates/moon-station/src");
    all.extend(sources("crates/moon-ai/src"));
    all
}

/// The bot and the Mini App the station runs: its code is the station's as much as the terminal's.
fn tg_sources() -> Vec<(PathBuf, String)> {
    sources("crates/moon-tg/src")
}

/// Breakage guarded: a station component that talks to a core through its own `MoonClient` —
/// and with it every call moonproto has, trading and `subscribe_all_trades` included — instead of
/// the terminal's feed in station mode or the narrow `StationLink`.
#[test]
fn the_station_crate_never_touches_moonproto_directly() {
    for (path, code) in station_sources().into_iter().chain(tg_sources()) {
        for forbidden in [
            "moonproto",
            "MoonClient",
            "subscribe_all_trades",
            "FeedCmd",
            "moon_strategy_ops",
        ] {
            assert!(
                !names(&code, forbidden),
                "{} names `{forbidden}`: the station reaches a core only through moon-core's \
                 station mode and `StationLink` (STATION.md §3.1)",
                path.display()
            );
        }
    }
}

/// Raw TradeLink stays in the Mini App adapter; MCP uses the separate guarded automation API.
#[test]
fn raw_trade_link_stays_inside_tg_trade() {
    let allowed = workspace().join("crates/moon-station/src/tg/trade");
    for (path, code) in station_sources() {
        if path.starts_with(&allowed) || path == allowed.with_extension("rs") {
            continue;
        }
        assert!(
            !names(&code, "TradeLink"),
            "{} names `TradeLink`: trading belongs to `tg::trade` alone (STATION.md §1 item 17)",
            path.display()
        );
    }
}

/// The `SessionManager` calls the station makes: start the feeds, drain them, map each core to
/// itself as its market source, sum the connection status, reconcile on a reload, and rebuild a
/// core whose exchange identity went stale — or whose reconnect the Mini App asked for — on a
/// fresh client (the terminal's Reconnect; it sends the core no command). Anything else it would
/// call on the session — a command to a core, a trading call — lands here first.
const SESSION_CALLS: [&str; 6] = [
    "conn_summary_group",
    "drain",
    "map_cores_to_themselves",
    "reconcile",
    "reconnect",
    "take_identity_respawn_requests",
];

/// What the station's host of the bot adds, in `tg.rs` alone: the order snapshot Panic Sell's
/// state is read from, and Panic Sell itself — the one Mini App command `moon-tg` routes through
/// its host (the override the host keeps must see the toggle).
const TG_HOST_SESSION_CALLS: [&str; 2] = ["panic_sell_market", "store"];

/// Breakage guarded: the station growing a call into the terminal's session beyond the ones
/// its mode was measured with (STATION.md §7.4, §7.7) — each new one is a decision, made here. Any
/// receiver ending in `session` counts: `self.session.` as much as `session.`.
#[test]
fn the_station_calls_only_its_share_of_the_session() {
    let tg_host = workspace().join("crates/moon-station/src/tg.rs");
    let mcp_bridge = workspace().join("crates/moon-ai/src/mcp/bridge.rs");
    let mcp_deal = workspace().join("crates/moon-ai/src/mcp/bridge/deal.rs");
    let mcp_follow = workspace().join("crates/moon-ai/src/mcp/bridge/follow.rs");
    let mcp_capture = workspace().join("crates/moon-ai/src/mcp/capture.rs");
    let mcp_chart = workspace().join("crates/moon-ai/src/mcp/chart.rs");
    let mcp_history = workspace().join("crates/moon-ai/src/mcp/history.rs");
    let mcp_backtest = workspace().join("crates/moon-ai/src/mcp/backtest.rs");
    let mcp_entry_exit = workspace().join("crates/moon-ai/src/mcp/entry_exit.rs");
    let mcp_sets = workspace().join("crates/moon-ai/src/mcp/sets.rs");
    let mcp_book = workspace().join("crates/moon-ai/src/mcp/book_observation.rs");
    for (path, code) in station_sources() {
        let mut allowed: BTreeSet<String> = SESSION_CALLS.iter().map(|s| s.to_string()).collect();
        if path == tg_host {
            allowed.extend(TG_HOST_SESSION_CALLS.iter().map(|s| s.to_string()));
        }
        if path == mcp_bridge {
            // Paged orders and compact settings views use the bridge's scoped read path.
            allowed.extend(
                [
                    "sessions",
                    "store",
                    // `market_candles`: the core's market list and exchange key, read only.
                    "automation_candle_scope",
                    // `core_status`: whether the core runs Compact, read only.
                    "automation_compact",
                    "market_source",
                    "automation_market",
                    // Station probes only use the authorized owner bridge. A diagnostics receipt
                    // holder polls its receiver and never receives a SessionManager.
                    "automation_market_book",
                    "automation_market_catalogue",
                    "automation_market_detects",
                    "automation_market_probe",
                    "automation_market_probe_current",
                    "automation_order_review",
                    // An applied order_place is matched to the order it created; both read the
                    // order list, nothing more.
                    "automation_order_baseline",
                    "automation_order_bind",
                    "automation_orders_page",
                    "automation_positions",
                    "automation_preview",
                    "automation_report_market_catalog",
                    "automation_schema_selected",
                    "automation_schema_view",
                    "automation_saved_observation",
                    "automation_settings_view",
                    "automation_strategies",
                    "automation_strategy_field_names",
                    // A submitted operation may read current, proof-qualified engine state;
                    // this accessor exposes no client or command path beyond the scoped bridge.
                    "automation_strategy_engine_observed",
                    "automation_strategy_matches",
                    "automation_strategy_read",
                    "automation_strategy_resolution",
                    "automation_submit",
                ]
                .map(str::to_string),
            );
            let market_calls = methods_called_on(&code, "market_source()", false);
            assert_eq!(
                market_calls,
                BTreeSet::from(["recorded_market_exchange".to_string()]),
                "the archive bridge uses the market source only to resolve the exact core's venue"
            );
        }
        if path == mcp_follow {
            // Following that order to its end reads the order list and its table revision.
            allowed.extend(["store", "automation_order_follow"].map(str::to_string));
        }
        if path == mcp_deal {
            // Answering for it reads the order list, the core's clock offset and the market's
            // report spellings.
            allowed.extend(
                [
                    "store",
                    "automation_core_offset",
                    "automation_order_locate",
                    "automation_report_coins",
                ]
                .map(str::to_string),
            );
        }
        if path == mcp_book {
            // A bounded agent book lease uses the existing feed and holds no SessionManager on the wait.
            allowed
                .extend(["automation_observe_book", "automation_book_current"].map(str::to_string));
        }
        if path == mcp_history {
            // Read saved edits from this core with the caller's scoped read grant, after the
            // core's build says it can answer.
            allowed.extend(
                [
                    "automation_strategy_history",
                    "automation_core_read_unsupported",
                ]
                .map(str::to_string),
            );
        }
        if path == mcp_backtest {
            // The core's exchange, whose recorded tapes are played, and the calculator inside a
            // core: it sends no order and changes nothing. A search reads the core's strategy
            // schema off the store, to know which fields it may vary.
            allowed.extend(
                [
                    "store",
                    "automation_backtest_scope",
                    "automation_backtest_peers",
                    "automation_calculator",
                ]
                .map(str::to_string),
            );
        }
        if path == mcp_entry_exit {
            // The core's exchange, whose recorded prints its trades are replayed on, and its strategy
            // schema, to know which fields may be varied. Nothing is sent.
            allowed.extend(["store", "automation_backtest_scope"].map(str::to_string));
        }
        if path == mcp_sets {
            // The exchange of the core a download is asked for. A station keeps no sets and never
            // comes so far.
            allowed.insert("market_source".to_string());
            assert_eq!(
                methods_called_on(&code, "market_source()", false),
                BTreeSet::from(["replay_address".to_string()]),
                "the sets use the market source only to resolve a core's exchange"
            );
        }
        if path == mcp_capture {
            allowed.extend(["sessions", "store", "automation_logs"].map(str::to_string));
        }
        if path == mcp_chart {
            allowed.extend(
                [
                    "automation_report_chart",
                    "automation_core_read_unsupported",
                ]
                .map(str::to_string),
            );
        }
        let called = methods_called_on(&code, "session", false);
        let extra: Vec<_> = called.difference(&allowed).collect();
        assert!(
            extra.is_empty(),
            "{} calls {extra:?} on the session; the station's share is {SESSION_CALLS:?} (and \
             {TG_HOST_SESSION_CALLS:?} in tg.rs) — add a call here only as a deliberate change \
             of the station's mode",
            path.display()
        );
    }
}

/// What the bot and the Mini App read from the sessions, anywhere in `moon-tg`.
/// `market_source` converts an open order's quote-currency PnL into dollars for the Mini App.
const TG_READ_CALLS: [&str; 6] = [
    "core_run_state",
    "core_venues",
    "market_source",
    "sessions",
    "store",
    "strategy_has_blacklist",
];

/// The owner's commands (STATION.md §1 item 9, §4.2: what the key allows), from the Mini App and
/// the chat's Control section alike: the terminal's own session calls, from the shared command
/// module `control.rs` alone. Trading and AutoDetect go through `dispatch_run`, which keeps them
/// away from a core that is not connected; the raw senders are crate-private.
///
/// The Mini App chart's manual trading (2026-12-08) adds the terminal chart's own order calls,
/// each sent only to a connected core the owner sees (`control::trading_core`):
/// - `place_order` — one manual limit order, sized and priced by `moon_app::manual_trading`;
/// - `move_order` / `move_order_stop_price` — one line of one own order, as the chart's drag;
/// - `move_orders_to_price` — the chart's Take (Moonbot's Move TP / Move Open);
/// - `join_sells` / `split_order_for_market` — the chart's Join and Split on one market;
/// - `set_leverage` — one futures market's leverage, within the venue's bounds.
///
/// The stop pin those orders wait for is sent by `moon_app::manual_trading::StopDesk`
/// (`move_order_stop_price`) — the host's desk (`TgHost::stop_desk`): the terminal's own where it
/// hosts the bot, the bot's on the station — which the scanner below cannot see into; the views
/// and the desk calls are confined to `control.rs` by
/// [`the_bot_builds_trading_views_only_in_the_owner_commands`].
///
/// The Mini App's strategy editor (2026-12-11) adds `edit_strategies` — the terminal's own Apply
/// of strategy settings, sent only to a connected core the owner sees (`control::strategy_edit`),
/// after the values were checked against the revision the page read.
const TG_TRADE_CALLS: [&str; 16] = [
    "apply_strategies",
    "cancel_market_buys",
    "cancel_order",
    "dispatch_run",
    "edit_strategies",
    "join_sells",
    "move_order",
    "move_order_stop_price",
    "move_orders_to_price",
    "place_order",
    "set_leverage",
    "set_temp_ban",
    "split_order_for_market",
    "turn_order_panic_sell",
    "write_core_blacklist",
    "write_strategy_blacklist",
];

/// Breakage guarded: the bot reaching `moon_app::manual_trading`'s session-holding views —
/// which send orders, stops and settings edits from inside `moon-app`, where the scanner above
/// does not look — anywhere but the shared owner commands.
#[test]
fn the_bot_builds_trading_views_only_in_the_owner_commands() {
    let src = workspace().join("crates/moon-tg/src");
    let commands = src.join("control.rs");
    // Where the desk is only NAMED, never used to send: the trait's signature, the bot's own desk
    // the station lends, and the crate's re-export for hosts.
    let declared = [
        src.join("host.rs"),
        src.join("state.rs"),
        src.join("lib.rs"),
    ];
    let mut views = false;
    let mut desk_calls = false;
    for (path, code) in tg_sources() {
        // Test fixtures lend a desk to drive the routes; they ship nowhere.
        let fixture = path.components().any(|c| c.as_os_str() == "tests")
            || path
                .file_name()
                .is_some_and(|name| name == "tests.rs" || name == "test_host.rs");
        if fixture {
            continue;
        }
        for view in ["ManualView", "ManualEdit"] {
            if names(&code, view) {
                assert!(
                    path == commands,
                    "{} names `{view}`: the manual-trading views are built in control.rs alone",
                    path.display()
                );
                views = true;
            }
        }
        if names(&code, "StopDesk") {
            assert!(
                path == commands || declared.contains(&path),
                "{} names `StopDesk`: the stop desk is lent by the host and used in control.rs alone",
                path.display()
            );
        }
        // The trait's own default `tick_stop_desk` ticks the desk it lends; nothing else in the
        // bot reaches the desk but the owner commands.
        if code.contains(".stop_desk()") || code.contains(".tick_stop_desk()") {
            assert!(
                path == commands || path == src.join("host.rs"),
                "{} reaches the host's stop desk: its orders' stops are queued from control.rs alone",
                path.display()
            );
            desk_calls |= path == commands;
        }
    }
    assert!(
        views && desk_calls,
        "the scanner lost sight of the trading views"
    );
}

/// Breakage guarded: a command to a core reaching the station from anywhere in the bot but the
/// shared owner commands — a chat report that trades, a read that switches a core off — or a
/// call the station's mode was never measured with.
#[test]
fn the_bot_trades_only_from_the_owner_commands() {
    let commands = workspace().join("crates/moon-tg/src/control.rs");
    let reads: BTreeSet<String> = TG_READ_CALLS.iter().map(|s| s.to_string()).collect();
    let trades: BTreeSet<String> = TG_TRADE_CALLS.iter().map(|s| s.to_string()).collect();
    let mut traded = BTreeSet::new();
    for (path, code) in tg_sources() {
        let called: BTreeSet<String> = methods_called_on(&code, "session()", false)
            .into_iter()
            .chain(methods_called_on(&code, "session_mut()", false))
            .collect();
        for call in &called {
            if reads.contains(call) {
                continue;
            }
            assert!(
                trades.contains(call),
                "{} calls `{call}` on the session: not a read the bot makes nor an owner \
                 command — a deliberate change of the station's mode",
                path.display()
            );
            assert!(
                path == commands,
                "{} calls `{call}`: owner commands live in control.rs alone",
                path.display()
            );
            traded.insert(call.clone());
        }
    }
    assert_eq!(
        traded, trades,
        "the scanner lost sight of the owner commands"
    );
}

/// Breakage guarded: the tape recorder — the one station component with a client of its own —
/// building a raw `MoonClient` again, or subscribing its donors to every market (the core then
/// streams the exchange AND the client retains every market's rings: +586 MB in a minute,
/// STATION.md §4.3, §7.1).
#[test]
fn the_tape_recorder_holds_only_a_station_link() {
    let root = workspace().join("crates");
    let mut links = 0;
    let host = rust_files(&root.join("moon-core/src/market/tape_recorder"));
    let tape = rust_files(&root.join("moon-market-record/src/tape"));
    assert!(
        !tape.is_empty(),
        "the extracted tape sources must be scanned"
    );
    for path in host.into_iter().chain(tape) {
        let code = code(&path);
        for forbidden in ["MoonClient", "subscribe_all_trades", "subscribe_trades_for"] {
            assert!(
                !names(&code, forbidden),
                "{} names `{forbidden}`: the recorder selects pairs through `StationLink` alone",
                path.display()
            );
        }
        links += code.matches("StationLink").count();
        // A book is subscribed in one place, which keeps it to the watched pairs and lets it go
        // with the lease.
        if code.contains(".subscribe_orderbook(") {
            assert!(
                path.ends_with("donor.rs") && code.contains("fn watch_books("),
                "{} subscribes an order book outside `Donor::watch_books`",
                path.display()
            );
        }
    }
    assert!(
        links > 0,
        "the tape recorder must build its donors on `StationLink`"
    );
}

/// Breakage guarded: a station opening `trades.sqlite` — the terminal's close-time capture, and
/// the tape recorder comparing against it — which creates the file and its writer thread for
/// nothing: the station's tape is the recorder's own file (STATION.md §4.3).
#[test]
fn the_tape_recorder_compares_only_in_the_terminal() {
    let code_of = |path: &str| code(&workspace().join(path));
    let code = code_of("crates/moon-core/src/market/tape_recorder/mod.rs");
    let gate = code
        .find("feed::station::enabled()")
        .expect("the recorder must ask whether it runs on a station");
    let queued = code
        .find("self.compares.push")
        .expect("the recorder queues its comparisons in one place");
    assert!(
        gate < queued,
        "the station gate must come before a comparison is queued"
    );
    assert_eq!(
        code.matches("self.compares.push").count(),
        1,
        "a second place queues comparisons past the station gate"
    );
    let lifecycle = code_of("crates/moon-core/src/session/lifecycle.rs");
    let from = lifecycle
        .find("fn capture_closed_trade(")
        .expect("the close-time capture has its own function");
    let lifecycle = &lifecycle[from..];
    let gate = lifecycle
        .find("feed::station::enabled()")
        .expect("the close-time capture must ask whether it runs on a station");
    let capture = lifecycle
        .find("trade_replay::worker::capture(")
        .expect("the close-time capture is queued from the session lifecycle");
    assert!(
        gate < capture,
        "a station must not queue the terminal's close-time capture into trades.sqlite"
    );
}

/// What `StationLink` may call on the client it wraps, and what it may call on each handle.
const LINK_CLIENT_CALLS: [&str; 5] = [
    "drain_events_into",
    "drain_lifecycle_events_into",
    "history",
    "snapshot_versioned",
    "streams",
];
///
/// The order-book pair (2026-12-09): the Mini App's chart shows the order book of the market it
/// holds (MOBILE.md §5.6, §13). The recorder subscribes it on the pair's donor only for a pair a
/// chart's lease watches, and lets it go when the lease lapses (`tape_recorder::donor`,
/// `Donor::watch_books`) — one book per watched pair, at most eight, never every market.
const LINK_STREAM_CALLS: [&str; 4] = [
    "subscribe_orderbook",
    "subscribe_trades_for",
    "unsubscribe_all_trades",
    "unsubscribe_orderbook",
];
const LINK_HISTORY_CALLS: [&str; 1] = ["request_chart"];

/// Breakage guarded: `StationLink` widening past the station's mode — a trading call, a
/// settings or strategies call, or `subscribe_all_trades` — which every station component would
/// then reach without anyone deciding it.
#[test]
fn the_station_link_exposes_only_the_station_mode() {
    let path = workspace().join("crates/moon-core/src/feed/station/link.rs");
    let code = code(&path);
    assert!(
        !names(&code, "subscribe_all_trades"),
        "StationLink must never subscribe to every market"
    );
    let client = methods_called_on(&code, "self.client", true);
    let allowed: BTreeSet<String> = LINK_CLIENT_CALLS.iter().map(|s| s.to_string()).collect();
    assert!(
        client.is_subset(&allowed),
        "StationLink calls {:?} on its client; allowed: {LINK_CLIENT_CALLS:?}",
        client.difference(&allowed).collect::<Vec<_>>()
    );
    let streams = methods_called_on(&code, "streams()", false);
    assert!(
        streams
            .iter()
            .all(|m| LINK_STREAM_CALLS.contains(&m.as_str())),
        "StationLink calls {streams:?} on the stream handle; allowed: {LINK_STREAM_CALLS:?}"
    );
    let history = methods_called_on(&code, "history()", false);
    assert!(
        history
            .iter()
            .all(|m| LINK_HISTORY_CALLS.contains(&m.as_str())),
        "StationLink calls {history:?} on the history handle; allowed: {LINK_HISTORY_CALLS:?}"
    );
    // The client is held privately: a `pub client` would hand every caller the whole API.
    assert!(
        !code.contains("pub client") && !code.contains("pub(crate) client"),
        "StationLink must keep its MoonClient private"
    );
}

/// The event classes one of `feed/station.rs`'s filters names, and its body.
fn kept_by(code: &str, filter: &str) -> (BTreeSet<String>, String) {
    let body = code
        .split_once(&format!("pub fn {filter}("))
        .map(|(_, rest)| rest)
        .and_then(|rest| rest.split_once("\n}"))
        .map(|(body, _)| body.to_string())
        .unwrap_or_else(|| panic!("feed/station.rs must define `pub fn {filter}`"));
    let kept = body
        .split("Event::")
        .skip(1)
        .filter_map(|tail| tail.split('(').next())
        .map(str::to_string)
        .collect();
    (kept, body)
}

/// Breakage guarded: the strategy version archive following anything but the account profile. A
/// gate back on "not a station" leaves every new terminal without history and the MCP's tools
/// without an archive; one dropped altogether starts a writer on the light station, which holds
/// no strategies to write and promises to keep none.
#[test]
fn the_strategy_archive_follows_the_account_profile() {
    let feed = code(&workspace().join("crates/moon-core/src/feed/live/mod.rs"));
    let gate = "if account\n                    && pending_strat_db_delivery.is_none()";
    assert!(
        feed.contains(gate),
        "the feed exports strategies to the archive on the account path alone"
    );
    let pull = code(&workspace().join("crates/moon-station/src/pull.rs"));
    assert_eq!(
        pull.matches("keeps_strategies().and_then").count(),
        3,
        "every archive request refuses on a station that keeps none"
    );
}

/// Breakage guarded: the station mode's event filters letting another class of core event in —
/// the light station anything past reports, the Mini App's station anything past the account its
/// tabs show — each of which starts a store or a queue the station was measured without
/// (STATION.md §3.1, §7.4, §7.7).
#[test]
fn each_station_profile_keeps_its_own_events_alone() {
    let code = code(&workspace().join("crates/moon-core/src/feed/station.rs"));
    let (light, _) = kept_by(&code, "keeps_reports");
    assert_eq!(
        light,
        BTreeSet::from(["Detect", "MarketHistory", "Report"].map(String::from)),
        "the light station keeps reports, archive answers and detects (judged for the bot's \
         Telegram events, never stored) — nothing else; the clock offset comes from the Ping"
    );
    let (account, body) = kept_by(&code, "keeps_account");
    assert!(
        body.contains("keeps_reports(event)"),
        "the Mini App's station keeps what the light one keeps"
    );
    assert_eq!(
        account,
        BTreeSet::from(
            [
                "Account",
                "Balance",
                "KernelHealth",
                "Order",
                "Settings",
                "Strat"
            ]
            .map(String::from)
        ),
        "the Mini App's station adds the account its tabs show — nothing else"
    );
}

/// Breakage guarded: a second `KlineCache::open` of `klines.sqlite` in the station — a second
/// connection and a second worker merging the same day chunks beside the first — or a candle read
/// that asks a core (`request_coin_card*`, which spends the core's exchange weight and moves the
/// one timeframe it holds). The station's AI tool `market_candles` and the Mini App's minute
/// history share ONE lazily opened handle, `mcp::candle_cache`, and fill it from the venue's
/// public REST through `kline_fill` only.
#[test]
fn the_station_opens_its_candle_store_once_and_never_asks_a_core_for_candles() {
    let openers: Vec<String> = station_sources()
        .into_iter()
        .chain(tg_sources())
        .filter(|(_, code)| code.contains("KlineCache::open"))
        .map(|(path, code)| {
            format!(
                "{} x{}",
                path.display(),
                code.matches("KlineCache::open").count()
            )
        })
        .collect();
    assert_eq!(
        openers.len(),
        1,
        "one opener of klines.sqlite, found {openers:?}"
    );
    assert!(
        openers[0]
            .replace('\\', "/")
            .ends_with("crates/moon-ai/src/mcp/mod.rs x1"),
        "the one opener is `mcp::candle_cache`, found {openers:?}"
    );
    // The station lends that handle to the Mini App: without the override the trait's default
    // (`None`) leaves a fresh pair's minute history starting at its recorder lease.
    let tg = code(&workspace().join("crates/moon-station/src/tg.rs"));
    assert!(
        tg.contains("fn candle_cache(&self) -> Option<moon_tg::CandleCacheOpener>")
            && tg.contains("Some(Box::new(moon_ai::mcp::candle_cache))"),
        "the station's TgHost must lend `mcp::candle_cache` to the Mini App's minute history"
    );
    for (path, code) in station_sources().into_iter().chain(tg_sources()) {
        assert!(
            !code.contains("request_coin_card"),
            "{} asks a core for candles: the station's candles come from the venue's REST",
            path.display()
        );
    }
}

/// Breakage guarded: one of the two versions bumped alone. `moon-ai` sends its own version to
/// OpenAI's tunnel service and to the MoonTerminal site under the station's name, so the pair must
/// move together or a station starts reporting a version it does not have.
#[test]
fn the_ai_service_reports_the_stations_version() {
    let version = |krate: &str| {
        let path = workspace().join("crates").join(krate).join("Cargo.toml");
        std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
            .lines()
            .find(|line| line.starts_with("version = "))
            .unwrap_or_else(|| panic!("{krate} must declare its version"))
            .to_owned()
    };
    assert_eq!(version("moon-ai"), version("moon-station"));
}

/// Breakage guarded: the station's log filter losing the AI service's crate. Its request and call
/// lines are `info`, below the base filter's `warn`: without the directive the log that shows why
/// an AI client could not connect goes silent, and nothing else says so.
#[test]
fn the_station_logs_the_ai_service_at_info() {
    let main = code(&workspace().join("crates/moon-station/src/main.rs"));
    assert!(
        main.contains("moon_station=info,moon_ai=info"),
        "main.rs must raise both crates to `info`"
    );
}
