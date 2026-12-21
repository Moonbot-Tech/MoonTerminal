// Chart shortcuts for the current market, the settings categories and the Telegram window.
//
// Owns: the market-specific rows in More. Exports: openChartMore.
// Must not: infer trade permissions or manage fullscreen requests.

import { viewLive } from "../../chart/coin-view.js";
import { tr } from "../../core/i18n.js";
import { modeChoices, paintScaleButton } from "../../trade/bar.js";
import { chartMarket, chartViewOnly } from "../../trade/market.js";
import { activeTab, scaleOf, tabKey } from "../../trade/prefs.js";
import { openScaleMenu, scaleText } from "../../trade/scale.js";
import { openMore } from "../../ui/more.js";
import { selectTab } from "../shell.js";
import { toggleChartDrawer } from "./drawer.js";

/** Only show shortcuts that apply to the currently mounted view and permissions. */
export function openChartMore(settings) {
    var t = activeTab();
    var trade = t && !chartViewOnly() && chartMarket !== "missing";
    openMore(function () { selectTab("settings"); settings(null); }, {
        market: t,
        before(body, item) {
            if (trade) {
                body.appendChild(modeChoices(false));
                item("scale", tr("mini_chart_scale"), scaleText(scaleOf(tabKey(t))), function () { openScaleMenu(paintScaleButton); });
            }
            if (!t) return;
            if (viewLive && !viewLive.stopped) {
                var count = new Set(Array.from(document.querySelectorAll(".coin-drawer [data-core]"), function (row) { return row.dataset.core; })).size;
                item("cores", tr("mini_coin_here"), count || "", function () { toggleChartDrawer("cores"); });
                item("positions", tr("mini_chart_positions"), "", function () { toggleChartDrawer("positions"); });
            }
            item("layers", tr("mini_chart_layers"), "", function () { selectTab("settings"); settings("chart"); });
        },
        after(body) {
            if (trade) body.appendChild(modeChoices(true));
        }
    });
}
