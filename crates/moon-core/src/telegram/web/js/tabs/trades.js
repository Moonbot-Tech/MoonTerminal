// Closed trades own their list, scroll position and optional landscape selection.
// Exports TRADES_TAB. The shell polls, and the detail owns the tape lifetime.

import { REPORT_POLL_MS, cancelPending } from "../core/api.js";
import { clear, el } from "../core/dom.js";
import { shortDate, sideClass, sideLabel, yearOf } from "../core/format.js";
import { pluralForm, tr, trf } from "../core/i18n.js";
import { current } from "../core/nav.js";
import { uiPx } from "../core/scale.js";
import { payloads } from "../core/store.js";
import { landscape } from "../ui/header.js";
import { applyMoney, tradePct } from "../ui/money.js";
import { fullName } from "../ui/name.js";
import { closeSheet, sheetOpen } from "../ui/sheet.js";
import { emptyState, showLoading } from "../ui/state.js";
import { coinTarget } from "./market-link.js";
import { splitPane } from "./report-split.js";
import { openTradeSheet } from "./sheets/trade-sheet.js";
import { addBackStop, sections, syncBackButton } from "./shell.js";

let list, detail, split, selected;
let denied = false;

/** Display and recorder IDs live in separate namespaces. */
function identity(trade) {
    return trade.core + (trade.rec_id ? ":id:" + trade.rec_id : ":new:" + trade.new_rec_id);
}

/** Show grouped closes only when the host supplies its own report clock. */
function tradeDays(rows) {
    if (!rows.every(row => "closed_day" in row && "closed_time_text" in row)) return [[null, rows]];
    const days = new Map();
    const unknown = [];
    for (const row of rows) {
        if (!row.closed_day) {
            unknown.push(row);
            continue;
        }
        if (!days.has(row.closed_day)) days.set(row.closed_day, []);
        days.get(row.closed_day).push(row);
    }
    if (unknown.length) days.set("", unknown);
    return days;
}

/** The live chart target handles its own keyboard events. A plain ticker belongs to the row. */
function tradeRow(trade, grouped) {
    const row = el("div", "trade-row");
    row.setAttribute("role", "button");
    row.tabIndex = 0;
    row.dataset.trade = identity(trade);
    const top = row.appendChild(el("div", "order-top"));
    if (trade.coin && trade.market && trade.core != null) {
        coinTarget(top, trade.coin, trade.market, trade.core);
    } else top.appendChild(el("span", "order-coin", trade.coin));
    top.appendChild(el("span", "badge order-side " + sideClass(trade.side), sideLabel(trade.side)));
    if (trade.core_name) fullName(row.appendChild(el("div", "sub trade-row-meta")), trade.core_name);
    applyMoney(row.appendChild(el("span")), "num trade-profit", trade.profit_text, trade.profit);
    row.appendChild(tradePct(trade, "num trade-percent"));
    const time = grouped ? trade.closed_time_text || "—" : trade.closed_short_text || trade.closed_text;
    const stamp = row.appendChild(el("span", "num trade-time", time));
    if (!grouped && time?.includes(" ")) stamp.classList.add("dated");
    row.addEventListener("click", () => selectTrade(trade));
    row.addEventListener("keydown", event => {
        if (event.key !== "Enter" && event.key !== " ") return;
        event.preventDefault();
        selectTrade(trade);
    });
    return row;
}

/** Mark the selection by key after reordering, never by position in the latest list. */
function highlight() {
    for (const row of list.querySelectorAll(".trade-row")) {
        row.classList.toggle("selected", row.dataset.trade === selected?.key);
    }
    detail.parentElement.classList.toggle("has-selection", !!selected);
    syncBackButton();
}

/** Keep the same empty detail on initial display and after eviction. */
function promptSelection() {
    const prompt = emptyState(tr("mini_trades_pick"));
    prompt.appendChild(el("small", "", tr("mini_trades_pick_note")));
    detail.replaceChildren(prompt);
}

/** Retire the selected tape before its host disappears. */
function deselect() {
    if (!selected) return;
    selected.stop();
    selected = null;
    promptSelection();
    highlight();
}

/** Retire any visible tape and prevent a queued poll from undoing its denial. */
function revokeTrades(path) {
    if (current === "trades" && path === "/api/trade/ticks") {
        cancelPending();
        denied = true;
    }
    if (document.querySelector("#sheet .closed-detail")) closeSheet();
    dropList();
}

/** Landscape is a non-modal detail, so another row and More remain usable. */
function selectTrade(trade) {
    if (!landscape.matches) {
        openTradeSheet(trade, null);
        return;
    }
    selected?.stop();
    clear(detail);
    selected = { key: identity(trade), ...openTradeSheet(trade, detail, deselect) };
    highlight();
}

/** Release the split observer with the list it measures. */
function dropList() {
    deselect();
    split?.stop();
    list = detail = split = null;
}

/** Only the list is rebuilt on a poll. A surviving tape keeps its view and scroll. */
function paintTrades() {
    const host = sections.trades;
    const trades = payloads.trades.trades || [];
    if (!trades.length) {
        dropList();
        host.replaceChildren(emptyState(tr("mini_empty_trades")));
        return;
    }
    if (!list) {
        const caption = el("div", "list-caption pane-summary");
        const panes = el("div", "trade-panes");
        host.replaceChildren(caption, panes);
        list = el("div", "trade-list");
        detail = el("div", "trade-detail closed-detail");
        detail.dataset.noGestures = "";
        promptSelection();
        split = splitPane(panes, list, detail, "trades", tr("mini_trades_width"), () => {
            const row = list.querySelector(".trade-row");
            const figures = row && row.offsetWidth ? row.offsetWidth - row.firstChild.offsetWidth : 0;
            // A short ticker with its glyph and side stays on the figures' line.
            return { left: Math.max(200, uiPx(108) + figures), right: 252, limit: 320, start: 240 };
        });
    }
    host.firstChild.textContent = trf("mini_trades_shown_" + pluralForm(trades.length), { n: trades.length });
    const grid = el("div", "trade-grid");
    for (const [day, rows] of tradeDays(trades)) {
        if (day !== null) {
            const date = shortDate(day, yearOf(day) !== String(new Date().getFullYear()));
            grid.appendChild(el("div", "trade-day", date || tr("mini_trades_no_close")));
        }
        for (const trade of rows) grid.appendChild(tradeRow(trade, day !== null));
    }
    const y = list.scrollTop;
    list.replaceChildren(grid);
    split.fit();
    list.scrollTop = y;
    if (selected) {
        const trade = trades.find(row => identity(row) === selected.key);
        if (!trade) deselect();
        else {
            selected.update(trade);
            highlight();
        }
    }
}

/** Back and Escape first dismiss any modal over the landscape selection. */
function inlineOpen() {
    return !!selected && !sheetOpen;
}

addBackStop({ open: inlineOpen, close: deselect });
document.addEventListener("keydown", event => {
    if (event.key === "Escape" && inlineOpen()) deselect();
});
landscape.addEventListener("change", () => {
    if (current !== "trades") return;
    if (document.querySelector("#sheet .closed-detail")) closeSheet();
    deselect();
    split?.fit();
});

export const TRADES_TAB = {
    paint: paintTrades,
    /** A cold load replaces the split, so the next paint needs a fresh list host. */
    loading: () => {
        dropList();
        showLoading(sections.trades, ["46%", "38%", "52%", "34%", "44%", "40%", "50%", "36%"]);
    },
    path: "/api/trades",
    pollMs: REPORT_POLL_MS,
    revoke: revokeTrades,
    holdReads: () => denied,
    dropped: dropList,
    left: () => {
        deselect();
        denied = false;
    }
};
