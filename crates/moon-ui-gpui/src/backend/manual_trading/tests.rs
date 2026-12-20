//! The terminal's routes into manual trading: what reaches its guards, and what runs its tick.
//!
//! Source checks of this binary's own files. The manual-trading logic they route into has its own
//! tests beside it; these stay here because the files they read are the terminal's.

/// Independent consumers must keep routing clicks and both live hotkey roots through the same
/// terms guard before immediate/pending dispatch. The Trade window remains a historical viewer.
/// These source bridges complement the executable currency decision test beside the guard
/// (`manual_quote_guard_compares_only_known_spot_currencies`) and its own ordering check
/// (`manual_quote_guard_runs_before_any_terms_are_resolved`).
#[test]
fn manual_quote_guard_covers_every_order_opening_route() {
    /// Only the closing line at the function's indentation ends this route. Braces inside
    /// comments, formatting strings or nested blocks must not admit another route's guard.
    fn body<'a>(source: &'a str, signature: &str) -> &'a str {
        let (head, tail) = source.split_once(signature).expect("order route");
        let line = head.rsplit('\n').next().unwrap_or_default();
        let indent = &line[..line.len() - line.trim_start().len()];
        let end = format!("\n{indent}}}");
        tail.split_once('{')
            .and_then(|(_, block)| block.split_once(end.as_str()))
            .unwrap_or_else(|| panic!("unterminated {signature}"))
            .0
    }

    let chart = include_str!("../../panels/chart/trade.rs");
    let placement = body(chart, "fn place_order_at_pos(");
    let shared = body(chart, "fn send_book_order(");
    let terms = shared.find("b.manual_order_terms(").unwrap();
    for send in [
        "crate::hotkeys::send_manual_limit(",
        "b.session.place_pending_order(",
    ] {
        assert!(terms < shared.find(send).unwrap(), "{send} bypassed terms");
    }
    let books = include_str!("../../panels/exchange_books/panel.rs");
    for route in [placement, books] {
        assert!(route.contains("send_book_order("));
        assert!(!route.contains("send_manual_limit("));
        assert!(!route.contains("place_pending_order("));
        assert!(route.contains("crate::hotkeys::warn_in_active_window(cx, reason)"));
    }
    assert!(chart.contains("self.place_order_at_pos(pos, intent, cx)"));
    let cursor = body(chart, "fn place_order_at_cursor(");
    assert!(cursor.contains("self.place_order_at_pos("));

    for root in [
        include_str!("../../shell/actions.rs"),
        include_str!("../../chart_tabs/detached_host/mod.rs"),
    ] {
        let opening = &root[root
            .find("HotkeyAction::NewLong | HotkeyAction::NewShort =>")
            .unwrap()..];
        assert!(
            opening[..opening
                .find("HotkeyAction::ChartShot")
                .unwrap_or(opening.len())]
                .contains("crate::hotkeys::new_long(")
        );
    }
    let hotkeys = include_str!("../../hotkeys.rs");
    assert!(hotkeys.contains("panel.place_order_at_cursor(short, pcx)"));
    // The shared immediate send: the visible stop is queued before the order, and the New Long
    // key's market entry resolves its terms before reaching it, exactly like the chart click above.
    let send = &hotkeys[hotkeys.find("fn send_manual_limit(").unwrap()..];
    assert!(
        send.find("b.queue_visible_stop(").unwrap() < send.find("b.session.place_order(").unwrap()
    );
    let entry = &hotkeys[hotkeys.find("fn market_entry(").unwrap()..];
    assert!(
        entry.find("b.manual_order_terms(").unwrap() < entry.find("send_manual_limit(b,").unwrap(),
        "the market entry bypassed terms"
    );
    let historical = include_str!("../../trade_window/hotkeys.rs");
    let route = &historical[historical.find("pub(super) fn route(").unwrap()..];
    let absorbed =
        &route[route.find("A::OrderSize(_)").unwrap()..route.find("impl TradeWindowView").unwrap()];
    assert!(absorbed.contains("| A::NewLong"));
    assert!(absorbed.contains("| A::NewShort"));
    assert!(absorbed.contains("=> None"));
    let firetest = include_str!("../../firetest/stages/order_cancel.rs");
    assert!(
        firetest.find(".manual_order_terms(").unwrap() < firetest.find(".place_order(").unwrap()
    );
}

/// Regression target: running the panic reconciliation anywhere but the unconditional coordination
/// loop leaves a stale Stop Panic label on a quiet market, where clicking it recomputes from the
/// core snapshot and arms panic sell. That the tick bumps the repaint revision is pinned beside it
/// (`panic_reconciliation_repaints_from_the_slow_tick`).
#[test]
fn panic_reconciliation_runs_on_the_slow_coordination_tick() {
    let boot = include_str!("../../startup/boot.rs");
    let coordination = boot
        .split("let coord_backend = backend.clone();")
        .nth(1)
        .and_then(|tail| tail.split("cx.spawn(async move |cx| {").nth(1))
        .expect("boot must retain its slow coordination task");
    assert!(
        coordination.contains("executor.timer(Duration::from_millis(100)).await;")
            && coordination.contains("if b.tick_panic_local() {")
            && coordination.contains("b.mark_backend_dirty(cx);"),
        "reconciliation must run on the unconditional 100 ms coordination loop and mark a repaint"
    );
}

/// The terminal lends the Mini App its OWN stop desk and ticks it once, on its coordination tick:
/// a phone order and a desktop order on one core bind through one desk, so neither takes the
/// other's stop (two desks each claim the next new bare order of a side within the pin window).
///
/// Mutation: hand the bot's `TelegramState` desk from `GuiTgHost::stop_desk`, or let the bot's tick
/// tick the terminal's desk as well. The first brings back two binders per core; the second runs
/// the terminal's queue from two places.
#[test]
fn the_mini_app_queues_its_stops_on_the_terminals_own_desk() {
    let host = include_str!("../telegram.rs");
    let desk = &host[host.find("fn stop_desk(&mut self)").expect("stop_desk")..];
    let desk = &desk[..desk.find("\n    }\n").expect("end of stop_desk")];
    assert!(desk.contains("state: &mut self.backend.manual"), "{desk}");
    assert!(host.contains("fn tick_stop_desk(&mut self) {}"));
    let boot = include_str!("../../startup/boot.rs");
    assert!(boot.contains("b.tick_pending_stops()"));
}
