// TickChart's view window: following the live edge, pan, zoom and the price fit.
//
// Owns: nothing.
// Exports: viewMethods (prototype methods).
// Must not: paint anything itself: it moves the window and asks the chart to draw.

import { finiteNumber } from "../core/format.js";
import { CHART_MIN_SPAN_MS, FIT_PAD_SHARE, LIVE_CENTER_BUFFER, LIVE_CENTER_SNAP_PX, LIVE_FIT_PAD, LIVE_IDLE_RETURN_MS, LIVE_MIN_HALF_SHARE, LIVE_RANGE_HYST, LIVE_REJOIN_FRAC, LIVE_REJOIN_MIN_PX, LIVE_RIGHT_MARGIN, LIVE_SCALE_SHARE, SCALE_CHOICES } from "./constants.js";
import { admitOrderBand, liveScale } from "./levels.js";

// TickChart methods of this subject; tick-chart.js puts them on the prototype.
export const viewMethods = {
    // Whether this chart can follow the present: it knows the time and its sheet has not frozen it.
    canFollow: function () {
        return !!this.opts.now && !this.frozen;
    },

    // The moment the live edge stands at: `to` less the right margin (ChartView::right_time_ms).
    rightAnchor: function () {
        return this.view.to - (this.view.to - this.view.from) * LIVE_RIGHT_MARGIN;
    },

    // The window `span` wide with its live-edge moment at `t`.
    placeAnchor: function (t, span) {
        this.view.to = t + span * LIVE_RIGHT_MARGIN;
        this.view.from = this.view.to - span;
    },

    // The live window: `span` wide, now LIVE_RIGHT_MARGIN in from the plot's right edge, on a whole
    // pixel (the terminal's NowPhase): the prints then step by whole pixels as time goes on, and a
    // zoom that keeps `span` leaves them where they were.
    anchor: function (span) {
        var now = this.opts.now();
        var ppm = this.plotWidth() / span;
        this.placeAnchor(ppm > 0 && isFinite(ppm) ? Math.round(now * ppm) / ppm : now, span);
    },

    // Distance from the live edge, in CSS px, within which a pan or zoom rejoins live.
    rejoinPx: function () {
        return Math.max(this.plotWidth() * LIVE_REJOIN_FRAC, LIVE_REJOIN_MIN_PX);
    },

    // A chart off the live edge whose live-edge moment is within the rejoin radius of now goes
    // back on it (snap_to_live_if_near). Returns whether it did.
    snapToLive: function () {
        if (this.follow || !this.canFollow()) return false;
        var span = this.view.to - this.view.from;
        var near = this.rejoinPx() / this.plotWidth() * span;
        if (Math.abs(this.opts.now() - this.rightAnchor()) > near) return false;
        this.follow = true;
        this.anchor(span);
        return true;
    },

    // Keep at least the first or last plotted point inside a detached market view. A candle
    // sits at the middle of its bucket, including when a zoom leaves only the edge in view.
    clampSeries: function () {
        if (this.follow || !this.opts.seriesBounds) return;
        var bounds = this.opts.seriesBounds();
        if (!bounds) return;
        var span = this.view.to - this.view.from;
        var pad = span / Math.max(2, this.plotWidth());
        var left = Math.max(bounds.first + pad - span, Math.min(this.view.from, bounds.last - pad));
        this.view.from = left;
        this.view.to = left + span;
    },

    // Pan time by `dx` CSS px, positive toward the past (pan_x_px): never past now, and a step
    // toward now that lands within the rejoin radius goes back on the live edge.
    panX: function (dx) {
        if (!dx || !isFinite(dx)) return;
        var span = this.view.to - this.view.from;
        var before = this.rightAnchor();
        var next = before - dx / this.plotWidth() * span;
        if (this.canFollow()) next = Math.min(next, Math.max(before, this.opts.now()));
        this.follow = false;
        this.placeAnchor(next, span);
        if (dx < 0) this.snapToLive();
        this.clampSeries();
    },

    // Zoom time by `factor` (above 1 zooms in) about `fx` of the plot width; see zoomSpan.
    zoomBy: function (factor, fx, pinned) {
        if (!(factor > 0) || !isFinite(factor)) return;
        this.zoomSpan((this.view.to - this.view.from) / factor, fx, pinned, null);
    },

    // Make the window `span` wide (within the chart's limits), as the terminal's zoom_x_at. A
    // `pinned` gesture on a live chart changes the scale only and leaves now where it stands, so
    // the newest prints stay put. Otherwise the moment at `fx` of `base` (the window the gesture
    // began on; the current one when null) stays under the cursor, the live edge is never pushed
    // past now nor further ahead than it was, and the chart is live again only if that lands
    // within the rejoin radius.
    zoomSpan: function (span, fx, pinned, base) {
        var b = base || { from: this.view.from, to: this.view.to };
        var old = b.to - b.from;
        var next = Math.max(this.opts.minSpan || CHART_MIN_SPAN_MS, Math.min(this.opts.maxSpan, span));
        if (!(next > 0) || !(old > 0)) return;
        if (pinned && this.follow && this.canFollow()) {
            this.anchor(next);
        } else {
            var before = b.to - old * LIVE_RIGHT_MARGIN;
            var right = b.from + fx * old - fx * next + next * (1 - LIVE_RIGHT_MARGIN);
            if (this.canFollow()) right = Math.min(right, Math.max(before, this.opts.now()));
            this.follow = false;
            this.placeAnchor(right, next);
            this.snapToLive();
            this.clampSeries();
        }
        this.userMoved();
    },

    // A pan, zoom or price drag changed the view: stamp it for the idle return, fit and draw.
    userMoved: function () {
        this.touched();
        this.fitY();
        this.draw();
        if (this.opts.onView) this.opts.onView();
    },

    // Stamp a view-changing gesture; a chart it left off the live edge returns to live after
    // LIVE_IDLE_RETURN_MS with no other. Ticks and redraws never stamp it.
    touched: function () {
        var self = this;
        this.touchedAt = Date.now();
        if (this.idleTimer) clearTimeout(this.idleTimer);
        this.idleTimer = null;
        if (this.follow || !this.canFollow()) return;
        this.idleTimer = setTimeout(function () { self.idleReturn(); }, LIVE_IDLE_RETURN_MS);
    },

    // The idle return: back on the live edge at the span the user left, unless something else
    // already brought it back or a newer gesture moved the deadline.
    idleReturn: function () {
        var self = this;
        this.idleTimer = null;
        if (this.follow || !this.canFollow()) return;
        var left = LIVE_IDLE_RETURN_MS - (Date.now() - this.touchedAt);
        if (left > 0) {
            this.idleTimer = setTimeout(function () { self.idleReturn(); }, left);
            return;
        }
        this.follow = true;
        this.anchor(this.view.to - this.view.from);
        this.fitY();
        this.draw();
        if (this.opts.onView) this.opts.onView();
    },

    setView: function (from, to) {
        // The sheet's own choice of window is where a double tap returns.
        this.home = [from, to];
        this.view.from = from;
        this.view.to = to;
        this.cross = null;
        this.fitY();
        this.draw();
    },

    // Double tap: a following chart goes back to the live edge at its sheet's span
    // (`opts.homeSpan`), any other chart to the last window its sheet set.
    resetView: function () {
        this.cross = null;
        this.markTip = null;
        this.priceShift = 0;
        this.yMid = null;
        if (this.canFollow() && this.opts.homeSpan) {
            this.follow = true;
            this.anchor(this.opts.homeSpan());
            this.fitY();
            this.draw();
        } else if (this.home) {
            this.setView(this.home[0], this.home[1]);
        } else {
            this.draw();
        }
        if (this.opts.onView) this.opts.onView();
    },

    // The price at `y` px from the canvas top, or null off the price plot (the volume strip and
    // the time axis below it). The same mapping `draw` uses for Y.
    priceAt: function (y) {
        var h = this.canvas.getBoundingClientRect().height;
        var plotH = h - this.volBand(h) - 18;
        var v = this.view;
        if (!(plotH > 6) || !(v.hi > v.lo) || y < 0 || y > plotH) return null;
        return v.hi - (y - 6) / (plotH - 6) * (v.hi - v.lo);
    },

    // Price per CSS pixel of the price plot at the current window, or null while it has no size.
    pricePerPx: function () {
        var h = this.canvas.getBoundingClientRect().height;
        var plotH = h - this.volBand(h) - 18;
        var v = this.view;
        if (!(plotH > 6) || !(v.hi > v.lo)) return null;
        return (v.hi - v.lo) / (plotH - 6);
    },

    // Opacity of something owned by `core` while one core is highlighted.
    dim: function (core, faded) {
        return this.highlight != null && core !== this.highlight ? faded : 1;
    },

    // The price span an auto fit covers: what the window holds — its prints, the minute history
    // and candles in view, and with `fills` the deal marks in view — with the own lines the fit
    // keeps admitted only as far as admitOrderBand lets them. Null when there is none of either.
    inView: function (fills) {
        var ts = this.opts.ticks();
        var v = this.view;
        var lo = Infinity;
        var hi = -Infinity;
        var olo = Infinity;
        var ohi = -Infinity;
        var i;
        for (i = 0; i < ts.length; i++) {
            if (ts[i][0] < v.from || ts[i][0] > v.to) continue;
            lo = Math.min(lo, ts[i][1]);
            hi = Math.max(hi, ts[i][1]);
        }
        for (i = 0; i < this.levels.length; i++) {
            if (!this.levels[i].fit) continue;
            olo = Math.min(olo, this.levels[i].price);
            ohi = Math.max(ohi, this.levels[i].price);
        }
        // The minute history in view counts too; what lies off screen does not.
        var bars = this.visibleCandles().concat(this.shownHistory().bars);
        for (i = 0; i < bars.length; i++) {
            lo = Math.min(lo, bars[i][3]);
            hi = Math.max(hi, bars[i][2]);
        }
        // A fill in view stays on the scale even where no print reached its price.
        for (i = 0; fills && i < this.marks.length; i++) {
            if (this.marks[i].t < v.from || this.marks[i].t > v.to) continue;
            lo = Math.min(lo, this.marks[i].price);
            hi = Math.max(hi, this.marks[i].price);
        }
        return admitOrderBand(isFinite(lo) && isFinite(hi) ? { lo: lo, hi: hi } : null,
            isFinite(olo) && isFinite(ohi) ? { lo: olo, hi: ohi } : null);
    },

    // The centre of a live window `range` wide around `price` (ChartView::update_y): the price
    // stays put on screen while it wanders within LIVE_CENTER_BUFFER of the window, and past that
    // the centre follows just far enough, in steps over LIVE_CENTER_SNAP_PX. A chart that just
    // came onto the live edge (`yMid` cleared) centres on the price itself.
    liveMid: function (price, range) {
        if (!finiteNumber(this.yMid)) {
            this.yMid = price;
            return price;
        }
        var room = LIVE_CENTER_BUFFER * range;
        var off = price - this.yMid;
        if (Math.abs(off) <= room) return this.yMid;
        var target = price - (off > 0 ? room : -room);
        var h = this.canvas.getBoundingClientRect().height;
        var plotH = h - this.volBand(h) - 18;
        var perPrice = (plotH - 6) / range;
        if (!(perPrice > 0) || Math.abs(target - this.yMid) * perPrice > LIVE_CENTER_SNAP_PX) this.yMid = target;
        return this.yMid;
    },

    // Set the price window to [lo, hi] moved by the finger's `moved`, and keep [lo, hi] as the
    // scale a window with nothing in it holds.
    putY: function (lo, hi, moved) {
        this.watchScale = false;
        this.yHeld = { lo: lo, hi: hi };
        this.view.lo = lo + moved;
        this.view.hi = hi + moved;
    },

    // Before the tape starts, Auto covers the advertised band and the picked core's lines.
    // The price window, as the terminal fits it (ChartView::update_y). On the live edge it is
    // about the newest print: the window stays centred on it (liveMid), and "A" sizes the window
    // to the farthest print in view from it, kept until that moves past LIVE_RANGE_HYST — so a
    // zoom that changes what is in view moves neither the price nor, mostly, the scale. Off the
    // live edge it is about what the window holds: a fixed share centred on it, or "A" fitted to
    // it; a window with nothing in it keeps the scale it had.
    fitY: function () {
        var ts = this.opts.ticks();
        var v = this.view;
        var ref = this.opts.band ? this.opts.band() : null;
        // A chart with a scale control: a fixed share of the price, or 0 ("A") fitted to what the
        // window holds, as moon-mobile's scale button sets it.
        var pct = this.opts.scale ? this.opts.scale() : null;
        var moved = this.priceShift || 0;
        var live = this.follow && this.canFollow();
        // The terminal centres on the last trade; before one, on the chart's reference price.
        var price = ts.length ? ts[ts.length - 1][1] : ref;
        if (!live || !finiteNumber(price)) {
            this.yMid = null;
            this.yRange = null;
        }
        live = live && finiteNumber(price);
        var held = this.inView(true);
        if (pct != null && pct > 0 && finiteNumber(ref) && ref > 0) {
            var width = ref * pct / 100;
            var mid = live ? this.liveMid(price, width)
                : held ? (held.lo + held.hi) / 2
                : this.yHeld ? (this.yHeld.lo + this.yHeld.hi) / 2 : ref;
            this.putY(mid - width / 2, mid + width / 2, moved);
            return;
        }
        if (pct === 0 && this.opts.shortVolume && !this.opts.live && !ts.length && finiteNumber(ref) && ref > 0
            && !this.visibleCandles().length && !this.shownHistory().bars.length) {
            var radius = ref * LIVE_SCALE_SHARE / 2;
            var bottom = ref - radius;
            var top = ref + radius;
            for (var level of this.levels) {
                bottom = Math.min(bottom, level.price);
                top = Math.max(top, level.price);
            }
            this.putY(bottom, top, moved);
            this.watchScale = !moved;
            return;
        }
        if (pct == null && finiteNumber(ref) && ref > 0) {
            // The order sheet's own scale: 10 % of the price, the sheet having no scale menu to
            // pick another, widened only as far as its prints and the lines admitted beside
            // them need; a line past that is drawn off the plot with its edge tag.
            var held0 = this.inView(false);
            var band = liveScale(ref, held0 ? [held0.lo, held0.hi] : [], LIVE_SCALE_SHARE);
            v.lo = band.lo;
            v.hi = band.hi;
            return;
        }
        if (live) {
            // "A" on the live edge: the price and everything in view around it, symmetric.
            var lo = held ? Math.min(held.lo, price) : price;
            var hi = held ? Math.max(held.hi, price) : price;
            var half = Math.max(price - lo, hi - price, Math.abs(price) * LIVE_MIN_HALF_SHARE);
            var target = half * 2 * LIVE_FIT_PAD;
            if (!(this.yRange > 0) || target > this.yRange * LIVE_RANGE_HYST || target < this.yRange / LIVE_RANGE_HYST) this.yRange = target;
            var c = this.liveMid(price, this.yRange);
            this.putY(c - this.yRange / 2, c + this.yRange / 2, moved);
            return;
        }
        if (held) {
            var pad = (held.hi - held.lo) * FIT_PAD_SHARE || Math.abs(held.hi) * 0.001 || 1;
            this.putY(held.lo - pad, held.hi + pad, moved);
            return;
        }
        if (this.yHeld) {
            // Panned into an empty stretch: the scale being read stays.
            this.putY(this.yHeld.lo, this.yHeld.hi, moved);
            return;
        }
        if (finiteNumber(ref) && ref > 0) {
            // Nothing in the window yet: the reference price at the menu's smallest share.
            this.putY(ref * (1 - SCALE_CHOICES[1] / 200), ref * (1 + SCALE_CHOICES[1] / 200), moved);
            return;
        }
        this.putY(0, 1, moved);
    }
};
