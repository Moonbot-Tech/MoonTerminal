// The price scale choices: inline steps and the scale sheet.
//
// Owns: nothing.
// Exports: inlineScale, scaleText, openScaleMenu.
// Must not: repaint the bar by itself: it calls the repaint it is given.

import { viewChart } from "../chart/coin-view.js";
import { SCALE_CHOICES } from "../chart/constants.js";
import { el } from "../core/dom.js";
import { hapticSelection } from "../core/haptics.js";
import { tr } from "../core/i18n.js";
import { button } from "../ui/button.js";
import { chartSheet, closeSheet } from "../ui/sheet.js";
import { activeTab, scaleOf, setChartScale, setChartView, tabKey } from "./prefs.js";

/** The scale steps inline, beside the scale chip: the same choices its sheet offers. `repaint()` redraws the bar. */
export function inlineScale(t, repaint) {
    var box = el("div", "bar-group bar-frame f-scale");
    box.setAttribute("data-frame", "scale");
    box.setAttribute("data-trade", "scale-inline");
    box.setAttribute("role", "group");
    box.setAttribute("aria-label", tr("mini_chart_scale"));
    appendChoices(box, t, scaleOf(tabKey(t)), repaint, false);
    return box;
}

function appendChoices(box, t, now, repaint, sheet) {
    SCALE_CHOICES.forEach(function (v) {
        var on = v === now;
        var label = sheet && v === 0 ? tr("mini_chart_scale_auto") : scaleText(v);
        var b = button("preset-chip" + (on ? " on" : ""), label, function () {
            setChartScale(tabKey(t), v);
            setChartView({ scale: v });
            hapticSelection();
            if (sheet) closeSheet();
            repaint();
            if (viewChart) {
                viewChart.fitY();
                viewChart.draw();
            }
        });
        b.setAttribute("aria-pressed", on ? "true" : "false");
        b.setAttribute(sheet ? "data-scale" : "data-scale-inline", String(v));
        box.appendChild(b);
    });
}

/**
 * The scale as the bar shows it: "A" for the fitted range, else the percentage kept short —
 * whole from 10 % up, two significant digits below — so a pinched 14.09 % reads "14%" and the
 * chip stays the width of a step.
 */
export function scaleText(pct) {
    if (!(pct > 0)) return "A";
    return String(pct >= 10 ? Math.round(pct) : Number(pct.toPrecision(2))) + tr("mini_unit_pct");
}

/**
 * The scale menu: "A" or a share of the price; the choice is this market's and the default.
 * `repaintScale()` redraws the bar's scale chip after a pick.
 */
export function openScaleMenu(repaintScale) {
    var t = activeTab();
    if (!t) return;
    var now = scaleOf(tabKey(t));
    chartSheet(tr("mini_chart_scale"), function (body) {
        body.appendChild(el("p", "settings-caption", tr("mini_chart_scale_note")));
        var grid = el("div", "lev-grid");
        appendChoices(grid, t, now, repaintScale, true);
        body.appendChild(grid);
    });
}
