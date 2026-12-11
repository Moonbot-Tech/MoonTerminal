// TickChart's order book: the depth column and the spread.
//
// Owns: nothing.
// Exports: bookMethods (prototype methods) and bookDepthAt.
// Must not: read the host: the view feeds the book in.

import { tr } from "../core/i18n.js";
import { BOOK_W_CAP, BOOK_W_MAX, BOOK_W_MIN, BOOK_W_SHARE } from "./constants.js";
import { levelRow } from "./levels.js";
import { relaxLabels } from "./marks.js";

// TickChart methods of this subject; tick-chart.js puts them on the prototype.
export const bookMethods = {
    // The book column's width for a canvas `w` px wide, or 0 while the chart has no book.
    bookWidthFor: function (w) {
        if (!this.book) return 0;
        return Math.round(Math.min(w * BOOK_W_CAP, Math.max(BOOK_W_MIN, Math.min(BOOK_W_MAX, w * BOOK_W_SHARE))));
    },

    // The order book as moon-mobile draws it: the ask side's tint from the best ask up, the bid
    // side's from the best bid down, and per level a bar as long as the size from the spread to
    // it, the deeper visible side reaching the full width. Each side's tint stops where its last
    // level does: past it a dashed edge and «end of book» say the host holds no deeper level,
    // rather than an empty tint passing for a thin book.
    drawBook: function (g, color, Y, plotH) {
        var book = this.book;
        var x0 = this.bookX;
        var w = this.bookWidth;
        function clampY(y) { return Math.max(0, Math.min(plotH, y)); }
        // One band per level: from its price to the next level's, its cumulative size; and the far
        // edge of each side, where the last level's band ends.
        var bands = [];
        var edges = [];
        function side(list, ask) {
            var cum = 0;
            var i;
            for (i = 0; i < list.length; i++) {
                cum += list[i].qty;
                var y0 = Y(list[i].price);
                var y1 = i + 1 < list.length ? Y(list[i + 1].price) : y0 + (i > 0 ? y0 - Y(list[i - 1].price) : (ask ? -3 : 3));
                if (i + 1 === list.length) edges.push({ y: y1, near: Y(list[0].price), ask: ask, cut: ask ? book.asksCut : book.bidsCut });
                var top = Math.min(y0, y1);
                var bottom = Math.max(y0, y1);
                if (bottom < 0 || top > plotH) continue;
                bands.push({ top: clampY(top), bottom: clampY(bottom), qty: cum, ask: ask });
            }
        }
        side(book.asks, true);
        side(book.bids, false);
        // A book the host has not seen change for a while is shown, dimmed.
        g.globalAlpha = book.stale ? 0.35 : 1;
        var i;
        for (i = 0; i < edges.length; i++) {
            var a = clampY(Math.min(edges[i].y, edges[i].near));
            var b = clampY(Math.max(edges[i].y, edges[i].near));
            g.fillStyle = color(edges[i].ask ? "--book-ask-bg" : "--book-bid-bg");
            if (b > a) g.fillRect(x0, a, w, b - a);
        }
        var most = 0;
        for (i = 0; i < bands.length; i++) most = Math.max(most, bands[i].qty);
        if (most > 0) {
            for (i = 0; i < bands.length; i++) {
                var bw = Math.max(1, Math.round(bands[i].qty / most * w));
                g.fillStyle = color(bands[i].ask ? "--book-ask" : "--book-bid");
                g.fillRect(x0 + w - bw, bands[i].top, bw, Math.max(1, bands[i].bottom - bands[i].top));
            }
        }
        // Where a side ends inside the plot: a dashed edge, and the words on the empty side of it.
        // A side the host cut at its depth goes on past its last level: no edge is claimed there.
        var ends = 0;
        g.font = "600 " + color("--chart-fs-tiny") + " " + color("--font-ui");
        g.textAlign = "center";
        g.textBaseline = "middle";
        for (i = 0; i < edges.length; i++) {
            var ey = edges[i].y;
            if (edges[i].cut || ey < 2 || ey > plotH - 2) continue;
            ends += 1;
            g.strokeStyle = color("--hint");
            g.lineWidth = 1;
            g.setLineDash([3, 3]);
            g.beginPath();
            g.moveTo(x0, ey);
            g.lineTo(x0 + w, ey);
            g.stroke();
            g.setLineDash([]);
            var ty = edges[i].ask ? ey - 7 : ey + 7;
            if (ty > 4 && ty < plotH - 4) {
                g.fillStyle = color("--hint");
                g.fillText(tr("mini_chart_book_end"), x0 + w / 2, ty, w - 4);
            }
        }
        g.globalAlpha = 1;
        g.fillStyle = color("--line");
        g.fillRect(x0, 0, 1, plotH);
        this.host.setAttribute("data-book", book.bids.length + "," + book.asks.length);
        this.host.setAttribute("data-book-ends", String(ends));
        this.host.setAttribute("data-book-stale", book.stale ? "1" : "0");
    },

    // Levels of several cores: a boxed name at the left edge and a price tag on the axis per line,
    // both spread apart so none overlap; one moved off its line keeps a connector to its price.
    drawSpread: function (g, color, tags, Y, plotW, plotH, axisW, nowPrice, drawn) {
        var dp = this.opts.dp;
        var mono = color("--font-mono");
        var ui = color("--font-ui");
        var levels = this.levels;
        var labs = [];
        var i;
        // Right of whatever stands over the plot's left edge (the trade buttons' column).
        var inset = this.opts.leftInset ? this.opts.leftInset() : 0;
        for (i = 0; i < levels.length; i++) labs.push({ want: Math.max(1, Math.min(plotH - 1, Y(levels[i].price) - 9)), level: levels[i] });
        g.font = "600 " + color("--chart-fs-micro") + " " + ui;
        // Buttons standing over the plot's bottom (Cancel Buy, Panic Sell, LIVE) where the labels
        // run: the labels stay above them, a moved one keeping its connector to the line.
        var widest = 0;
        for (i = 0; i < labs.length; i++) widest = Math.max(widest, g.measureText(labs[i].level.label).width + 10);
        var floor = plotH - 1;
        var blocks = this.opts.labelBlocks ? this.opts.labelBlocks() : [];
        for (i = 0; i < blocks.length; i++) {
            var bk = blocks[i];
            if (bk.x < inset + 2 + widest && bk.x + bk.w > inset + 2) floor = Math.min(floor, bk.y - 1);
        }
        relaxLabels(labs, 15, 1, Math.max(1 + labs.length * 15, floor));
        g.textAlign = "left";
        g.textBaseline = "middle";
        drawn.labels = [];
        for (i = 0; i < labs.length; i++) {
            var l = labs[i].level;
            var col = color(l.color);
            var tw = g.measureText(l.label).width + 10;
            // The connector runs to where the line is drawn: a pinned exit's edge row, or for a
            // line off the plot the edge its label stands at, never off the canvas.
            var raw = Y(l.price);
            var row = levelRow(l, raw, plotH);
            var ly = row != null ? row : Math.max(0, Math.min(plotH, raw));
            g.globalAlpha = this.dim(l.core, 0.35);
            if (Math.abs(labs[i].y - (ly - 9)) > 1.5) {
                g.strokeStyle = col;
                g.lineWidth = 1;
                g.beginPath();
                g.moveTo(inset + tw + 2, labs[i].y);
                g.lineTo(inset + tw + 14, ly);
                g.stroke();
            }
            g.fillStyle = color("--card");
            g.fillRect(inset + 2, labs[i].y - 7, tw, 14);
            g.strokeStyle = col;
            g.lineWidth = 1;
            g.strokeRect(inset + 2.5, labs[i].y - 6.5, tw - 1, 13);
            g.fillStyle = col;
            g.fillText(l.label, inset + 7, labs[i].y + 0.5);
            drawn.labels.push({ x: inset + 2, y: labs[i].y - 7, w: tw, h: 14 });
            g.globalAlpha = 1;
        }
        g.font = "600 " + color("--chart-fs-micro") + " " + mono;
        for (i = 0; i < tags.length; i++) {
            var t = tags[i];
            var tagCol = t.now ? color("--ink") : color(t.level.color);
            g.globalAlpha = t.now ? 1 : this.dim(t.level.core, 0.35);
            if (Math.abs(t.y - t.want) > 1.5) {
                g.strokeStyle = tagCol;
                g.lineWidth = 1;
                g.beginPath();
                g.moveTo(plotW - 6, t.want);
                g.lineTo(plotW, t.y);
                g.stroke();
            }
            g.fillStyle = tagCol;
            g.fillRect(plotW, t.y - 8, axisW, 16);
            g.fillStyle = color("--card");
            g.fillText((t.now ? nowPrice : t.level.price).toFixed(dp), plotW + 4, t.y);
            drawn.tags.push({ x: plotW, y: t.y - 8, w: axisW, h: 16 });
            g.globalAlpha = 1;
        }
    }
};

// The book's size from the spread to `price` on its side, in the coin: {qty, ask}.
export function bookDepthAt(book, price) {
    var i;
    var cum = 0;
    if (book.asks.length && price >= book.asks[0].price) {
        for (i = 0; i < book.asks.length && book.asks[i].price <= price; i++) cum += book.asks[i].qty;
        return { qty: cum, ask: true };
    }
    if (book.bids.length && price <= book.bids[0].price) {
        for (i = 0; i < book.bids.length && book.bids[i].price >= price; i++) cum += book.bids[i].qty;
        return { qty: cum, ask: false };
    }
    return { qty: 0, ask: false };
}
