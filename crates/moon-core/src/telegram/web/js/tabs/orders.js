// The open orders pane: grouped order rows and their summary.
//
// Owns: nothing.
// Exports: ORDERS_TAB.
// Must not: send a command directly: order-actions.js does.

import { clear, el } from "../core/dom.js";
import { finiteNumber, sideClass, sideLabel, signClass, signedDollars } from "../core/format.js";
import { pluralForm, tr, trf } from "../core/i18n.js";
import { tapMin } from "../core/scale.js";
import { payloads } from "../core/store.js";
import { appendGroups, ensureCollapse, groupBy } from "../ui/group.js";
import { applyMoney } from "../ui/money.js";
import { emptyList } from "../ui/state.js";
import { coinTarget } from "./market-link.js";
import { listSplit } from "./list-split.js";
import { syncSheetDock } from "../ui/sheet.js";
import { openOrderSheet, revokeOrderList, syncOrderSheet, selectedOrder } from "./sheets/order-sheet.js";
import { restoreScroll, sections } from "./shell.js";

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
    if (!order.pnl_text) return el("span", "num order-pnl hint", "—");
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

/** Keep both sides of the price comparison even when the host lacks a quote. */
function orderRow(order, data) {
    var row = el("div", "row order-row");
    var main = el("div", "order-main");
    var top = el("div", "order-top");
    // (E) marks an emulated order, as the desktop orders table does.
    var label = (order.coin || "") + (order.emulator ? " (E)" : "");
    if (order.market) coinTarget(top, order.coin, order.market, order.core, label);
    else top.appendChild(el("span", "name order-coin", label));
    row.dataset.order = JSON.stringify([order.core, order.uid]);
    row.dataset.market = JSON.stringify([order.core, order.market]);
    row.classList.toggle("selected-row", selectedOrder() === row.dataset.order);
    top.appendChild(el("span", "badge order-side " + sideClass(order.side), sideLabel(order.side)));
    if (order.panic_armed) top.appendChild(el("span", "badge order-armed", tr("mini_panic_armed")));
    main.appendChild(top);
    // Entry -> current price, then entry volume. Each figure is one unbreakable unit and the
    // line wraps between them, so no price is ever cut to an ellipsis.
    var flow = el("div", "sub order-flow");
    var prices = flow.appendChild(el("span", "order-bit"));
    prices.appendChild(el("span", "k", tr("mini_orders_entry")));
    prices.appendChild(el("span", "num", order.entry_text || "—"));
    prices.appendChild(el("span", "order-arrow", " → "));
    prices.appendChild(el("span", "num order-mark", order.mark_text || "—"));
    if (order.volume_text) {
        var volume = el("span", "order-bit");
        volume.appendChild(document.createTextNode("· "));
        volume.appendChild(el("span", "k", tr("mini_orders_volume")));
        volume.appendChild(el("span", "num", order.volume_text));
        flow.appendChild(volume);
    }
    main.appendChild(flow);
    row.appendChild(main);
    var result = orderResult(order);
    var change = orderChange(order);
    if (result || change) {
        var figures = el("div", "order-figures");
        if (result) figures.appendChild(result);
        if (change) figures.appendChild(change);
        row.appendChild(figures);
    }
    var arrow = el("span", "chev", "›");
    arrow.setAttribute("aria-hidden", "true");
    row.appendChild(arrow);
    row.setAttribute("role", "button");
    row.tabIndex = 0;
    row.addEventListener("click", function () {
        openOrderSheet(order, data);
    });
    row.addEventListener("keydown", function (event) {
        if (event.key !== "Enter" && event.key !== " ") return;
        event.preventDefault();
        openOrderSheet(order, data);
    });
    return row;
}

/** Count all rows and explain the scope of any valued PnL. */
function ordersSummary(orders) {
    var line = el("div", "card order-summary pane-summary");
    if (new Set(orders.map(orderCoreKey)).size === 1) line.appendChild(el("b", "order-owner", whereLabel(orders[0])));
    line.appendChild(el("span", "", tr("mini_orders_summary").replace("{n}", String(orders.length))));
    var pnl = knownPnl(orders);
    if (pnl.known || pnl.unvalued) {
        var fig = el("span", "");
        applyMoney(fig, "num money-col", pnl.unvalued ? null : signedDollars(pnl.sum), pnl.sum);
        line.appendChild(fig);
        line.appendChild(el("small", "", tr("mini_pnl_scope")));
    }
    return line;
}

/** A single core does not need its own group header or another copy of the total. */
function whereLabel(order) {
    return [order.core_name, order.exchange].filter(Boolean).join(" · ");
}

// A wrapped name must scroll away when pinning it would cover the first tap target.
const headerSizes = new ResizeObserver(function () {
    var list = sections.orders.querySelector(".split-list");
    if (!list?.clientHeight) return;
    var tap = tapMin();
    for (var head of list.querySelectorAll(".group-head")) {
        head.classList.toggle("scroll-head", list.clientHeight - head.offsetHeight < tap);
    }
});

/** Rebind the height check after a poll replaces the list and its group headers. */
function paintOrders() {
    headerSizes.disconnect();
    var host = sections.orders;
    var y = window.pageYOffset || 0;
    if (!host.querySelector(".list-split")) clear(host);
    var data = payloads.orders || {};
    var orders = Array.isArray(data.orders) ? data.orders : [];
    if (!orders.length) {
        clear(host);
        syncSheetDock();
        host.appendChild(emptyList("inbox", "mini_empty_orders", "mini_empty_orders_note"));
        restoreScroll(y);
        return;
    }
    host.querySelector(".order-summary")?.remove();
    host.prepend(ordersSummary(orders));
    var root = listSplit(host, 252, syncSheetDock);
    var list = root.querySelector(".split-list");
    var previous = list.scrollTop;
    clear(list);
    root.querySelector(".split-detail").replaceChildren(el("p", "choose-item", tr("mini_choose_order")));
    syncSheetDock();
    if (new Set(orders.map(orderCoreKey)).size === 1) {
        for (var order of orders) list.appendChild(orderRow(order, data));
        list.scrollTop = previous;
        restoreScroll(y);
        return;
    }
    ensureCollapse("orders", orders, orderCoreKey, true);
    // Core groups arrive in exchange sections; each section gets the terminal's caption.
    var sectionsOf = groupBy(orders, function (order) { return String(order.exchange || ""); });
    var s;
    for (s = 0; s < sectionsOf.length; s++) {
        if (sectionsOf[s].key) list.appendChild(el("h2", "section-label", sectionsOf[s].key));
        appendGroups(
            list,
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
    headerSizes.observe(list);
    for (var head of list.querySelectorAll(".group-head")) headerSizes.observe(head);
    list.scrollTop = previous;
    restoreScroll(y);
}

// The tape shares the list's grant. A denial must also retire the cached rows and clock.
export const ORDERS_TAB = {
    paint: paintOrders,
    path: "/api/orders",
    afterRead: syncOrderSheet,
    revoke: revokeOrderList
};
