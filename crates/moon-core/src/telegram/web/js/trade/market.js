// What is known of the active tab's market: its trading data and availability.
//
// Owns: the market reply and the unavailable flag.
// Exports: chartMarket and chartUnavailable (read-only), their setters, displayCoreName and chartViewOnly.
// Must not: read the market: the Chart tab does.

import { payloads } from "../core/store.js";

// The /api/chart/market reply for the active tab: null while unknown, "missing" on a host
// without the trading routes, "forbidden" for a chat that may only watch, "error" when the
// first read failed transiently, "rejected" for a failed read without a retry.
export let chartMarket = null;

/** Suppress the routing id fallback, but keep a trader's numeric display name. */
export function displayCoreName(name, core) {
    var text = String(name || "").trim();
    return text === String(core) ? "" : text;
}

/** Replace what is known of the active tab's market. */
export function setChartMarket(market) {
    chartMarket = market;
}

// True while the host says this core or market is not available now; the last good market
// data stays on screen.
export let chartUnavailable = false;

/** Record whether the host says the core or market is unavailable now. */
export function setChartUnavailable(on) {
    chartUnavailable = on;
}

/**
 * True when this chat may only watch: the host refused the market read (403), or a list the
 * page already holds says the chat has no control.
 */
export function chartViewOnly() {
    if (chartMarket === "forbidden") return true;
    return [payloads.orders, payloads.cores, payloads.strategies].some(function (p) {
        return !!p && p.can_control === false;
    });
}
