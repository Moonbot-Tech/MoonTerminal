// TickChart's drawing: the plot, the axes, the volume band, the cursor and the preview.
//
// Owns: nothing.
// Exports: drawMethods (prototype methods).
// Must not: change the view window: view.js does.

import { clear, el } from "../core/dom.js";
import { clockAt, compactQty, finiteNumber, millisTail, qtyText, shortNumber } from "../core/format.js";
import { tr, trf } from "../core/i18n.js";
import { uiPx } from "../core/scale.js";
import { bookDepthAt } from "./book.js";
import { CHART_AXIS_W, CHART_VOL_H, CHART_VOL_MIN_CANVAS_H, DEAL_ARROW_HALF_H, DEAL_CONNECTOR_ALPHA, DEAL_CONNECTOR_W, GRID_COLS, GRID_GAIN, GRID_SHARE } from "./constants.js";
import { gridRows } from "./grid.js";
import { levelRow } from "./levels.js";
import { dealArrow, dealConnects, relaxLabels, tickRadius } from "./marks.js";
import { lineStyle } from "./style.js";

// TickChart methods of this subject; tick-chart.js puts them on the prototype.
export const drawMethods = {
    draw: function () {
        var cv = this.canvas;
        var g = cv.getContext ? cv.getContext("2d") : null;
        if (!g || !cv.width || !cv.height) return;
        var ratio = window.devicePixelRatio || 1;
        var W = cv.width / ratio;
        var H = cv.height / ratio;
        g.setTransform(ratio, 0, 0, ratio, 0, 0);
        g.clearRect(0, 0, W, H);
        var v = this.view;
        var dp = this.opts.dp;
        var plotW;
        var volH = chartVolH(H, this.opts.shortVolume);
        var plotH = H - volH - 18;
        // The band's height this frame, for the cursor's time tag and the overlays' foot.
        this.volH = volH;
        var span = v.to - v.from || 1;
        var tone = {};
        // Colours from the chart's own box: a chart background (Settings → Chart) sets its own.
        var style = getComputedStyle(this.host);
        function color(name) {
            if (!Object.prototype.hasOwnProperty.call(tone, name)) tone[name] = style.getPropertyValue(name).trim();
            return tone[name];
        }
        var bg = color("--chart-bg");
        if (bg) {
            g.fillStyle = bg;
            g.fillRect(0, 0, W, H);
        }
        function X(t) { return (t - v.from) / span * plotW; }
        function Y(p) { return 6 + (v.hi - p) / (v.hi - v.lo) * (plotH - 6); }
        var mono = color("--font-mono");
        var ui = color("--font-ui");
        var ts = this.opts.ticks();
        var vis = [];
        var i;
        for (i = 0; i < ts.length; i++) {
            if (ts[i][0] >= v.from - 2000 && ts[i][0] <= v.to + 2000) vis.push(ts[i]);
        }
        this.shown = 0;
        for (i = 0; i < vis.length; i++) if (vis[i][0] >= v.from && vis[i][0] <= v.to) this.shown += 1;
        // What is drawn, readable without the canvas: held prints, the window, and follow.
        this.host.setAttribute("data-ticks", String(ts.length));
        this.host.setAttribute("data-span", String(Math.round(span)));
        this.host.setAttribute("data-follow", this.follow ? "1" : "0");
        if (this.opts.band) this.host.setAttribute("data-ref", String(this.opts.band()));
        this.host.setAttribute("data-lo", String(v.lo));
        this.host.setAttribute("data-hi", String(v.hi));
        var levels = this.levels;
        var nowPrice = null;
        if (this.opts.live) {
            if (finiteNumber(this.mark)) nowPrice = this.mark;
            else if (ts.length) nowPrice = ts[ts.length - 1][1];
        }
        // Measure at the drawing precision so small-price tags stay inside narrow canvases.
        var axisW = CHART_AXIS_W;
        g.font = "600 " + color("--chart-fs-micro") + " " + mono;
        var labelPrices = [v.lo, v.hi];
        for (i = 0; i < levels.length; i++) labelPrices.push(levels[i].price);
        if (nowPrice != null) labelPrices.push(nowPrice);
        for (i = 0; i < labelPrices.length; i++) axisW = Math.max(axisW, Math.ceil(g.measureText(labelPrices[i].toFixed(dp)).width) + 12);
        this.axisWidth = axisW;
        var bookW = this.bookWidthFor(W);
        plotW = Math.max(1, W - axisW - bookW);
        this.bookWidth = bookW;
        this.bookX = plotW + axisW;
        this.host.setAttribute("data-plot-w", String(Math.round(plotW)));
        this.host.setAttribute("data-book-x", bookW ? String(Math.round(this.bookX)) : "");
        // The overlays (captions, buttons) keep clear of the axis and the book on the right, and of
        // the volume band and the time axis below (the foot, smaller when the band is off).
        this.host.setAttribute("data-vol", String(volH));
        if (W - plotW !== this.layoutRight || volH + 18 !== this.layoutFoot) {
            this.layoutRight = W - plotW;
            this.layoutFoot = volH + 18;
            if (this.opts.onLayout) this.opts.onLayout(this.layoutRight, this.layoutFoot);
        }
        var look = this.opts.grid ? this.opts.grid() : null;
        // A grid line in the text colour. Static: at the terminal's grid brightness times the
        // chosen level, one device pixel wide as the terminal draws it. Dynamic: moon-mobile's
        // share at one CSS pixel, unchanged.
        var fixedGrid = !!(look && look.fixed);
        var gridShare = parseFloat(color("--grid-share"));
        function gridStroke() {
            if (look) {
                var lvl = Math.max(0, Math.min(GRID_GAIN.length - 1, look.level));
                g.strokeStyle = color("--ink");
                g.globalAlpha = fixedGrid ? Math.min(1, (finiteNumber(gridShare) ? gridShare : 0) * GRID_GAIN[lvl]) : GRID_SHARE[lvl];
                g.lineWidth = fixedGrid ? 1 / ratio : 1;
            } else {
                g.strokeStyle = color("--grid");
                g.lineWidth = 1;
            }
        }
        // A static grid line's coordinate on the middle of a device pixel, so it draws one pixel
        // sharp; any other line where it falls.
        function gridAt(px) {
            return fixedGrid ? (Math.floor(px * ratio) + 0.5) / ratio : px;
        }
        // Grid and price axis; an axis label gives way to a level tag or the price tag on its row.
        g.font = color("--chart-fs-micro") + " " + mono;
        g.textBaseline = "middle";
        var taken = [];
        // Many cores' levels: the axis tags are spread apart first, so the grid labels give way
        // to where the tags end up rather than where they wanted to be.
        var axisTags = null;
        if (this.opts.relax) {
            axisTags = [];
            for (i = 0; i < levels.length; i++) axisTags.push({ want: Math.max(0, Math.min(plotH, Y(levels[i].price))), level: levels[i] });
            if (nowPrice != null) axisTags.push({ want: Math.max(0, Math.min(plotH, Y(nowPrice))), now: true });
            relaxLabels(axisTags, 16, 0, plotH);
            for (i = 0; i < axisTags.length; i++) taken.push(axisTags[i].y);
        } else {
            for (i = 0; i < levels.length; i++) taken.push(Y(levels[i].price));
            if (nowPrice != null) taken.push(Y(nowPrice));
        }
        var rows = gridRows(look, v.lo, v.hi, plotH, dp);
        var lastRowLabel = -Infinity;
        // Where the grid's lines are drawn, in CSS px, for the preview harness: a static grid's
        // never move while the chart runs.
        var gridYs = [];
        var gridXs = [];
        for (i = 0; i < rows.length; i++) {
            var gy = Y(rows[i].price);
            gridYs.push(gridAt(gy).toFixed(2));
            gridStroke();
            g.beginPath();
            g.moveTo(0, gridAt(gy));
            g.lineTo(plotW, gridAt(gy));
            g.stroke();
            g.globalAlpha = 1;
            var busyRow = Math.abs(gy - lastRowLabel) < 12;
            var k;
            for (k = 0; k < taken.length; k++) if (Math.abs(taken[k] - gy) < 14) busyRow = true;
            if (busyRow) continue;
            // A short plot's ten fixed rows sit closer than a caption: every other one is named.
            lastRowLabel = gy;
            g.fillStyle = color("--hint");
            g.textAlign = "left";
            g.fillText(rows[i].text, plotW + 6, gy);
        }
        this.host.setAttribute("data-grid", look ? (look.fixed ? "static" : "dynamic") + ":" + look.level + ":" + rows.length : "");
        // Time axis.
        var tstep = span > 43200000 ? 7200000 : span > 14400000 ? 3600000 : span > 5400000 ? 900000
            : span > 1800000 ? 300000 : span > 600000 ? 120000 : span > 180000 ? 60000 : span > 60000 ? 15000 : span > 20000 ? 5000 : 2000;
        g.textAlign = "center";
        // Drawn label and tag boxes in CSS pixels, kept for the preview harness.
        var drawn = { times: [], tags: [] };
        cv.drawnBoxes = drawn;
        var lastRight = -Infinity;
        var columns = [];
        var tt;
        // Static, as the terminal: the columns stand still on the plot, and the time captions sit
        // on round times of their own, moving with the chart, with no line of their own.
        if (fixedGrid) {
            gridStroke();
            g.beginPath();
            for (i = 1; i < GRID_COLS; i++) {
                gridXs.push(gridAt(plotW * i / GRID_COLS).toFixed(2));
                g.moveTo(gridAt(plotW * i / GRID_COLS), 0);
                g.lineTo(gridAt(plotW * i / GRID_COLS), plotH);
            }
            g.stroke();
            g.globalAlpha = 1;
        }
        for (tt = Math.ceil(v.from / tstep) * tstep; tt < v.to; tt += tstep) columns.push({ x: X(tt), label: span > 600000 ? clockAt(tt).slice(0, 5) : clockAt(tt) });
        for (i = 0; i < columns.length; i++) {
            var tx = columns[i].x;
            if (!fixedGrid) {
                gridXs.push(gridAt(tx).toFixed(2));
                gridStroke();
                g.beginPath();
                g.moveTo(gridAt(tx), 0);
                g.lineTo(gridAt(tx), plotH);
                g.stroke();
            }
            g.globalAlpha = 1;
            g.fillStyle = color("--hint");
            var timeLabel = columns[i].label;
            var halfTime = g.measureText(timeLabel).width / 2;
            var lx = Math.max(halfTime, Math.min(plotW - halfTime, tx));
            // A label crowding the previous one is skipped; its grid line stays.
            if (lx - halfTime < lastRight + 8) continue;
            lastRight = lx + halfTime;
            g.fillText(timeLabel, lx, H - 8);
            drawn.times.push({ x: lx - halfTime, y: H - 14, w: halfTime * 2, h: 12 });
        }
        this.host.setAttribute("data-grid-y", gridYs.join(","));
        this.host.setAttribute("data-grid-x", gridXs.join(","));
        this.host.setAttribute("data-book", "");
        this.host.setAttribute("data-book-ends", "");
        if (bookW) this.drawBook(g, color, Y, plotH);
        // Candles: one bar per bucket, its volume below in the bar's colour.
        var bars = this.visibleCandles();
        var tf = this.opts.tf || 60000;
        var barW = Math.max(1, tf / span * plotW * 0.7);
        if (bars.length) {
            var maxBarV = 0;
            for (i = 0; i < bars.length; i++) if (finiteNumber(bars[i][5]) && bars[i][5] > maxBarV) maxBarV = bars[i][5];
            if (maxBarV > 0 && volH) {
                var volBase = plotH + 2 + volH - 4;
                g.globalAlpha = 0.5;
                for (i = 0; i < bars.length; i++) {
                    var vh = (finiteNumber(bars[i][5]) ? bars[i][5] : 0) / maxBarV * (volH - 6);
                    g.fillStyle = color(bars[i][4] >= bars[i][1] ? "--tick-buy" : "--tick-sell");
                    g.fillRect(X(bars[i][0] + tf / 2) - barW / 2, volBase - vh, barW, vh);
                }
                g.globalAlpha = 1;
            }
        }
        // A tick chart's minute history where its tape has no print yet.
        var history = this.shownHistory();
        this.host.setAttribute("data-history", String(history.bars.length));
        this.host.setAttribute("data-first-tick", isFinite(history.cut) ? String(history.cut) : "");
        // Where the newest print and the live edge are drawn, for the harness's zoom checks.
        drawn.newest = ts.length ? { t: ts[ts.length - 1][0], x: X(ts[ts.length - 1][0]), y: Y(ts[ts.length - 1][1]) } : null;
        drawn.edge = this.canFollow() ? X(this.opts.now()) : null;
        // What the window holds as it is — prints, candles and minute history apart from the
        // fills — for the harness's check of the fit's order-line cap.
        var inLo = Infinity;
        var inHi = -Infinity;
        for (i = 0; i < ts.length; i++) {
            if (ts[i][0] < v.from || ts[i][0] > v.to) continue;
            inLo = Math.min(inLo, ts[i][1]);
            inHi = Math.max(inHi, ts[i][1]);
        }
        var inBars = bars.concat(history.bars);
        for (i = 0; i < inBars.length; i++) {
            inLo = Math.min(inLo, inBars[i][3]);
            inHi = Math.max(inHi, inBars[i][2]);
        }
        drawn.prints = isFinite(inLo) ? { lo: inLo, hi: inHi } : null;
        var fillLo = Infinity;
        var fillHi = -Infinity;
        for (i = 0; i < this.marks.length; i++) {
            if (this.marks[i].t < v.from || this.marks[i].t > v.to) continue;
            fillLo = Math.min(fillLo, this.marks[i].price);
            fillHi = Math.max(fillHi, this.marks[i].price);
        }
        drawn.fills = isFinite(fillLo) ? { lo: fillLo, hi: fillHi } : null;
        // Off-plot levels, each drawn as its edge tag (and an exit as its pinned line too).
        drawn.edgeMarks = [];
        // Volume: server buckets when given (raw, before thinning), else the visible prints.
        if (!this.opts.noVolume && !this.opts.candles && volH) {
            var vol = this.opts.volume;
            var bucket = Math.max(250, span / 90);
            if (vol && vol.width > 0) bucket = Math.max(1, Math.ceil(span / 90 / vol.width)) * vol.width;
            var sums = {};
            var maxV = 0;
            var add = function (start, buy, sell) {
                var key = Math.floor(start / bucket);
                var cell = sums[key] || (sums[key] = [0, 0]);
                cell[0] += buy || 0;
                cell[1] += sell || 0;
            };
            if (vol) {
                for (i = 0; i < vol.rows.length; i++) {
                    var row = vol.rows[i];
                    if (Array.isArray(row) && row[0] >= v.from - bucket && row[0] <= v.to) add(row[0], row[1], row[2]);
                }
            } else {
                for (i = 0; i < vis.length; i++) {
                    if (vis[i][3] === 1) add(vis[i][0], vis[i][2], 0);
                    else add(vis[i][0], 0, vis[i][2]);
                }
            }
            this.historyVolume(add, bucket, history);
            var key;
            for (key in sums) {
                if (Object.prototype.hasOwnProperty.call(sums, key)) maxV = Math.max(maxV, sums[key][0] + sums[key][1]);
            }
            if (maxV > 0) {
                var bw = Math.max(1, bucket / span * plotW - 1);
                var base = plotH + 2 + volH - 4;
                g.globalAlpha = 0.55;
                for (key in sums) {
                    if (!Object.prototype.hasOwnProperty.call(sums, key)) continue;
                    var bx = X(key * bucket);
                    var hb = sums[key][0] / maxV * (volH - 6);
                    var hs = sums[key][1] / maxV * (volH - 6);
                    g.fillStyle = color("--tick-buy");
                    g.fillRect(bx, base - hb, bw, hb);
                    g.fillStyle = color("--tick-sell");
                    g.fillRect(bx, base - hb - hs, bw, hs);
                }
                g.globalAlpha = 1;
            }
        }
        // Order levels, pass 1: the lines, under the prints, each with the terminal's pen for it.
        // Another core's line under a highlighted one only fades; its pen stays the terminal's.
        for (i = 0; i < levels.length; i++) {
            var ly = levelRow(levels[i], Y(levels[i].price), plotH);
            if (ly == null) continue;
            var pen = lineStyle(color, levels[i].color);
            g.globalAlpha = this.dim(levels[i].core, 0.22);
            g.strokeStyle = color(levels[i].color);
            g.setLineDash(pen.dashed ? [5, 4] : []);
            g.lineWidth = pen.width;
            g.beginPath();
            g.moveTo(0, ly);
            g.lineTo(plotW, ly);
            // Over the book too, so an order and the book's size at its price read together.
            if (bookW) {
                g.moveTo(this.bookX, ly);
                g.lineTo(W, ly);
            }
            g.stroke();
            g.setLineDash([]);
            g.globalAlpha = 1;
        }
        for (i = 0; i < bars.length; i++) {
            var bx0 = X(bars[i][0] + tf / 2);
            var rising = bars[i][4] >= bars[i][1];
            g.strokeStyle = color(rising ? "--tick-buy" : "--tick-sell");
            g.fillStyle = g.strokeStyle;
            g.lineWidth = 1;
            g.beginPath();
            g.moveTo(bx0, Y(bars[i][2]));
            g.lineTo(bx0, Y(bars[i][3]));
            g.stroke();
            var by0 = Y(Math.max(bars[i][1], bars[i][4]));
            var by1 = Y(Math.min(bars[i][1], bars[i][4]));
            g.fillRect(bx0 - barW / 2, by0, barW, Math.max(1, by1 - by0));
        }
        if (this.opts.history) this.drawHistory(g, color, X, Y, plotW, plotH, history);
        // Price line, then the dots, radius by the square root of the quantity.
        g.strokeStyle = color("--sub");
        g.globalAlpha = 0.45;
        g.lineWidth = 1;
        g.beginPath();
        for (i = 0; i < vis.length; i++) {
            if (i) g.lineTo(X(vis[i][0]), Y(vis[i][1]));
            else g.moveTo(X(vis[i][0]), Y(vis[i][1]));
        }
        g.stroke();
        var maxQ = 0;
        for (i = 0; i < vis.length; i++) if (finiteNumber(vis[i][2]) && vis[i][2] > maxQ) maxQ = vis[i][2];
        g.globalAlpha = 0.8;
        for (i = 0; i < vis.length; i++) {
            var q = finiteNumber(vis[i][2]) && maxQ > 0 ? vis[i][2] / maxQ : 0;
            g.fillStyle = color(vis[i][3] === 1 ? "--tick-buy" : "--tick-sell");
            g.beginPath();
            g.arc(X(vis[i][0]), Y(vis[i][1]), tickRadius(q), 0, Math.PI * 2);
            g.fill();
        }
        g.globalAlpha = 1;
        g.save();
        g.beginPath();
        g.rect(0, 0, plotW, plotH);
        g.clip();
        this.host.setAttribute("data-mark-line", "0");
        this.host.setAttribute("data-liq", String(this.liquidations ? this.liquidations.length : 0));
        if (this.markLine && this.markLine.length) this.drawMarkLine(g, color, X, Y, plotW);
        if (this.liquidations && this.liquidations.length) {
            g.fillStyle = color("--liq-dot");
            for (i = 0; i < this.liquidations.length; i++) {
                var lq = this.liquidations[i];
                if (lq.t < v.from || lq.t > v.to) continue;
                g.beginPath();
                g.arc(X(lq.t), Y(lq.price), 1.7, 0, Math.PI * 2);
                g.fill();
            }
        }
        g.restore();
        // Deal marks: each deal's dashed connector first, then its arrows over it.
        var marks = this.marks;
        var j;
        drawn.arrows = [];
        drawn.connectors = [];
        for (i = 0; i < marks.length; i++) {
            if (marks[i].deal == null) continue;
            for (j = i + 1; j < marks.length; j++) {
                if (marks[j].deal !== marks[i].deal) continue;
                var xa = X(marks[i].t);
                var ya = Y(marks[i].price);
                var xb = X(marks[j].t);
                var yb = Y(marks[j].price);
                if (Math.max(xa, xb) < 0 || Math.min(xa, xb) > plotW || !dealConnects(xa, ya, xb, yb)) continue;
                // Clipped to the plot: an end outside the window must not reach into the axis.
                g.save();
                g.beginPath();
                g.rect(0, 0, plotW, plotH);
                g.clip();
                g.globalAlpha = DEAL_CONNECTOR_ALPHA * this.dim(marks[i].core, 0.3);
                g.strokeStyle = color(marks[i].color);
                g.lineWidth = DEAL_CONNECTOR_W;
                g.setLineDash([5, 4]);
                g.beginPath();
                g.moveTo(xa, ya);
                g.lineTo(xb, yb);
                g.stroke();
                g.restore();
                drawn.connectors.push({ x0: xa, y0: ya, x1: xb, y1: yb, color: marks[i].color });
            }
        }
        g.globalAlpha = 1;
        for (i = 0; i < marks.length; i++) {
            var m = marks[i];
            var mx = X(m.t);
            var my = Y(m.price);
            m.hx = null;
            if (mx < -10 || mx > plotW + 10) continue;
            m.hx = mx;
            m.hy = m.up ? my + DEAL_ARROW_HALF_H : my - DEAL_ARROW_HALF_H;
            var corners = dealArrow(mx, my, m.up);
            g.globalAlpha = 0.95 * this.dim(m.core, 0.3);
            g.fillStyle = color(m.color);
            g.beginPath();
            g.moveTo(corners[0][0], corners[0][1]);
            g.lineTo(corners[1][0], corners[1][1]);
            g.lineTo(corners[2][0], corners[2][1]);
            g.closePath();
            g.fill();
            g.globalAlpha = 1;
            drawn.arrows.push({ x: mx, y: my, up: m.up, color: m.color, base: corners[1][1], halfW: mx - corners[1][0] });
        }
        // Hold span.
        if (this.opts.hold) {
            var h0 = X(this.opts.hold[0]);
            var h1 = X(this.opts.hold[1]);
            g.fillStyle = color("--tint");
            g.fillRect(h0, 0, Math.max(1, h1 - h0), plotH);
        }
        // Levels, pass 2: the price as a tag on the axis, the name at the left edge, and an arrow
        // chip at the right edge for a level outside the price range.
        var off = 0;
        var tagRows = [];
        // Move only the axis tag to the nearest free row, first toward its own price side away
        // from the tag it collides with; the line and execution marker retain their true price.
        // Several levels close together (the default 10 % window) still get a row each.
        function tagY(y0) {
            var top = 8;
            var bottom = plotH - 8;
            var base = Math.max(top, Math.min(bottom, y0));
            function hit(y) {
                var j;
                for (j = 0; j < tagRows.length; j++) if (Math.abs(y - tagRows[j].y) < 16) return tagRows[j];
                return null;
            }
            var first = hit(base);
            var pref = first && y0 < first.at ? -1 : 1;
            var y = base;
            var d;
            for (d = 0; first && d <= plotH; d += 2) {
                var a = base + pref * d;
                var b = base - pref * d;
                if (a >= top && a <= bottom && !hit(a)) { y = a; break; }
                if (b >= top && b <= bottom && !hit(b)) { y = b; break; }
            }
            tagRows.push({ y: y, at: y0 });
            drawn.tags.push({ x: plotW, y: y - 8, w: axisW, h: 16 });
            return y;
        }
        if (axisTags) this.drawSpread(g, color, axisTags, Y, plotW, plotH, axisW, nowPrice, drawn);
        for (i = 0; axisTags && i < axisTags.length; i++) {
            // The axis tags stand inside the plot's height, so an off-plot level's tag is its edge mark.
            var at = axisTags[i];
            var aty = at.level ? Y(at.level.price) : 0;
            if (at.level && (aty < 0 || aty > plotH)) drawn.edgeMarks.push({ kind: at.level.kind, price: at.level.price, edge: aty < 0 ? "top" : "bottom", y: at.y });
        }
        for (i = 0; !axisTags && i < levels.length; i++) {
            var lv = levels[i];
            var y = Y(lv.price);
            if (y < 0 || y > plotH) {
                var up = y < 0;
                drawn.edgeMarks.push({ kind: lv.kind, price: lv.price, edge: up ? "top" : "bottom", y: up ? 10 + off * 18 : plotH - 10 - off * 18 });
                var lab = (up ? "↑ " : "↓ ") + lv.label + " " + lv.price.toFixed(dp);
                g.font = "600 " + color("--chart-fs-micro") + " " + ui;
                var tw = g.measureText(lab).width + 10;
                var cy = up ? 10 + off * 18 : plotH - 10 - off * 18;
                var cx = plotW - tw - 4;
                off += 1;
                g.fillStyle = color("--card-high");
                g.fillRect(cx, cy - 8, tw, 16);
                g.strokeStyle = color(lv.color);
                g.lineWidth = 1;
                g.strokeRect(cx + 0.5, cy - 7.5, tw - 1, 15);
                g.fillStyle = color(lv.color);
                g.textAlign = "left";
                g.fillText(lab, cx + 5, cy);
                continue;
            }
            g.fillStyle = color(lv.color);
            var tagRow = tagY(y);
            g.fillRect(plotW, tagRow - 8, axisW, 16);
            g.fillStyle = color("--card");
            g.textAlign = "left";
            g.font = "600 " + color("--chart-fs-micro") + " " + mono;
            g.fillText(lv.price.toFixed(dp), plotW + 4, tagRow);
            g.font = "600 " + color("--chart-fs-micro") + " " + ui;
            var nw = g.measureText(lv.label).width + 8;
            g.fillStyle = color("--card");
            g.globalAlpha = 0.9;
            g.fillRect(2, y - 15, nw, 13);
            g.globalAlpha = 1;
            g.fillStyle = color(lv.color);
            g.fillText(lv.label, 6, y - 8);
        }
        // The current price, neutral so it never reads as an order level.
        if (nowPrice != null && !axisTags) {
            var py = Y(nowPrice);
            if (py >= 0 && py <= plotH) {
                py = tagY(py);
                g.fillStyle = color("--ink");
                g.fillRect(plotW, py - 8, axisW, 16);
                g.fillStyle = color("--card");
                g.textAlign = "left";
                g.font = "600 " + color("--chart-fs-micro") + " " + mono;
                g.fillText(nowPrice.toFixed(dp), plotW + 4, py);
            }
        }
        // A line being dragged: its own colour at the finger's price, the price on the axis.
        if (this.dragLine) {
            var gy = Y(this.dragLine.price);
            g.strokeStyle = color(this.dragLine.level.color || "--entry-pending");
            g.lineWidth = 2;
            g.setLineDash([6, 4]);
            g.beginPath();
            g.moveTo(0, gy);
            g.lineTo(plotW, gy);
            g.stroke();
            g.setLineDash([]);
            g.lineWidth = 1;
            g.fillStyle = color(this.dragLine.level.color || "--entry-pending");
            g.fillRect(plotW, gy - 8, axisW, 16);
            g.fillStyle = color("--card");
            g.textAlign = "left";
            g.font = "600 " + color("--chart-fs-micro") + " " + mono;
            g.fillText(this.dragLine.price.toFixed(dp), plotW + 4, gy);
        }
        this.host.setAttribute("data-take-flash", this.takeFlash ? String(this.takeFlash.pct) : "");
        if (this.takeFlash) {
            // A take just chosen: where it would sit, that % above and below the middle of the
            // spread (the last price without a book), dashed light blue for half a second.
            var bk = this.book;
            var mid = bk && !bk.stale && bk.bids.length && bk.asks.length ? (bk.bids[0].price + bk.asks[0].price) / 2 : nowPrice;
            if (finiteNumber(mid) && mid > 0) {
                var fl = this.takeFlash.pct;
                [1, -1].forEach(function (sign) {
                    var fy = Y(mid * (1 + sign * fl / 100));
                    if (fy < 0 || fy > plotH) return;
                    g.strokeStyle = color("--take-flash");
                    g.lineWidth = 1.5;
                    g.setLineDash([6, 4]);
                    g.beginPath();
                    g.moveTo(0, fy);
                    g.lineTo(W, fy);
                    g.stroke();
                    g.setLineDash([]);
                    g.fillStyle = color("--take-flash");
                    g.font = "600 " + color("--chart-fs-micro") + " " + mono;
                    g.textAlign = "left";
                    g.fillText((sign > 0 ? "+" : "−") + shortNumber(fl) + tr("mini_unit_pct"), uiPx(66), fy - 7);
                });
            }
        }
        this.host.setAttribute("data-preview", this.preview ? (this.preview.text || this.preview.price.toFixed(dp)) : "");
        this.host.setAttribute("data-preview-label", this.preview ? this.preview.label : "");
        if (this.preview) this.drawPreview(g, color, Y, W, plotW, plotH, axisW);
        this.host.setAttribute("data-cursor", "");
        if (this.cursor && this.opts.cursorMode && this.opts.cursorMode()) {
            this.drawCursor(g, color, X, Y, W, plotW, plotH, axisW, nowPrice, vis);
            return;
        }
        // A tapped marker's own tip, else the crosshair on the print or candle nearest the tap.
        var tip = this.tip;
        if (this.markTip && this.markTip.hx != null) {
            clear(tip);
            this.markTip.tip(tip);
            tip.hidden = false;
            placeTip(tip, this.markTip.hx, this.markTip.hy, plotW);
            return;
        }
        var best = null;
        var candle = !!bars.length;
        var pool = candle ? bars : vis;
        if (this.cross && this.cross.x < plotW) {
            var at = v.from + this.cross.x / plotW * span;
            var gap = Infinity;
            for (i = 0; i < pool.length; i++) {
                var dd = Math.abs(pool[i][0] + (candle ? tf / 2 : 0) - at);
                if (dd < gap) {
                    gap = dd;
                    best = pool[i];
                }
            }
        }
        if (!best) {
            tip.hidden = true;
            return;
        }
        var cxp = X(best[0] + (candle ? tf / 2 : 0));
        var cyp = Y(candle ? best[4] : best[1]);
        if (candle) {
            g.strokeStyle = color("--hint");
            g.setLineDash([2, 3]);
            g.beginPath();
            g.moveTo(cxp, 0);
            g.lineTo(cxp, plotH);
            g.moveTo(0, cyp);
            g.lineTo(plotW, cyp);
            g.stroke();
            g.setLineDash([]);
            clear(tip);
            tip.appendChild(el("span", "num", clockAt(best[0]).slice(0, 5)));
            tip.appendChild(document.createTextNode(" · O "));
            tip.appendChild(el("span", "num", best[1].toFixed(dp)));
            tip.appendChild(document.createTextNode(" H "));
            tip.appendChild(el("span", "num", best[2].toFixed(dp)));
            tip.appendChild(el("br"));
            tip.appendChild(document.createTextNode("L "));
            tip.appendChild(el("span", "num", best[3].toFixed(dp)));
            tip.appendChild(document.createTextNode(" C "));
            tip.appendChild(el("span", "num", best[4].toFixed(dp)));
            tip.hidden = false;
            placeTip(tip, cxp, cyp, plotW);
            return;
        }
        g.strokeStyle = color("--hint");
        g.setLineDash([2, 3]);
        g.beginPath();
        g.moveTo(cxp, 0);
        g.lineTo(cxp, plotH);
        g.moveTo(0, cyp);
        g.lineTo(plotW, cyp);
        g.stroke();
        g.setLineDash([]);
        clear(tip);
        tip.appendChild(el("b", "num", best[1].toFixed(dp)));
        tip.appendChild(document.createTextNode(" · " + tr(best[3] === 1 ? "mini_chart_buy" : "mini_chart_sell")));
        tip.appendChild(el("br"));
        tip.appendChild(el("span", "num", clockAt(best[0]) + "." + millisTail(best[0])));
        tip.appendChild(document.createTextNode(" · " + tr("mini_chart_qty") + " "));
        tip.appendChild(el("span", "num", qtyText(best[2])));
        tip.hidden = false;
        var left = cxp + 10;
        if (left > plotW - 150) left = Math.max(4, cxp - 160);
        tip.style.left = left + "px";
        tip.style.top = Math.max(4, cyp - 46) + "px";
    },

    // The band as the last frame drew it, so a touch maps to the plot the user sees (draw measures
    // the backing store, a touch the box, and the two may straddle the threshold by a fraction).
    volBand: function (h) {
        return this.volH != null ? this.volH : chartVolH(h, this.opts.shortVolume);
    },

    // The futures mark price in the terminal's mark-line colour (`ChartTheme::mark_line`): a step
    // line holding each mark until the next, a short tick on each when they stand apart, the
    // newest held up to now.
    drawMarkLine: function (g, color, X, Y, plotW) {
        var marks = this.markLine;
        var v = this.view;
        var i;
        var pts = [];
        for (i = 0; i < marks.length; i++) {
            if (marks[i].t < v.from - 60000 || marks[i].t > v.to + 60000) continue;
            pts.push({ x: X(marks[i].t), y: Y(marks[i].price), t: marks[i].t });
        }
        if (!pts.length) return;
        g.strokeStyle = color("--mark-line");
        g.lineWidth = 1.1;
        g.beginPath();
        g.moveTo(pts[0].x, pts[0].y);
        for (i = 1; i < pts.length; i++) {
            g.lineTo(pts[i].x, pts[i - 1].y);
            g.lineTo(pts[i].x, pts[i].y);
        }
        var last = pts[pts.length - 1];
        var until = Math.min(last.t + 15000, this.opts.now ? this.opts.now() : last.t, v.to);
        if (until > last.t) g.lineTo(X(until), last.y);
        g.stroke();
        var seen = pts.filter(function (p) { return p.x >= 0 && p.x <= plotW; });
        if (seen.length >= 2 && (seen[seen.length - 1].x - seen[0].x) / (seen.length - 1) >= 4) {
            g.lineWidth = 1.2;
            g.beginPath();
            for (i = 0; i < seen.length; i++) {
                g.moveTo(seen[i].x, seen[i].y - 2.5);
                g.lineTo(seen[i].x, seen[i].y + 2.5);
            }
            g.stroke();
        }
        this.host.setAttribute("data-mark-line", String(pts.length));
    },

    // The price an order is being picked at: a line across the chart in the side's colour, the
    // price on the axis and "price · how far from the market" above the line.
    drawPreview: function (g, color, Y, W, plotW, plotH, axisW) {
        var p = this.preview;
        var y = Y(p.price);
        if (y < 0 || y > plotH) return;
        // In the colour of the line the order becomes: a placed entry of that side (a plain
        // limit, no buy condition), or the exit.
        var tone = color(p.side === "short" ? "--short-placed" : p.side === "take" ? "--take" : "--entry-placed");
        var mono = color("--font-mono");
        g.strokeStyle = tone;
        g.lineWidth = 1.5;
        g.setLineDash([6, 4]);
        g.beginPath();
        g.moveTo(0, y);
        g.lineTo(W, y);
        g.stroke();
        g.setLineDash([]);
        g.fillStyle = tone;
        g.fillRect(plotW, y - 8, axisW, 16);
        g.fillStyle = color("--card");
        g.textAlign = "left";
        g.textBaseline = "middle";
        g.font = "600 " + color("--chart-fs-micro") + " " + mono;
        g.fillText(p.text || p.price.toFixed(this.opts.dp), plotW + 4, y);
        if (!p.label) return;
        g.font = "600 " + color("--chart-fs-mini") + " " + mono;
        var tw = g.measureText(p.label).width + 12;
        var lx = Math.max(uiPx(64), plotW - tw - 4);
        var ly = y - 22 < 2 ? y + 6 : y - 22;
        g.fillStyle = color("--card");
        g.globalAlpha = 0.92;
        g.fillRect(lx, ly, tw, 16);
        g.globalAlpha = 1;
        g.strokeStyle = tone;
        g.lineWidth = 1;
        g.strokeRect(lx + 0.5, ly + 0.5, tw - 1, 15);
        g.fillStyle = tone;
        g.fillText(p.label, lx + 6, ly + 8);
    },

    // Cursor mode: thin lines from the cursor; the price on the axis, the book's size up to that
    // price and its distance from the last price beside the book, the time below, and what the
    // tape bought and sold over the volume interval ending at the cursor (in the coin).
    drawCursor: function (g, color, X, Y, W, plotW, plotH, axisW, last, vis) {
        var c = this.cursor;
        var v = this.view;
        var y = Math.max(0, Math.min(plotH - 1, c.y));
        var x = Math.max(0, Math.min(W - 1, c.x));
        var price = v.hi - (y - 6) / (plotH - 6) * (v.hi - v.lo);
        var mono = color("--font-mono");
        var span = v.to - v.from || 1;
        g.fillStyle = color("--hint");
        g.globalAlpha = 0.8;
        g.fillRect(0, y, W, 1);
        var inPlot = x < plotW;
        if (inPlot) g.fillRect(x, 0, 1, plotH);
        g.globalAlpha = 1;
        g.font = "600 " + color("--chart-fs-micro") + " " + mono;
        g.textAlign = "left";
        g.textBaseline = "middle";
        g.fillStyle = color("--card-high");
        g.fillRect(plotW, y - 8, axisW, 16);
        g.fillStyle = color("--ink");
        g.fillText(price.toFixed(this.opts.dp), plotW + 4, y);
        var lines = [];
        if (this.book) {
            var depth = bookDepthAt(this.book, price);
            lines.push({ text: compactQty(depth.qty), tone: depth.ask ? "--neg" : "--pos" });
        }
        if (finiteNumber(last) && last > 0) {
            var away = (price / last - 1) * 100;
            lines.push({ text: (away >= 0 ? "+" : "−") + Math.abs(away).toFixed(2) + tr("mini_unit_pct"), tone: away < 0 ? "--neg" : "--pos" });
        }
        var bx = this.bookWidth ? this.bookX + 2 : plotW - 70;
        var i;
        for (i = 0; i < lines.length; i++) {
            var top = y + 3 + i * 15;
            var tw = g.measureText(lines[i].text).width + 8;
            g.fillStyle = color("--card-high");
            g.fillRect(bx, top, tw, 15);
            g.fillStyle = color(lines[i].tone);
            g.fillText(lines[i].text, bx + 4, top + 8);
        }
        this.host.setAttribute("data-cursor", price.toFixed(this.opts.dp));
        if (!inPlot) return;
        var t = v.from + x / plotW * span;
        var label = clockAt(t);
        var lw = g.measureText(label).width + 8;
        g.fillStyle = color("--card-high");
        g.fillRect(x - lw / 2, plotH + this.volH, lw, 15);
        g.fillStyle = color("--ink");
        g.textAlign = "center";
        g.fillText(label, x, plotH + this.volH + 8);
        var interval = volumeIntervalMs(span);
        var buy = 0;
        var sell = 0;
        for (i = 0; i < vis.length; i++) {
            if (vis[i][0] <= t - interval || vis[i][0] > t || !finiteNumber(vis[i][2])) continue;
            if (vis[i][3] === 1) buy += vis[i][2];
            else sell += vis[i][2];
        }
        g.textAlign = "right";
        g.font = "600 " + color("--chart-fs-mini") + " " + mono;
        g.fillStyle = color("--hint");
        var rows = [trf("mini_chart_cursor_rows", { s: Math.round(interval / 1000) }), "Bv: " + compactQty(buy), "Sv: " + compactQty(sell)];
        for (i = 0; i < rows.length; i++) g.fillText(rows[i], plotW - 8, 70 + i * 15);
    }
};

// Seconds of tape the cursor's bought and sold sums cover at a window `span` ms wide.
function volumeIntervalMs(span) {
    var minutes = Math.round(span / 60000);
    var seconds = minutes >= 120 ? 300 : minutes >= 60 ? 180 : minutes >= 40 ? 60 : minutes >= 20 ? 30 : minutes >= 10 ? 15 : minutes >= 5 ? 5 : 2;
    return seconds * 1000;
}

// The volume band's height on a canvas `h` CSS px tall: none on a short Chart tab canvas
// (`short`, CHART_VOL_MIN_CANVAS_H), whose price plot needs the room more.
function chartVolH(h, short) {
    // The cutoff is a Medium-page height of the side buttons it makes room for, which follow
    // Settings → Scale; the band itself is canvas geometry and keeps its px.
    return short && h < uiPx(CHART_VOL_MIN_CANVAS_H) ? 0 : CHART_VOL_H;
}

// A tip beside (x, y), flipped to the left when it would cross the axis.
function placeTip(tip, x, y, plotW) {
    var w = tip.offsetWidth;
    var left = x + 12;
    if (left + w > plotW) left = x - w - 12;
    tip.style.left = Math.max(4, left) + "px";
    tip.style.top = Math.max(4, y - 46) + "px";
}
