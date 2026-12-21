// Chart shortcuts for the current market, the settings categories and the Telegram window.
//
// Owns: the More sheet. Exports: openChartMore.
// Must not: infer trade permissions or manage fullscreen requests.

import { viewLive } from "../../chart/coin-view.js";
import { el } from "../../core/dom.js";
import { tr } from "../../core/i18n.js";
import { modeChoices, paintScaleButton } from "../../trade/bar.js";
import { chartMarket, chartViewOnly } from "../../trade/market.js";
import { activeTab, scaleOf, tabKey } from "../../trade/prefs.js";
import { openScaleMenu, scaleText } from "../../trade/scale.js";
import { button, chartIcon } from "../../ui/button.js";
import { chartSheet, closeSheet, onSheetReset } from "../../ui/sheet.js";
import { selectTab } from "../shell.js";
import { toggleChartDrawer } from "./drawer.js";

// Borrow the bound Telegram button. Native exits, timeouts and unsupported clients keep
// one source of truth, including when a sheet is dismissed during a request.
const fullscreen = document.getElementById("app-fullscreen");
const headerRow = fullscreen.parentNode;
onSheetReset(function () {
    if (fullscreen.parentNode !== headerRow) headerRow.appendChild(fullscreen);
});

/** Only show shortcuts that apply to the currently mounted view and permissions. */
export function openChartMore(settings) {
    var t = activeTab();
    var trade = t && !chartViewOnly() && chartMarket !== "missing";
    chartSheet(tr("mini_chart_more"), function (body) {
        body.classList.add("chart-more-grid");
        /** Close the modal before navigating or opening a panel above the plot. */
        function item(kind, label, value, run) {
            var row = button("chart-shortcut", label, function () {
                closeSheet();
                run();
            });
            row.setAttribute("data-shortcut", kind);
            row.append(el("span", "num", value), chartIcon("next"));
            body.appendChild(row);
        }
        if (trade) {
            body.appendChild(modeChoices(false));
            item("scale", tr("mini_chart_scale"), scaleText(scaleOf(tabKey(t))), function () { openScaleMenu(paintScaleButton); });
        }
        if (t && viewLive && !viewLive.stopped) {
            var count = new Set(Array.from(document.querySelectorAll(".coin-drawer [data-core]"), function (row) { return row.dataset.core; })).size;
            item("cores", tr("mini_coin_here"), count || "", function () { toggleChartDrawer("cores"); });
            item("positions", tr("mini_chart_positions"), "", function () { toggleChartDrawer("positions"); });
        }
        if (t) {
            item("layers", tr("mini_chart_layers"), "", function () { selectTab("settings"); settings("chart"); });
        }
        item("settings", tr("mini_tab_settings"), "", function () { selectTab("settings"); settings(null); });
        fullscreen.setAttribute("data-pending", tr("mini_fullscreen_pending"));
        body.appendChild(fullscreen);
        if (trade) body.appendChild(modeChoices(true));
        var updated = document.getElementById("app-updated");
        if (t && !updated.hidden) body.appendChild(el("div", "chart-updated", tr("mini_updated") + " " + updated.title));
    });
}
