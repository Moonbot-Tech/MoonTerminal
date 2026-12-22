// TickChart's drawing: the plot, the axes, the volume band, the cursor and the preview.
//
// Owns: nothing.
// Exports: drawMethods (prototype methods).
// Must not: change the view window: view.js does.

import { clear, el } from "../core/dom.js";
import { clockAt, compactQty, finiteNumber, millisTail, qtyText, shortNumber } from "../core/format.js";
import { tr, trf } from "../core/i18n.js";
import { uiPx } from "../core/scale.js";
import { pageVisible } from "../core/telegram.js";
import { bookDepthAt } from "./book.js";
import { CHART_AXIS_W, CHART_VOL_H, CHART_VOL_MIN_CANVAS_H, DEAL_ARROW_HALF_H, DEAL_CONNECTOR_ALPHA, DEAL_CONNECTOR_W, GRID_COLS, GRID_GAIN, GRID_SHARE } from "./constants.js";
import { gridRows } from "./grid.js";
import { levelRow } from "./levels.js";
import { dealArrow, dealConnects, relaxLabels, tickRadius } from "./marks.js";
import { lineStyle } from "./style.js";

/**
 * Resolve the canvas fonts together so labels keep their relative sizes. A short chart
 * with many order levels can spend only its spare row height on larger text.
 */
function chartText(color, plotH, count) {
    var base = parseFloat(color("--chart-fs-micro"));
    var wanted = Math.round(base * parseFloat(color("--chart-scale")));
    var room = Math.floor(plotH / Math.max(count, 1)) - 6;
    var extra = Math.max(0, Math.min(wanted, room) - base);
    return {
        tiny: (parseFloat(color("--chart-fs-tiny")) + extra) + "px",
        micro: (base + extra) + "px",
        mini: (parseFloat(color("--chart-fs-mini")) + extra) + "px",
        tagH: Math.min(base + extra + 6, plotH / Math.max(count, 1))
    };
}

/**
 * A cursor, held price or dragged order must survive a paint before a gesture can send it.
 * Identical stream redraws keep the same tag, even on a feed faster than the display.
 */
function confirmPriceTag(chart, pick) {
    if (!pick || !pageVisible()) {
        chart.priceTag = null;
        return;
    }
    if (chart.priceTag && chart.priceTag.text === pick.text && chart.priceTag.side === pick.side) return;
    var tag = { text: pick.text, side: pick.side, visible: false };
    chart.priceTag = tag;
    requestAnimationFrame(function () {
        if (chart.priceTag !== tag) return;
        requestAnimationFrame(function () {
            if (chart.priceTag !== tag) return;
            if (!pageVisible() || !chart.canvas.getClientRects().length) chart.priceTag = null;
            else tag.visible = true;
        });
    });
}

// TickChart methods of this subject; tick-chart.js puts them on the prototype.
export const drawMethods = {
    /** Reserve readable price rows before spending space on a compact order's time axis. */
    draw: function () {
        var cv = this.canvas;
        var g = cv.getContext ? cv.getContext("2d") : null;
        if (!g || !cv.width || !cv.height) {
            this.priceTag = null;
            return;
        }
        var ratio = this.ratio || 1;
        var W = cv.width / ratio;
        var H = cv.height / ratio;
        g.setTransform(ratio, 0, 0, ratio, 0, 0);
        g.clearRect(0, 0, W, H);
        var v = this.view;
        var dp = this.opts.dp;
        var plotW;
        // An unwatched market has order prices but no sampled time or volume yet.
        var waiting = this.opts.shortVolume && !this.opts.live;
        if (this.opts.onWatchScale) this.opts.onWatchScale(!waiting || !!this.watchScale);
        var compactOrder = this.opts.orderSheet && this.host.closest(".side-nav");
        var volH = waiting || compactOrder ? 0 : chartVolH(H, this.opts.shortVolume);
        // The band's height this frame, for the cursor's time tag.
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
        var minRow = parseFloat(color("--chart-fs-micro")) + 4;
        var rowsNeeded = levels.length + (nowPrice != null ? 1 : 0);
        this.timeH = compactOrder && H < 18 + rowsNeeded * minRow ? 0 : 18;
        var plotH = H - volH - this.timeH;
        // Measure at the drawing precision so small-price tags stay inside narrow canvases.
        var moving = this.dragLine;
        var cursor = !moving && !this.preview && this.cursor && this.opts.cursorMode && this.opts.cursorMode() ? this.cursor : null;
        if (this.cursor) this.cursor.pick = null;
        if (cursor && (cursor.y < 0 || cursor.y > plotH)) cursor = null;
        var activeY = this.preview ? Y(this.preview.price) : cursor ? cursor.y : null;
        // A dragged exit can sit beyond the price range. Its tag stays on the nearest edge.
        if (moving) activeY = Math.max(0, Math.min(Y(moving.price), plotH));
        if (cursor && this.opts.cursorSide && this.orderZone(cursor.x, cursor.y)) {
            var pick = this.orderPrice(cursor.y);
            if (pick) {
                activeY = Y(pick.price);
                if (activeY >= 0 && activeY <= plotH) cursor.pick = pick;
                else cursor = null;
            }
        }
        if (activeY < 0 || activeY > plotH) activeY = null;
        var font = chartText(color, plotH, rowsNeeded + (activeY == null ? 0 : 1));
        // Keep at least two pixels around each glyph. Suppress excess tags, not their lines.
        if (compactOrder) font.tagH = Math.max(parseFloat(font.micro) + 4, Math.floor(font.tagH * ratio) / ratio);
        var tagH = font.tagH;
        var axisW = CHART_AXIS_W;
        g.font = "600 " + font.micro + " " + mono;
        var labelPrices = [v.lo, v.hi];
        for (i = 0; i < levels.length; i++) labelPrices.push(levels[i].price);
        if (nowPrice != null) labelPrices.push(nowPrice);
        for (i = 0; i < labelPrices.length; i++) axisW = Math.max(axisW, Math.ceil(g.measureText(labelPrices[i].toFixed(dp)).width) + 12);
        var active = moving || this.preview || (cursor && cursor.pick);
        if (active && activeY != null) {
            if (moving || !active.text) active.text = this.opts.priceText ? this.opts.priceText(active.price) : active.price.toFixed(dp);
            axisW = Math.max(axisW, Math.ceil(g.measureText(active.text).width) + 10);
        }
        this.axisWidth = axisW;
        var bookW = this.bookWidthFor(W);
        plotW = Math.max(1, W - axisW - bookW);
        this.bookWidth = bookW;
        this.bookX = plotW + axisW;
        this.host.setAttribute("data-plot-w", String(Math.round(plotW)));
        this.host.setAttribute("data-book-x", bookW ? String(Math.round(this.bookX)) : "");
        this.host.setAttribute("data-vol", String(volH));
        if (this.opts.onLayout && (this.layoutWidth !== plotW || this.layoutAxis !== axisW ||
            this.layoutDepth !== bookW || this.layoutVolume !== volH)) {
            this.layoutWidth = plotW;
            this.layoutAxis = axisW;
            this.layoutDepth = bookW;
            this.layoutVolume = volH;
            this.opts.onLayout(plotW, axisW, bookW, volH + 18);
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
        g.font = font.micro + " " + mono;
        g.textBaseline = "middle";
        // A sheet puts out-of-range levels in arrow chips. The Chart tab keeps them
        // on the axis. Both use the same label placement for every price on the plot.
        var axisTags = [];
        var edgeChips = [];
        var pinTags = this.opts.pinTags;
        /** Reserve the final tag rows before placing any grid captions. */
        function addTag(price, level) {
            var raw = Y(price);
            var edge = raw < 0 ? "top" : raw > plotH ? "bottom" : null;
            if (edge && !pinTags) {
                if (level) edgeChips.push({ level: level, edge: edge });
                return;
            }
            axisTags.push({ price: price, level: level, edge: edge, raw: raw, want: Math.max(0, Math.min(plotH, raw)) });
        }
        for (i = 0; i < levels.length; i++) addTag(levels[i].price, levels[i]);
        if (nowPrice != null) addTag(nowPrice, null);
        if (compactOrder && axisTags.length * tagH > plotH) {
            // Keep the mark and protective levels first. The underlying lines stay visible.
            var priority = tag => !tag.level ? 0 : tag.level.kind === "stop" ? 1 : tag.level.kind === "trail_take" ? 2 : 3;
            axisTags.sort((a, b) => priority(a) - priority(b));
            axisTags.length = Math.floor(plotH / tagH);
        }
        var reserved = null;
        if (activeY != null) {
            var tagTop = Math.max(0, Math.min(activeY - tagH / 2, plotH - tagH));
            reserved = { top: tagTop, bottom: tagTop + tagH, movable: true };
        }
        relaxLabels(axisTags, tagH, 0, plotH, reserved);
        if (reserved) font.activeTagY = reserved.top + tagH / 2;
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
            var busyRow = Math.abs(gy - lastRowLabel) < tagH - 4 ||
                (reserved && gy + tagH / 2 > reserved.top && gy - tagH / 2 < reserved.bottom);
            var k;
            for (k = 0; k < axisTags.length; k++) if (Math.abs(axisTags[k].y - gy) < tagH - 2) busyRow = true;
            if (busyRow || compactOrder && (gy < minRow / 2 || gy > plotH - minRow / 2)) continue;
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
        // Centre the captions in the 18 px time strip. A bitmap may round up from
        // a fractional CSS height, so leave a pixel below even the largest font.
        var timeY = H - 9;
        if (cursor && cursor.x < plotW) {
            var x = Math.max(0, cursor.x);
            var time = v.from + x / plotW * span;
            var text = clockAt(time);
            g.save();
            g.font = "600 " + font.micro + " " + mono;
            var width = g.measureText(text).width + 8;
            g.restore();
            drawn.cursorTime = { x: Math.max(0, Math.min(x - width / 2, plotW - width)), w: width, text: text, time: time };
        }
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
            if (waiting || !this.timeH) continue;
            var timeLabel = columns[i].label;
            var halfTime = g.measureText(timeLabel).width / 2;
            var lx = Math.max(halfTime, Math.min(plotW - halfTime, tx));
            // A label crowding the previous one is skipped; its grid line stays.
            if (lx - halfTime < lastRight + 8) continue;
            if (drawn.cursorTime && lx + halfTime > drawn.cursorTime.x - 2 &&
                lx - halfTime < drawn.cursorTime.x + drawn.cursorTime.w + 2) continue;
            lastRight = lx + halfTime;
            g.fillText(timeLabel, lx, timeY);
            drawn.times.push({ x: lx - halfTime, y: timeY - (tagH - 4) / 2, w: halfTime * 2, h: tagH - 4 });
        }
        this.host.setAttribute("data-grid-y", gridYs.join(","));
        this.host.setAttribute("data-grid-x", gridXs.join(","));
        this.host.setAttribute("data-book", "");
        this.host.setAttribute("data-book-ends", "");
        this.host.setAttribute("data-book-stale", "");
        if (bookW) this.drawBook(g, color, Y, plotH, font);
        // Keep both volume layers in the time plot, including partial edge buckets.
        g.save();
        g.beginPath();
        g.rect(0, 0, plotW, H);
        g.clip();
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
                    if (vis[i][0] < v.from || vis[i][0] > v.to) continue;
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
        g.restore();
        // Order levels, pass 1: the lines, under the prints, each with the terminal's pen for it.
        // Another core's line under a highlighted one only fades; its pen stays the terminal's.
        for (i = 0; i < levels.length; i++) {
            var ly = levelRow(levels[i], Y(levels[i].price), plotH);
            if (ly == null) continue;
            var pen = lineStyle(color, levels[i].color);
            g.globalAlpha = this.dim(levels[i].core, 0.22);
            g.strokeStyle = color(levels[i].color);
            g.setLineDash(levels[i].dash || (pen.dashed ? [5, 4] : []));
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
        // Clip the price line and its overscan before any padded print reaches the depth strip.
        g.save();
        g.beginPath();
        g.rect(0, 0, plotW, plotH);
        g.clip();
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
        // One path per side. Paint the newest side last at coincident prices.
        for (var pass = 0; vis.length && pass < 2; pass++) {
            var buy = (vis[vis.length - 1][3] === 1) === (pass === 1);
            g.fillStyle = color(buy ? "--tick-buy" : "--tick-sell");
            g.beginPath();
            for (i = 0; i < vis.length; i++) {
                if ((vis[i][3] === 1) !== buy) continue;
                var radius = tickRadius(finiteNumber(vis[i][2]) && maxQ > 0 ? vis[i][2] / maxQ : 0);
                var dotX = X(vis[i][0]);
                var dotY = Y(vis[i][1]);
                g.moveTo(dotX + radius, dotY);
                g.arc(dotX, dotY, radius, 0, Math.PI * 2);
            }
            g.fill();
        }
        g.globalAlpha = 1;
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
        this.drawSpread(g, color, axisTags, plotW, plotH, axisW, drawn, font);
        for (i = 0; i < edgeChips.length; i++) {
            var lv = edgeChips[i].level;
            var up = edgeChips[i].edge === "top";
            var inset = tagH / 2 + 2 + i * (tagH + 2);
            var cy = up ? inset : plotH - inset;
            drawn.edgeMarks.push({ kind: lv.kind, price: lv.price, edge: edgeChips[i].edge, y: cy });
            var lab = (up ? "↑ " : "↓ ") + lv.label + " " + lv.price.toFixed(dp);
            g.font = "600 " + font.micro + " " + ui;
            var tw = g.measureText(lab).width + 10;
            var cx = plotW - tw - 4;
            g.fillStyle = color("--card-high");
            g.fillRect(cx, cy - tagH / 2, tw, tagH);
            g.strokeStyle = color(lv.color);
            g.lineWidth = 1;
            g.strokeRect(cx + 0.5, cy - tagH / 2 + 0.5, tw - 1, tagH - 1);
            g.fillStyle = color(lv.color);
            g.textAlign = "left";
            g.fillText(lab, cx + 5, cy);
        }
        // A line being dragged: its own colour at the finger's price, the price on the axis.
        if (moving && activeY != null) {
            var gy = Y(moving.price);
            g.strokeStyle = color(moving.level.color || "--entry-pending");
            g.lineWidth = 2;
            g.setLineDash([6, 4]);
            g.beginPath();
            g.moveTo(0, gy);
            g.lineTo(plotW, gy);
            g.stroke();
            g.setLineDash([]);
            g.lineWidth = 1;
            g.fillStyle = color(moving.level.color || "--entry-pending");
            var dragY = font.activeTagY;
            g.fillRect(plotW, dragY - tagH / 2, axisW, tagH);
            g.fillStyle = color("--card");
            g.textAlign = "left";
            g.font = "600 " + font.micro + " " + mono;
            g.fillText(moving.text, plotW + 4, dragY);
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
                    g.font = "600 " + font.micro + " " + mono;
                    g.textAlign = "left";
                    g.fillText((sign > 0 ? "+" : "−") + shortNumber(fl) + tr("mini_unit_pct"), uiPx(66), fy - tagH / 2 + 1);
                });
            }
        }
        this.host.setAttribute("data-preview", this.preview ? (this.preview.text || this.preview.price.toFixed(dp)) : "");
        if (this.preview) {
            var heldPick = this.preview;
            heldPick.label = this.opts.previewLabel ? this.opts.previewLabel(Number(heldPick.text || heldPick.price), heldPick.side, heldPick.text) : "";
        }
        this.host.setAttribute("data-preview-label", this.preview ? this.preview.label : "");
        if (!moving && this.preview && activeY != null) this.drawPreview(g, color, Y, W, plotW, plotH, axisW, font);
        this.host.setAttribute("data-cursor", "");
        confirmPriceTag(this, activeY == null ? null : active);
        if (cursor) {
            this.drawCursor(g, color, W, plotW, plotH, axisW, nowPrice, vis, font, drawn.cursorTime);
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
        var bestTime;
        if (this.cross && this.cross.x < plotW) {
            var at = v.from + this.cross.x / plotW * span;
            // A history candle stops at the first print, including a partial final minute.
            var historical = history.bars.length && at < history.cut;
            if (historical) {
                candle = true;
                pool = history.bars;
            }
            var gap = Infinity;
            for (i = 0; i < pool.length; i++) {
                var start = pool[i][0];
                var end = historical ? Math.min(start + history.tf, history.cut) : start + tf;
                if (!candle && (start < v.from || start > v.to)) continue;
                var middle = candle ? (start + end) / 2 : start;
                var dd = Math.abs(middle - at);
                if (dd < gap) {
                    gap = dd;
                    best = pool[i];
                    bestTime = middle;
                }
            }
        }
        if (!best) {
            tip.hidden = true;
            return;
        }
        // Match the drawn wick. Pin only centres that actually fall outside the plot.
        var cxp = Math.max(0, Math.min(plotW, X(bestTime)));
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
        // A closed tape supplies its own compact readout. Keep it inside the plot on both axes.
        if (this.opts.tickTip) {
            tip.textContent = this.opts.tickTip({
                side: tr(best[3] === 1 ? "mini_chart_buy" : "mini_chart_sell"),
                price: best[1].toFixed(dp),
                time: clockAt(best[0]) + "." + millisTail(best[0]),
                qty: qtyText(best[2])
            });
            tip.hidden = false;
            tip.style.maxWidth = Math.max(1, plotW - 8) + "px";
            placeTip(tip, cxp, cyp, plotW);
            tip.style.top = Math.max(4, Math.min(cyp - tip.offsetHeight - 6, plotH - tip.offsetHeight - 4)) + "px";
            return;
        }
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

    /** Map touches with the exact volume and time strips reserved by the last frame. */
    plotHeight: function (h) {
        return h - (this.volH ?? chartVolH(h, this.opts.shortVolume)) - (this.timeH ?? 18);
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
    // price on the axis and distance clear of the finger's 40px contact area.
    drawPreview: function (g, color, Y, W, plotW, plotH, axisW, font) {
        var tagH = font.tagH;
        var p = this.preview;
        var y = Y(p.price);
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
        var tagY = font.activeTagY;
        g.fillRect(plotW, tagY - tagH / 2, axisW, tagH);
        g.fillStyle = color("--card");
        g.textAlign = "left";
        g.textBaseline = "middle";
        g.font = "600 " + font.micro + " " + mono;
        g.fillText(p.text || p.price.toFixed(this.opts.dp), plotW + 4, tagY);
        if (!p.label) return;
        g.font = "600 " + font.mini + " " + mono;
        // The axis already carries the price. Keep the distance on the plot even on short phones.
        var label = p.label;
        var short = g.measureText(label).width + 20 > plotW && label.includes(" · ");
        if (short) label = label.slice(label.indexOf(" · ") + 3);
        var tw = Math.min(Math.max(13, plotW - 8), g.measureText(label).width + 12);
        var lx = short ? 4 : Math.max(4, plotW - tw - 4);
        if (!short && lx < p.x + 22 && p.x - 22 >= tw + 4) lx = p.x - 22 - tw;
        // Search the free intervals between captions, the finger and the pinned notices.
        var obstacles = this.canvas.drawnBoxes.labels.filter(function (box) {
            return lx < box.x + box.w && lx + tw > box.x;
        });
        if (lx < p.x + 22 && lx + tw > p.x - 22) obstacles.push({ y: p.y - 22, h: 44 });
        if (this.captionGap) obstacles.push({ y: this.captionGap.top, h: this.captionGap.bottom - this.captionGap.top });
        obstacles.sort(function (a, b) { return a.y - b.y; });
        var bottom = plotH - Math.max(0, (this.captionBottom || 0) - this.volH - 18);
        obstacles.push({ y: bottom, h: 0 });
        var top = (this.captionTop || 0) + 2;
        var want = y - tagH - 6;
        var ly = null;
        for (var box of obstacles) {
            var end = box.y - tagH - 2;
            if (end >= top) {
                var slot = Math.max(top, Math.min(end, want));
                if (ly == null || Math.abs(slot - want) < Math.abs(ly - want)) ly = slot;
            }
            top = Math.max(top, box.y + box.h + 2);
        }
        if (ly == null) return;
        g.fillStyle = color("--card");
        g.globalAlpha = 0.92;
        g.fillRect(lx, ly, tw, tagH);
        g.globalAlpha = 1;
        g.strokeStyle = tone;
        g.lineWidth = 1;
        g.strokeRect(lx + 0.5, ly + 0.5, tw - 1, tagH - 1);
        g.fillStyle = tone;
        g.fillText(label, lx + 6, ly + tagH / 2, tw - 12);
    },

    // Cursor mode: thin lines from the cursor; the price on the axis, the book's size up to that
    // price and its distance from the last price beside the book, the time below, and what the
    // tape bought and sold over the interval ending at the reserved time caption.
    drawCursor: function (g, color, W, plotW, plotH, axisW, last, vis, font, stamp) {
        var tagH = font.tagH;
        var c = this.cursor;
        var v = this.view;
        var x = Math.max(0, Math.min(W - 1, c.x));
        var price = c.pick ? c.pick.price : v.hi - (c.y - 6) / (plotH - 6) * (v.hi - v.lo);
        var text = c.pick ? c.pick.text : price.toFixed(this.opts.dp);
        var y = c.pick ? 6 + (v.hi - price) / (v.hi - v.lo) * (plotH - 6) : c.y;
        var mono = color("--font-mono");
        var span = v.to - v.from || 1;
        g.fillStyle = color("--hint");
        g.globalAlpha = 0.8;
        g.fillRect(0, y, W, 1);
        var inPlot = x < plotW;
        if (inPlot) g.fillRect(x, 0, 1, plotH);
        g.globalAlpha = 1;
        g.font = "600 " + font.micro + " " + mono;
        g.textAlign = "left";
        g.textBaseline = "middle";
        g.fillStyle = color("--card-high");
        var tagY = font.activeTagY;
        g.fillRect(plotW, tagY - tagH / 2, axisW, tagH);
        g.fillStyle = color("--ink");
        g.fillText(text, plotW + 4, tagY);
        var lines = [];
        if (this.book) {
            var depth = bookDepthAt(this.book, price);
            lines.push({ text: compactQty(depth.qty), tone: depth.ask ? "--neg" : "--pos" });
        }
        if (finiteNumber(last) && last > 0) {
            var away = (price / last - 1) * 100;
            lines.push({ text: (away >= 0 ? "+" : "−") + Math.abs(away).toFixed(2) + tr("mini_unit_pct"), tone: away < 0 ? "--neg" : "--pos" });
        }
        var lineH = tagH - 1;
        var start = Math.max(0, Math.min(y + 3, plotH - lines.length * lineH));
        var i;
        for (i = 0; i < lines.length; i++) {
            var top = start + i * lineH;
            var tw = g.measureText(lines[i].text).width + 8;
            var bx = this.bookWidth ? Math.min(this.bookX + 2, W - tw) : plotW - Math.max(70, tw);
            g.fillStyle = color("--card-high");
            g.fillRect(bx, top, tw, lineH);
            g.fillStyle = color(lines[i].tone);
            g.fillText(lines[i].text, bx + 4, top + tagH / 2);
        }
        this.host.setAttribute("data-cursor", text);
        if (!stamp) return;
        var t = stamp.time;
        g.fillStyle = color("--card-high");
        g.fillRect(stamp.x, plotH + this.volH, stamp.w, 18);
        g.fillStyle = color("--ink");
        g.textAlign = "center";
        g.fillText(stamp.text, stamp.x + stamp.w / 2, plotH + this.volH + 9);
        var interval = volumeIntervalMs(span);
        var buy = 0;
        var sell = 0;
        for (i = 0; i < vis.length; i++) {
            if (vis[i][0] <= t - interval || vis[i][0] > t || !finiteNumber(vis[i][2])) continue;
            if (vis[i][3] === 1) buy += vis[i][2];
            else sell += vis[i][2];
        }
        g.textAlign = "right";
        g.font = "600 " + font.mini + " " + mono;
        g.fillStyle = color("--hint");
        var rows = [trf("mini_chart_cursor_rows", { s: Math.round(interval / 1000) }), "Bv: " + compactQty(buy), "Sv: " + compactQty(sell)];
        for (i = 0; i < rows.length; i++) g.fillText(rows[i], plotW - 8, 70 + i * lineH);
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
    // The cutoff follows Settings → Scale. The band itself is fixed canvas geometry.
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
