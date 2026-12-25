// Chart writes: send once with a fresh intent, check a lost write's intent, and show the outcome.
//
// Owns: the write in flight and the writes being checked.
// Exports: sendChartWrite, sendPanic, tradeReady, writeLocked, marketChecking, priceText, tradeBusy
//   (read-only) and setOrderView.
// Must not: resend a write, or import the view: it repaints through setOrderView.

import { viewChart, viewLive } from "../chart/coin-view.js";
import { FETCH_TIMEOUT_MS, api, cancelPending, commandUnresolved, newIntent } from "../core/api.js";
import { finiteNumber, shortNumber } from "../core/format.js";
import { haptic } from "../core/haptics.js";
import { tr, trf } from "../core/i18n.js";
import { current } from "../core/nav.js";
import { showOrderCheck } from "../ui/cmd-line.js";
import { tradeSay, chartReceiptsActive } from "../ui/toast.js";
import { chartMarket, chartUnavailable, chartViewOnly, displayCoreName } from "./market.js";
import { activeTab, chartActive } from "./prefs.js";

// A write whose outcome is unknown (its reply was lost) is checked by its intent this often,
// for this long, and never sent again.
const INTENT_POLL_MS = 2000;

const INTENT_WAIT_MS = 120000;

// "absent" is final only once the write can no longer be waiting in the host's queue: the host
// answers within 5 s, and the page gives up on a reply after FETCH_TIMEOUT_MS.
const INTENT_ABSENT_AFTER_MS = FETCH_TIMEOUT_MS + 3000;

export let tradeBusy = false;

// Writes being checked by their intents, by "core|market": {key, intent, started, timer,
// deadline}. Each locks its own market's trading until it ends.
const tradeChecks = {};

// The host's refusal keys (`error: "refused"`, `refusal: <key>`), each with its own words.
const REFUSAL_KEYS = {
    below_minimum: "mini_refusal_below_minimum",
    short_on_spot: "mini_refusal_short_on_spot",
    quote_mismatch: "mini_refusal_quote_mismatch",
    compact_missing: "mini_refusal_compact_missing",
    market_unknown: "mini_refusal_market_unknown",
    no_rate: "mini_refusal_no_rate",
    not_ready: "mini_refusal_not_ready",
    exit_out_of_range: "mini_refusal_exit_out_of_range",
    not_futures: "mini_refusal_not_futures",
    leverage_out_of_range: "mini_refusal_leverage_out_of_range",
    no_such_line: "mini_refusal_no_such_line"
};

/** Format a definite refusal after lost replies have entered observation. */
function tradeRefusal(res, minimum) {
    if ([401, 403, 503].includes(res.status)) return res.error;
    var d = res.data || {};
    if (d.error === "refused" && typeof d.refusal === "string" && Object.prototype.hasOwnProperty.call(REFUSAL_KEYS, d.refusal)) {
        var reason = tr(REFUSAL_KEYS[d.refusal]);
        if (d.refusal === "below_minimum" && finiteNumber(minimum)) reason += " (" + shortNumber(minimum) + "$)";
        return trf("mini_trade_refused", { reason: reason });
    }
    if (d.error === "market_unavailable") return tr("mini_trade_market_unavailable");
    if (d.error === "offline") return tr("mini_cmd_offline");
    if (d.error === "not_found") return tr("mini_cmd_not_found");
    return tr("mini_cmd_failed");
}

const sides = { long: "Long", short: "Short", buy: "Buy" };

/** Snapshot the chart's action and target separately from the request. Dragged lines
 * can belong to a different core from the one selected on the chart. */
function writeContext(path, body, lineCore) {
    var action = {
        "/api/chart/order": sides[body.side],
        "/api/chart/take": tr("mini_trade_take_btn"),
        "/api/chart/move": tr("mini_cmd_move_order"),
        "/api/chart/join": "Join",
        "/api/chart/split": "Split",
        "/api/chart/cancel_buys": "Cancel Buy",
        "/api/chart/leverage": tr("mini_trade_lev"),
        "/api/panic": tr("mini_panic_sell")
    }[path];
    var key = body.core + "|" + body.market;
    var d = viewLive && viewLive.data;
    var own = key === chartActive;
    var position = d && Array.isArray(d.positions) && d.positions.find(p => Number(p.core) === body.core);
    var name = displayCoreName(lineCore, body.core) || displayCoreName(own && d?.chart_core?.name, body.core)
        || displayCoreName(position?.core_name, body.core) || displayCoreName(own && chartMarket?.core, body.core);
    var suffix = name ? " · " + name : "";
    return { action, key, target: body.market + suffix, label: (d?.market_display || body.market) + suffix };
}

/** Keep the source captured at submission. Unresolved actions stay on the shared stack
 * until an Orders snapshot, even after the trader leaves the chart.
 */
function outcome(context, line, tone, refusal) {
    orderView.closeDrawer();
    if (context.until) {
        if (chartReceiptsActive()) return tradeSay(context.label + " · " + line, tone, context);
        return tradeSay(line, tone, { ...context, kind: "trade" });
    }
    // The stack names the original target but must not quote a cached market minimum.
    var stackText = refusal === "below_minimum" ? tr("mini_cmd_below_minimum") : null;
    return tradeSay(line, tone, { ...context, stackText });
}

/**
 * The success line: what the host says went to the core ("Long 50$ @ 64000"), never a figure
 * the page worked out; without that report, the plain "sent".
 */
function tradeSentLine(data) {
    var sent = data && data.sent;
    if (!sent || !sides[sent.side] || sent.usd == null || sent.price == null) return tr("mini_cmd_sent");
    return trf("mini_trade_sent", { side: sides[sent.side], usd: String(sent.usd), price: String(sent.price) });
}

// The trade view's painters the write flow calls, installed by the Chart tab (setOrderView):
// `paintBusy()` the buttons' busy state, `disarm()` an armed side button, `paintPanel()` the
// bar, `reread()` the market. This module never imports that view.
let orderView = {
    closeDrawer: function () {},
    denyTrading: function () {},
    paintBusy: function () {},
    disarm: function () {},
    paintPanel: function () {},
    reread: function () {}
};

/** Install the trade view's painters. */
export function setOrderView(view) {
    orderView = view;
}

/** Chart Panic has no intent. Follow its market in Orders without a failure haptic. */
function tradeDone(res, minimum, context, panic) {
    // Close the controls before releasing the busy lock. Only a fresh market read can rearm them.
    if (res.status === 403) orderView.denyTrading();
    tradeBusy = false;
    orderView.paintBusy();
    if (panic && commandUnresolved(res)) {
        orderView.closeDrawer();
        showOrderCheck("/api/panic", panic, { ...context, kind: "trade" }, res.status === 504);
    } else if (res.ok && res.data && res.data.ok === true) {
        haptic("success");
        outcome(context, tradeSentLine(res.data), "pos");
    } else {
        haptic("error");
        outcome(context, tradeRefusal(res, minimum), "neg", res.data?.refusal);
    }
    orderView.reread();
    if (viewLive && !viewLive.inflight) viewLive.poll();
}

/**
 * Send one chart write with a fresh intent. It is sent once: a failure is shown and never
 * resent, as a repeat could place a second order. A lost reply locks the market and checks
 * that intent instead.
 */
export function sendChartWrite(path, body, lineCore) {
    if (tradeBusy) return;
    if (!tradeReady() || writeLocked(body.core, body.market)) {
        // The market locked or went away while a sheet or a drag was open.
        haptic("error");
        tradeSay(tr("mini_trade_not_sent"), "neg");
        return;
    }
    var context = writeContext(path, body, lineCore);
    var key = context.key;
    // Keep the displayed minimum with the request even if another tab opens before the reply.
    var minimum = key === chartActive ? chartMarket.min_order_usd : null;
    tradeBusy = true;
    // Every order needs its own hold: a button disabled under the finger may never see the
    // finger lift, and must not stay armed for the next tap.
    orderView.disarm();
    orderView.paintBusy();
    body.intent = newIntent();
    var wire = body;
    if (path === "/api/chart/move") {
        wire = { core: body.core, uid: body.uid, phase: body.phase, line: body.line, price: body.price, intent: body.intent };
    }
    // A write must not wait behind a background read.
    cancelPending();
    api(path, wire, true).then(function (res) {
        if (commandUnresolved(res)) startIntentCheck(key, body.intent, minimum, context);
        else tradeDone(res, minimum, context);
    });
}

/**
 * True when a write may not go to `core` on `market` now: a write to that core and market, or
 * to the shown tab's, is still being checked. Every write gate asks this one helper.
 */
export function writeLocked(core, market) {
    return !!(tradeChecks[chartActive] || tradeChecks[core + "|" + market]);
}

/** The chart has room for one checking note. Other intents keep their named lines. */
function inlineCheck() {
    var tab = activeTab();
    if (!tab) return;
    return Object.values(tradeChecks).find(check => check.key.slice(check.key.indexOf("|") + 1) === tab.m);
}

/** Explain the live lock on Chart until the intent resolves, even after an Orders read. */
export function marketChecking() {
    return !!inlineCheck();
}

/** A full Orders snapshot retires shared feedback without unlocking the market. */
function waitForOrders(context) {
    return { ...context, until: (pane, data) => pane === "orders" && Array.isArray(data.orders) };
}

/** Lock `key`'s trading and ask the host about `intent` until it answers or time runs out. */
function startIntentCheck(key, intent, minimum, context) {
    var check = { minimum, key, intent, context, started: Date.now(), timer: null, deadline: null };
    tradeChecks[key] = check;
    tradeBusy = false;
    check.timer = setTimeout(function () { pollIntent(check); }, INTENT_POLL_MS);
    // The last word even if the checks themselves never come back.
    check.deadline = setTimeout(function () { endIntentCheck(check, tr("mini_trade_unknown_check"), false); }, INTENT_WAIT_MS);
    orderView.paintPanel();
    check.dismiss = tradeSay(tr("mini_trade_checking"), "warn", {
        ...waitForOrders(context),
        inline: () => current === "chart" && check === inlineCheck() && orderView.checkingShown()
    });
}

/** One check of the locked write's intent; the answer ends the lock or the next check follows. */
function pollIntent(check) {
    check.timer = null;
    if (tradeChecks[check.key] !== check) return;
    api("/api/chart/intent", { intent: check.intent }, true).then(function (res) {
        // The lookup is owner-only even if the viewer can still read another market's ticks.
        // Losing access says nothing about the previous write. Keep its lock and deadline.
        if (res.status === 403) orderView.denyTrading();
        if (tradeChecks[check.key] !== check) return;
        var d = res.ok && res.data ? res.data : null;
        var age = Date.now() - check.started;
        if (d && d.state === "done" && d.result && typeof d.result === "object") {
            var ok = d.result.ok === true;
            endIntentCheck(check, ok ? tradeSentLine(d.result) : tradeRefusal({ ok: true, status: 200, data: d.result }, check.minimum), ok, d.result.refusal);
            return;
        }
        if (d && d.state === "absent" && age >= INTENT_ABSENT_AFTER_MS) {
            endIntentCheck(check, tr("mini_trade_not_sent"), false);
            return;
        }
        if (age >= INTENT_WAIT_MS) {
            endIntentCheck(check, tr("mini_trade_unknown_check"), false);
            return;
        }
        check.timer = setTimeout(function () { pollIntent(check); }, INTENT_POLL_MS);
    });
}

/** End the check with `line`; the market unlocks and reads again. Nothing is resent. */
function endIntentCheck(check, line, ok, refusal) {
    if (tradeChecks[check.key] !== check) return;
    if (check.timer) clearTimeout(check.timer);
    if (check.deadline) clearTimeout(check.deadline);
    delete tradeChecks[check.key];
    if (ok) haptic("success");
    else haptic("error");
    if (check.dismiss) check.dismiss();
    outcome(line === tr("mini_trade_unknown_check") ? waitForOrders(check.context) : check.context, line, ok ? "pos" : "neg", refusal);
    orderView.paintPanel();
    orderView.reread();
    if (viewLive && !viewLive.inflight) viewLive.poll();
}

/**
 * Price text for a write: the price under the finger with the decimals of the market's step,
 * or the chart's own while the step is unknown ("0"). The core snaps it to the step.
 */
export function priceText(price) {
    var dp = viewChart && Number.isInteger(viewChart.opts.dp) ? viewChart.opts.dp : 8;
    var step = chartMarket && typeof chartMarket === "object" ? String(chartMarket.price_step || "") : "";
    if (/^\d+(\.\d+)?$/.test(step) && Number(step) > 0) {
        var dot = step.indexOf(".");
        dp = dot < 0 ? 0 : step.length - dot - 1;
    }
    return price.toFixed(Math.max(0, Math.min(12, dp)));
}

/**
 * True when the active market's trading data has arrived, it is available now, the chat may
 * trade, no write is in flight and no lost write on it is still being checked.
 */
export function tradeReady() {
    return !!(chartMarket && typeof chartMarket === "object" && !tradeBusy && !chartUnavailable
        && !chartViewOnly() && !tradeChecks[chartActive]);
}

/** Keep the same Panic target for the completed hold and its later Orders check. */
export function sendPanic(target) {
    if (tradeBusy || chartViewOnly() || !chartMarket || typeof chartMarket !== "object") return;
    var context = writeContext("/api/panic", target);
    tradeBusy = true;
    orderView.disarm();
    orderView.paintBusy();
    cancelPending();
    var body = { core: target.core, market: target.market, on: true };
    api("/api/panic", body, true).then(function (res) {
        tradeDone(res, null, context, body);
    });
}
