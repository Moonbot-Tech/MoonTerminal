// The closed trades pane.
//
// Owns: nothing.
// Exports: TRADES_TAB.
// Must not: open a chart itself: the trade sheet does.

import { REPORT_POLL_MS } from "../core/api.js";
import { clear, el } from "../core/dom.js";
import { sideClass, sideLabel } from "../core/format.js";
import { pluralForm, tr, trf } from "../core/i18n.js";
import { payloads } from "../core/store.js";
import { applyMoney, tradePct } from "../ui/money.js";
import { fullName } from "../ui/name.js";
import { emptyState } from "../ui/state.js";
import { coinTarget } from "./market-link.js";
import { openTradeSheet } from "./sheets/trade-sheet.js";
import { refreshAction, restoreScroll, sections } from "./shell.js";

function tradeRow(trade) {
    var row = el("div", "row trade-row");
    row.setAttribute("role", "button");
    row.tabIndex = 0;
    var left = el("div", "grow");
    var top = el("div", "order-top");
    coinTarget(top, trade.coin, trade.market, trade.core);
    top.appendChild(el("span", "badge order-side " + sideClass(trade.side), sideLabel(trade.side)));
    left.appendChild(top);
    // The core name in full on as many lines as it needs; the close time ends the last one.
    var meta = el("div", "sub trade-row-meta");
    var when = trade.closed_short_text || trade.closed_text;
    if (trade.core_name) fullName(meta, trade.core_name);
    if (when) {
        if (trade.core_name) meta.appendChild(document.createTextNode(" "));
        meta.appendChild(el("span", "trade-when", (trade.core_name ? "· " : "") + when));
    }
    left.appendChild(meta);
    row.appendChild(left);
    var right = el("div", "trade-result");
    var profit = el("span", "");
    applyMoney(profit, "num money-col", trade.profit_text, trade.profit);
    right.appendChild(profit);
    right.appendChild(tradePct(trade, "num fine"));
    row.appendChild(right);
    function open() {
        openTradeSheet(trade);
    }
    row.addEventListener("click", open);
    row.addEventListener("keydown", function (event) {
        if (event.key !== "Enter" && event.key !== " ") return;
        event.preventDefault();
        open();
    });
    return row;
}

function paintTrades() {
    var host = sections.trades;
    var y = window.pageYOffset || 0;
    clear(host);
    var data = payloads.trades || {};
    var trades = Array.isArray(data.trades) ? data.trades : [];
    if (!trades.length) {
        host.appendChild(emptyState(tr("mini_empty_trades"), refreshAction()));
        restoreScroll(y);
        return;
    }
    // The count shown, not the backend's cap.
    host.appendChild(el("p", "list-caption", trf("mini_trades_shown_" + pluralForm(trades.length), { n: trades.length })));
    var card = el("div", "card");
    var i;
    for (i = 0; i < trades.length; i++) card.appendChild(tradeRow(trades[i]));
    host.appendChild(card);
    restoreScroll(y);
}

// The closed-trades pane of the deals tab, read at the report's pace.
export const TRADES_TAB = { paint: paintTrades, path: "/api/trades", pollMs: REPORT_POLL_MS };
