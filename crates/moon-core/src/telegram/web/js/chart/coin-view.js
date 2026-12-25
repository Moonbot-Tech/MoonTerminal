// The market view: a TickChart fed by the market's poll, its live stream and its minute history.
//
// Owns: the mounted view (viewChart, viewLive) and its generation token.
// Exports: mountCoinView, syncCoinView, unmountCoinView, priceTextOk, viewChart and viewLive
//   (read-only).
// Must not: trade: the Chart tab passes trading in through the mount options.

import { api, cancelChartReads } from "../core/api.js";
import { clear, el } from "../core/dom.js";
import { clockAt, finiteNumber, priceDecimals, sideLabel, signClass, signedDollars, signedPct } from "../core/format.js";
import { tr, trf } from "../core/i18n.js";
import { current } from "../core/nav.js";
import { pageVisible } from "../core/telegram.js";
import { button } from "../ui/button.js";
import { chartChips, pressChip } from "../ui/chip.js";
import { chartRead } from "../ui/updated.js";
import { BOOK_STALE_MS, CHART_LOAD_WAIT_MS, CHART_MIN_SPAN_MS, CHART_POLL_MS, CHART_SLOW_POLL_MS, CHART_TRANSIENT_TRIES, HISTORY_MAX_SPAN_MS, HISTORY_PENDING_MS, HISTORY_REFRESH_MS, HISTORY_RETRY_MS, LIVE_MAX_SPAN_MS, STREAM_GLIDE_MIN_MS, STREAM_POLL_MS } from "./constants.js";
import { mergeRing, mergeSnapshot, retainedState } from "./data.js";
import { chartArea, chartLegend, chartSkeleton, chartState, chartTransient, setLiveTag, staleSeconds } from "./frame.js";
import { candleList, candlePager, mergeCandles, receivePage, seriesBounds, wantPage } from "./history.js";
import { dealMarks } from "./marks.js";
import { liveStream } from "./stream.js";
import { TickChart } from "./tick-chart.js";

// The Chart tab's market view: its chart, its poll state and its generation (a reply or a timer
// of an older view sees the change and stops). Apart from the sheet's, so a picker or a preset
// editor opened in the sheet over the Chart tab never stops the chart.
export let viewChart = null;

export let viewLive = null;

let viewToken = 0;

// Coin chart modes by the wire's `tf`: the bucket, the default, narrowest and widest window.
const COIN_MODES = {
    ticks: { tf: 0, span: 300000, minSpan: CHART_MIN_SPAN_MS, maxSpan: LIVE_MAX_SPAN_MS },
    "1m": { tf: 60000, span: 5400000, minSpan: 900000, maxSpan: 86400000 },
    "5m": { tf: 300000, span: 27000000, minSpan: 3600000, maxSpan: 86400000 },
    "15m": { tf: 900000, span: 81000000, minSpan: 10800000, maxSpan: 86400000 }
};

const COIN_MODE_KEYS = [["ticks", "mini_coin_mode_ticks"], ["1m", "mini_coin_mode_1m"], ["5m", "mini_coin_mode_5m"], ["15m", "mini_coin_mode_15m"]];

// A core name on a level label is cut to this many characters; the cards show it whole.
const COIN_LABEL_CHARS = 14;

function shortCore(name) {
    var text = String(name || "");
    return text.length > COIN_LABEL_CHARS ? text.slice(0, COIN_LABEL_CHARS - 1) + "…" : text;
}

// Levels of every core on the coin, each in the terminal's colour and pen for its line and
// side (pending buy, placed buy, entry, exit, trailing target, stop; `lineStyle`); each
// labelled «CORE ▲ entry» and owned by its core. An unfilled entry comes as `buy` (held by a buy
// condition: the pending dash) or `buy_placed` (a plain limit: solid); both are the page's one
// `buy` line, the line `/api/chart/move` names, told apart by their colour token.
function coinLevels(levels, ownCore) {
    // An unknown kind from a newer host is left out, never drawn as something else.
    var words = { buy: "mini_chart_buy", buy_placed: "mini_chart_buy", entry: "mini_chart_entry", take: "mini_chart_take", stop: "mini_chart_stop", trail_take: "mini_chart_trail_take" };
    var out = [];
    var i;
    if (!Array.isArray(levels)) return out;
    for (i = 0; i < levels.length; i++) {
        var l = levels[i];
        if (!l || !words[l.kind] || !finiteNumber(l.price)) continue;
        // A stop belongs to a position: an entry still waiting draws none, whatever the
        // host sends with it.
        if (l.kind === "stop" && l.pending === true) continue;
        var tone = l.kind === "trail_take" ? "--trail-take"
            : l.kind === "stop" ? "--stop"
            : l.kind === "take" ? (l.is_short ? "--take-short" : "--take")
            : l.kind === "buy" ? (l.is_short ? "--short-pending" : "--entry-pending")
            : l.kind === "buy_placed" ? (l.is_short ? "--short-placed" : "--entry-placed")
            : l.is_short ? "--short" : "--entry";
        out.push({
            kind: l.kind === "buy_placed" ? "buy" : l.kind,
            core: String(l.core),
            // The order a line belongs to, when the chat may move it; null otherwise.
            uid: typeof l.uid === "string" && /^[0-9]+$/.test(l.uid) ? l.uid : null,
            phase: l.phase,
            coreName: l.core_name,
            // The host offers this line for dragging (an unfilled entry, a take or a stop it can
            // move).
            // A trailing target is the core's own: it is never dragged.
            movable: l.movable === true && l.kind !== "trail_take",
            price: l.price,
            // The colour token, which also names the line's pen (`lineStyle`).
            color: tone,
            short: l.is_short === true,
            fit: true,
            // Only other cores need a name to distinguish their levels from this tab's.
            label: (ownCore != null && String(l.core) === String(ownCore) ? "" : shortCore(l.core_name || l.core) + " ") + (l.is_short ? "▼" : "▲") + " " + tr(words[l.kind])
        });
    }
    return out;
}

// Closed deals of the coin as entry and exit arrows joined by a dashed connector, drawn as
// the terminal draws them (`dealMarks`). A tap on either end opens the deal's tip.
function coinDealMarks(deals, coreOf) {
    var out = [];
    var i;
    if (!Array.isArray(deals)) return out;
    for (i = 0; i < deals.length; i++) {
        (function (d) {
            if (!d || !finiteNumber(d.close_ms) || !finiteNumber(d.close_price)) return;
            var core = coreOf(d.core_name);
            function tip(host) {
                host.appendChild(el("b", "", d.core_name || ""));
                host.appendChild(document.createTextNode(" · " + sideLabel(d.is_short ? "sell" : "buy") + " · "));
                var bits = [];
                if (finiteNumber(d.profit_usd)) bits.push(signedDollars(d.profit_usd));
                if (finiteNumber(d.profit_pct)) bits.push(signedPct(d.profit_pct));
                var tone = finiteNumber(d.profit_usd) ? d.profit_usd : d.profit_pct;
                host.appendChild(el("span", "num " + signClass(tone), bits.join(" · ") || "—"));
                host.appendChild(el("br"));
                host.appendChild(document.createTextNode(trf("mini_coin_entry_exit", {
                    from: finiteNumber(d.open_ms) ? clockAt(d.open_ms) : "—",
                    to: clockAt(d.close_ms)
                })));
            }
            var entry = finiteNumber(d.open_ms) && finiteNumber(d.open_price) ? { t: d.open_ms, price: d.open_price } : null;
            out = out.concat(dealMarks(!d.is_short, entry, { t: d.close_ms, price: d.close_price }, { core: core, tip: tip, deal: "deal:" + i }));
        })(deals[i]);
    }
    return out;
}

// A decimal price text as the host sends it, or null.
export function priceTextOk(text) {
    return typeof text === "string" && /^\d+(\.\d+)?$/.test(text) && Number(text) > 0 ? text : null;
}

// The book as the host sends it ({bids, asks: [[price text, qty in the coin]], at_ms, and
// bids_cut / asks_cut on a side cut at the host's depth}, best first) as
// {bids, asks: [{price, text, qty}], bidsCut, asksCut}, or null when it holds no level.
function bookOf(raw, now) {
    if (!raw || typeof raw !== "object") return null;
    function side(list, ask) {
        var out = [];
        if (!Array.isArray(list)) return out;
        list.forEach(function (row) {
            if (!Array.isArray(row) || row.length < 2) return;
            var text = priceTextOk(row[0]);
            if (!text || !finiteNumber(row[1]) || row[1] <= 0) return;
            out.push({ price: Number(text), text: text, qty: row[1] });
        });
        out.sort(function (a, b) { return ask ? a.price - b.price : b.price - a.price; });
        return out;
    }
    var bids = side(raw.bids, false);
    var asks = side(raw.asks, true);
    // A side the host cut at its depth: the venue's book goes on past its last level.
    return bids.length || asks.length ? {
        bids: bids, asks: asks, bidsCut: raw.bids_cut === true, asksCut: raw.asks_cut === true,
        // Check at use time too. The browser may delay the expiry paint behind a gesture.
        get stale() { return !finiteNumber(raw.at_ms) || now() - raw.at_ms >= BOOK_STALE_MS; }
    } : null;
}

// The mark price line ([[t_ms, price text]], oldest first) as [{t, price}].
function markLineOf(raw) {
    var out = [];
    if (!Array.isArray(raw)) return out;
    raw.forEach(function (row) {
        var text = Array.isArray(row) ? priceTextOk(row[1]) : null;
        if (text && finiteNumber(row[0])) out.push({ t: row[0], price: Number(text) });
    });
    return out;
}

// Liquidations ([{t_ms, price text, qty, side}]) as [{t, price, side}].
function liquidationsOf(raw) {
    var out = [];
    if (!Array.isArray(raw)) return out;
    raw.forEach(function (l) {
        var text = l && typeof l === "object" ? priceTextOk(l.price) : null;
        if (text && finiteNumber(l.t_ms)) out.push({ t: l.t_ms, price: Number(text), side: l.side === "short" ? "short" : "long" });
    });
    return out;
}

// The market chart of the Chart tab: every visible core's view of `ref.market` (prints or
// candles, order lines, deals, the cores holding it), polling while the tab is shown. `ref`:
// {coin, market, core}; `hooks` carry the trading gestures into the chart. Replaces the old
// coin sheet, so one place shows a market and trades it.
export function mountCoinView(host, ref, hooks) {
    unmountCoinView();
    viewToken += 1;
    var token = viewToken;
    clear(host);
    var root = host.appendChild(el("div", "coin-view"));
    root.id = "coin-view";
    var live = {
        timer: null,
        inflight: false,
        stopped: false,
        ring: [],
        candles: [],
        page: candlePager(),
        bookTimer: null,
        last: null,
        transient: 0,
        offset: 0,
        okAt: 0,
        mode: "ticks",
        gen: 0,
        data: null,
        open: null,
        levels: [],
        // Whether the tab's own core held an order here at the last reply: its order arriving
        // picks it again (see paintCards).
        ownHeld: false,
        // The mark line and the liquidations held for the tape: in ticks mode the host
        // answers only what came after `since_ms`, so they are gathered like the prints.
        marks: [],
        liqs: [],
        // The live push socket (liveStream), made once a reply says the host serves it.
        stream: null,
        // The newest print the poll itself has carried (see pollCursor), and whether a ticks
        // reply has seeded this mode's tape (the socket waits for it).
        pollLast: null,
        seeded: false,
        glide: null,
        drawQueued: false,
        // The market's minute history for the tick chart ([t, o, h, l, c, volume]), its candle
        // width, when it is next asked for, and whether a read is out.
        history: [],
        historyTf: 60000,
        historyDue: 0,
        historyBusy: false,
        // When the last answer came (0 after a failed read), and whether the tape already
        // outran it and asked again early (historyOutrun).
        historyOkAt: 0,
        historyChased: false,
        poll: poll,
        // The metadata and positions may arrive in either order.
        refreshCards: function () { if (live.data) paintCards(live.data); },
        suspend: function () {
            resetRead();
            live.history = [];
            live.historyDue = 0;
            live.historyOkAt = 0;
            live.historyChased = false;
        }
    };
    viewLive = live;

    var head = el("div", "sheet-head");
    var titleBox = el("div", "grow");
    var title = el("div", "name coin-title", ref.coin);
    titleBox.appendChild(title);
    var where = el("div", "sub coin-where", ref.market + " · " + tr("mini_coin_market_all"));
    titleBox.appendChild(where);
    head.appendChild(titleBox);
    root.appendChild(head);

    var hero = el("div", "coin-hero");
    var price = el("span", "coin-price num");
    var change = el("span", "coin-change num");
    var tag = el("span", "live-tag");
    // «Сес:» — this core's result on the market since the session began (the host's figure).
    var session = el("span", "trade-session num");
    session.hidden = true;
    // The core's ping, as the cores read reports it.
    var ping = el("span", "coin-ping num");
    ping.hidden = true;
    hero.appendChild(price);
    hero.appendChild(change);
    hero.appendChild(tag);
    hero.appendChild(session);
    hero.appendChild(ping);
    root.appendChild(hero);
    if (hooks && hooks.background) root.classList.add("chart-bg-" + hooks.background());

    var follow = button("chart-chip chart-follow on", tr("mini_chart_follow"), function () {
        if (!viewChart) return;
        viewChart.follow = true;
        viewChart.anchor(viewChart.view.to - viewChart.view.from);
        viewChart.fitY();
        viewChart.draw();
        syncFollow();
    });
    follow.setAttribute("aria-pressed", "true");
    var chips = chartChips(root, COIN_MODE_KEYS, live.mode, pickMode, follow);
    chips.classList.add("coin-modes");
    var note = el("div", "coin-watch-note");
    note.hidden = true;
    root.appendChild(note);
    var area = chartArea(root);
    var legend = el("div", "chart-legend");
    legend.hidden = true;
    root.appendChild(legend);
    var source = el("div", "chart-provenance");
    root.appendChild(source);

    var hereTitle = el("div", "coin-here-title");
    hereTitle.appendChild(el("h2", "", tr("mini_coin_here")));
    var hereCount = el("span", "");
    hereTitle.appendChild(hereCount);
    root.appendChild(hereTitle);
    hereTitle.title = tr("mini_coin_here_hint");
    var cards = el("div", "coin-cards");
    root.appendChild(cards);

    function now() {
        return Date.now() + live.offset;
    }
    function mode() {
        var m = COIN_MODES[live.mode];
        // The tape's window is the one Settings → Chart sets.
        if (live.mode === "ticks" && hooks && hooks.tickSpan) {
            return { tf: m.tf, span: hooks.tickSpan(), minSpan: m.minSpan, maxSpan: m.maxSpan };
        }
        return m;
    }
    function syncFollow() {
        var on = !!(viewChart && viewChart.follow);
        follow.classList.toggle("on", on);
        follow.setAttribute("aria-pressed", on ? "true" : "false");
        if (hooks && hooks.onFollow) hooks.onFollow(on);
    }
    /** Invalidate pending callbacks before releasing the socket and resetting the model. */
    function resetRead() {
        live.gen += 1;
        live.inflight = false;
        live.historyBusy = false;
        live.offset = 0;
        live.page = candlePager();
        live.drawQueued = false;
        live.data = null;
        live.okAt = 0;
        live.transient = 0;
        live.ring = [];
        live.marks = [];
        live.liqs = [];
        live.merged = false;
        live.candles = [];
        live.last = null;
        live.pollLast = null;
        live.seeded = false;
        live.open = null;
        if (hooks && hooks.onPlotWidth) hooks.onPlotWidth(null);
        if (viewChart) {
            viewChart.destroy();
            viewChart = null;
        }
        if (live.stream) live.stream.sync();
        cancelChartReads(false);
        if (live.timer) clearTimeout(live.timer);
        live.timer = null;
        if (live.bookTimer) clearTimeout(live.bookTimer);
        live.bookTimer = null;
        tag.hidden = true;
        legend.hidden = true;
        note.hidden = true;
        change.textContent = "";
        clear(price);
        price.appendChild(el("span", "coin-price-skel chart-skeleton"));
        source.textContent = trf("mini_coin_loading", { coin: ref.coin });
        chartSkeleton(area);
        syncFollow();
    }
    /** A mode starts with its own poll, even if the previous response was still arriving. */
    function pickMode(key) {
        if (live.stopped || key === live.mode || !COIN_MODES[key]) return;
        live.mode = key;
        pressChip(chips, key);
        resetRead();
        poll();
    }
    /** A socket release during a tab switch must not restart polling in the background. */
    function next(ms) {
        if (token !== viewToken || live.stopped || current !== "chart" || !pageVisible()) return;
        if (live.timer) clearTimeout(live.timer);
        live.timer = setTimeout(poll, ms);
    }
    /** Read this generation once, cancelling any scheduled duplicate on manual refresh. */
    function poll() {
        if (live.timer) clearTimeout(live.timer);
        live.timer = null;
        if (token !== viewToken || live.stopped || live.inflight) return;
        if (!pageVisible() || current !== "chart") return;
        var body = { core: ref.core, market: ref.market, tf: live.mode };
        // The poll asks from its own cursor, never from `live.last`, which the socket moves: the
        // mark line and liquidations (which the host windows by `since_ms` too) between two
        // polls are then never skipped, from the first push on. Prints repeated from there are
        // dropped by the tape merge. Without a socket the two cursors are the same.
        if (live.pollLast != null) body.since_ms = live.pollLast;
        // The session's start (Settings → Chart → Session), for the host's «Сес:» figure.
        // Only a host whose replies carry `book` knows the field; an older one refuses the read.
        if (hooks && hooks.sessionFrom && live.sessionKnown) body.session_from_ms = hooks.sessionFrom();
        var gen = live.gen;
        live.inflight = true;
        api("/api/coin/ticks", body).then(function (res) {
            if (token !== viewToken || gen !== live.gen) return;
            live.inflight = false;
            if (res.cancelled) {
                next(CHART_POLL_MS);
                return;
            }
            if (!res.ok || !res.data) {
                failed(res);
                return;
            }
            received(res.data);
        });
    }
    /** A denial also removes the last successful time in an open More sheet. */
    function failed(res) {
        if (current === "chart" && (res.status === 401 || res.status === 403)) chartRead("ticks", res.status);
        if (!live.okAt && chartTransient(res) && live.transient < CHART_TRANSIENT_TRIES) {
            live.transient += 1;
            next(CHART_LOAD_WAIT_MS * 2);
            return;
        }
        // Before any answer (an older station without the route answers 404) the error box;
        // afterwards the chart freezes and the tag counts the gap while it reconnects.
        if (res.status === 401 || res.status === 403 || !live.okAt) {
            live.stopped = res.status === 401 || res.status === 403;
            if (live.stopped) {
                resetRead();
                clear(cards);
                clear(legend);
                paintSession(null);
                ping.hidden = true;
                ping.textContent = "";
                hereCount.textContent = "";
                if (hooks && hooks.onDenied) hooks.onDenied();
                if (live.stream) live.stream.stop();
                chips.querySelectorAll("button").forEach(function (chip) {
                    chip.disabled = true;
                    chip.setAttribute("aria-disabled", "true");
                });
            }
            if (viewChart) {
                if (hooks && hooks.onPlotWidth) hooks.onPlotWidth(null);
                viewChart.destroy();
                viewChart = null;
            }
            syncFollow();
            legend.hidden = true;
            note.hidden = true;
            source.textContent = "";
            clear(price);
            price.textContent = "—";
            change.textContent = "";
            change.removeAttribute("title");
            tag.hidden = true;
            var specific = chartTransient(res) || live.stopped;
            var message = specific && res.error ? res.error : tr("mini_chart_error_note");
            chartState(area, tr("mini_chart_error"), message, live.stopped ? null : function () {
                live.transient = 0;
                chartSkeleton(area);
                poll();
            });
            return;
        }
        tag.hidden = false;
        setLiveTag(tag, staleSeconds((Date.now() - live.okAt) / 1000), true);
        source.textContent = live.data && finiteNumber(live.data.last_tick_ms)
            ? trf("mini_chart_stale_note", { time: clockAt(live.data.last_tick_ms) })
            : tr("mini_chart_offline");
        next(live.stream && live.stream.up() ? STREAM_POLL_MS : CHART_SLOW_POLL_MS);
    }
    // The price the window centres on: the mark, else the newest print or close, else the
    // first order level; null while none is known.
    function refPrice(d) {
        if (d && finiteNumber(d.mark_price) && d.mark_price > 0) return d.mark_price;
        if (live.ring.length) return live.ring[live.ring.length - 1][1];
        if (live.candles.length) return live.candles[live.candles.length - 1][4];
        if (d && Array.isArray(d.levels)) {
            var i;
            for (i = 0; i < d.levels.length; i++) {
                if (d.levels[i] && finiteNumber(d.levels[i].price) && d.levels[i].price > 0) return d.levels[i].price;
            }
        }
        return null;
    }
    function coreOf(name) {
        var list = live.data && Array.isArray(live.data.positions) ? live.data.positions : [];
        var i;
        for (i = 0; i < list.length; i++) if (list[i].core_name === name) return String(list[i].core);
        return "name:" + String(name || "");
    }
    /** Reuse unchanged overlays across poll replies and all intervening socket paints. */
    function syncOverlays(d) {
        if (viewChart.inputs !== d) {
            viewChart.inputs = d;
            var levels = JSON.stringify(d.levels || []);
            if (viewChart.levelKey !== levels) {
                viewChart.levelKey = levels;
                live.levels = coinLevels(d.levels, ref.core);
                viewChart.levels = pickedLevels();
            }
            var cores = Array.isArray(d.positions) ? d.positions.map(function (p) { return [p.core_name, p.core]; }) : [];
            var deals = JSON.stringify([d.deals, cores]);
            if (viewChart.dealKey !== deals) {
                viewChart.dealKey = deals;
                viewChart.dealMarks = coinDealMarks(d.deals, coreOf);
            }
        }
        viewChart.marks = d.state === "no_tape" ? [] : viewChart.dealMarks;
        if (viewChart.rawBook === d.book) return;
        if (live.bookTimer) clearTimeout(live.bookTimer);
        viewChart.rawBook = d.book;
        viewChart.book = bookOf(d.book, now);
        if (viewChart.book && !viewChart.book.stale) {
            live.bookTimer = setTimeout(function () {
                if (token !== viewToken || !viewChart || !viewChart.book) return;
                viewChart.draw();
            }, d.book.at_ms + BOOK_STALE_MS - now());
        }
    }

    /** Update a mounted chart, keeping the detached time window over the loaded series. */
    function drawChart(d) {
        var m = mode();
        if (!viewChart) {
            clear(area);
            var wrap = el("div", "chart-wrap");
            area.appendChild(wrap);
            viewChart = new TickChart(wrap, {
                ticks: function () { return live.mode === "ticks" ? live.ring : []; },
                candles: live.mode === "ticks" ? null : function () { return live.candles; },
                history: live.mode === "ticks" ? function () { return live.history; } : null,
                historyTf: function () { return live.historyTf; },
                seriesBounds: function () { return seriesBounds(live, m.tf); },
                tf: m.tf,
                dp: priceDecimals(d.price_decimals),
                minSpan: m.minSpan,
                maxSpan: m.maxSpan,
                hold: null,
                volume: null,
                live: true,
                pinTags: true,
                now: now,
                homeSpan: function () { return mode().span; },
                band: function () { return refPrice(live.data); },
                onView: function () { syncFollow(); readPage(true); },
                armed: hooks && hooks.armed,
                canMove: hooks && hooks.canMove,
                onTradeTap: hooks && hooks.onTradeTap,
                onLineMove: hooks && hooks.onLineMove,
                onTradeMiss: hooks && hooks.onTradeMiss,
                bookTap: hooks && hooks.bookTap,
                spotSingle: hooks && hooks.spotSingle,
                cursorMode: hooks && hooks.cursorMode,
                cursorSide: hooks && hooks.cursorSide,
                previewLabel: hooks && hooks.previewLabel,
                priceText: hooks && hooks.priceText,
                onWatchScale: function (shown) { source.hidden = !shown; },
                scale: hooks && hooks.scale,
                onScale: hooks && hooks.onScale,
                onScaleEnd: hooks && hooks.onScaleEnd,
                grid: hooks && hooks.grid,
                // The Chart tab's own chart: a short one gives its volume band to the price.
                shortVolume: true,
                // Keep feedback left of the price tags and above the volume and time strips.
                onLayout: function (width, axis, depth, footer) {
                    root.style.setProperty("--plot-right", axis + depth + "px");
                    root.style.setProperty("--plot-axis", axis + "px");
                    root.style.setProperty("--plot-footer", footer + "px");
                    if (hooks && hooks.onPlotWidth) hooks.onPlotWidth(width);
                }
            });
            if (typeof ResizeObserver === "function") {
                var chart = viewChart;
                var notes = root.querySelector(".chart-notes");
                var feedback = hooks && hooks.feedback;
                // Only measure when the copy or its available space changes, never on a tick.
                chart.captionObserver = new ResizeObserver(function () {
                    if (chart !== viewChart) return;
                    var box = wrap.getBoundingClientRect();
                    var bottom = source.getBoundingClientRect();
                    var waiting = note.getBoundingClientRect();
                    chart.captionGap = waiting.height ? { top: waiting.top - box.top - 2, bottom: waiting.bottom - box.top + 2 } : null;
                    chart.captionTop = Math.max(0, notes ? notes.getBoundingClientRect().bottom - box.top : 0,
                        feedback ? feedback.getBoundingClientRect().bottom - box.top : 0);
                    chart.captionBottom = bottom.height ? box.bottom - bottom.top : 0;
                    chart.draw();
                });
                [wrap, notes, note, source, feedback].forEach(function (node) { if (node) chart.captionObserver.observe(node); });
            }
            // The tab's own core has its lines drawn from the start: they are what it trades.
            viewChart.highlight = String(ref.core);
            viewChart.follow = true;
            viewChart.anchor(m.span);
            syncFollow();
        }
        viewChart.opts.dp = priceDecimals(d.price_decimals);
        // Held minute history lets the tape zoom out over it.
        viewChart.opts.maxSpan = live.mode === "ticks" && live.history.length ? Math.max(m.maxSpan, HISTORY_MAX_SPAN_MS) : m.maxSpan;
        // Before the first print there is no price to tag, only the orders' lines.
        viewChart.opts.live = d.state !== "no_tape";
        syncOverlays(d);
        viewChart.mark = refPrice(d);
        var layers = hooks && hooks.layers ? hooks.layers() : null;
        viewChart.markLine = !layers || layers.mark ? live.marks : [];
        viewChart.liquidations = !layers || layers.liq ? live.liqs : [];
        if (viewChart.follow) viewChart.anchor(viewChart.view.to - viewChart.view.from);
        else viewChart.clampSeries();
        viewChart.fitY();
        viewChart.draw();
    }
    // Order lines, their labels and axis tags only for the core picked in «На этой монете»:
    // every core's lines at once are a wall of them. Nothing picked: price and deals only.
    function pickedLevels() {
        var on = viewChart ? viewChart.highlight : null;
        var out = [];
        var i;
        for (i = 0; on != null && i < live.levels.length; i++) if (live.levels[i].core === on) out.push(live.levels[i]);
        return out;
    }
    function paintHero(d) {
        var dp = priceDecimals(d.price_decimals);
        var p = live.ring.length && live.mode === "ticks" ? live.ring[live.ring.length - 1][1] : d.mark_price;
        if (d.state === "no_tape" || !finiteNumber(p) || p <= 0) {
            price.textContent = "—";
            var ref0 = refPrice(d);
            change.className = "coin-change sub";
            change.removeAttribute("title");
            change.textContent = ref0 != null ? trf("mini_coin_order_price", { price: ref0.toFixed(dp) }) : "";
            return;
        }
        price.textContent = p.toFixed(dp);
        if (finiteNumber(live.open) && live.open > 0) {
            var pct = (p / live.open - 1) * 100;
            change.className = "coin-change num " + (pct >= 0 ? "pos" : "neg");
            change.textContent = signedPct(pct);
            change.title = trf("mini_coin_since_open", { pct: signedPct(pct) });
        } else {
            change.className = "coin-change num";
            change.textContent = "";
            change.removeAttribute("title");
        }
    }
    function paintLegend(d, watching) {
        var items = live.mode === "ticks"
            ? [{ dot: true, color: "--tick-buy", key: "mini_chart_buy" }, { dot: true, color: "--tick-sell", key: "mini_chart_sell" }]
            : [{ dot: true, square: true, color: "--tick-buy", key: "mini_coin_candle_up" }, { dot: true, square: true, color: "--tick-sell", key: "mini_coin_candle_down" }];
        var levels = viewChart ? viewChart.levels : [];
        var i;
        var has = {};
        // The first line of each kind and side gives its swatch, so an unfilled entry's swatch
        // carries its own pen: dashed while it waits on a condition, solid as a plain limit.
        for (i = 0; i < levels.length; i++) {
            var key = levels[i].kind + (levels[i].short ? "-short" : "");
            if (!has[key]) has[key] = levels[i].color;
        }
        if (has.buy) items.push({ color: has.buy, key: "mini_chart_buy_order" });
        else if (has["buy-short"]) items.push({ color: has["buy-short"], key: "mini_chart_buy_order" });
        if (has.entry) items.push({ color: "--entry", key: "mini_coin_long_entry" });
        if (has["entry-short"]) items.push({ color: "--short", key: "mini_coin_short_entry" });
        if (has.take) items.push({ color: "--take", key: "mini_chart_take" });
        if (has["take-short"]) items.push({ color: "--take-short", key: "mini_chart_take" });
        if (has.trail_take || has["trail_take-short"]) items.push({ color: "--trail-take", key: "mini_chart_trail_take" });
        if (has.stop || has["stop-short"]) items.push({ color: "--stop", key: "mini_chart_stop" });
        if (!watching && Array.isArray(d.deals) && d.deals.length) items.push({ key: "mini_coin_deals_hint" });
        chartLegend(legend, items);
    }
    /** A core's single-row summary and the order details available from More. */
    function card(p, dp) {
        var row = button("coin-core-row", "", toggle);
        row.setAttribute("data-core", String(p.core));
        var name = p.core_name || String(p.core);
        var spotBuy = p.pending && !p.is_short && hooks && hooks.isSpot && hooks.isSpot(p.core);
        var side = spotBuy ? "BUY" : sideLabel(p.is_short ? "sell" : "buy");
        // The host computes directional entry distance for pending orders too.
        var value = p.pnl_pct;
        var summary = side + (finiteNumber(value) ? " · " + signedPct(value) : "");
        var detail = [name, summary];
        if (finiteNumber(value)) detail.push(tr(p.pending ? "mini_coin_to_price" : "mini_coin_pnl"));
        if (finiteNumber(p.entry)) detail.push(tr(p.pending ? "mini_coin_price" : "mini_chart_entry") + " " + p.entry.toFixed(dp));
        if (!p.pending && finiteNumber(p.take)) detail.push(tr("mini_chart_take") + " " + p.take.toFixed(dp));
        if (!p.pending && finiteNumber(p.stop)) detail.push(tr("mini_chart_stop") + " " + p.stop.toFixed(dp));
        if (p.strategy) detail.push(p.strategy);
        if (finiteNumber(p.volume_usd)) detail.push(p.volume_usd.toFixed(p.volume_usd >= 100 ? 0 : 2) + "$");
        row.appendChild(el("span", "coin-core-name", name));
        row.appendChild(el("span", "coin-core-pnl num " + (p.pending ? "wait" : signClass(value)), summary));
        row.appendChild(el("span", "drawer-detail", detail.join(" · ")));
        row.title = detail.join(" · ");
        /** Pick this core's levels, or clear them on a second activation. */
        function toggle() {
            if (!viewChart) return;
            var key = String(p.core);
            viewChart.highlight = viewChart.highlight === key ? null : key;
            viewChart.levels = pickedLevels();
            paintHighlight();
            if (live.data) paintLegend(live.data, live.data.state === "no_tape");
            viewChart.fitY();
            viewChart.draw();
        }
        return row;
    }
    function paintHighlight() {
        var on = viewChart ? viewChart.highlight : null;
        var rows = cards.querySelectorAll(".coin-core-row");
        var i;
        for (i = 0; i < rows.length; i++) {
            var hl = on != null && rows[i].getAttribute("data-core") === on;
            rows[i].classList.toggle("hl", hl);
            rows[i].setAttribute("aria-pressed", hl ? "true" : "false");
        }
    }
    /** Patch summaries in place so keyboard focus survives a poll. */
    function paintCards(d) {
        var list = Array.isArray(d.positions) ? d.positions : [];
        var dp = priceDecimals(d.price_decimals);
        var seen = {};
        var i;
        for (i = 0; i < list.length; i++) seen[String(list[i].core)] = true;
        var n = Object.keys(seen).length;
        hereCount.textContent = n ? trf("mini_coin_cores_n", { n: n }) : "";
        var box = cards.firstChild;
        if (!list.length || !box || box.querySelector(".coin-empty")) {
            clear(cards);
            box = cards.appendChild(el("div", "coin-core-card"));
        }
        if (!list.length) {
            var empty = el("div", "coin-empty");
            empty.appendChild(el("b", "", tr("mini_coin_empty")));
            empty.appendChild(document.createTextNode(trf("mini_coin_empty_note", { coin: ref.coin })));
            box.appendChild(empty);
        } else {
            // Rows are patched in place by core so a poll keeps keyboard focus and a tap.
            var old = {};
            var rows = box.querySelectorAll(".coin-core-row");
            var nth = {};
            for (i = 0; i < rows.length; i++) old[rows[i].getAttribute("data-key")] = rows[i];
            for (i = 0; i < list.length; i++) {
                var core = String(list[i].core);
                nth[core] = (nth[core] || 0) + 1;
                var key = core + ":" + nth[core];
                var fresh = card(list[i], dp);
                var row = old[key];
                if (row) {
                    delete old[key];
                    row.title = fresh.title;
                    clear(row);
                    while (fresh.firstChild) row.appendChild(fresh.firstChild);
                } else {
                    row = fresh;
                    row.setAttribute("data-key", key);
                }
                if (box.children[i] !== row) box.insertBefore(row, box.children[i] || null);
            }
            Object.keys(old).forEach(function (stale) { box.removeChild(old[stale]); });
        }
        // The highlight follows the list. A highlighted core that left it lets go of its lines
        // (a highlight on a core with no card would fade every other core's deal marks); the
        // tab's own core taking an order here — one placed from this chart above all — has its
        // lines drawn at once, whatever was picked or tapped off before.
        var own = String(ref.core);
        var arrived = seen[own] === true && !live.ownHeld;
        live.ownHeld = seen[own] === true;
        if (viewChart) {
            var on = arrived ? own : viewChart.highlight != null && seen[viewChart.highlight] ? viewChart.highlight : null;
            if (viewChart.highlight !== on) {
                viewChart.highlight = on;
                viewChart.levels = pickedLevels();
                viewChart.fitY();
                viewChart.draw();
            }
        }
        paintHighlight();
    }
    /** Advance the poll cursor independently of pushes and preserve the historical prefix. */
    function received(d) {
        live.okAt = Date.now();
        live.transient = 0;
        chartRead("ticks", 200);
        mergeSnapshot(live, d, live.okAt);
        live.data = d;
        if (Object.prototype.hasOwnProperty.call(d, "book")) live.sessionKnown = true;
        // Cursor replies omit the opening; the window's first reply keeps it.
        if (finiteNumber(d.open_price)) live.open = d.open_price;
        if (d.market_display) where.textContent = d.market_display + " · " + tr("mini_coin_market_all");
        if (live.mode === "ticks") {
            mergeRing(live, d.ticks, d.truncated, now());
            live.pollLast = pollCursor(d, live.pollLast);
            // The socket may open now: the tape holds this mode's window, which streamed
            // prints arriving first would have cut short (mergeRing keeps only what is newer).
            live.seeded = true;
        }
        else {
            var incoming = candleList(d.candles);
            // After a long detour the windows may no longer touch. Page backwards from
            // the new window instead of stranding the gap behind an old cache floor.
            if (live.candles.length && incoming.length && incoming[0][0] > live.candles[live.candles.length - 1][0] + mode().tf) {
                live.gen += 1;
                live.historyBusy = false;
                live.page = candlePager();
                live.candles = [];
            }
            live.candles = mergeCandles(live.candles, incoming);
            if (finiteNumber(d.last_tick_ms)) live.pollLast = d.last_tick_ms;
        }
        mergeMarks(d);
        var watching = d.state === "no_tape";
        tag.hidden = false;
        drawChart(d);
        paintHero(d);
        paintCards(d);
        paintLegend(d, watching);
        paintSession(d);
        if (hooks && hooks.onData) hooks.onData(d);
        paintState(d);
        // A host that serves the live channel says so in every reply; an older one never does.
        if (d.stream === true && !live.stream) live.stream = liveStream(ref, streamSince, streamWanted, { up: streamUp, down: streamDown, frame: streamFrame });
        if (live.stream) live.stream.sync();
        // The minute history rides the poll, which keeps running (slower) while the socket is up.
        if (live.mode === "ticks") wantHistory();
        else readPage();
        next(live.stream && live.stream.up() ? STREAM_POLL_MS : CHART_SLOW_POLL_MS);
    }

    // The live tag, the "not watched yet" note and the provenance line for the tape's state.
    function paintState(d) {
        var watching = d.state === "no_tape";
        note.hidden = !watching;
        if (watching) {
            clear(note);
            note.appendChild(el("b", "", trf("mini_coin_watch_title", { coin: ref.coin })));
            note.appendChild(el("span", "live-dot"));
            note.appendChild(el("span", "coin-watch-more", tr("mini_coin_watch_note")));
            setLiveTag(tag, tr("mini_coin_connecting"), false);
            tag.classList.add("connecting");
            source.textContent = tr("mini_coin_watch_scale");
        } else if (d.state === "live") {
            setLiveTag(tag, tr("mini_chart_live"), false);
            var levelCores = {};
            var k;
            for (k = 0; k < live.levels.length; k++) levelCores[live.levels[k].core] = true;
            source.textContent = trf("mini_coin_live_note", { n: Object.keys(levelCores).length });
        } else {
            var lag = finiteNumber(d.last_tick_ms) && finiteNumber(d.now_ms) ? (d.now_ms - d.last_tick_ms) / 1000 : null;
            setLiveTag(tag, staleSeconds(lag), true);
            source.textContent = finiteNumber(d.last_tick_ms)
                ? trf("mini_chart_stale_note", { time: clockAt(d.last_tick_ms) })
                : tr("mini_chart_offline");
        }
    }

    // ---- The live push channel: prints as the host gets them, between the polls ----

    /** The socket stays open only for a seeded tape, on the Chart tab of a visible page. */
    function streamWanted() {
        return token === viewToken && !live.stopped && live.mode === "ticks" && live.seeded && pageVisible() && current === "chart";
    }
    /** Resume from the newest print held, else from the last reply's host clock. */
    function streamSince() {
        if (live.last != null) return live.last;
        return live.data && finiteNumber(live.data.now_ms) ? live.data.now_ms : null;
    }
    function streamUp() {
        root.setAttribute("data-stream", "live");
        // The poll now only refreshes the slower fields: stretch the wait already set.
        if (live.timer) next(STREAM_POLL_MS);
        glide();
    }
    function streamDown() {
        root.setAttribute("data-stream", "poll");
        if (live.glide) clearTimeout(live.glide);
        live.glide = null;
        // The poll carries the prints again, from now.
        if (!live.inflight) next(0);
    }
    /** One prints frame: merge it like a poll's delta and redraw on the next frame. */
    function streamFrame(f) {
        var d = live.data;
        if (!streamWanted() || !d) return;
        var late = finiteNumber(d.now_ms) && (!finiteNumber(f.now_ms) || f.now_ms < d.now_ms);
        if (finiteNumber(f.now_ms) && (!finiteNumber(d.now_ms) || f.now_ms > d.now_ms)) {
            live.offset = Math.max(live.offset, f.now_ms - Date.now());
            d.now_ms = f.now_ms;
        }
        mergeRing(live, f.ticks, f.truncated === true, now());
        // The host's price is its last print (`latest_price`); the newest streamed one is it,
        // so the axis tag keeps up with the tape instead of waiting for the next poll.
        if (Array.isArray(f.ticks) && f.ticks.length && live.ring.length) d.mark_price = live.ring[live.ring.length - 1][1];
        var advanced = finiteNumber(f.last_tick_ms) && (!finiteNumber(d.last_tick_ms) || f.last_tick_ms > d.last_tick_ms);
        if (advanced) d.last_tick_ms = f.last_tick_ms;
        if (f.book && typeof f.book === "object" && (!d.book || f.book.at_ms >= d.book.at_ms)) d.book = f.book;
        live.okAt = Date.now();
        root.setAttribute("data-last", live.last == null ? "" : String(live.last));
        var state = !late && f.last_tick_ms === d.last_tick_ms ? f.state : retainedState(d.now_ms, d.last_tick_ms, f.state);
        if ((!late || advanced) && typeof state === "string" && state !== d.state) {
            d.state = state;
            paintState(d);
        }
        if (live.drawQueued) return;
        live.drawQueued = true;
        var gen = live.gen;
        var paint = function () {
            if (token !== viewToken || gen !== live.gen || live.stopped) return;
            live.drawQueued = false;
            if (!live.data || !pageVisible() || current !== "chart") return;
            drawChart(live.data);
            paintHero(live.data);
        };
        if (typeof requestAnimationFrame === "function") requestAnimationFrame(paint);
        else setTimeout(paint, 16);
    }
    /**
     * The poll's own tape cursor: the newest print its replies carried, kept through an empty
     * reply; `null` until one carried a print, so the next read asks for the whole window.
     */
    function pollCursor(d, held) {
        var list = Array.isArray(d.ticks) ? d.ticks : [];
        var newest = list.length && Array.isArray(list[list.length - 1]) && finiteNumber(list[list.length - 1][0]) ? list[list.length - 1][0] : null;
        if (d.truncated === true) return newest;
        if (newest != null) return held != null ? Math.max(held, newest) : newest;
        return held;
    }
    /**
     * While the socket is up a following tape moves its live edge a pixel at a time, so a quiet
     * market glides instead of stepping on each poll.
     */
    function glide() {
        if (live.glide) clearTimeout(live.glide);
        live.glide = null;
        if (token !== viewToken || !live.stream || !live.stream.up() || !streamWanted()) return;
        var span = 0;
        if (viewChart) {
            span = viewChart.view.to - viewChart.view.from;
            if (viewChart.follow && !live.drawQueued) {
                var previous = viewChart.view.to;
                viewChart.anchor(span);
                if (viewChart.view.to !== previous) viewChart.draw();
            }
        }
        var px = viewChart && viewChart.canvas && viewChart.canvas.clientWidth > 0 ? viewChart.canvas.clientWidth : 300;
        live.glide = setTimeout(glide, Math.min(1000, Math.max(STREAM_GLIDE_MIN_MS, span / px)));
    }

    /**
     * Ask for the market's minute history when it is due: once the tick chart has its first
     * answer, then every HISTORY_REFRESH_MS — sooner while the host still fetches minutes from
     * the venue (`pending`). Driven by the tape's answers, so a hidden page or another tab asks
     * nothing. A failed read leaves the chart the tape alone until the retry.
     * On a busy pair the held prints can span less than a minute: once the tape's first print
     * has moved past the last history candle's end, a gap would stand until the next refresh,
     * so the history is asked again at once — once per scheduled read, never inside a failed read's
     * backoff or a pending answer's wait.
     */
    function wantHistory() {
        if (live.historyBusy) return;
        var due = Date.now() >= live.historyDue;
        if (!due && !historyOutrun()) return;
        if (!due) live.historyChased = true;
        live.historyBusy = true;
        var gen = live.gen;
        api("/api/coin/history", { core: ref.core, market: ref.market }).then(function (res) {
            if (token !== viewToken || gen !== live.gen) return;
            live.historyBusy = false;
            if (res.cancelled) return;
            if (!res.ok || !res.data) {
                // Any failure waits out the retry, a 404 included: the page and its routes ship
                // in one binary, so a 404 here means the chat lost this core for now, not a host
                // without the route, and the history comes back once the core is visible again.
                live.historyDue = Date.now() + HISTORY_RETRY_MS;
                // No early ask inside a failed read's backoff.
                live.historyOkAt = 0;
                return;
            }
            live.history = candleList(res.data.candles);
            live.historyOkAt = Date.now();
            // A still-lagging feed can cross a minute boundary during the early read.
            // Only a scheduled refresh earns another chase, even if the answer advanced.
            if (due) live.historyChased = false;
            if (finiteNumber(res.data.tf_ms) && res.data.tf_ms > 0) live.historyTf = res.data.tf_ms;
            live.historyDue = Date.now() + (res.data.pending === true ? HISTORY_PENDING_MS : HISTORY_REFRESH_MS);
            if (viewChart && live.data && live.mode === "ticks") drawChart(live.data);
        });
    }

    /** Issue only a due page for the current model, dropping replies after a reset. */
    function readPage(moved) {
        if (!pageVisible() || current !== "chart") return;
        var m = mode();
        var before = wantPage(live, viewChart, m.tf, now(), moved);
        if (!(before > 0)) return;
        var gen = live.gen;
        live.historyBusy = true;
        api("/api/coin/history", { core: ref.core, market: ref.market, tf: live.mode, before_ms: before }).then(function (res) {
            if (token !== viewToken || gen !== live.gen) return;
            live.historyBusy = false;
            if (res.cancelled) return;
            if (receivePage(live, m, before, res) && viewChart && live.data) drawChart(live.data);
        });
    }

    /** Where the held minute history ends (host ms), or -Infinity with none held. */
    function historyEnd() {
        var last = live.history.length ? live.history[live.history.length - 1] : null;
        return last && finiteNumber(last[0]) ? last[0] + live.historyTf : -Infinity;
    }
    /**
     * Whether the tape's first print has moved past the end of the held history, after a
     * successful answer that has had its pending wait and that this gap was not already chased
     * for.
     */
    function historyOutrun() {
        if (live.historyChased || !live.history.length || !live.ring.length || !live.historyOkAt) return false;
        if (Date.now() < live.historyOkAt + HISTORY_PENDING_MS) return false;
        return live.ring[0][0] > historyEnd();
    }

    /**
     * Gather the mark line and the liquidations. A ticks reply after the first carries only
     * what came after `since_ms`: new points join the held ones (by time, once each) and
     * those older than the tape's longest window go. A candle reply is the whole window,
     * as is the first ticks reply and a truncated one. `null` is an empty window: in a
     * whole reply nothing is held, in a delta nothing new came and the held points stay.
     */
    function mergeMarks(d) {
        var whole = live.mode !== "ticks" || d.truncated === true || !live.merged;
        live.merged = live.mode === "ticks";
        if (d.mark == null) {
            if (whole) live.marks = [];
        } else {
            var marks = markLineOf(d.mark);
            if (whole) live.marks = marks;
            else {
                var lastT = live.marks.length ? live.marks[live.marks.length - 1].t : -Infinity;
                marks.forEach(function (m) { if (m.t > lastT) { live.marks.push(m); lastT = m.t; } });
            }
        }
        if (d.liquidations == null) {
            if (whole) live.liqs = [];
        } else {
            var liqs = liquidationsOf(d.liquidations);
            if (whole) live.liqs = liqs;
            else {
                var seen = {};
                live.liqs.forEach(function (l) { seen[l.t + "|" + l.price + "|" + l.side] = true; });
                liqs.forEach(function (l) {
                    var key = l.t + "|" + l.price + "|" + l.side;
                    if (!seen[key]) { seen[key] = true; live.liqs.push(l); }
                });
            }
        }
        if (live.mode === "ticks") {
            var from = now() - LIVE_MAX_SPAN_MS;
            live.marks = live.marks.filter(function (m) { return m.t >= from; });
            live.liqs = live.liqs.filter(function (l) { return l.t >= from; });
        }
    }

    // «Сес: ±X$» from the host's own figure; nothing while it sends none.
    function paintSession(d) {
        var ms = hooks && hooks.ping ? hooks.ping() : null;
        ping.hidden = !finiteNumber(ms);
        if (finiteNumber(ms)) ping.textContent = trf("mini_coin_ping", { ms: Math.round(ms) });
        var usd = d && finiteNumber(d.session_usd) ? d.session_usd : null;
        session.hidden = usd == null;
        if (usd == null) {
            session.textContent = "";
            return;
        }
        session.className = "trade-session num " + signClass(usd);
        session.textContent = trf("mini_coin_session", { usd: signedDollars(usd) });
    }
    /** Draw again after a Settings → Chart change: the layers, the grid, the background. */
    live.restyle = function () {
        root.className = "coin-view";
        if (hooks && hooks.background) root.classList.add("chart-bg-" + hooks.background());
        // A new tape window applies at once to a chart on the live edge.
        if (viewChart && viewChart.follow && live.mode === "ticks") viewChart.anchor(mode().span);
        if (live.data && viewChart) drawChart(live.data);
    };

    setLiveTag(tag, tr("mini_coin_connecting"), false);
    tag.hidden = true;
    price.appendChild(el("span", "coin-price-skel chart-skeleton"));
    chartSkeleton(area);
    source.textContent = trf("mini_coin_loading", { coin: ref.coin });
    poll();
    return { root: root, area: area, live: live, follow: function () { follow.click(); } };
}

/** Pause on another tab, discarding the model only when Telegram hides the whole page. */
export function syncCoinView() {
    var live = viewLive;
    if (!live || live.stopped) return;
    if (!pageVisible()) {
        live.suspend();
        return;
    }
    if (live.stream) live.stream.sync();
    if (current !== "chart") {
        if (live.timer) clearTimeout(live.timer);
        live.timer = null;
        return;
    }
    if (!live.timer && !live.inflight) live.poll();
}

/** Stop the Chart tab's market view: its poll, its chart and any reply still on the way. */
export function unmountCoinView() {
    viewToken += 1;
    if (viewLive) {
        cancelChartReads(true);
        viewLive.stopped = true;
        if (viewLive.bookTimer) clearTimeout(viewLive.bookTimer);
        if (viewLive.timer) clearTimeout(viewLive.timer);
        viewLive.timer = null;
        if (viewLive.stream) viewLive.stream.stop();
        if (viewLive.glide) clearTimeout(viewLive.glide);
        viewLive.glide = null;
        viewLive = null;
    }
    if (viewChart) {
        viewChart.destroy();
        viewChart = null;
    }
}
