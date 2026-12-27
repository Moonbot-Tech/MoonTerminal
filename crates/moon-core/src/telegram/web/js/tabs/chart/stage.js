// The Chart tab's captions, trade actions and return to the live edge.
//
// Owns: the armed side and the stage's nodes.
// Exports: tradeArm and chartLiveButton (read-only), mountTradeStage, paintTradeBusy,
//   paintSideButtons, disarmTrade, releaseArm, onTradeTap, onLineMove, previewLabel,
//   paintChartNotes, paintPosition and paintChartCore.
// Must not: send a write itself: trade/order.js does.

import { priceTextOk, viewChart, viewLive } from "../../chart/coin-view.js";
import { clear, el } from "../../core/dom.js";
import { finiteNumber, shortNumber, signClass, signedPct } from "../../core/format.js";
import { haptic, hapticImpact, hapticSelection } from "../../core/haptics.js";
import { tr, trf } from "../../core/i18n.js";
import { chartMarket, chartUnavailable, chartViewOnly, displayCoreName } from "../../trade/market.js";
import { marketChecking, priceText, sendChartWrite, sendPanic, tradeBusy, tradeReady } from "../../trade/order.js";
import { syncInlineFeedback } from "../../ui/cmd-line.js";
import { activeTab, chartLayers, chartSizeSel, chartSizes, chartStop, chartView } from "../../trade/prefs.js";
import { orderTake } from "../../trade/presets.js";
import { button, chartIcon } from "../../ui/button.js";
import { setToastBox, setToastBusy, tradeSay } from "../../ui/toast.js";
import { closeChartDrawer } from "./drawer.js";

// Cancel Buy and Panic Sell fire only after this hold.
const DANGER_HOLD_MS = 600;

// A side button held (or, with a mouse or a keyboard, toggled): "long", "short", "buy",
// "take" or null.
export let tradeArm = null;

let tradeArmSticky = false;

let tradeStage = null;

let tradeButtons = {};

// A tab can be hidden or replaced before the held button receives pointerup.
let cancelHold = null;

// The core the chart trades on: its name and balance, in the price row.
let chartCoreBox = null;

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

/** Move the buy, take or stop with the decimal the drag tag actually displayed. */
export function onLineMove(level, text) {
    var core = Number(level.core);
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
    sendChartWrite("/api/chart/move", { core: core, uid: level.uid, phase: level.phase, line: level.kind, price: text, market: t.m }, level.coreName);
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
    var id = activeTab()?.c;
    var name = displayCoreName(core && core.name, id) || displayCoreName(m && m.core, id);
    var bal = core && core.balance && typeof core.balance === "object" ? core.balance : null;
    var free = bal && bal.free_text ? bal.free_text : "";
    var total = bal && bal.total_text ? bal.total_text : "";
    var stale = !!bal && bal.state === "stale";
    var key = chartViewOnly() + "|" + name + "|" + free + "|" + total + "|" + stale;
    if (box.getAttribute("data-key") === key) return;
    box.setAttribute("data-key", key);
    clear(box);
    box.hidden = !name;
    box.classList.toggle("stale", stale);
    box.appendChild(el("span", "chart-core-name", name));
    if (chartViewOnly()) {
        box.title = name;
        return;
    }
    var money = box.appendChild(el("span", "chart-core-balance num", free || "—"));
    if (total) money.appendChild(el("span", "chart-core-total", " / " + total));
    box.title = trf("mini_chart_core_balance", { core: name, free: free || "—", total: total || "—" });
}

/**
 * The label beside the price being picked: the price, then "at market" when the order would
 * fill at once (a buy at or over the best ask, a short at or under the best bid; the last
 * price without a book), else how far above or below the market it stands.
 */
export function previewLabel(price, side, exact) {
    var shown = exact || priceText(price);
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

/** Persistent trading status over the plot. A temporary receipt takes precedence. */
export function paintChartNotes() {
    var box = chartNotesList;
    if (!box) return;
    clear(box);
    paintPosition();
    if (chartViewOnly()) return;
    if (marketChecking()) {
        var checking = box.appendChild(el("p", "trade-note trade-checking", tr("mini_trade_checking")));
        checking.setAttribute("data-trade-checking", "");
        checking.setAttribute("role", "status");
    }
    if (chartUnavailable) box.appendChild(el("p", "trade-note trade-unavailable", tr("mini_trade_market_unavailable")));
    if (chartMarket === "missing") box.appendChild(el("p", "trade-note trade-unavailable", tr("mini_trade_missing")));
    if (chartMarket === "error") box.appendChild(el("p", "trade-note trade-unavailable", tr("mini_trade_market_error")));
    if (chartMarket === "rejected") box.appendChild(el("p", "trade-note neg", tr("mini_trade_market_error")));
    if (box.childElementCount || !chartMarket || chartSizeSel >= 0) return;
    var notes = [chartMinBox.textContent, tr("mini_trade_size_hint"), tr(chartView.cursor ? "mini_chart_mode_cursor_note" : "mini_trade_gesture_hint")];
    var line = box.appendChild(el("p", "trade-note", notes.filter(Boolean).join(" · ")));
    line.title = line.textContent;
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
    var min = m && finiteNumber(m.min_order_usd) ? trf("mini_trade_min", { usd: shortNumber(m.min_order_usd) }) : "";
    var key = text + "|" + (pnl == null ? "" : pnl.toFixed(2)) + "|" + min + "|" + chartSizeSel;
    if (box.getAttribute("data-key") === key) return;
    box.setAttribute("data-key", key);
    box.setAttribute("data-side", pos ? pos.side : "");
    chartMinBox.textContent = min;
    chartMinBox.hidden = !min || chartSizeSel < 0;
    clear(box);
    box.hidden = !pos;
    if (pos) box.appendChild(el("span", "", text));
    if (pnl != null) box.appendChild(el("span", "num " + signClass(pnl), " · " + signedPct(pnl)));
}

let chartNotesList = null;
// A transient toast can hide or uncover the chart notice independently of navigation.
const notesSize = typeof ResizeObserver === "function" ? new ResizeObserver(syncInlineFeedback) : null;
let chartPositionBox = null;
let chartMinBox = null;
let sending = null;

export let chartLiveButton = null;

/** Disable the trading controls while a write is in flight or the market is unknown. */
export function paintTradeBusy() {
    var off = !tradeReady();
    // Panic Sell only arms the market's panic, so a write still being checked never blocks
    // it: it cannot place a second order.
    var panicOff = tradeBusy || chartViewOnly() || !(chartMarket && typeof chartMarket === "object");
    Object.keys(tradeButtons).forEach(function (k) {
        if (!tradeButtons[k]) return;
        tradeButtons[k].disabled = k === "panic" ? panicOff : off;
        tradeButtons[k].setAttribute("aria-disabled", String(tradeButtons[k].disabled));
    });
    if (off && tradeArm && !tradeBusy) {
        tradeArm = null;
        tradeArmSticky = false;
        paintArm();
    }
    if (tradeBusy) closeChartDrawer();
    if (sending) sending.hidden = !tradeBusy;
    setToastBusy(tradeBusy);
    syncInlineFeedback();
}

/** Clear gestures without painting when a new market mounts its own buttons. */
export function releaseArm() {
    if (cancelHold) cancelHold();
    tradeArm = null;
    tradeArmSticky = false;
}

/** Cancel the current hold and let go of any armed side button. */
export function disarmTrade() {
    if (cancelHold) cancelHold();
    if (!tradeArm && !tradeArmSticky) return;
    tradeArm = null;
    tradeArmSticky = false;
    paintArm();
}

/** Light the armed side button and tell assistive tech which one is armed. */
function paintArm() {
    if (tradeArm) closeChartDrawer();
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
 * join or split. The visible actions share the row.
 */
export function paintSideButtons() {
    if (!tradeButtons.long) return;
    var m = chartMarket && typeof chartMarket === "object" ? chartMarket : null;
    var tab = activeTab();
    var fut = m ? m.futures : !!(tab && tab.f);
    var watch = chartViewOnly();
    var held = !!(m && m.position && m.position.qty);
    tradeButtons.long.hidden = watch || !fut;
    tradeButtons.short.hidden = watch || !(fut && (!m || m.short_allowed !== false));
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
    var b = button("trade-btn", label, function () {
        var t = activeTab();
        if (!t) return;
        var target = { core: t.c, market: t.m };
        if (kind === "join") {
            // The server may already have received a different position.
            target.side = chartPositionBox.getAttribute("data-side");
            if (target.side !== "long" && target.side !== "short") {
                tradeSay(tr("mini_trade_not_sent"), "neg");
                return;
            }
        }
        sendChartWrite("/api/chart/" + kind, target);
    });
    b.setAttribute("data-trade", kind);
    return b;
}

/**
 * A side button: a finger held on it arms it until lifted (a second finger then taps the
 * chart); a mouse click or a keyboard press arms it for the next click on the chart.
 */
function sideButton(kind, label) {
    var b = button("trade-btn", label, function (e) {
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
 * lifting earlier does nothing. Pointer and keyboard holds belong to the starting market.
 */
function holdButton(kind, label, fullLabel, fire) {
    var b = button("trade-btn hold-btn", label, function () {});
    b.title = fullLabel;
    b.appendChild(el("small", "", tr("mini_trade_hold_short")));
    b.setAttribute("data-trade", kind);
    b.setAttribute("aria-label", fullLabel + " · " + tr("mini_trade_hold_note"));
    var started = 0;
    var frame = null;
    var target = null;
    /** A removed button can miss release, and must never complete on another market. */
    function step() {
        frame = null;
        var t = activeTab();
        if (!target || !b.isConnected || b.disabled || b.hidden || !t || t.c !== target.core || t.m !== target.market) {
            end();
            return;
        }
        var share = Math.min(1, (Date.now() - started) / DANGER_HOLD_MS);
        b.style.setProperty("--hold", share.toFixed(3));
        if (share < 1) {
            frame = requestAnimationFrame(step);
            return;
        }
        var held = target;
        end();
        hapticImpact("heavy");
        fire(held);
    }
    /** Remember the wire identifiers before starting the timer. */
    function begin() {
        var t = activeTab();
        if (!t || b.disabled || target) return;
        if (cancelHold) cancelHold();
        cancelHold = end;
        target = { core: t.c, market: t.m };
        started = Date.now();
        document.addEventListener("visibilitychange", end);
        hapticSelection();
        frame = requestAnimationFrame(step);
    }
    /** Drop the pending frame and its target together, including on loss of capture. */
    function end() {
        if (cancelHold === end) cancelHold = null;
        document.removeEventListener("visibilitychange", end);
        target = null;
        if (frame !== null) cancelAnimationFrame(frame);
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
    b.addEventListener("lostpointercapture", end);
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

/** Keep trade actions outside the plot and put transient feedback over it without shifting prices. */
export function mountTradeStage(view) {
    var area = view.area;
    tradeStage = el("div", "trade-stage");
    tradeStage.setAttribute("data-no-gestures", "");
    area.parentNode.insertBefore(tradeStage, area);
    tradeStage.appendChild(area);
    tradeButtons = {
        long: sideButton("long", "Long"),
        buy: sideButton("buy", "Buy"),
        short: sideButton("short", "Short"),
        split: tapButton("split", "Split"),
        join: tapButton("join", "Join"),
        take: sideButton("take", tr("mini_trade_take_btn")),
        cancel: holdButton("cancel", "Cancel", "Cancel Buy", function (target) {
            sendChartWrite("/api/chart/cancel_buys", target);
        }),
        panic: holdButton("panic", "Panic", "Panic Sell", sendPanic)
    };
    var row = el("div", "trade-actions");
    row.setAttribute("data-no-gestures", "");
    row.append(tradeButtons.panic, tradeButtons.cancel, tradeButtons.take, tradeButtons.short, tradeButtons.long, tradeButtons.buy);
    tradeStage.after(row);
    chartLiveButton = button("plot-live", "LIVE", function () {
        hapticSelection();
        view.follow();
    });
    chartLiveButton.appendChild(chartIcon("next"));
    chartLiveButton.hidden = true;
    tradeStage.appendChild(chartLiveButton);
    // The core it trades on, in the price row after the price.
    chartCoreBox = el("span", "chart-core");
    chartCoreBox.hidden = true;
    var hero = view.root.querySelector(".coin-hero");
    // The browser wraps the account as a unit using the actual price, badge and balance widths.
    var quote = el("div", "chart-quote");
    hero.prepend(quote);
    quote.append(hero.querySelector(".coin-price"), hero.querySelector(".live-tag"), chartCoreBox);
    // The session remains pinned when the position and its actions move into the scroll area.
    var status = el("div", "chart-status");
    status.appendChild(hero.querySelector(".trade-session"));
    var details = status.appendChild(el("div", "trade-details"));
    chartPositionBox = details.appendChild(el("div", "trade-position"));
    details.append(tradeButtons.join, tradeButtons.split);
    chartMinBox = status.appendChild(el("span", "trade-min"));
    tradeStage.before(status);
    tradeStage.append(view.root.querySelector(".coin-watch-note"), view.root.querySelector(".chart-provenance"));
    var notes = tradeStage.appendChild(el("div", "chart-notes"));
    chartNotesList = notes.appendChild(el("div", "chart-notes-list"));
    notesSize?.disconnect();
    notesSize?.observe(chartNotesList);
    sending = notes.appendChild(el("div", "trade-note trade-sending", tr("mini_trade_sending")));
    sending.setAttribute("role", "status");
    var toast = notes.appendChild(el("div", "trade-toast"));
    toast.setAttribute("role", "status");
    toast.setAttribute("aria-live", "polite");
    toast.hidden = true;
    setToastBox(toast);
    paintChartNotes();
    paintSideButtons();
    paintTradeBusy();
}
