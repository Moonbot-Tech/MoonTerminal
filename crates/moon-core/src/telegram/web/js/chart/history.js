// TickChart's minute history drawn before the first print.
//
// Owns: nothing.
// Exports: historyMethods, candleList, mergeCandles, seriesBounds and candle paging.
// Must not: read the host: the view feeds the candles in.

import { finiteNumber } from "../core/format.js";
import { HISTORY_PENDING_MS, HISTORY_RETRY_MS } from "./constants.js";

// Bound background attempts while leaving an explicit recovery path for outages.
const PAGE_FAILURE_LIMIT = 3;

/** A new timeframe starts without a cursor, an outstanding fill or a known cache floor. */
export function candlePager() {
    return { before: null, due: 0, failures: 0, empty: false, exhausted: false };
}

/** Keep pending fills, suspending failed ones while following Live. Pan to cross an empty day. */
export function wantPage(live, chart, width, now, moved) {
    var page = live.page;
    if (!width || !chart || !live.data || live.historyBusy || live.stopped || page.exhausted || Date.now() < page.due) return null;
    var oldest = live.candles.length ? live.candles[0][0] : Math.floor(now / width) * width;
    if (page.failures && (chart.follow || (page.failures >= PAGE_FAILURE_LIMIT && !moved))) return null;
    if (page.empty && (!moved || chart.follow || chart.view.from >= oldest)) return null;
    if (chart.view.from >= oldest && page.before == null) return null;
    return page.before == null ? oldest : page.before;
}

/** A filled retry replaces provisional buckets only below the request's exclusive boundary. */
export function receivePage(live, mode, before, res) {
    var page = live.page;
    if (!res.ok || !res.data || res.data.tf_ms !== mode.tf) {
        page.failures += 1;
        // A loading catalog (404) or outage can recover on a later pan, without a mode switch.
        page.exhausted = res.status === 401 || res.status === 403 ||
            (page.failures >= PAGE_FAILURE_LIMIT && res.status !== 404 && res.status >= 400 && res.status < 500);
        page.due = Date.now() + HISTORY_RETRY_MS;
        return false;
    }
    page.failures = 0;
    var bars = candleList(res.data.candles).filter(function (bar) { return bar[0] < before; });
    page.empty = !res.data.pending && !bars.length;
    page.before = res.data.pending ? before : page.empty ? before - mode.maxSpan : null;
    page.due = res.data.pending ? Date.now() + HISTORY_PENDING_MS : 0;
    page.exhausted = !res.data.pending && res.data.exhausted === true;
    live.candles = mergeCandles(live.candles, bars);
    return bars.length > 0;
}

// Candles as the wire sends them: [t_ms, open, high, low, close, volume].
export function candleList(value) {
    var out = [];
    if (!Array.isArray(value)) return out;
    var i;
    for (i = 0; i < value.length; i++) {
        var c = value[i];
        if (Array.isArray(c) && c.length >= 6 && finiteNumber(c[0]) && finiteNumber(c[2]) && finiteNumber(c[3]) && finiteNumber(c[4])) out.push(c);
    }
    return out;
}

/** Combine sorted pages by bucket open. A fresh poll replaces the still-forming bucket. */
export function mergeCandles(held, incoming) {
    if (!incoming.length) return held;
    if (!held.length) return incoming;
    var first = incoming[0][0];
    var i = held.length;
    while (i && held[i - 1][0] >= first) i--;
    var merged = held.slice(0, i);
    for (var j = 0; j < incoming.length; j++) {
        while (i < held.length && held[i][0] < incoming[j][0]) merged.push(held[i++]);
        if (i < held.length && held[i][0] === incoming[j][0]) i++;
        merged.push(incoming[j]);
    }
    return merged.concat(held.slice(i));
}

/** Match the plotted candle centres and the tape's partial minute at its history cut. */
export function seriesBounds(live, tf) {
    var bars = tf ? live.candles : live.history;
    var tape = live.ring;
    if (!bars.length && !tape.length) return null;
    var width = tf || live.historyTf;
    var first = tape.length ? tape[0][0] : Infinity;
    if (bars.length && bars[0][0] < first) first = (bars[0][0] + Math.min(first, bars[0][0] + width)) / 2;
    var last = tape.length ? tape[tape.length - 1][0] : bars[bars.length - 1][0] + width / 2;
    return { first: first, last: last };
}

// TickChart methods of this subject; tick-chart.js puts them on the prototype.
export const historyMethods = {
    // Candles that touch the view; none on a tick chart.
    visibleCandles: function () {
        var out = [];
        if (!this.opts.candles) return out;
        var all = this.opts.candles();
        var tf = this.opts.tf || 60000;
        var i;
        for (i = 0; i < all.length; i++) if (all[i][0] + tf >= this.view.from && all[i][0] <= this.view.to) out.push(all[i]);
        return out;
    },

    // The minute history a tick chart draws where its tape has no print yet (moon-mobile's
    // `candles_until`): the candles that touch the view and open before the first held print,
    // `cut` that print's time (none held: no cut) and `tf` the candle width. Empty without
    // `opts.history`.
    shownHistory: function () {
        var out = { bars: [], cut: Infinity, tf: 60000 };
        if (!this.opts.history) return out;
        var all = this.opts.history();
        if (!all.length) return out;
        var ts = this.opts.ticks();
        if (ts.length) out.cut = ts[0][0];
        if (this.opts.historyTf) out.tf = this.opts.historyTf();
        var v = this.view;
        var i;
        for (i = 0; i < all.length; i++) {
            if (all[i][0] >= out.cut) break;
            if (all[i][0] + out.tf > v.from && all[i][0] <= v.to) out.bars.push(all[i]);
        }
        return out;
    },

    // Draw the minute history as candles, each cut at the first print so a candle never runs
    // under the tape; drawn boxes go to `drawnBoxes.history` for the preview harness.
    drawHistory: function (g, color, X, Y, plotW, plotH, shown) {
        var drawn = this.canvas.drawnBoxes;
        if (drawn) {
            drawn.history = [];
            drawn.historyCut = isFinite(shown.cut) ? X(shown.cut) : null;
        }
        var cutX = Math.min(plotW, isFinite(shown.cut) ? X(shown.cut) : plotW);
        var i;
        // Clipped to the plot: on a fixed scale far history may stand outside the price range.
        g.save();
        g.beginPath();
        g.rect(0, 0, plotW, plotH);
        g.clip();
        g.globalAlpha = 0.9;
        for (i = 0; i < shown.bars.length; i++) {
            var c = shown.bars[i];
            if (!(c[2] >= c[3]) || c[3] <= 0) continue;
            var x0 = X(c[0]);
            var x1 = Math.min(X(c[0] + shown.tf), cutX);
            if (x1 <= x0) continue;
            var width = x1 - x0;
            var bodyW = width >= 3 ? Math.max(1, width * 0.72) : Math.max(1, width);
            var mid = x0 + width / 2;
            g.fillStyle = color(c[4] >= c[1] ? "--tick-buy" : "--tick-sell");
            var yHigh = Y(c[2]);
            g.fillRect(mid - 0.5, yHigh, 1, Math.max(1, Y(c[3]) - yHigh));
            var top = Math.min(Y(c[1]), Y(c[4]));
            g.fillRect(mid - bodyW / 2, top, bodyW, Math.max(1, Math.abs(Y(c[1]) - Y(c[4]))));
            if (drawn) drawn.history.push({ x0: mid - bodyW / 2, x1: mid + bodyW / 2, t: c[0] });
        }
        g.restore();
    },

    // The history's volume joins the tape's band: each candle spread evenly over its own time up
    // to the first print, all of it bought when the candle closed up and sold when down, so a
    // bucket of the band means the same span of trading on both sides of the cut. `add(start,
    // buy, sell)` and `bucket` are the band's own.
    historyVolume: function (add, bucket, shown) {
        var v = this.view;
        var i;
        for (i = 0; i < shown.bars.length; i++) {
            var c = shown.bars[i];
            if (!finiteNumber(c[5]) || c[5] <= 0) continue;
            var lo = Math.max(c[0], v.from - bucket);
            var hi = Math.min(c[0] + shown.tf, shown.cut, v.to);
            var k;
            for (k = Math.floor(lo / bucket); k * bucket < hi; k++) {
                var share = c[5] * (Math.min(hi, (k + 1) * bucket) - Math.max(lo, k * bucket)) / shown.tf;
                if (!(share > 0)) continue;
                // The middle of the bucket, so the band's own floor() lands on bucket `k`.
                if (c[4] >= c[1]) add((k + 0.5) * bucket, share, 0);
                else add((k + 0.5) * bucket, 0, share);
            }
        }
    }
};
