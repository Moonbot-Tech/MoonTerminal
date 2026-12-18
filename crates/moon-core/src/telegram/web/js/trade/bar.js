// The trade bar over the chart: sizes, leverage, takes, the stop, the scale, the mode and the cores
// chip, fitted to one row.
//
// Owns: its node, the fitted runs and its size watch.
// Exports: paintTradePanel, watchTradeBar, paintScaleButton, tradePanelBox (read-only),
//   setTradePanelBox and setTradeBarHost.
// Must not: import the Chart tab: the tab's side comes in through setTradeBarHost.

import { viewChart } from "../chart/coin-view.js";
import { clear, el } from "../core/dom.js";
import { finiteNumber, pctText, shortNumber } from "../core/format.js";
import { hapticSelection } from "../core/haptics.js";
import { tr } from "../core/i18n.js";
import { uiPx } from "../core/scale.js";
import { prefWrite } from "../core/storage.js";
import { webapp } from "../core/telegram.js";
import { button } from "../ui/button.js";
import { barFrame } from "../ui/frame.js";
import { chartSheet, closeSheet } from "../ui/sheet.js";
import { chartMarket, chartViewOnly } from "./market.js";
import { sendChartWrite, tradeReady } from "./order.js";
import { SIZES_KEY, SIZE_SEL_KEY, TAKES_KEY, TAKE_SEL_KEY, activeTab, chartSizeSel, chartSizes, chartStop, chartTakeFine, chartTakeSel, chartTakes, chartView, scaleOf, setChartSizeSel, setChartTakeSel, setChartView, tabKey } from "./prefs.js";
import { editPreset, presetChip, takePresetPicked } from "./presets.js";
import { inlineScale, openScaleMenu, scaleText } from "./scale.js";
import { inlineStop, inlineTakeFine, openStopEditor } from "./stop.js";

const LEVERAGES = [1, 2, 3, 5, 10, 15, 20, 25, 50, 75, 100, 125];

// The bar's node in the Chart tab (setTradePanelBox).
export let tradePanelBox = null;

/** Make `box` the bar's node; the Chart tab builds it once. */
export function setTradePanelBox(box) {
    tradePanelBox = box;
}

// What the bar needs from the tab around it, installed by that tab (setTradeBarHost):
// `drawer()` the open panel's kind or null, `toggleDrawer(kind)`, `paintNotes()` the notes over
// the chart, `paintStage()` the trade buttons, which follow every bar paint.
let barHost = {
    drawer: function () { return null; },
    toggleDrawer: function () {},
    paintNotes: function () {},
    paintStage: function () {}
};

/** Install the tab's side of the bar. */
export function setTradeBarHost(host) {
    barHost = host;
}

/**
 * The top bar, one row: as many sizes and takes as fit (fitTradeBar), leverage on futures; the
 * scale, the stop, the mode and the cores panel at the right end. The market picker and П sit
 * in the strip above, or alongside a short chart. A chat that may only watch gets the market's name and the cores panel
 * alone. The notes go over the chart.
 */
export function paintTradePanel() {
    var box = tradePanelBox;
    if (!box) return;
    // A repaint (a pick, a market read) keeps the bar where the user scrolled it.
    var oldBar = box.querySelector(".bar-scroll");
    var scrolled = oldBar ? oldBar.scrollLeft : 0;
    clear(box);
    var t = activeTab();
    var watch = chartViewOnly();
    var bar = box.appendChild(el("div", "bar-scroll"));
    var tools = box.appendChild(el("div", "bar-tools"));
    if (watch || !t) bar.appendChild(el("span", "bar-market", t ? t.n : ""));
    var coresFrame = null;
    if (t) {
        var cores = button("bar-chip bar-cores" + (barHost.drawer() === "cores" ? " on" : ""), tr("mini_tab_cores"), function () { barHost.toggleDrawer("cores"); });
        cores.setAttribute("data-trade", "cores");
        cores.setAttribute("aria-label", tr("mini_coin_here"));
        cores.setAttribute("aria-expanded", barHost.drawer() ? "true" : "false");
        coresFrame = tools.appendChild(barFrame("cores"));
        coresFrame.appendChild(cores);
    }
    barHost.paintNotes();
    if (!t || watch || chartMarket === "missing") {
        barHost.paintStage();
        return;
    }
    // Restored once the chips are in, after this function's appends below.
    requestAnimationFrame(function () { if (bar.isConnected) bar.scrollLeft = scrolled; });
    // Scale, then the stop with the mode, stay at the right end before the cores, each group
    // in its own frame.
    var scale = button("bar-chip scale-chip", scaleText(scaleOf(tabKey(t))), function () { openScaleMenu(paintScaleButton); });
    scale.setAttribute("data-trade", "scale");
    scale.setAttribute("aria-label", tr("mini_chart_scale"));
    var scaleFrame = tools.insertBefore(barFrame("scale"), coresFrame);
    scaleFrame.appendChild(scale);
    var stopModeFrame = tools.insertBefore(barFrame("stop-mode"), coresFrame);
    var modeChip = button("bar-chip mode-chip" + (chartView.cursor ? " on" : ""), chartView.cursor ? "⌖" : "☝", openModeMenu);
    modeChip.setAttribute("data-trade", "mode");
    modeChip.setAttribute("aria-label", tr("mini_chart_mode"));
    stopModeFrame.appendChild(modeChip);
    var m = chartMarket && typeof chartMarket === "object" ? chartMarket : null;
    var minUsd = m && finiteNumber(m.min_order_usd) ? m.min_order_usd : null;
    var sizes = el("div", "bar-group");
    sizes.setAttribute("role", "group");
    sizes.setAttribute("aria-label", tr("mini_trade_size"));
    sizes.setAttribute("data-trade", "sizes");
    chartSizes.forEach(function (v, i) {
        sizes.appendChild(presetChip("size" + i, shortNumber(v) + "$", i === chartSizeSel, minUsd != null && v < minUsd, function () {
            setChartSizeSel(chartSizeSel === i ? -1 : i);
            prefWrite(SIZE_SEL_KEY, String(chartSizeSel));
            prefWrite(SIZES_KEY, JSON.stringify(chartSizes));
            hapticSelection();
            paintTradePanel();
        }, function () { editPreset("size", i, paintTradePanel); }));
    });
    bar.appendChild(barFrame("sizes")).appendChild(sizes);
    if (m && m.futures) {
        var lev = button("bar-chip lev-chip", "x" + (finiteNumber(m.leverage) ? shortNumber(m.leverage) : "—"), openLeverage);
        lev.setAttribute("aria-label", tr("mini_trade_lev"));
        lev.setAttribute("data-trade", "leverage");
        bar.appendChild(barFrame("leverage")).appendChild(lev);
    }
    var takes = el("div", "bar-group");
    takes.setAttribute("role", "group");
    takes.setAttribute("aria-label", tr("mini_trade_take"));
    takes.setAttribute("data-trade", "takes");
    chartTakes.forEach(function (v, i) {
        takes.appendChild(presetChip("take" + i, pctText(v), i === chartTakeSel, false, function () {
            setChartTakeSel(chartTakeSel === i ? -1 : i);
            prefWrite(TAKE_SEL_KEY, String(chartTakeSel));
            prefWrite(TAKES_KEY, JSON.stringify(chartTakes));
            takePresetPicked();
            hapticSelection();
            // Where a take of that size would sit, for a moment.
            if (chartTakeSel >= 0 && viewChart) viewChart.flashTake(chartTakes[chartTakeSel]);
            paintTradePanel();
        }, function () { editPreset("take", i, paintTradePanel); }));
    });
    // The takes' frame also holds the fine take when it is inline.
    var takesFrame = bar.appendChild(barFrame("takes"));
    takesFrame.appendChild(takes);
    // Where the bar has room after all twelve presets: the stop, the fine take and the scale
    // steps inline, in that priority (fitTradeBar). The stop chip and the scale chip in the
    // tools open the same controls in a sheet, and stand in for whichever does not fit. The
    // inline stop's frame and the inline steps' frame are hidden whole when folded.
    takesFrame.appendChild(inlineTakeFine(paintTradePanel));
    bar.appendChild(inlineStop(paintTradePanel));
    bar.appendChild(inlineScale(t, paintTradePanel));
    // The sheet behind it holds the stop and the fine take: a folded fine take lights it too, or
    // nothing on the bar would say the next order carries one. Lit, not lengthened: a wider
    // chip on a preset pick would refit the bar and slide the chips under a double tap.
    var fineOn = chartTakeFine.on && chartTakeSel < 0;
    var stop = button("bar-chip stop-chip" + (chartStop.on || fineOn ? " on" : ""), "S" + (chartStop.on ? pctText(chartStop.pct) : ""), function () { openStopEditor(paintTradePanel); });
    stop.setAttribute("aria-label", tr("mini_trade_stop") + " · " + tr("mini_trade_take_fine") + (fineOn ? " " + pctText(chartTakeFine.pct) : ""));
    stop.setAttribute("data-take-fine-on", fineOn ? "1" : "0");
    stop.setAttribute("data-trade", "stop");
    stopModeFrame.insertBefore(stop, modeChip);
    barHost.paintStage();
    fitTradeBar();
}

// Where each chip group's shown run starts, kept across repaints.
const fitStarts = { sizes: 0, takes: 0 };

/**
 * One row, nothing over anything, filled in priority order: the size chips (six when they
 * fit), the take chips (six), then the stop, the fine take and the scale steps inline. What
 * does not fit stays a long press, a double tap or a sheet away: the presets' sheet lists all
 * six, the stop chip opens the stop and the fine take, the scale chip all the steps. The
 * chosen chip is always among the shown ones.
 */
function fitTradeBar() {
    var bar = tradePanelBox && tradePanelBox.querySelector(".bar-scroll");
    if (!bar || !bar.clientWidth) return;
    var groups = [
        { box: bar.querySelector('[data-trade="sizes"]'), sel: chartSizeSel, key: "sizes" },
        { box: bar.querySelector('[data-trade="takes"]'), sel: chartTakeSel, key: "takes" }
    ].filter(function (g) { return !!g.box; });
    // Inline extras, lowest priority last; each hides the tools chip that stands in for it.
    var stopChip = tradePanelBox.querySelector('[data-trade="stop"]');
    var scaleChip = tradePanelBox.querySelector('[data-trade="scale"]');
    var extras = [
        bar.querySelector('[data-frame="sl"]'),
        bar.querySelector('[data-trade="tp-inline"]'),
        bar.querySelector('[data-trade="scale-inline"]')
    ];
    function extrasShown(n) {
        var i;
        for (i = 0; i < extras.length; i++) if (extras[i]) extras[i].hidden = i >= n;
        // The stop chip opens the stop and the fine take: needed while either is folded away.
        if (stopChip) stopChip.hidden = n >= 2 && !!extras[0] && !!extras[1];
        if (scaleChip) {
            scaleChip.hidden = n >= 3 && !!extras[2];
            // Its frame holds nothing else: folded with it, so no empty border is left.
            scaleChip.parentNode.hidden = scaleChip.hidden;
        }
        bar.setAttribute("data-extras", String(n));
    }
    // The runs of the last paint, read once: the trials below overwrite fitStarts.
    var base = { sizes: fitStarts.sizes, takes: fitStarts.takes };
    function show(g, n) {
        var chips = g.box.children;
        var total = chips.length;
        // The shown run stays put while it still holds the chosen chip: a pick must not slide
        // the chips under a finger about to tap again (a double tap edits).
        var prev = Math.max(0, Math.min(base[g.key] || 0, total - n));
        var start = g.sel < 0 || (g.sel >= prev && g.sel < prev + n) ? prev : Math.max(0, Math.min(g.sel - Math.floor((n - 1) / 2), total - n));
        fitStarts[g.key] = start;
        var i;
        for (i = 0; i < total; i++) chips[i].hidden = i < start || i >= start + n;
    }
    function fits() {
        return bar.scrollWidth <= bar.clientWidth + 1;
    }
    // Every preset first, then the extras one by one while they still fit.
    groups.forEach(function (g) { show(g, 6); });
    var k;
    for (k = extras.length; k >= 0; k--) {
        extrasShown(k);
        if (fits()) {
            bar.setAttribute("data-fit", "6,6");
            return;
        }
    }
    var n;
    for (n = 6; n >= 1; n--) {
        // The sizes keep one chip more than the takes before both give one up.
        var tries = [[n, n], [n, n - 1]];
        for (k = 0; k < tries.length; k++) {
            if (tries[k][1] < 1) continue;
            groups.forEach(function (g, j) { show(g, tries[k][j]); });
            if (fits()) {
                bar.setAttribute("data-fit", tries[k].join(","));
                return;
            }
        }
    }
    bar.setAttribute("data-fit", "1,1");
}

// Even at a constant width, changing only the window height can grow the Auto font.
let tradeBarWidth = 0;
let tradeBarScale = 0;

let tradeBarWatch = null;

/** Refit on width or scale changes, including when a hidden bar comes back. */
export function watchTradeBar(box) {
    function refit() {
        var w = box.clientWidth;
        // Hidden (another tab): forget the width, so showing it again refits whatever a paint
        // made meanwhile could not measure.
        if (!w) {
            tradeBarWidth = 0;
            return;
        }
        var scale = uiPx(1);
        if (w === tradeBarWidth && scale === tradeBarScale) return;
        tradeBarWidth = w;
        tradeBarScale = scale;
        fitTradeBar();
    }
    if (typeof ResizeObserver === "function") {
        if (tradeBarWatch) tradeBarWatch.disconnect();
        tradeBarWatch = new ResizeObserver(refit);
        tradeBarWatch.observe(box);
    } else {
        window.addEventListener("resize", refit);
        if (webapp && webapp.onEvent) webapp.onEvent("viewportChanged", refit);
    }
}

/**
 * The scale chip and the inline steps after the scale changed off the bar (a pinch, a
 * right-button drag, the sheet). A chip whose text changed width refits the bar: the bar's own
 * width watch never sees a chip grow inside it.
 */
export function paintScaleButton() {
    var t = activeTab();
    var b = tradePanelBox && tradePanelBox.querySelector('[data-trade="scale"]');
    var text = t ? scaleText(scaleOf(tabKey(t))) : null;
    var changed = false;
    if (b && t && b.textContent !== text) {
        b.textContent = text;
        changed = true;
    }
    // The inline steps too: a pinch or a right-button drag moves the scale off (or onto) one.
    var steps = tradePanelBox && t ? tradePanelBox.querySelectorAll("[data-scale-inline]") : [];
    var now = t ? scaleOf(tabKey(t)) : null;
    Array.prototype.forEach.call(steps, function (c) {
        var on = Number(c.getAttribute("data-scale-inline")) === now;
        c.classList.toggle("on", on);
        c.setAttribute("aria-pressed", on ? "true" : "false");
    });
    if (changed) fitTradeBar();
}

/** The mode menu: sensor or cursor, and whether a spot order takes one tap or two. */
function openModeMenu() {
    chartSheet(tr("mini_chart_mode"), function (body) {
        function choice(attr, on, title, note, pick) {
            var row = button("settings-choice" + (on ? " on" : ""), "", function () {
                pick();
                hapticSelection();
                closeSheet();
                paintTradePanel();
                barHost.paintNotes();
                if (viewChart) {
                    viewChart.cursor = null;
                    viewChart.draw();
                }
            });
            row.setAttribute("aria-pressed", on ? "true" : "false");
            row.setAttribute("data-mode", attr);
            row.appendChild(el("span", "settings-label", title));
            if (note) row.appendChild(el("span", "settings-caption", note));
            body.appendChild(row);
        }
        choice("sensor", !chartView.cursor, tr("mini_chart_mode_sensor"), tr("mini_chart_mode_sensor_note"), function () { setChartView({ cursor: false }); });
        choice("cursor", chartView.cursor, tr("mini_chart_mode_cursor"), tr("mini_chart_mode_cursor_note"), function () { setChartView({ cursor: true }); });
        body.appendChild(el("div", "settings-label", tr("mini_chart_spot_taps")));
        choice("spot-single", chartView.spotSingle, tr("mini_chart_spot_single"), "", function () { setChartView({ spotSingle: true }); });
        choice("spot-double", !chartView.spotSingle, tr("mini_chart_spot_double"), "", function () { setChartView({ spotSingle: false }); });
    });
}

/** The leverage sheet (futures): the steps up to the market's maximum. */
function openLeverage() {
    var m = chartMarket && typeof chartMarket === "object" ? chartMarket : null;
    var t = activeTab();
    if (!m || !m.futures || !t) return;
    var max = finiteNumber(m.leverage_max) && m.leverage_max >= 1 ? m.leverage_max : 20;
    chartSheet(tr("mini_trade_lev"), function (body) {
        var grid = el("div", "lev-grid");
        LEVERAGES.filter(function (v) { return v <= max; }).forEach(function (v) {
            var on = finiteNumber(m.leverage) && m.leverage === v;
            var b = button("preset-chip" + (on ? " on" : ""), "x" + v, function () {
                closeSheet();
                if (on) return;
                sendChartWrite("/api/chart/leverage", { core: t.c, market: t.m, leverage: v });
            });
            b.setAttribute("aria-pressed", on ? "true" : "false");
            b.setAttribute("data-lev", String(v));
            b.disabled = !tradeReady();
            grid.appendChild(b);
        });
        body.appendChild(grid);
    });
}
