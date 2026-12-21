// Chart data merging: the print list and the ring of live prints.
//
// Owns: nothing: pure functions over the caller's state.
// Exports: tickList, mergeRing, mergeSnapshot, retainedState.
// Must not: touch the DOM.

import { finiteNumber } from "../core/format.js";
import { LIVE_KEEP_MS, LIVE_RING, LIVE_STALE_MS } from "./constants.js";

// Prints as the wire sends them: [t_ms, price, qty, side] with side 1 a buy.
export function tickList(value) {
    var out = [];
    if (!Array.isArray(value)) return out;
    var i;
    for (i = 0; i < value.length; i++) {
        var t = value[i];
        if (Array.isArray(t) && t.length >= 4 && finiteNumber(t[0]) && finiteNumber(t[1])) out.push(t);
    }
    return out;
}

/** Match charts::live_state when the freshest sample and freshest print came from different feeds. */
export function retainedState(now, last, fallback) {
    if (!finiteNumber(now) || !finiteNumber(last)) return fallback;
    return now - last > LIVE_STALE_MS ? "stale" : "live";
}

/** Preserve newer push fields while still admitting the poll's orders, deals and own cursor. */
export function mergeSnapshot(live, d, receivedAt) {
    var held = live.data;
    var late = held && finiteNumber(held.now_ms) && (!finiteNumber(d.now_ms) || d.now_ms <= held.now_ms);
    // A delayed response may carry a later sample than the last frame yet still trail
    // the clock that has been running since that frame. Do not revive an expired book.
    if (late) d.now_ms = held.now_ms;
    else if (finiteNumber(d.now_ms)) live.offset = held ? Math.max(live.offset, d.now_ms - receivedAt) : d.now_ms - receivedAt;
    if (held && held.book && (!d.book || !finiteNumber(d.book.at_ms) || d.book.at_ms < held.book.at_ms)) d.book = held.book;
    var olderPrint = held && finiteNumber(held.last_tick_ms) && finiteNumber(d.last_tick_ms) && d.last_tick_ms < held.last_tick_ms;
    if (late && finiteNumber(d.last_tick_ms) && (!finiteNumber(held.last_tick_ms) || d.last_tick_ms > held.last_tick_ms)) {
        // A slower sample can have read farther along the recorder than the socket.
        d.state = retainedState(d.now_ms, d.last_tick_ms, d.state);
        d.truncated = false;
        return;
    }
    if (late || olderPrint || (live.stream && live.stream.up() && held && held.last_tick_ms != null && d.last_tick_ms == null)) {
        d.mark_price = held.mark_price;
        d.last_tick_ms = held.last_tick_ms;
        d.state = late ? held.state : retainedState(d.now_ms, d.last_tick_ms, held.state);
        // Grid precision belongs to the polled market metadata, never to a push frame.
        if (!finiteNumber(d.price_decimals)) d.price_decimals = held.price_decimals;
        // Never let an older whole-window reply clear the newer tape.
        d.truncated = false;
    }
}

// Append a live reply's prints to `live.ring` past the `live.last` cursor; a truncated reply
// replaces the ring. An inclusive cursor repeats the boundary millisecond, so a print at that
// millisecond is dropped only as the repeat of one the ring already held there, each held print
// matched once: two identical prints in one millisecond are two trades and both stay, as the
// live channel sends them (web/live.rs, `Cursor`). The ring keeps LIVE_KEEP_MS before `nowMs`
// and at most LIVE_RING prints.
export function mergeRing(live, ticks, truncated, nowMs) {
    var list = tickList(ticks);
    if (truncated && (live.last == null || (list.length && list[list.length - 1][0] >= live.last))) {
        live.ring = [];
        live.last = null;
    }
    var ring = live.ring;
    var edge = live.last;
    // The prints held at the cursor's millisecond, each able to absorb one repeat.
    var held = new Map();
    var j;
    for (j = ring.length - 1; edge != null && j >= 0 && ring[j][0] === edge; j--) {
        var key = ring[j].join("|");
        held.set(key, (held.get(key) || 0) + 1);
    }
    var i;
    for (i = 0; i < list.length; i++) {
        var tick = list[i];
        if (edge != null && tick[0] < edge) continue;
        if (edge != null && tick[0] === edge) {
            var id = tick.join("|");
            if (held.get(id)) {
                held.set(id, held.get(id) - 1);
                continue;
            }
        }
        ring.push(tick);
        live.last = tick[0];
    }
    var cut = nowMs - LIVE_KEEP_MS;
    var drop = 0;
    while (drop < ring.length && ring[drop][0] < cut) drop += 1;
    if (ring.length - drop > LIVE_RING) drop = ring.length - LIVE_RING;
    if (drop) ring.splice(0, drop);
}
