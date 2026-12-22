// Deal markers: arrows, their connector, print dots and label relaxation.
//
// Owns: nothing.
// Exports: dealArrow, dealConnects, dealMarks, tickRadius, relaxLabels.
// Must not: draw: draw.js paints what these compute.

import { DEAL_ARROW_HALF_H, DEAL_ARROW_HALF_W, DEAL_CONNECTOR_MIN } from "./constants.js";

// A deal arrow's corners: the apex ON the fill price, the body hanging away from it — below
// for a buy (`up`), above for a sell.
export function dealArrow(x, y, up) {
    var base = up ? y + 2 * DEAL_ARROW_HALF_H : y - 2 * DEAL_ARROW_HALF_H;
    return [[x, y], [x - DEAL_ARROW_HALF_W, base], [x + DEAL_ARROW_HALF_W, base]];
}

// Whether entry and exit stand far enough apart for a connector between them.
export function dealConnects(xa, ya, xb, yb) {
    return Math.sqrt((xb - xa) * (xb - xa) + (yb - ya) * (yb - ya)) >= DEAL_CONNECTOR_MIN;
}

// One deal's marks as the terminal draws them: colour is the SIDE (long green, short red, both
// ends alike), shape the ACTION (a buy points up, a sell down). `entry` / `exit` are
// { t, price } or null; ends sharing `extra.deal` are joined by the dashed connector.
export function dealMarks(long, entry, exit, extra) {
    var out = [];
    function end(at, up) {
        var m = { t: at.t, price: at.price, up: up, color: long ? "--tick-buy" : "--tick-sell" };
        var key;
        for (key in extra) if (Object.prototype.hasOwnProperty.call(extra, key)) m[key] = extra[key];
        out.push(m);
    }
    if (entry) end(entry, long);
    if (exit) end(exit, !long);
    return out;
}

// Dot radius of a print; `q` is its quantity over the largest one in view.
export function tickRadius(q) {
    return 0.4 + Math.sqrt(Math.max(0, q)) * 1.33;
}

// Spread labels apart on one axis: each item wants its centre at `want`, `h` tall. Overlapping
// neighbours merge into a block centred on their wanted positions; a block stays inside
// [minY, maxY], clear of an optional reserved band. Sets the centres and returns sorted items.
export function relaxLabels(items, h, minY, maxY, reserved) {
    items.sort(function (a, b) { return a.want - b.want; });
    if (reserved && reserved.bottom > minY && reserved.top < maxY) {
        // Keep order, moving only as many labels across the occupied band as capacity requires.
        var above = Math.max(0, Math.floor((reserved.top - minY) / h));
        var below = Math.max(0, Math.floor((maxY - reserved.bottom) / h));
        var mid = (reserved.top + reserved.bottom) / 2;
        if (reserved.movable && above + below < items.length) {
            // Fragmentation can cost one row even when all tags fit in total. Move only
            // the active tag to the nearest complete row, leaving its price line in place.
            var height = reserved.bottom - reserved.top;
            above = Math.min(items.length, Math.round((reserved.top - minY) / h));
            reserved.top = Math.min(minY + above * h, maxY - height - (items.length - above) * h);
            reserved.bottom = reserved.top + height;
            below = items.length - above;
        }
        var split = 0;
        while (split < items.length && items[split].want < mid) split++;
        split = Math.max(items.length - below, Math.min(above, split));
        relaxLabels(items.slice(0, split), h, minY, reserved.top);
        relaxLabels(items.slice(split), h, reserved.bottom, maxY);
        return items;
    }
    var blocks = [];
    var i;
    for (i = 0; i < items.length; i++) {
        blocks.push({ items: [items[i]], top: items[i].want - h / 2 });
        while (blocks.length > 1) {
            var prev = blocks[blocks.length - 2];
            var cur = blocks[blocks.length - 1];
            if (prev.top + prev.items.length * h <= cur.top) break;
            var all = prev.items.concat(cur.items);
            var sum = 0;
            var k;
            for (k = 0; k < all.length; k++) sum += all[k].want - h / 2 - k * h;
            blocks.splice(blocks.length - 2, 2, { items: all, top: sum / all.length });
        }
        var last = blocks[blocks.length - 1];
        last.top = Math.max(minY, Math.min(maxY - last.items.length * h, last.top));
    }
    // A clamp can push a block back into its predecessor: a forward sweep separates them, a
    // backward one pulls the tail back under maxY (both hold while the labels fit at all).
    var floor = minY;
    for (i = 0; i < blocks.length; i++) {
        blocks[i].top = Math.max(blocks[i].top, floor);
        floor = blocks[i].top + blocks[i].items.length * h;
    }
    var ceiling = maxY;
    for (i = blocks.length - 1; i >= 0; i--) {
        blocks[i].top = Math.max(minY, Math.min(blocks[i].top, ceiling - blocks[i].items.length * h));
        ceiling = blocks[i].top;
    }
    for (i = 0; i < blocks.length; i++) {
        var j;
        for (j = 0; j < blocks[i].items.length; j++) blocks[i].items[j].y = blocks[i].top + j * h + h / 2;
    }
    return items;
}
