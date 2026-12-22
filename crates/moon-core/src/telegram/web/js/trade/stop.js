// The per-order stop and the fine take: inline controls and the stop sheet.
//
// Owns: nothing; the values live in prefs.js.
// Exports: inlineStop, inlineTakeFine, openStopEditor.
// Must not: repaint the bar by itself: it calls the repaint it is given.

import { viewChart } from "../chart/coin-view.js";
import { el } from "../core/dom.js";
import { pctText } from "../core/format.js";
import { hapticSelection } from "../core/haptics.js";
import { tr } from "../core/i18n.js";
import { prefWrite } from "../core/storage.js";
import { button } from "../ui/button.js";
import { barFrame } from "../ui/frame.js";
import { chartSheet } from "../ui/sheet.js";
import { barSlider } from "../ui/slider.js";
import { STOP_KEY, STOP_MAX, STOP_MIN, TAKE_FINE_KEY, TAKE_FINE_MAX, TAKE_FINE_MIN, TAKE_SEL_KEY, chartStop, chartTakeFine, chartTakeSel, setChartStop, setChartTakeFine, setChartTakeSel, stopPref, takeFinePref } from "./prefs.js";
import { orderTake } from "./presets.js";

/** The stop inline: its switch, its percent slider and the value; the order carries it. `repaint()` redraws the bar. */
export function inlineStop(repaint) {
    var box = el("div", "bar-inline" + (chartStop.on ? " on" : ""));
    box.setAttribute("data-trade", "sl-inline");
    box.setAttribute("role", "group");
    box.setAttribute("aria-label", tr("mini_trade_stop"));
    var value = el("span", "bar-inline-value num", chartStop.on ? pctText(chartStop.pct) : "—");
    var slider = barSlider(STOP_MIN, STOP_MAX, 0.1, chartStop.pct, tr("mini_trade_stop"));
    slider.disabled = !chartStop.on;
    slider.setAttribute("aria-disabled", String(slider.disabled));
    var pill = button("bar-chip bar-inline-switch" + (chartStop.on ? " on" : ""), "SL", function () {
        setChartStop(stopPref({ on: !chartStop.on, pct: chartStop.pct }));
        prefWrite(STOP_KEY, JSON.stringify(chartStop));
        hapticSelection();
        repaint();
    });
    pill.setAttribute("aria-pressed", chartStop.on ? "true" : "false");
    pill.setAttribute("aria-label", tr("mini_trade_stop_use"));
    slider.addEventListener("input", function () {
        setChartStop(stopPref({ on: chartStop.on, pct: Number(slider.value) }));
        value.textContent = pctText(chartStop.pct);
    });
    slider.addEventListener("change", function () {
        prefWrite(STOP_KEY, JSON.stringify(chartStop));
        repaint();
    });
    box.appendChild(pill);
    box.appendChild(slider);
    box.appendChild(value);
    // Its own frame, folded whole with it (fitTradeBar hides the frame).
    var frame = barFrame("sl");
    frame.appendChild(box);
    return frame;
}

/**
 * The fine take inline, as the terminal's fine TP slider: 0.01 % steps below 2 %. Moving it
 * makes it the next order's take and lets go of the picked preset; a preset pick lets go of it.
 */
export function inlineTakeFine(repaint) {
    var box = el("div", "bar-inline" + (chartTakeFine.on ? " on" : ""));
    box.setAttribute("data-trade", "tp-inline");
    box.setAttribute("role", "group");
    box.setAttribute("aria-label", tr("mini_trade_take_fine"));
    box.appendChild(el("span", "bar-inline-label", "TP"));
    var take = orderTake();
    var slider = barSlider(TAKE_FINE_MIN, TAKE_FINE_MAX, 0.01, take != null ? Math.min(TAKE_FINE_MAX, take) : chartTakeFine.pct, tr("mini_trade_take_fine"));
    // A preset above the fine range leaves the thumb at its end: moving it replaces the preset.
    slider.title = tr("mini_trade_take_fine_note");
    var value = el("span", "bar-inline-value num", take != null ? pctText(take) : "—");
    bindTakeFine(slider, value, repaint);
    box.appendChild(slider);
    box.appendChild(value);
    return box;
}

/** Wire a fine-take slider and its read-out: the shared handlers of the bar and the sheet. */
function bindTakeFine(slider, value, repaint) {
    slider.addEventListener("input", function () {
        setChartTakeFine(takeFinePref({ on: true, pct: Number(slider.value) }));
        value.textContent = pctText(chartTakeFine.pct);
    });
    slider.addEventListener("change", function () {
        setChartTakeSel(-1);
        prefWrite(TAKE_SEL_KEY, String(chartTakeSel));
        prefWrite(TAKE_FINE_KEY, JSON.stringify(chartTakeFine));
        // Where a take of that size would sit, for a moment.
        if (viewChart) viewChart.flashTake(chartTakeFine.pct);
        repaint();
    });
}

/** The stop sheet keeps the stop preference and the precise take independently editable. */
export function openStopEditor(repaint) {
    chartSheet(tr("mini_trade_stop"), function (body) {
        var row = body.appendChild(el("div", "row spread settings-row"));
        row.appendChild(el("div", "settings-label grow", tr("mini_trade_stop_use")));
        var options = row.appendChild(el("div", "mode-options"));
        var caption = body.appendChild(el("div", "settings-caption", tr("mini_trade_stop_core")));
        var slider = document.createElement("input");
        var line = el("div", "stop-line");
        /** Keep the selected segment, the core note and slider in sync without losing focus. */
        function syncStop() {
            for (var option of options.children) {
                var active = option.hasAttribute("data-stop-on") === chartStop.on;
                option.classList.toggle("on", active);
                option.setAttribute("aria-pressed", String(active));
            }
            slider.disabled = !chartStop.on;
            slider.setAttribute("aria-disabled", String(slider.disabled));
            line.hidden = !chartStop.on;
            caption.hidden = chartStop.on;
        }
        [true, false].forEach(function (on) {
            var option = button("mode-option", tr(on ? "mini_settings_on" : "mini_settings_off"), function () {
                if (on === chartStop.on) return;
                setChartStop(stopPref({ on: on, pct: chartStop.pct }));
                prefWrite(STOP_KEY, JSON.stringify(chartStop));
                hapticSelection();
                syncStop();
                repaint();
            });
            option.setAttribute(on ? "data-stop-on" : "data-stop-off", "");
            options.appendChild(option);
        });
        syncStop();
        slider.type = "range";
        slider.min = String(STOP_MIN);
        slider.max = String(STOP_MAX);
        slider.step = "0.1";
        slider.value = String(chartStop.pct);
        slider.className = "stop-slider";
        slider.setAttribute("aria-label", tr("mini_trade_stop"));
        slider.setAttribute("data-stop-pct", "");
        var value = el("span", "stop-value num", pctText(chartStop.pct));
        slider.addEventListener("input", function () {
            setChartStop(stopPref({ on: chartStop.on, pct: Number(slider.value) }));
            value.textContent = pctText(chartStop.pct);
        });
        slider.addEventListener("change", function () {
            prefWrite(STOP_KEY, JSON.stringify(chartStop));
            repaint();
        });
        line.appendChild(slider);
        line.appendChild(value);
        body.appendChild(line);
        // The fine take, for a bar too narrow to show it inline.
        var fineHead = el("div", "settings-label grow", tr("mini_trade_take_fine"));
        var fineLine = el("div", "stop-line");
        var take = orderTake();
        var fine = document.createElement("input");
        fine.type = "range";
        fine.min = String(TAKE_FINE_MIN);
        fine.max = String(TAKE_FINE_MAX);
        fine.step = "0.01";
        fine.value = String(take != null ? Math.min(TAKE_FINE_MAX, take) : chartTakeFine.pct);
        fine.hidden = true;
        fine.setAttribute("aria-label", tr("mini_trade_take_fine"));
        fine.setAttribute("data-take-fine", "");
        var fineValue = el("span", "stop-value num", take != null ? pctText(take) : "—");
        bindTakeFine(fine, fineValue, repaint);
        /** Reuse the range's decimal rounding, limits and preference handlers for each step. */
        function step(delta) {
            var control = button("preset-chip", delta < 0 ? "−" : "+", function () {
                var before = fine.value;
                if (delta < 0) fine.stepDown();
                else fine.stepUp();
                // A preset can exceed the slider maximum. A no-op must leave it selected.
                if (fine.value === before) return;
                fine.dispatchEvent(new Event("input"));
                fine.dispatchEvent(new Event("change"));
            });
            control.disabled = take != null && take > TAKE_FINE_MAX;
            control.setAttribute("aria-disabled", String(control.disabled));
            return control;
        }
        var steps = el("div", "mode-options");
        steps.append(step(-1), step(1));
        fineLine.append(fineHead, fine, fineValue, steps);
        body.appendChild(fineLine);
        body.appendChild(el("div", "settings-caption", tr("mini_trade_take_fine_note")));
    });
}
