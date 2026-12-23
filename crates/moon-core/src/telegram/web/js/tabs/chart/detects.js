// The detect column beside the chart on a wide screen.
//
// Owns: its node, its poll and the last rows.
// Exports: mountChartDetects, syncChartDetects, dropChartDetects.
// Must not: poll while hidden: syncChartDetects stops it.

import { viewLive } from "../../chart/coin-view.js";
import { POLL_MS, api } from "../../core/api.js";
import { clear, el } from "../../core/dom.js";
import { finiteNumber } from "../../core/format.js";
import { tr, trf } from "../../core/i18n.js";
import { current } from "../../core/nav.js";
import { afterPress } from "../../core/press.js";
import { payloads } from "../../core/store.js";
import { pageVisible } from "../../core/telegram.js";
import { activeTab, chartLayers } from "../../trade/prefs.js";
import { button } from "../../ui/button.js";
import { detectCoreId, detectsAddToChart, detectsNow, syncDetectsClock } from "../detects.js";
import { openMarketTab } from "../market-link.js";

// The detect cards beside the chart, on a screen wide enough for them (moon-mobile's panel).
let chartDetectsBox = null;

let chartDetectsTimer = null;

let chartDetectsBusy = false;

let chartDetectsRows = [];

/** Forget the detect column: the market view it stood beside went. */
export function dropChartDetects() {
    chartDetectsBox = null;
}

/** Put the detect column in `chartBody`, beside the freshly mounted chart; CSS shows it on wide screens. */
export function mountChartDetects(chartBody) {
    if (chartDetectsBox && chartDetectsBox.parentNode) chartDetectsBox.parentNode.removeChild(chartDetectsBox);
    chartDetectsBox = el("aside", "chart-detects");
    chartDetectsBox.setAttribute("data-no-gestures", "");
    chartDetectsBox.setAttribute("aria-label", tr("mini_tab_detects"));
    chartBody.classList.add("with-detects");
    chartBody.appendChild(chartDetectsBox);
    paintChartDetects();
    syncChartDetects();
}

/** Read the detects while the column is on screen, every POLL_MS; stop when it is not. */
export function syncChartDetects() {
    var shown = !!(chartDetectsBox && chartDetectsBox.isConnected && chartDetectsBox.offsetParent && current === "chart" && pageVisible());
    if (!shown) {
        if (chartDetectsTimer) clearTimeout(chartDetectsTimer);
        chartDetectsTimer = null;
        return;
    }
    if (chartDetectsTimer || chartDetectsBusy) return;
    chartDetectsTimer = setTimeout(readChartDetects, 0);
}

function readChartDetects() {
    chartDetectsTimer = null;
    if (!(chartDetectsBox && chartDetectsBox.offsetParent && current === "chart" && pageVisible())) return;
    chartDetectsBusy = true;
    api("/api/detects", { show_add_to_chart: detectsAddToChart }).then(function (res) {
        chartDetectsBusy = false;
        if (!res.cancelled && res.ok && res.data && Array.isArray(res.data.detects)) {
            chartDetectsRows = res.data.detects;
            syncDetectsClock(res.data);
        }
        if (chartDetectsBox) afterPress(chartDetectsBox, paintChartDetects);
        if (chartDetectsTimer) clearTimeout(chartDetectsTimer);
        chartDetectsTimer = setTimeout(readChartDetects, POLL_MS);
    });
}

/**
 * The column: the shown market and core on top, then one card per live detect (the newest per
 * core and market), full or compact as Settings → Chart says. A card opens its market.
 */
function paintChartDetects() {
    var box = chartDetectsBox;
    if (!box) return;
    clear(box);
    var t = activeTab();
    var head = box.appendChild(el("div", "chart-detects-head"));
    head.appendChild(el("b", "", t ? t.n : ""));
    if (t) head.appendChild(el("span", "chart-detects-core", coreNameOf(t.c)));
    var now = detectsNow();
    var seen = {};
    var alive = chartDetectsRows.filter(function (d) {
        if (!d || !finiteNumber(d.time_ms) || !finiteNumber(d.ttl_ms) || d.time_ms + d.ttl_ms <= now) return false;
        var key = String(d.core) + ":" + String(d.market);
        if (seen[key]) return false;
        seen[key] = true;
        return true;
    });
    box.setAttribute("data-count", String(alive.length));
    if (!alive.length) {
        box.appendChild(el("p", "chart-detects-empty", tr("mini_chart_detects_empty")));
        return;
    }
    alive.forEach(function (d) {
        var core = detectCoreId(d.core);
        var card = button("chart-detect detect-" + (d.is_alert ? "alert" : d.is_short ? "short" : "long"), "", function () {
            if (core != null && d.market) openMarketTab({ coin: d.coin || d.market, market: d.market, core: core });
        });
        card.disabled = core == null || !d.market;
        var top = card.appendChild(el("span", "chart-detect-top"));
        top.appendChild(el("b", "", d.coin || d.market || ""));
        top.appendChild(el("span", "chart-detect-left num", trf("mini_chart_detect_left", { s: Math.max(0, Math.ceil((d.time_ms + d.ttl_ms - now) / 1000)) })));
        var mid = card.appendChild(el("span", "chart-detect-mid"));
        if (d.kind_label) mid.appendChild(el("span", "detect-kind", d.kind_label));
        if (d.core_name) mid.appendChild(el("span", "chart-detect-core", d.core_name));
        if (!chartLayers.compact) {
            if (d.strat_name) card.appendChild(el("span", "chart-detect-strat", d.strat_name));
            if (d.text) card.appendChild(el("span", "chart-detect-text", d.text));
        }
        box.appendChild(card);
    });
}

/** A core's name from the cores read or the chart's own, or its id. */
function coreNameOf(id) {
    var list = payloads.cores && Array.isArray(payloads.cores.cores) ? payloads.cores.cores : [];
    var held = viewLive && viewLive.data && Array.isArray(viewLive.data.positions) ? viewLive.data.positions : [];
    var i;
    for (i = 0; i < list.length; i++) if (list[i].id === id) return list[i].name || String(id);
    for (i = 0; i < held.length; i++) if (String(held[i].core) === String(id) && held[i].core_name) return held[i].core_name;
    return String(id);
}
