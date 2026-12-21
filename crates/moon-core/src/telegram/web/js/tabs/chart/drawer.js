// The panel over the chart: the cores on this market, or every open position.
//
// Owns: whether it is open, what it shows, and its nodes.
// Exports: mountChartDrawer, toggleChartDrawer, closeChartDrawer, resetChartDrawer,
//   paintPositionsPanel, chartDrawerShown, denyChartDrawer.
// Must not: open a market itself: market-link.js does.

import { api } from "../../core/api.js";
import { clear, el } from "../../core/dom.js";
import { sideLabel, signClass } from "../../core/format.js";
import { hapticSelection } from "../../core/haptics.js";
import { tr } from "../../core/i18n.js";
import { current } from "../../core/nav.js";
import { payloads, setPayload } from "../../core/store.js";
import { activeTab } from "../../trade/prefs.js";
import { button } from "../../ui/button.js";
import { chartCloseButton } from "../../ui/sheet.js";
import { setToastCovered } from "../../ui/toast.js";
import { openMarketTab } from "../market-link.js";
import { syncBackButton } from "../shell.js";

/** True while the Chart tab shows its panel over the chart: Back closes it. */
export function chartDrawerShown() {
    return current === "chart" && chartDrawerOpen;
}

// The cores-on-this-market panel over the chart: open or not, and its box.
let chartDrawerOpen = false;

// What the panel shows: "cores" (the cores on this market) or "positions" (every open
// position across the cores).
let chartDrawerKind = "cores";

let chartDrawer = null;

let chartPositionsBox = null;

/** Forget an open panel without painting: a new market view mounts its own (mountChartDrawer). */
export function resetChartDrawer() {
    chartDrawerOpen = false;
    setToastCovered(false);
}

/** Open the panel over the chart with `kind`, or close it when it already shows that. */
export function toggleChartDrawer(kind) {
    var want = kind === "positions" ? "positions" : "cores";
    if (chartDrawerOpen && chartDrawerKind === want) closeChartDrawer();
    else openChartDrawer(want);
}

/** Always open at the concise summaries, even after inspecting a different list. */
function openChartDrawer(kind) {
    if (!chartDrawer) return;
    chartDrawerKind = kind === "positions" ? "positions" : "cores";
    chartDrawer.setAttribute("data-kind", chartDrawerKind);
    chartDrawer.scrollTop = 0;
    chartDrawer.querySelector(".drawer-expand").setAttribute("aria-pressed", "false");
    chartDrawerOpen = true;
    setToastCovered(true);
    chartDrawer.hidden = false;
    if (chartDrawerKind === "positions") {
        paintPositionsPanel();
        readPositions();
    }
    hapticSelection();
    syncBackButton();
}

let positionsSeq = 0;

/** Read the open orders for Positions (the Orders tab's own read); the panel repaints with them. */
function readPositions() {
    positionsSeq += 1;
    var seq = positionsSeq;
    api("/api/orders", {}).then(function (res) {
        if (seq !== positionsSeq || res.cancelled) return;
        if (res.ok && res.data && Array.isArray(res.data.orders)) setPayload("orders", res.data);
        paintPositionsPanel();
    });
}

/** Positions: every open order across the cores (read when it opens), each opening its market. */
export function paintPositionsPanel() {
    var box = chartPositionsBox;
    if (!box || !chartDrawerOpen || chartDrawerKind !== "positions") return;
    clear(box);
    var head = box.appendChild(el("div", "coin-drawer-head"));
    head.appendChild(el("h2", "grow", tr("mini_chart_positions")));
    head.appendChild(chartCloseButton(closeChartDrawer));
    var list = payloads.orders && Array.isArray(payloads.orders.orders) ? payloads.orders.orders : [];
    if (!list.length) {
        box.appendChild(el("p", "trade-note positions-empty", tr("mini_chart_positions_empty")));
        return;
    }
    var card = box.appendChild(el("div", "coin-core-card"));
    list.forEach(function (o) {
        var core = o ? Number(o.core) : NaN;
        if (!o || !o.market || !Number.isSafeInteger(core)) return;
        var row = button("coin-core-row positions-row", "", function () {
            closeChartDrawer();
            openMarketTab({ coin: o.coin || o.market, market: o.market, core: core });
        });
        row.setAttribute("data-position", core + "|" + o.market);
        var active = activeTab();
        if (active && active.c === core && active.m === o.market) {
            row.classList.add("hl");
            row.setAttribute("aria-current", "true");
        }
        var name = (o.coin || o.market) + " · " + (o.core_name || String(core));
        var summary = [sideLabel(o.side), o.change_text].filter(Boolean).join(" · ");
        var identity = row.appendChild(el("span", "coin-core-name"));
        identity.append(el("span", "", o.coin || o.market), el("span", "", o.core_name || String(core)));
        row.appendChild(el("span", "coin-core-pnl num " + signClass(o.change_pct), summary));
        row.title = [name, summary, o.volume_text, o.entry_text, o.pnl_text].filter(Boolean).join(" · ");
        row.appendChild(el("span", "drawer-detail", row.title));
        card.appendChild(row);
    });
}

/** Drop the account rows and invalidate outstanding reads when access is revoked. */
export function denyChartDrawer() {
    positionsSeq += 1;
    closeChartDrawer();
    if (chartPositionsBox) clear(chartPositionsBox);
    chartDrawer = null;
}

/** Release the panel and return Back to the chart. */
export function closeChartDrawer() {
    if (!chartDrawerOpen) return;
    chartDrawerOpen = false;
    if (chartDrawer) chartDrawer.hidden = true;
    setToastCovered(false);
    syncBackButton();
}

/**
 * The cores holding this market, and the legend: a panel over the chart of a
 * freshly mounted view. Positions shows every open position in the same place.
 */
export function mountChartDrawer(view) {
    chartDrawer = view.root.querySelector(".trade-stage").appendChild(el("div", "coin-drawer"));
    chartDrawer.setAttribute("data-no-gestures", "");
    chartDrawer.setAttribute("data-kind", chartDrawerKind);
    chartDrawer.hidden = true;
    chartPositionsBox = chartDrawer.appendChild(el("div", "drawer-positions"));
    var drawerHead = chartDrawer.appendChild(el("div", "coin-drawer-head"));
    var drawerClose = chartCloseButton(closeChartDrawer);
    [".coin-here-title", ".coin-cards", ".chart-legend"].forEach(function (sel, n) {
        var node = view.root.querySelector(sel);
        if (!node) return;
        if (n === 0) {
            drawerHead.appendChild(node);
            drawerHead.appendChild(drawerClose);
        } else {
            chartDrawer.appendChild(node);
        }
    });
    var expand = button("drawer-expand", tr("mini_chart_more"), function () {
        expand.setAttribute("aria-pressed", String(expand.getAttribute("aria-pressed") !== "true"));
    });
    chartDrawer.appendChild(expand);
}
