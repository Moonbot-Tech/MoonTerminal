// TickChart's order lines: placement zones, the line under a finger, and the price scale they
// bound.
//
// Owns: nothing.
// Exports: levelsMethods (prototype methods), levelRow, admitOrderBand, liveScale.
// Must not: move an order: the view's options do.

import { finiteNumber } from "../core/format.js";
import { BOOK_SNAP_PX, CHART_LINE_REACH_PX, ORDER_FIT_MIN_SHARE, ORDER_FIT_SLACK } from "./constants.js";

// TickChart methods of this subject; tick-chart.js puts them on the prototype.
export const levelsMethods = {
    // Where an order's price is picked at (x, y) CSS px of the canvas: on the book column while
    // the chart has a book, anywhere on the price plot while it has none.
    orderZone: function (x, y) {
        var w = this.canvas.getBoundingClientRect().width;
        var price = this.priceAt(y);
        if (price == null || !(price > 0) || x < 0 || x > w) return false;
        return this.bookWidth ? x >= this.bookX : true;
    },

    // The price an order picked at `y` gets: a book level's own price text when the finger is on
    // its row, else the price under the finger. {price, text: string or null} or null.
    orderPrice: function (y) {
        var price = this.priceAt(y);
        if (price == null) return null;
        var book = this.book;
        var per = this.pricePerPx();
        if (book && !book.stale && per) {
            var best = null;
            var gap = BOOK_SNAP_PX * per;
            [book.bids, book.asks].forEach(function (side) {
                side.forEach(function (l) {
                    if (Math.abs(l.price - price) <= gap) {
                        gap = Math.abs(l.price - price);
                        best = l;
                    }
                });
            });
            if (best) return { price: best.price, text: best.text };
        }
        return { price: price, text: null };
    },

    // The level now drawn for the same order line as `level` (a poll replaces the objects and
    // may have moved the order), or null once the host no longer offers it. An entry or a take whose
    // order changed phase is no longer the line that was grabbed; a stop outlives the change.
    currentLine: function (level) {
        var i;
        for (i = 0; i < this.levels.length; i++) {
            var l = this.levels[i];
            if (l.uid === level.uid && l.kind === level.kind && l.core === level.core && l.movable
                && (l.kind === "stop" || l.phase === level.phase)) return l;
        }
        return null;
    },

    // The movable line (an own order's unfilled entry, take or stop) nearest `y`, within a finger's
    // reach, or null.
    lineNear: function (y) {
        var h = this.canvas.getBoundingClientRect().height;
        var plotH = this.plotHeight(h);
        var v = this.view;
        if (!(plotH > 6) || !(v.hi > v.lo)) return null;
        var best = null;
        var gap = CHART_LINE_REACH_PX;
        var over = Infinity;
        var i;
        for (i = 0; i < this.levels.length; i++) {
            var l = this.levels[i];
            if (!l.uid || !l.movable || (l.kind !== "buy" && l.kind !== "take" && l.kind !== "stop")) continue;
            var raw = 6 + (v.hi - l.price) / (v.hi - v.lo) * (plotH - 6);
            // An unpinned line is found by its price's row, on the plot or a finger's reach past
            // it, as the terminal's hit test finds it (panels/chart/trade.rs).
            var row = levelRow(l, raw, plotH);
            var ly = row == null ? raw : row;
            var pinned = ly !== raw;
            // A pinned exit is found where it is drawn, by a finger on the plot only: the reach
            // past the edge lies over the volume band and the time axis.
            if (pinned && (y < 0 || y > plotH)) continue;
            // Exits pinned on one row: the one nearest the price on screen wins, as the terminal
            // ranks them by overshoot.
            var d = Math.abs(ly - y);
            var o = pinned ? Math.abs(raw - ly) : 0;
            if (d < gap || (best && d === gap && o < over)) {
                gap = d;
                over = o;
                best = l;
            }
        }
        return best;
    },

    // Whether `level` is drawn pinned to the plot's edge at the current window: its price is off
    // the plot and it is the kind levelRow pins.
    levelPinned: function (level) {
        var h = this.canvas.getBoundingClientRect().height;
        var plotH = this.plotHeight(h);
        var v = this.view;
        if (!(plotH > 6) || !(v.hi > v.lo)) return false;
        var raw = 6 + (v.hi - level.price) / (v.hi - v.lo) * (plotH - 6);
        var row = levelRow(level, raw, plotH);
        return row != null && row !== raw;
    }
};

// The row a level's line is drawn on, `ly` being its price's row in a plot `plotH` tall, or
// null when it is off the plot and not drawn. As the terminal's pin_line_y and line_is_pinned
// (moon-chart order_geometry.rs): only the exit, the line a user reaches for while a position
// runs, is pinned to the nearer edge once the fit leaves it off the plot; every other line
// stays where its price puts it, its price tag at the axis edge.
export function levelRow(level, ly, plotH) {
    if (ly >= 0 && ly <= plotH) return ly;
    if (level.kind !== "take" || !isFinite(ly)) return null;
    return ly < 0 ? 0.5 : plotH - 0.5;
}

// The span an auto fit covers (the terminal's admit_order_band, moon-chart view.rs): what the
// window holds (`data`, {lo, hi} or null) first, the order lines (`orders`) admitted only up
// to half that span beyond it, never less than half a percent of its middle, so a far stop or
// take cannot squeeze the prints into a corner. A line past that is drawn off the plot.
export function admitOrderBand(data, orders) {
    if (!data || !orders) return data || orders;
    var height = data.hi - data.lo;
    var mid = (data.lo + data.hi) / 2;
    if (!isFinite(height) || !isFinite(mid)) return { lo: Math.min(data.lo, orders.lo), hi: Math.max(data.hi, orders.hi) };
    var slack = Math.max(Math.max(height, 0) * ORDER_FIT_SLACK, Math.abs(mid) * ORDER_FIT_MIN_SHARE);
    return {
        lo: Math.min(data.lo, Math.max(orders.lo, data.lo - slack)),
        hi: Math.max(data.hi, Math.min(orders.hi, data.hi + slack))
    };
}

// Default vertical window of a live chart: `share` of the reference price, centred on the
// span that holds the price and `prices` (the order's lines and the prints in view). When
// that span is wider than the window, the window widens just enough to hold it, with a margin.
export function liveScale(price, prices, share) {
    var lo = price;
    var hi = price;
    var i;
    for (i = 0; i < prices.length; i++) {
        if (!finiteNumber(prices[i])) continue;
        lo = Math.min(lo, prices[i]);
        hi = Math.max(hi, prices[i]);
    }
    var width = Math.max(Math.abs(price) * share, (hi - lo) * 1.12) || 1;
    var mid = (lo + hi) / 2;
    return { lo: mid - width / 2, hi: mid + width / 2 };
}
