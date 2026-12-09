// The panel over the chart: the cores on this market, or every open position (П).
//
// Owns: whether it is open, what it shows, and its nodes.
// Exports: mountChartDrawer, toggleChartDrawer, closeChartDrawer, resetChartDrawer,
//   paintPositionsPanel, chartDrawerShown, chartDrawerOpen / chartDrawerKind (read-only).
// Must not: open a market itself: market-link.js does.

import { api } from "../../core/api.js";
import { clear, el } from "../../core/dom.js";
import { sideLabel } from "../../core/format.js";
import { hapticSelection } from "../../core/haptics.js";
import { tr } from "../../core/i18n.js";
import { current } from "../../core/nav.js";
import { payloads, setPayload } from "../../core/store.js";
import { tradePanelBox } from "../../trade/bar.js";
import { button } from "../../ui/button.js";
import { openMarketTab } from "../market-link.js";
import { sections, syncBackButton } from "../shell.js";

/** True while the Chart tab shows its panel over the chart: Back closes it. */
export function chartDrawerShown() {
    return current === "chart" && chartDrawerOpen;
}

// The cores-on-this-market panel over the chart: open or not, and its box.
export let chartDrawerOpen = false;

// What the panel shows: "cores" (the cores on this market) or "positions" (П, every open
// position across the cores).
export let chartDrawerKind = "cores";

let chartDrawer = null;

let chartPositionsBox = null;

/** Forget an open panel without painting: a new market view mounts its own (mountChartDrawer). */
export function resetChartDrawer() {
    chartDrawerOpen = false;
}

/** Open the panel over the chart with `kind`, or close it when it already shows that. */
export function toggleChartDrawer(kind) {
    var want = kind === "positions" ? "positions" : "cores";
    if (chartDrawerOpen && chartDrawerKind === want) closeChartDrawer();
    else openChartDrawer(want);
}

function openChartDrawer(kind) {
    if (!chartDrawer) return;
    chartDrawerKind = kind === "positions" ? "positions" : "cores";
    chartDrawer.setAttribute("data-kind", chartDrawerKind);
    chartDrawerOpen = true;
    chartDrawer.hidden = false;
    if (chartDrawerKind === "positions") {
        paintPositionsPanel();
        readPositions();
    }
    hapticSelection();
    paintDrawerButton();
    syncBackButton();
}

let positionsSeq = 0;

/** Read the open orders for П (the Orders tab's own read); the panel repaints with them. */
function readPositions() {
    positionsSeq += 1;
    var seq = positionsSeq;
    api("/api/orders", {}).then(function (res) {
        if (seq !== positionsSeq || res.cancelled) return;
        if (res.ok && res.data && Array.isArray(res.data.orders)) setPayload("orders", res.data);
        paintPositionsPanel();
    });
}

/** П: every open order across the cores (read when it opens), each opening its market. */
export function paintPositionsPanel() {
    var box = chartPositionsBox;
    if (!box || !chartDrawerOpen || chartDrawerKind !== "positions") return;
    clear(box);
    var head = box.appendChild(el("div", "coin-drawer-head"));
    head.appendChild(el("h2", "grow", tr("mini_chart_positions")));
    head.appendChild(button("cmd text-btn sheet-close", tr("mini_close"), closeChartDrawer));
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
        var body = row.appendChild(el("span", "grow"));
        var top = body.appendChild(el("span", "coin-core-name"));
        top.appendChild(el("b", "", o.coin || o.market));
        top.appendChild(document.createTextNode(" · " + (o.core_name || String(core))));
        var line = body.appendChild(el("span", "coin-order"));
        line.appendChild(el("span", "badge order-side " + (o.side === "sell" ? "neg" : "pos"), sideLabel(o.side === "sell" ? "sell" : "buy")));
        if (o.volume_text) line.appendChild(el("span", "num", o.volume_text));
        if (o.entry_text) line.appendChild(el("span", "num", o.entry_text));
        row.appendChild(el("span", "num " + (o.pnl_sign > 0 ? "pos" : o.pnl_sign < 0 ? "neg" : ""), o.pnl_text || "—"));
        card.appendChild(row);
    });
}

export function closeChartDrawer() {
    if (!chartDrawerOpen) return;
    chartDrawerOpen = false;
    if (chartDrawer) chartDrawer.hidden = true;
    paintDrawerButton();
    syncBackButton();
}

function paintDrawerButton() {
    var b = tradePanelBox && tradePanelBox.querySelector('[data-trade="cores"]');
    var cores = chartDrawerOpen && chartDrawerKind === "cores";
    if (b) {
        b.setAttribute("aria-expanded", cores ? "true" : "false");
        b.classList.toggle("on", cores);
    }
    // П sits in the market strip, on top or in the side panel: both inside the Chart tab.
    var p = sections.chart && sections.chart.querySelector('.market-tabs [data-trade="positions"]');
    var held = chartDrawerOpen && chartDrawerKind === "positions";
    if (p) {
        p.setAttribute("aria-expanded", held ? "true" : "false");
        p.classList.toggle("on", held);
    }
}

/**
 * The cores holding this market, the legend and the source: a panel over the chart of a
 * freshly mounted view. П shows every open position in the same place.
 */
export function mountChartDrawer(view) {
    chartDrawer = view.root.appendChild(el("div", "coin-drawer"));
    chartDrawer.setAttribute("data-no-gestures", "");
    chartDrawer.setAttribute("data-kind", chartDrawerKind);
    chartDrawer.hidden = true;
    chartPositionsBox = chartDrawer.appendChild(el("div", "drawer-positions"));
    var drawerHead = chartDrawer.appendChild(el("div", "coin-drawer-head"));
    var drawerClose = button("cmd text-btn sheet-close", tr("mini_close"), closeChartDrawer);
    [".coin-here-title", ".coin-here-hint", ".coin-cards", ".chart-legend", ".chart-provenance"].forEach(function (sel, n) {
        var node = view.root.querySelector(sel);
        if (!node) return;
        if (n === 0) {
            drawerHead.appendChild(node);
            drawerHead.appendChild(drawerClose);
        } else {
            chartDrawer.appendChild(node);
        }
    });
}
