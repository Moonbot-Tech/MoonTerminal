// More sheet shared by the shell and Chart. Exports openMore with optional chart-only rows.
// Owns placement of the one native action and its status, never the request itself.

import { el } from "../core/dom.js";
import { tr } from "../core/i18n.js";
import { current } from "../core/nav.js";
import { button, chartIcon } from "./button.js";
import { chartSheet, closeSheet, onSheetReset } from "./sheet.js";
import { paintUpdated } from "./updated.js";

const more = document.getElementById("app-more");
const fullscreen = document.getElementById("app-fullscreen");
const parking = fullscreen.parentNode;
const feedback = document.getElementById("fullscreen-status");
const stack = feedback.parentNode;

/** Restore both nodes even when the next sheet replaces this one directly. */
onSheetReset(function () {
    if (fullscreen.parentNode === parking) return;
    parking.appendChild(fullscreen);
    stack.appendChild(feedback);
    more.setAttribute("aria-expanded", "false");
    paintUpdated();
});

/** The chart can insert market controls before Settings and mode controls before the clock. */
export function openMore(settings, chart, destination) {
    chartSheet(tr("mini_chart_more"), function (body) {
        body.classList.add("chart-more-grid");
        if (!chart) {
            body.classList.add("shell-more");
            more.setAttribute("aria-expanded", "true");
        }
        body.before(feedback);
        /** Dismiss before navigating so focus can move to the destination. */
        function item(kind, label, value, run) {
            var row = button("chart-shortcut", label, function () {
                closeSheet();
                run();
            });
            row.dataset.shortcut = kind;
            if (kind === "settings" && destination) {
                var name = el("span", "", label);
                name.appendChild(el("small", "", destination));
                row.replaceChildren(name, chartIcon("next"));
            } else row.append(el("span", "num", value), chartIcon("next"));
            body.appendChild(row);
        }
        if (chart) chart.before(body, item);
        if (current !== "settings") item("settings", tr("mini_tab_settings"), "", settings);
        fullscreen.dataset.pending = tr("mini_fullscreen_pending");
        body.appendChild(fullscreen);
        if (chart) chart.after(body);
        if (!chart || chart.market) {
            body.appendChild(el("div", "chart-updated"));
            paintUpdated();
        }
    });
}
