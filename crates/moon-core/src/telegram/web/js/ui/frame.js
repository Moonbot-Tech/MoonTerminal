// A framed group of the trade bar, one per function.
//
// Owns: nothing.
// Exports: barFrame.
// Must not: fold or fit anything: the bar does.

import { el } from "../core/dom.js";

/**
 * A frame around one functional group of the trade bar (sizes, leverage, takes, stop, scale,
 * stop and mode, cores): its own border and a calm tint of its own (`.bar-frame.f-<kind>` in
 * css/trade.css), so the groups read apart at a glance. A frame whose whole content is folded away
 * is hidden with it (fitTradeBar).
 */
export function barFrame(kind) {
    var frame = el("div", "bar-frame f-" + kind);
    frame.setAttribute("data-frame", kind);
    return frame;
}
