// Size and take presets: the chip, the picked take, and the preset editor sheet.
//
// Owns: the last chip tap (for the double tap) and the selection it cleared.
// Exports: presetChip, takePresetPicked, orderTake, editPreset.
// Must not: repaint the bar by itself: editPreset calls the repaint it is given.

import { CHART_DOUBLE_TAP_MS } from "../chart/constants.js";
import { el } from "../core/dom.js";
import { inputNumber, shortNumber } from "../core/format.js";
import { hapticSelection } from "../core/haptics.js";
import { tr, trf } from "../core/i18n.js";
import { prefWrite } from "../core/storage.js";
import { button } from "../ui/button.js";
import { chartSheet, closeSheet } from "../ui/sheet.js";
import { SIZES_KEY, SIZE_MAX, SIZE_SEL_KEY, TAKES_KEY, TAKE_FINE_KEY, TAKE_MAX, TAKE_SEL_KEY, chartSizeSel, chartSizes, chartTakeFine, chartTakeSel, chartTakes, setChartSizeSel, setChartTakeFine, setChartTakeSel, storePresets, takeFinePref } from "./prefs.js";

// A preset chip held this long opens its editor.
const PRESET_HOLD_MS = 500;

// The last preset tap, by chip id: a pick repaints the panel, so the second tap of a double
// tap lands on a new chip and must find the first one here.
let presetTap = { id: "", at: 0 };

/** The present choice as a function that puts it back, the fine take a cleared preset drops included. */
function keepSelection() {
    var size = chartSizeSel;
    var take = chartTakeSel;
    var fine = chartTakeFine;
    return function () {
        setChartSizeSel(size);
        prefWrite(SIZE_SEL_KEY, String(size));
        setChartTakeSel(take);
        prefWrite(TAKE_SEL_KEY, String(take));
        setChartTakeFine(fine);
        prefWrite(TAKE_FINE_KEY, JSON.stringify(fine));
    };
}

/**
 * One preset chip `id`: a tap selects (or clears), a hold or a double tap edits its value.
 * `repaint()` redraws the chips once a double tap has put back what its first tap cleared.
 */
export function presetChip(id, text, on, below, onPick, onEdit, repaint) {
    var chip = button("preset-chip" + (on ? " on" : "") + (below ? " below" : ""), text, function () {});
    chip.setAttribute("aria-pressed", on ? "true" : "false");
    var hold = null;
    var held = false;
    function stop() {
        if (hold) clearTimeout(hold);
        hold = null;
    }
    chip.addEventListener("pointerdown", function () {
        held = false;
        stop();
        hold = setTimeout(function () {
            hold = null;
            held = true;
            hapticSelection();
            onEdit();
        }, PRESET_HOLD_MS);
    });
    chip.addEventListener("pointerup", stop);
    chip.addEventListener("pointercancel", stop);
    chip.addEventListener("pointerleave", stop);
    chip.addEventListener("contextmenu", function (e) { e.preventDefault(); });
    chip.addEventListener("click", function () {
        if (held) {
            held = false;
            return;
        }
        var now = Date.now();
        if (presetTap.id === id && now - presetTap.at <= CHART_DOUBLE_TAP_MS) {
            // The second tap of a double tap edits. The first one already picked the chip, or
            // cleared a picked one, which an edit must not do.
            var restore = presetTap.restore;
            presetTap = { id: "", at: 0 };
            if (restore) {
                restore();
                repaint();
            }
            onEdit();
            return;
        }
        presetTap = { id: id, at: now, restore: on ? keepSelection() : null };
        onPick();
    });
    return chip;
}

/**
 * A take preset was picked or cleared, from the bar or its sheet: the preset replaces the fine
 * take, and clearing the preset then leaves no take at all — never the old fine one revived.
 */
export function takePresetPicked() {
    if (!chartTakeFine.on) return;
    setChartTakeFine(takeFinePref({ on: false, pct: chartTakeFine.pct }));
    prefWrite(TAKE_FINE_KEY, JSON.stringify(chartTakeFine));
}

/** The effective take of the next order: the picked preset, else the fine take when on. */
export function orderTake() {
    if (chartTakeSel >= 0) return chartTakes[chartTakeSel];
    return chartTakeFine.on ? chartTakeFine.pct : null;
}

/**
 * Edit one size or take preset in a small sheet; a positive number within bounds saves.
 * `repaint()` redraws the bar after a pick or a save.
 */
export function editPreset(kind, index, repaint) {
    var list = kind === "size" ? chartSizes : chartTakes;
    var label = tr(kind === "size" ? "mini_trade_edit_size" : "mini_trade_edit_take");
    var unit = kind === "size" ? "$" : tr("mini_unit_pct");
    // All six, each with its value: the bar shows only those it has room for.
    chartSheet(label, function (body) {
        var inputs = [];
        var rows = el("div", "preset-rows");
        list.forEach(function (v, i) {
            var row = rows.appendChild(el("label", "preset-row"));
            var sel = kind === "size" ? chartSizeSel : chartTakeSel;
            var pick = button("preset-chip" + (i === sel ? " on" : ""), String(i + 1), function () {
                if (kind === "size") {
                    setChartSizeSel(chartSizeSel === i ? -1 : i);
                    prefWrite(SIZE_SEL_KEY, String(chartSizeSel));
                    prefWrite(SIZES_KEY, JSON.stringify(chartSizes));
                } else {
                    setChartTakeSel(chartTakeSel === i ? -1 : i);
                    prefWrite(TAKE_SEL_KEY, String(chartTakeSel));
                    prefWrite(TAKES_KEY, JSON.stringify(chartTakes));
                    takePresetPicked();
                }
                hapticSelection();
                var now = kind === "size" ? chartSizeSel : chartTakeSel;
                Array.prototype.forEach.call(rows.querySelectorAll(".preset-chip"), function (c, n) {
                    c.classList.toggle("on", n === now);
                    c.setAttribute("aria-pressed", n === now ? "true" : "false");
                });
                repaint();
            });
            pick.setAttribute("aria-pressed", i === sel ? "true" : "false");
            pick.setAttribute("aria-label", trf("mini_trade_preset_pick", { n: i + 1 }));
            pick.setAttribute("data-preset-pick", String(i));
            row.appendChild(pick);
            var input = document.createElement("input");
            input.type = "text";
            input.setAttribute("inputmode", "decimal");
            input.setAttribute("autocomplete", "off");
            input.className = "settings-input";
            input.value = shortNumber(v);
            input.setAttribute("aria-label", label + " " + (i + 1));
            input.setAttribute(i === index ? "data-preset-input" : "data-preset-other", String(i));
            row.appendChild(input);
            row.appendChild(el("span", "preset-unit", unit));
            inputs.push(input);
        });
        body.appendChild(rows);
        var err = body.appendChild(el("p", "trade-note neg", tr("mini_trade_edit_bad")));
        err.hidden = true;
        var save = button("retry", tr("mini_trade_save"), function () {
            var max = kind === "size" ? SIZE_MAX : TAKE_MAX;
            var next = [];
            var bad = false;
            inputs.forEach(function (input) {
                var n = inputNumber(input.value);
                var ok = n != null && n > 0 && n <= max;
                input.setAttribute("aria-invalid", ok ? "false" : "true");
                if (!ok) bad = true;
                next.push(n);
            });
            if (bad) {
                err.hidden = false;
                return;
            }
            storePresets(list, next);
            prefWrite(kind === "size" ? SIZES_KEY : TAKES_KEY, JSON.stringify(list));
            hapticSelection();
            closeSheet();
            repaint();
        });
        save.setAttribute("data-preset-save", "");
        body.appendChild(save);
        inputs.forEach(function (input) {
            input.addEventListener("keydown", function (e) { if (e.key === "Enter") save.click(); });
        });
        if (inputs[index]) inputs[index].focus({ preventScroll: true });
    });
}
