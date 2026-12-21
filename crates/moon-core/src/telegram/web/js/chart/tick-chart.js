// The TickChart canvas chart: construction, sizing, teardown, the plot width, the take flash and
// the scale in force.
//
// Owns: the prototype: it gathers the methods of book, draw, gestures, history, levels and view.
// Exports: TickChart.
// Must not: grow subject code here: a new method goes to the module of its subject.

import { el } from "../core/dom.js";
import { finiteNumber } from "../core/format.js";
import { bookMethods } from "./book.js";
import { CHART_AXIS_W, TAKE_FLASH_MS } from "./constants.js";
import { drawMethods } from "./draw.js";
import { gesturesMethods } from "./gestures.js";
import { historyMethods } from "./history.js";
import { levelsMethods } from "./levels.js";
import { viewMethods } from "./view.js";

// Canvas tick chart: every print a dot sized by quantity on a thin price line, a side-split
// volume histogram below, dashed order levels, entry/exit markers and the hold-span tint.
// Drag pans, wheel and pinch zoom, a tap places the crosshair. `opts`: ticks() -> prints,
// dp, maxSpan, hold [from, to] or null, volume {width, rows: [[start, buy, sell]]} or null
// (null buckets the prints themselves), noVolume, live (the current-price tag), onView,
// history () -> minute candles drawn before the first print or null, historyTf () -> their width.
export function TickChart(host, opts) {
    var self = this;
    this.host = host;
    this.opts = opts;
    this.levels = [];
    this.marks = [];
    this.mark = null;
    this.view = { from: 0, to: 1, lo: 0, hi: 1 };
    this.cross = null;
    // The tapped marker whose tip is open, and the core whose lines stand out (null: none).
    this.markTip = null;
    this.highlight = null;
    this.follow = false;
    this.shown = 0;
    this.canvas = el("canvas", "chart-canvas");
    this.tip = el("div", "chart-tip");
    this.tip.hidden = true;
    host.appendChild(this.canvas);
    host.appendChild(this.tip);
    this.observer = null;
    if (typeof ResizeObserver === "function") {
        this.observer = new ResizeObserver(function () { self.size(); });
        this.observer.observe(host);
    }
    this.bind();
    this.size();
}

/** Release pending gestures, timers and layout listeners with the canvas. */
TickChart.prototype.destroy = function () {
    if (this.stopHold) this.stopHold();
    if (this.recentre) clearTimeout(this.recentre);
    this.recentre = null;
    if (this.idleTimer) clearTimeout(this.idleTimer);
    this.idleTimer = null;
    if (this.flashTimer) clearTimeout(this.flashTimer);
    this.flashTimer = null;
    if (this.observer) this.observer.disconnect();
    if (this.captionObserver) this.captionObserver.disconnect();
    this.observer = null;
};

/** Keep the scale used to allocate this buffer until the next resize. */
TickChart.prototype.size = function () {
    var box = this.host.getBoundingClientRect();
    var ratio = Math.min(2, window.devicePixelRatio || 1);
    if (!box.width || !box.height) return;
    this.ratio = ratio;
    this.canvas.width = Math.round(box.width * ratio);
    this.canvas.height = Math.round(box.height * ratio);
    this.draw();
};

/** Use the current depth column for gestures, anchoring and painting. */
TickChart.prototype.plotWidth = function () {
    var width = this.canvas.getBoundingClientRect().width;
    return Math.max(1, width - (this.axisWidth || CHART_AXIS_W) - this.bookWidthFor(width));
};

// Show where a take of `pct` would sit for a moment (moon-mobile's take flash).
TickChart.prototype.flashTake = function (pct) {
    var self = this;
    this.takeFlash = { pct: pct };
    if (this.flashTimer) clearTimeout(this.flashTimer);
    this.flashTimer = setTimeout(function () {
        self.flashTimer = null;
        self.takeFlash = null;
        self.draw();
    }, TAKE_FLASH_MS);
    this.draw();
};

// The current price scale as a percentage of the reference price, or null without one.
TickChart.prototype.scaleNow = function () {
    var ref = this.opts.band ? this.opts.band() : null;
    if (!finiteNumber(ref) || ref <= 0 || !(this.view.hi > this.view.lo)) return null;
    return (this.view.hi - this.view.lo) / ref * 100;
};

// The rest of the chart's methods live by subject in their own modules.
Object.assign(TickChart.prototype, bookMethods, levelsMethods, gesturesMethods, viewMethods, historyMethods, drawMethods);
