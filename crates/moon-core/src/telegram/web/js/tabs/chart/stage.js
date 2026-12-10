// The trade stage over the chart: side buttons, holds, notes, the position, the core chip and the
// label clearances.
//
// Owns: the armed side, the stage's nodes and the bottom buttons' measured rects.
// Exports: tradeArm, tradeButtons, chartDangerRects and chartLiveButton (read-only), mountTradeStage, paintTradeBusy, paintSideButtons, disarmTrade, releaseArm, onTradeTap,
//   onLineMove, previewLabel, paintChartNotes, paintPosition, paintChartCore, measureChartDanger,
//   unwatchChartDanger.
// Must not: send a write itself: trade/order.js does.

import { priceTextOk, viewChart, viewLive } from "../../chart/coin-view.js";
import { clear, el } from "../../core/dom.js";
import { finiteNumber, shortNumber, signClass, signedDollars, signedPct } from "../../core/format.js";
import { haptic, hapticImpact, hapticSelection } from "../../core/haptics.js";
import { tr, trf } from "../../core/i18n.js";
import { tradePanelBox } from "../../trade/bar.js";
import { chartMarket, chartUnavailable, chartViewOnly } from "../../trade/market.js";
import { marketChecking, priceText, sendChartWrite, sendPanic, tradeBusy, tradeReady } from "../../trade/order.js";
import { activeTab, chartLayers, chartSizeSel, chartSizes, chartStop, chartView } from "../../trade/prefs.js";
import { orderTake } from "../../trade/presets.js";
import { button } from "../../ui/button.js";
import { setToastBox, tradeSay } from "../../ui/toast.js";

// Cancel Buy and Panic Sell fire only after this hold.
const DANGER_HOLD_MS = 600;

// A side button held (or, with a mouse or a keyboard, toggled): "long", "short", "buy",
// "take" or null.
export let tradeArm = null;

let tradeArmSticky = false;

let tradeStage = null;

export let tradeButtons = {};

// The core the chart trades on: its name and balance, in the price row.
let chartCoreBox = null;

// Cancel Buy, Panic Sell and LIVE as they stand over the plot, {x, y, w, h} in the plot's CSS
// px; measured when they or the stage change size, read by the chart's labels each frame.
export let chartDangerRects = [];

let chartDangerWatch = null;

/**
 * What the picked price does: `side` (long, short, buy or take, read when the finger came
 * down) at `price`, or at `exact`, a book level's own price text, when the finger was on it.
 */
export function onTradeTap(price, side, exact) {
    var t = activeTab();
    if (tradeArmSticky) {
        tradeArm = null;
        tradeArmSticky = false;
        paintArm();
    }
    var text = typeof exact === "string" && priceTextOk(exact) ? exact : priceText(price);
    if (!t || !side || !(Number(text) > 0) || !tradeReady()) return;
    if (side === "take") {
        sendChartWrite("/api/chart/take", { core: t.c, market: t.m, price: text });
        return;
    }
    if (chartSizeSel < 0) {
        haptic("error");
        tradeSay(tr("mini_trade_size_hint"), "warn");
        return;
    }
    sendChartWrite("/api/chart/order", {
        core: t.c,
        market: t.m,
        side: side,
        price: text,
        usd: chartSizes[chartSizeSel],
        take_pct: orderTake(),
        stop_pct: chartStop.on ? chartStop.pct : null
    });
}

/** A dragged own line released at `price`: one move of that order's buy, take or stop. */
export function onLineMove(level, price) {
    var core = Number(level.core);
    var text = priceText(price);
    if (!level.uid || !Number.isSafeInteger(core) || !(Number(text) > 0)) return;
    if (!tradeReady()) {
        // The drag started while a move could be sent; something got in its way meanwhile.
        haptic("error");
        tradeSay(tr("mini_trade_not_sent"), "neg");
        return;
    }
    var t = activeTab();
    if (!t) return;
    // `market` keys the lock to that core's own market; it is not sent.
    sendChartWrite("/api/chart/move", { core: core, uid: level.uid, line: level.kind, price: text, market: t.m });
}

/** Stop measuring the bottom buttons: the market view went. */
export function unwatchChartDanger() {
    if (chartDangerWatch) chartDangerWatch.disconnect();
    chartDangerWatch = null;
    chartDangerRects = [];
}

/** Measure Cancel Buy, Panic Sell and LIVE over the plot, and redraw the labels clear of them. */
export function measureChartDanger() {
    var rects = [];
    if (tradeStage && tradeStage.isConnected) {
        var stage = tradeStage.getBoundingClientRect();
        Array.prototype.forEach.call(tradeStage.querySelectorAll(".trade-danger > *"), function (b) {
            if (b.hidden) return;
            var r = b.getBoundingClientRect();
            if (r.width && r.height) rects.push({ x: r.left - stage.left, y: r.top - stage.top, w: r.width, h: r.height });
        });
    }
    var was = JSON.stringify(chartDangerRects);
    chartDangerRects = rects;
    if (viewChart && JSON.stringify(rects) !== was) viewChart.draw();
}

/**
 * The chart's core in the price row: its name, and its free / total balance as the Cores tab
 * shows it (the host's `chart_core`, read with the chart's own poll). A stale figure is shown
 * muted; none yet is a dash.
 */
export function paintChartCore() {
    var box = chartCoreBox;
    if (!box) return;
    var d = viewLive && viewLive.data;
    var core = d && d.chart_core && typeof d.chart_core === "object" ? d.chart_core : null;
    var m = chartMarket && typeof chartMarket === "object" ? chartMarket : null;
    // Never the bare id: until a read names the core the chip stays hidden.
    var name = core && core.name ? core.name : m && m.core ? m.core : "";
    var bal = core && core.balance && typeof core.balance === "object" ? core.balance : null;
    var free = bal && bal.free_text ? bal.free_text : "";
    var total = bal && bal.total_text ? bal.total_text : "";
    var stale = !!bal && bal.state === "stale";
    var key = name + "|" + free + "|" + total + "|" + stale;
    if (box.getAttribute("data-key") === key) return;
    box.setAttribute("data-key", key);
    clear(box);
    box.hidden = !name;
    box.classList.toggle("stale", stale);
    box.appendChild(el("span", "chart-core-name", name));
    var money = box.appendChild(el("span", "chart-core-balance num", free || "—"));
    if (total) money.appendChild(el("span", "chart-core-total", " / " + total));
    box.title = trf("mini_chart_core_balance", { core: name, free: free || "—", total: total || "—" });
}

/**
 * The label beside the price being picked: the price, then "at market" when the order would
 * fill at once (a buy at or over the best ask, a short at or under the best bid; the last
 * price without a book), else how far above or below the market it stands.
 */
export function previewLabel(price, side) {
    var shown = priceText(price);
    var book = viewChart && viewChart.book && !viewChart.book.stale ? viewChart.book : null;
    var last = viewChart && finiteNumber(viewChart.mark) && viewChart.mark > 0 ? viewChart.mark : null;
    if (side !== "take") {
        var ask = book && book.asks.length ? book.asks[0].price : last;
        var bid = book && book.bids.length ? book.bids[0].price : last;
        var buying = side === "long" || side === "buy";
        if ((buying && ask != null && price >= ask) || (!buying && bid != null && price <= bid)) {
            return shown + " · " + tr("mini_trade_at_market");
        }
    }
    if (last == null) return shown;
    var pct = (price / last - 1) * 100;
    return shown + " · " + trf(pct >= 0 ? "mini_trade_above" : "mini_trade_below", { pct: Math.abs(pct).toFixed(2) });
}

/**
 * The notes over the chart, under its captions: a write being checked, an unavailable or
 * outdated host, the position, the minimum, and how to trade until a size is chosen.
 */
export function paintChartNotes() {
    var box = chartNotesList;
    if (!box) return;
    clear(box);
    if (chartViewOnly()) return;
    if (marketChecking()) {
        var checking = box.appendChild(el("p", "trade-note trade-checking", tr("mini_trade_checking")));
        checking.setAttribute("data-trade-checking", "");
        checking.setAttribute("role", "status");
    }
    if (chartUnavailable) box.appendChild(el("p", "trade-note trade-unavailable", tr("mini_trade_market_unavailable")));
    if (chartMarket === "missing") {
        box.appendChild(el("p", "trade-note trade-unavailable", tr("mini_trade_missing")));
        return;
    }
    var m = chartMarket && typeof chartMarket === "object" ? chartMarket : null;
    var notes = [];
    if (chartMarket === "error") notes.push(tr("mini_trade_market_error"));
    paintPosition();
    if (m && finiteNumber(m.min_order_usd)) notes.push(trf("mini_trade_min", { usd: shortNumber(m.min_order_usd) }));
    // Until a size is chosen the note says what is missing and how the gesture goes.
    if (chartSizeSel < 0) notes.push(tr("mini_trade_size_hint"), tr(chartView.cursor ? "mini_chart_mode_cursor_note" : "mini_trade_gesture_hint"));
    if (notes.length) {
        // One line; the whole text is its title.
        var line = box.appendChild(el("p", "trade-note", notes.join(" · ")));
        line.title = notes.join(" · ");
    }
}

/**
 * The filled position in the chart's caption: side, size and entry as the market read says,
 * and this core's PnL on it as the host computed it (the chart's own read), when it has one.
 */
export function paintPosition() {
    var box = chartPositionBox;
    if (!box) return;
    var m = chartMarket && typeof chartMarket === "object" ? chartMarket : null;
    var pos = m && m.position && m.position.qty && !chartViewOnly() ? m.position : null;
    var t = activeTab();
    var pnl = null;
    var held = viewLive && viewLive.data && Array.isArray(viewLive.data.positions) ? viewLive.data.positions : [];
    var i;
    for (i = 0; pos && t && i < held.length; i++) {
        if (String(held[i].core) === String(t.c) && !held[i].pending && finiteNumber(held[i].pnl_pct)) {
            pnl = held[i].pnl_pct;
            break;
        }
    }
    var text = pos ? trf("mini_trade_position", { side: pos.side === "short" ? "SHORT" : "LONG", qty: pos.qty, entry: pos.entry }) : "";
    // «Сес:» rides this line too: on a phone the price caption has no room for it.
    var session = viewLive && viewLive.data && finiteNumber(viewLive.data.session_usd) && !chartViewOnly() ? viewLive.data.session_usd : null;
    var key = text + "|" + (pnl == null ? "" : pnl.toFixed(2)) + "|" + (session == null ? "" : session);
    if (box.getAttribute("data-key") === key) return;
    box.setAttribute("data-key", key);
    clear(box);
    box.hidden = !pos && session == null;
    if (box.hidden) return;
    box.classList.toggle("short", !!pos && pos.side === "short");
    if (pos) box.appendChild(el("span", "", text));
    if (pnl != null) box.appendChild(el("span", "num " + signClass(pnl), " · " + signedPct(pnl)));
    if (session != null) box.appendChild(el("span", "num trade-session " + signClass(session), (pos ? " · " : "") + trf("mini_coin_session", { usd: signedDollars(session) })));
}

let chartNotesBox = null;

let chartNotesList = null;

let chartPositionBox = null;

export let chartLiveButton = null;

/** Disable the trading controls while a write is in flight or the market is unknown. */
export function paintTradeBusy() {
    var off = !tradeReady();
    // Panic Sell only arms the market's panic, so a write still being checked never blocks
    // it: it cannot place a second order.
    var panicOff = tradeBusy || chartViewOnly() || !(chartMarket && typeof chartMarket === "object");
    Object.keys(tradeButtons).forEach(function (k) {
        if (tradeButtons[k]) tradeButtons[k].disabled = k === "panic" ? panicOff : off;
    });
    if (off && tradeArm && !tradeBusy) {
        tradeArm = null;
        tradeArmSticky = false;
        paintArm();
    }
    if (tradePanelBox) tradePanelBox.classList.toggle("busy", tradeBusy);
}

/** Forget the armed side button without painting: a new market view mounts its own buttons. */
export function releaseArm() {
    tradeArm = null;
    tradeArmSticky = false;
}

/** Let go of any armed side button. */
export function disarmTrade() {
    if (!tradeArm && !tradeArmSticky) return;
    tradeArm = null;
    tradeArmSticky = false;
    paintArm();
}

/** Light the armed side button and tell assistive tech which one is armed. */
function paintArm() {
    Object.keys(tradeButtons).forEach(function (k) {
        if (!tradeButtons[k]) return;
        tradeButtons[k].classList.toggle("armed", tradeArm === k);
        if (k === "short" || k === "long" || k === "buy" || k === "take") tradeButtons[k].setAttribute("aria-pressed", tradeArm === k ? "true" : "false");
    });
    if (tradeStage) tradeStage.classList.toggle("arming", !!tradeArm);
}

/**
 * Show Short and Long on futures (Short only where the market allows it), Buy on spot, and
 * Split and Join only while the market holds a position: before that there is nothing to
 * join or split. A hidden button keeps its place, so the others never move.
 */
export function paintSideButtons() {
    if (!tradeButtons.long) return;
    var m = chartMarket && typeof chartMarket === "object" ? chartMarket : null;
    var fut = !!(m && m.futures);
    var watch = chartViewOnly();
    var held = !!(m && m.position && m.position.qty);
    tradeButtons.long.hidden = watch || !fut;
    tradeButtons.short.hidden = watch || !(fut && m.short_allowed !== false);
    tradeButtons.buy.hidden = watch || fut;
    tradeButtons.take.hidden = watch;
    tradeButtons.join.hidden = watch || !held || !chartLayers.joinSplit;
    tradeButtons.split.hidden = watch || !held || !chartLayers.joinSplit;
    tradeButtons.cancel.hidden = watch;
    tradeButtons.panic.hidden = watch;
    paintArm();
}

/** Join or Split: a plain tap, in the side buttons' shape. */
function tapButton(kind, label) {
    var b = button("trade-btn side-btn tap-btn", label, function () {
        var t = activeTab();
        if (t) sendChartWrite("/api/chart/" + kind, { core: t.c, market: t.m });
    });
    b.setAttribute("data-trade", kind);
    return b;
}

/**
 * A side button: a finger held on it arms it until lifted (a second finger then taps the
 * chart); a mouse click or a keyboard press arms it for the next click on the chart.
 */
function sideButton(kind, label) {
    var b = button("trade-btn side-btn", label, function (e) {
        // Keyboard activation (no pointer): toggle, like a mouse click.
        if (e.detail !== 0) return;
        tradeArm = tradeArm === kind ? null : kind;
        tradeArmSticky = !!tradeArm;
        paintArm();
    });
    b.setAttribute("data-trade", kind);
    b.addEventListener("contextmenu", function (e) { e.preventDefault(); });
    b.addEventListener("pointerdown", function (e) {
        if (b.disabled) return;
        if (e.pointerType === "mouse") {
            tradeArm = tradeArm === kind ? null : kind;
            tradeArmSticky = !!tradeArm;
        } else {
            tradeArm = kind;
            tradeArmSticky = false;
            try { b.setPointerCapture(e.pointerId); } catch (err) { /* a synthetic pointer has no capture */ }
        }
        hapticSelection();
        paintArm();
    });
    function release(e) {
        if (e.pointerType === "mouse" || tradeArmSticky) return;
        if (tradeArm === kind) {
            tradeArm = null;
            paintArm();
        }
    }
    b.addEventListener("pointerup", release);
    b.addEventListener("pointercancel", release);
    return b;
}

/**
 * A dangerous button: it fires only after DANGER_HOLD_MS held, a ring filling meanwhile;
 * lifting earlier does nothing. Holding Enter or Space works the same way.
 */
function holdButton(kind, label, cls, fire) {
    var b = button("trade-btn plot-btn hold-btn " + cls, label, function () {});
    b.setAttribute("data-trade", kind);
    b.setAttribute("aria-label", label + " · " + tr("mini_trade_hold_note"));
    var started = 0;
    var frame = null;
    function step() {
        frame = null;
        if (!started) return;
        var share = Math.min(1, (Date.now() - started) / DANGER_HOLD_MS);
        b.style.setProperty("--hold", share.toFixed(3));
        if (share < 1) {
            frame = requestAnimationFrame(step);
            return;
        }
        started = 0;
        b.style.setProperty("--hold", "0");
        hapticImpact("heavy");
        fire();
    }
    function begin() {
        if (b.disabled || started) return;
        started = Date.now();
        hapticSelection();
        frame = requestAnimationFrame(step);
    }
    function end() {
        started = 0;
        if (frame) cancelAnimationFrame(frame);
        frame = null;
        b.style.setProperty("--hold", "0");
    }
    b.addEventListener("contextmenu", function (e) { e.preventDefault(); });
    b.addEventListener("pointerdown", function (e) {
        try { b.setPointerCapture(e.pointerId); } catch (err) { /* a synthetic pointer has no capture */ }
        begin();
    });
    b.addEventListener("pointerup", end);
    b.addEventListener("pointercancel", end);
    b.addEventListener("keydown", function (e) {
        if ((e.key === "Enter" || e.key === " ") && !e.repeat) {
            e.preventDefault();
            begin();
        }
    });
    b.addEventListener("keyup", function (e) {
        if (e.key === "Enter" || e.key === " ") end();
    });
    b.addEventListener("blur", end);
    return b;
}

/**
 * Put the trade buttons, the notes and the cores panel over the chart of a freshly mounted
 * view. Short, Split, Take, Join and Long go down the plot's left edge in five equal slots;
 * LIVE, Cancel Buy and Panic Sell sit at the bottom right above the volume band.
 */
export function mountTradeStage(view) {
    var area = view.area;
    tradeStage = el("div", "trade-stage");
    tradeStage.setAttribute("data-no-gestures", "");
    area.parentNode.insertBefore(tradeStage, area);
    tradeStage.appendChild(area);
    tradeButtons = {
        short: sideButton("short", "Short"),
        split: tapButton("split", "Split"),
        take: sideButton("take", tr("mini_trade_take_btn")),
        join: tapButton("join", "Join"),
        long: sideButton("long", "Long"),
        buy: sideButton("buy", "Buy"),
        cancel: holdButton("cancel", "Cancel Buy", "danger-cancel", function () {
            var t = activeTab();
            if (t) sendChartWrite("/api/chart/cancel_buys", { core: t.c, market: t.m });
        }),
        panic: holdButton("panic", "Panic Sell", "danger-panic", sendPanic)
    };
    var side = el("div", "trade-side");
    [["short"], ["split"], ["take"], ["join"], ["long", "buy"]].forEach(function (kinds) {
        var slot = side.appendChild(el("div", "side-slot"));
        kinds.forEach(function (k) { slot.appendChild(tradeButtons[k]); });
    });
    var right = el("div", "trade-danger");
    chartLiveButton = button("plot-btn plot-live", "▶ LIVE", function () {
        hapticSelection();
        view.follow();
    });
    chartLiveButton.hidden = true;
    // Cancel Buy and Panic Sell hold the bottom line; on a narrow phone LIVE wraps above them.
    right.appendChild(tradeButtons.cancel);
    right.appendChild(tradeButtons.panic);
    right.appendChild(chartLiveButton);
    // The core it trades on, in the price row after the price.
    chartCoreBox = el("span", "chart-core");
    chartCoreBox.hidden = true;
    var hero = view.root.querySelector(".coin-hero");
    if (hero) hero.appendChild(chartCoreBox);
    chartNotesBox = el("div", "chart-notes");
    // The position first, then the view's own one-line "watching" note, then the trade notes.
    chartPositionBox = chartNotesBox.appendChild(el("div", "trade-position"));
    chartPositionBox.hidden = true;
    var watching = view.root.querySelector(".coin-watch-note");
    if (watching) chartNotesBox.appendChild(watching);
    chartNotesList = chartNotesBox.appendChild(el("div", "chart-notes-list"));
    // Above the plot, never over it: the lines, their labels and the axis stay readable.
    tradeStage.parentNode.insertBefore(chartNotesBox, tradeStage);
    // A trade's outcome: over the chart's top, where the finger just was.
    var toast = tradeStage.appendChild(el("div", "trade-toast"));
    setToastBox(toast);
    toast.setAttribute("role", "status");
    toast.setAttribute("aria-live", "polite");
    toast.hidden = true;
    tradeStage.appendChild(side);
    tradeStage.appendChild(right);
    // The labels keep clear of the bottom buttons: measured when the buttons or the stage
    // change size (a button shown or hidden, LIVE wrapping, a resize), not every frame.
    chartDangerRects = [];
    if (chartDangerWatch) chartDangerWatch.disconnect();
    chartDangerWatch = null;
    if (typeof ResizeObserver === "function") {
        chartDangerWatch = new ResizeObserver(measureChartDanger);
        chartDangerWatch.observe(tradeStage);
        chartDangerWatch.observe(right);
    }
    paintChartNotes();
    paintSideButtons();
    paintTradeBusy();
}
