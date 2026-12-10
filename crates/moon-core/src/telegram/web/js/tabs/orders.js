// The open orders pane: grouped order rows and their summary.
//
// Owns: nothing.
// Exports: ORDERS_TAB.
// Must not: send a command directly: order-actions.js does.

import { clear, el } from "../core/dom.js";
import { finiteNumber, sideClass, sideLabel, signClass, signedDollars } from "../core/format.js";
import { pluralForm, tr, trf } from "../core/i18n.js";
import { payloads } from "../core/store.js";
import { appendGroups, ensureCollapse, groupBy } from "../ui/group.js";
import { applyMoney } from "../ui/money.js";
import { emptyState } from "../ui/state.js";
import { coinTarget } from "./market-link.js";
import { orderActions } from "./order-actions.js";
import { openOrderSheet } from "./sheets/order-sheet.js";
import { refreshAction, restoreScroll, sections } from "./shell.js";

// Dollar PnL of a set of orders: the sum of the server's dollar figures (order.pnl_usd) of
// REAL orders, how many there were, and how many real orders with a PnL had no dollar value.
// order.pnl is in each market's own quote and is never added. Emulator orders stay out, as the
// desktop keeps them apart. An order with no position yet has no pnl and adds nothing; the
// chart position caption skips the same rows. A sum missing a real order is not shown.
function knownPnl(orders) {
    var sum = 0;
    var known = 0;
    var unvalued = 0;
    var i;
    for (i = 0; i < orders.length; i++) {
        var order = orders[i];
        if (!order || order.emulator || !finiteNumber(order.pnl)) continue;
        if (!finiteNumber(order.pnl_usd)) {
            unvalued += 1;
            continue;
        }
        known += 1;
        sum += order.pnl_usd;
    }
    return { sum: sum, known: known, unvalued: unvalued };
}

// Core header: "<N> orders", plus the core's open PnL in signed dollars. A core with no real
// order holding a position shows the count alone; one whose real orders cannot all be valued
// in dollars shows "No value" beside it.
function orderGroupSummary(items) {
    var wrap = el("span", "group-meta");
    var n = items.length;
    wrap.appendChild(el("span", "num hint", trf("mini_orders_n_" + pluralForm(n), { n: n })));
    var pnl = knownPnl(items);
    // A sum missing a real order is not shown; "No value" says why instead of an empty slot.
    if (pnl.known || pnl.unvalued) {
        var fig = el("span", "num");
        applyMoney(fig, "num", pnl.unvalued ? null : signedDollars(pnl.sum), pnl.sum);
        wrap.appendChild(fig);
    }
    return wrap;
}

// Directional move of a held position; for a resting entry, how far the mark is from it.
// Nothing at all when neither is known: a dash reads as a broken figure.
function orderChange(order) {
    if (order.change_text) {
        var tone = signClass(order.change_pct);
        return el("span", "num order-change" + (tone ? " " + tone : ""), order.change_text);
    }
    if (order.to_entry_text) {
        var wait = el("span", "num order-change hint");
        wait.appendChild(el("span", "k", tr("mini_orders_to_entry") + " "));
        wait.appendChild(document.createTextNode(order.to_entry_text));
        return wait;
    }
    return null;
}

function orderResult(order) {
    if (!order.pnl_text) return null;
    var node = el("span", "num order-pnl");
    // The server's text carries the unit: dollars for a USD-stable quote, else the quote. The
    // tone follows the sign of that rounded text, not the raw value.
    applyMoney(node, "num order-pnl", order.pnl_text, order.pnl_sign);
    return node;
}

function orderCoreKey(order) {
    return "id:" + String(order.core);
}

function orderCoreLabel(order) {
    return order.core_name || "";
}

function orderIsProblem() {
    return false;
}

// Dense terminal row: coin, side, change and PnL; the price line; the owner's actions below.
function orderRow(order, data) {
    var row = el("div", "row order-row");
    var main = el("div", "order-main");
    var top = el("div", "order-top");
    // (E) marks an emulated order, as the desktop orders table does.
    coinTarget(top, order.coin, order.market, order.core, (order.coin || "") + (order.emulator ? " (E)" : ""));
    top.appendChild(el("span", "badge order-side " + sideClass(order.side), sideLabel(order.side)));
    var change = orderChange(order);
    if (change) top.appendChild(change);
    var result = orderResult(order);
    if (result) top.appendChild(result);
    main.appendChild(top);
    // Entry -> current price, then entry volume. Each figure is one unbreakable unit and the
    // line wraps between them, so no price is ever cut to an ellipsis.
    var flow = el("div", "sub order-flow");
    if (order.entry_text || order.mark_text) {
        var prices = el("span", "order-bit");
        prices.appendChild(el("span", "k", tr("mini_orders_entry")));
        prices.appendChild(el("span", "num", order.entry_text || "?"));
        if (order.mark_text) {
            prices.appendChild(el("span", "order-arrow", " → "));
            prices.appendChild(el("span", "num order-mark", order.mark_text));
        }
        flow.appendChild(prices);
    }
    if (order.volume_text) {
        var volume = el("span", "order-bit");
        volume.appendChild(el("span", "k", tr("mini_orders_volume")));
        volume.appendChild(el("span", "num", order.volume_text));
        flow.appendChild(volume);
    }
    main.appendChild(flow);
    row.appendChild(main);
    if (data.can_control) {
        orderActions(row, order);
        row.classList.add("has-actions");
    }
    // A row tap opens the live chart; a tap on cancel or Panic Sell stays theirs.
    row.setAttribute("role", "button");
    row.tabIndex = 0;
    function onAction(event) {
        return !!(event.target && event.target.closest && event.target.closest(".order-actions"));
    }
    row.addEventListener("click", function (event) {
        if (onAction(event)) return;
        openOrderSheet(order, data);
    });
    row.addEventListener("keydown", function (event) {
        if (onAction(event) || (event.key !== "Enter" && event.key !== " ")) return;
        event.preventDefault();
        openOrderSheet(order, data);
    });
    return row;
}

// Order count plus the dollar sum of real orders (knownPnl), same rounding as the group heads.
function ordersSummary(orders) {
    var line = el("p", "summary spread");
    line.appendChild(el("span", "", tr("mini_orders_summary").replace("{n}", String(orders.length))));
    var pnl = knownPnl(orders);
    if (pnl.known || pnl.unvalued) {
        var fig = el("span", "");
        applyMoney(fig, "num money-col", pnl.unvalued ? null : signedDollars(pnl.sum), pnl.sum);
        line.appendChild(fig);
    }
    return line;
}

function paintOrders() {
    var host = sections.orders;
    var y = window.pageYOffset || 0;
    clear(host);
    var data = payloads.orders || {};
    var orders = Array.isArray(data.orders) ? data.orders : [];
    if (!orders.length) {
        host.appendChild(emptyState(tr("mini_empty_orders"), refreshAction()));
        restoreScroll(y);
        return;
    }
    host.appendChild(ordersSummary(orders));
    ensureCollapse("orders", orders, orderCoreKey);
    // Core groups arrive in exchange sections; each section gets the terminal's caption.
    var sectionsOf = groupBy(orders, function (order) { return String(order.exchange || ""); });
    var s;
    for (s = 0; s < sectionsOf.length; s++) {
        if (sectionsOf[s].key) host.appendChild(el("h2", "section-label", sectionsOf[s].key));
        appendGroups(
            host,
            "orders",
            sectionsOf[s].items,
            orderIsProblem,
            function (order) { return orderRow(order, data); },
            paintOrders,
            orderCoreKey,
            orderCoreLabel,
            "name grow core-name core-full",
            orderGroupSummary
        );
    }
    restoreScroll(y);
}

// The open-orders pane of the deals tab.
export const ORDERS_TAB = { paint: paintOrders, path: "/api/orders" };
