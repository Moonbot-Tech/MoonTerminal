// Chart data merging: the print list and the ring of live prints.
//
// Owns: nothing: pure functions over the caller's state.
// Exports: tickList, mergeRing.
// Must not: touch the DOM.

import { finiteNumber } from "../core/format.js";
import { LIVE_KEEP_MS, LIVE_RING } from "./constants.js";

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

// Append a live reply's prints to `live.ring` past the `live.last` cursor; a truncated reply
// replaces the ring. An inclusive cursor repeats the boundary millisecond, so a print at that
// millisecond is dropped only as the repeat of one the ring already held there, each held print
// matched once: two identical prints in one millisecond are two trades and both stay, as the
// live channel sends them (web/live.rs, `Cursor`). The ring keeps LIVE_KEEP_MS before `nowMs`
// and at most LIVE_RING prints.
export function mergeRing(live, ticks, truncated, nowMs) {
    var list = tickList(ticks);
    if (truncated) {
        live.ring = [];
        live.last = null;
    }
    var ring = live.ring;
    var edge = live.last;
    // The prints held at the cursor's millisecond, each able to absorb one repeat.
    var held = [];
    var j;
    for (j = ring.length - 1; edge != null && j >= 0 && ring[j][0] === edge; j--) held.push(ring[j]);
    var i;
    for (i = 0; i < list.length; i++) {
        var tick = list[i];
        if (edge != null && tick[0] < edge) continue;
        if (edge != null && tick[0] === edge) {
            var repeat = -1;
            for (j = 0; j < held.length && repeat < 0; j++) {
                if (held[j][1] === tick[1] && held[j][2] === tick[2] && held[j][3] === tick[3]) repeat = j;
            }
            if (repeat >= 0) {
                held.splice(repeat, 1);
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
