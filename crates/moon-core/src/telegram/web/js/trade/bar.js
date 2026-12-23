// Order presets and the controls that fit beside them on one row.
//
// Owns: its node, the fitted runs and its size watch.
// Exports: paintTradePanel, watchTradeBar, paintScaleButton, modeChoices, tradePanelBox (read-only),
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
import { button, chartIcon } from "../ui/button.js";
import { barFrame } from "../ui/frame.js";
import { chartSheet, closeSheet } from "../ui/sheet.js";
import { chartMarket, chartViewOnly } from "./market.js";
import { sendChartWrite, tradeReady } from "./order.js";
import { SIZES_KEY, SIZE_SEL_KEY, TAKES_KEY, TAKE_SEL_KEY, activeTab, chartSizeSel, chartSizes, chartStop, chartTakeFine, chartTakeSel, chartTakes, chartView, scaleOf, setChartSizeSel, setChartTakeSel, setChartView, tabKey } from "./prefs.js";
import { editPreset, presetChip, takePresetPicked } from "./presets.js";
import { inlineScale } from "./scale.js";
import { inlineStop, inlineTakeFine, openStopEditor } from "./stop.js";

const LEVERAGES = [1, 2, 3, 5, 10, 15, 20, 25, 50, 75, 100, 125];

// The bar's node in the Chart tab (setTradePanelBox).
export let tradePanelBox = null;

/** Make `box` the bar's node; the Chart tab builds it once. */
export function setTradePanelBox(box) {
    tradePanelBox = box;
}

// The tab refreshes captions and trade availability after every bar paint.
let barHost = {
    paintNotes: function () {},
    paintStage: function () {}
};

/** Install the tab's side of the bar. */
export function setTradeBarHost(host) {
    barHost = host;
}

/** Build fresh preset controls for either surface. Selection and editing use the same handlers. */
function presetGroups(repaint) {
    var m = chartMarket;
    var minUsd = m && finiteNumber(m.min_order_usd) ? m.min_order_usd : null;
    var sizes = el("div", "bar-group");
    sizes.setAttribute("role", "group");
    sizes.setAttribute("aria-label", tr("mini_trade_size"));
    sizes.setAttribute("data-trade", "sizes");
    chartSizes.forEach(function (v, i) {
        sizes.appendChild(presetChip("size" + i, (v >= 1000 && v % 100 === 0 ? shortNumber(v / 1000) + "k" : shortNumber(v)) + "$", i === chartSizeSel, minUsd != null && v < minUsd, function () {
            setChartSizeSel(chartSizeSel === i ? -1 : i);
            prefWrite(SIZE_SEL_KEY, String(chartSizeSel));
            prefWrite(SIZES_KEY, JSON.stringify(chartSizes));
            hapticSelection();
            repaint();
        }, function () { editPreset("size", i, paintTradePanel); }, repaint));
    });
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
            repaint();
        }, function () { editPreset("take", i, paintTradePanel); }, repaint));
    });
    return { sizes: sizes, takes: takes };
}

/** A single tap picks without dismissing the sheet, so a second tap can edit that chip. */
function openPresets() {
    chartSheet(tr("mini_trade_presets"), function (body) {
        function paint() {
            clear(body);
            var groups = presetGroups(function () {
                paintTradePanel();
                paint();
            });
            body.append(el("span", "settings-caption", tr("mini_trade_size")), groups.sizes,
                el("span", "settings-caption", tr("mini_trade_take")), groups.takes);
        }
        paint();
    });
}

/** Mouse clicks in cursor mode use the spot shortcut's tap count on either market. */
function modeButton(m) {
    var chip = button("bar-chip mode-chip on", "", openModeMenu);
    chip.setAttribute("data-trade", "mode");
    chip.setAttribute("aria-label", tr("mini_chart_mode") + " · " + tr(chartView.cursor ? "mini_chart_mode_cursor" : "mini_chart_mode_sensor"));
    chip.appendChild(chartIcon(chartView.cursor ? "cursor" : "sensor"));
    if (m && (!m.futures || chartView.cursor)) chip.appendChild(el("small", "", chartView.spotSingle ? "1×" : "2×"));
    return chip;
}

/** One fitted row. Wide windows can still edit the stop, fine take and scale inline. */
export function paintTradePanel() {
    var box = tradePanelBox;
    if (!box) return;
    clear(box);
    var t = activeTab();
    var watch = chartViewOnly();
    barHost.paintNotes();
    barHost.paintStage();
    if (!t || watch || chartMarket === "missing") {
        if (t) box.appendChild(el("span", "bar-market", t.n));
        return;
    }
    var bar = box.appendChild(el("div", "bar-scroll"));
    var m = chartMarket && typeof chartMarket === "object" ? chartMarket : null;
    var groups = presetGroups(paintTradePanel);
    bar.appendChild(barFrame("sizes")).appendChild(groups.sizes);
    if (m ? m.futures : t.f) {
        var lev = button("bar-chip lev-chip", "x" + (m && finiteNumber(m.leverage) ? shortNumber(m.leverage) : "—"), openLeverage);
        lev.disabled = !m;
        lev.setAttribute("aria-disabled", String(!m));
        lev.setAttribute("aria-label", tr("mini_trade_lev"));
        lev.setAttribute("data-trade", "leverage");
        bar.appendChild(barFrame("leverage")).appendChild(lev);
    }
    bar.appendChild(el("span", "tp-label", "TP"));
    // The takes' frame also holds the fine take when it is inline.
    var takesFrame = bar.appendChild(barFrame("takes"));
    takesFrame.appendChild(groups.takes);
    // Wide windows have room for the same choices inline.
    takesFrame.appendChild(inlineTakeFine(paintTradePanel));
    bar.appendChild(inlineStop(paintTradePanel));
    bar.appendChild(inlineScale(t, paintTradePanel));
    // The sheet behind it holds the stop and the fine take: a folded fine take lights it too, or
    // nothing on the bar would say the next order carries one. Lit, not lengthened: a wider
    // chip on a preset pick would refit the bar and slide the chips under a double tap.
    var fineOn = chartTakeFine.on && chartTakeSel < 0;
    var stop = button("bar-chip stop-chip" + (chartStop.on || fineOn ? " on" : ""), "SL" + (chartStop.on ? " −" + pctText(chartStop.pct) : ""), function () { openStopEditor(paintTradePanel); });
    stop.setAttribute("aria-label", tr("mini_trade_stop") + " · " + tr("mini_trade_take_fine") + (fineOn ? " " + pctText(chartTakeFine.pct) : ""));
    stop.setAttribute("data-take-fine-on", fineOn ? "1" : "0");
    stop.setAttribute("data-trade", "stop");
    var all = button("bar-chip", "…", openPresets);
    all.setAttribute("data-trade", "presets");
    all.setAttribute("aria-label", tr("mini_trade_presets"));
    bar.append(stop, all);
    box.appendChild(modeButton(m));
    fitTradeBar();
}

// Where each chip group's shown run starts, kept across repaints.
const fitStarts = { sizes: 0, takes: 0 };

/**
 * One row, nothing over anything, filled in priority order: the size chips (six when they
 * fit), the take chips (six), then the stop, the fine take and the scale steps inline. What
 * does not fit stays a long press, a double tap or a sheet away: the presets' sheet lists all
 * six, the stop chip opens the stop and the fine take, More all scale steps. The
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
    // Phone widths reserve one chosen chip per group. Landscape fills sizes before takes.
    var narrow = bar.clientWidth < 400 || compactRail();
    var max = narrow ? 1 : 6;
    for (var n = max * 2; n >= 2; n--) {
        var count = [Math.min(max, n - 1), Math.max(1, n - max)];
        groups.forEach(function (g, j) { show(g, count[j]); });
        for (var k = n === 12 ? extras.length : 0; k >= 0; k--) {
            extrasShown(k);
            if (fits()) {
                bar.setAttribute("data-fit", count.join(","));
                return;
            }
        }
    }
    bar.setAttribute("data-fit", "1,1");
}

// Even at a constant width, changing only the window height can grow the Auto font.
let tradeBarWidth = 0;
let tradeBarScale = 0;
let tradeBarCompact = false;

/** The paired hold buttons mark the short layout even when the toolbar is wide. */
function compactRail() {
    var actions = tradePanelBox.parentNode.querySelector(".trade-actions");
    return actions && getComputedStyle(actions).getPropertyValue("--paired-holds").trim() === "1";
}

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
        var compact = compactRail();
        if (w === tradeBarWidth && scale === tradeBarScale && compact === tradeBarCompact) return;
        tradeBarCompact = compact;
        tradeBarWidth = w;
        tradeBarScale = scale;
        fitTradeBar();
    }
    if (typeof ResizeObserver === "function") {
        if (tradeBarWatch) tradeBarWatch.disconnect();
        tradeBarWatch = new ResizeObserver(refit);
        tradeBarWatch.observe(box);
        tradeBarWatch.observe(box.parentNode);
        tradeBarWatch.observe(box.parentNode.querySelector(".trade-actions"));
    } else {
        if (tradeBarWatch) return;
        tradeBarWatch = true;
        window.addEventListener("resize", refit);
        if (webapp && webapp.onEvent) webapp.onEvent("viewportChanged", refit);
    }
}

/** A pinch or a scale sheet pick also updates the selected inline step on a wide window. */
export function paintScaleButton() {
    var t = activeTab();
    if (!tradePanelBox || !t) return;
    var now = scaleOf(tabKey(t));
    tradePanelBox.querySelectorAll("[data-scale-inline]").forEach(function (c) {
        var on = Number(c.getAttribute("data-scale-inline")) === now;
        c.classList.toggle("on", on);
        c.setAttribute("aria-pressed", on ? "true" : "false");
    });
}

/** Shared segmented control in More and the mode shortcut. */
export function modeChoices(spot) {
    var row = el("div", "mode-choices" + (spot ? " spot-taps" : ""));
    row.appendChild(el("span", "", tr(spot ? "mini_chart_spot_taps" : "mini_chart_mode")));
    var group = row.appendChild(el("div", "mode-options"));
    function choice(attr, on, title, note, patch) {
        var pick = button("mode-option" + (on ? " on" : ""), title, function () {
            setChartView(patch);
            hapticSelection();
            closeSheet();
            paintTradePanel();
            if (viewChart) {
                viewChart.cursor = null;
                viewChart.draw();
            }
        });
        pick.setAttribute("aria-pressed", on ? "true" : "false");
        pick.setAttribute("data-mode", attr);
        if (note) pick.title = note;
        group.appendChild(pick);
    }
    if (spot) {
        choice("spot-single", chartView.spotSingle, tr("mini_chart_spot_single"), "", { spotSingle: true });
        choice("spot-double", !chartView.spotSingle, tr("mini_chart_spot_double"), "", { spotSingle: false });
    } else {
        choice("sensor", !chartView.cursor, tr("mini_chart_mode_sensor"), tr("mini_chart_mode_sensor_note"), { cursor: false });
        choice("cursor", chartView.cursor, tr("mini_chart_mode_cursor"), tr("mini_chart_mode_cursor_note"), { cursor: true });
    }
    return row;
}

/** The shortcut also explains each mode to a first-time user. */
function openModeMenu() {
    chartSheet(tr("mini_chart_mode"), function (body) {
        body.append(modeChoices(false), el("p", "settings-caption", tr("mini_chart_mode_sensor_note")),
            el("p", "settings-caption", tr("mini_chart_mode_cursor_note")), modeChoices(true));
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
            b.setAttribute("aria-disabled", String(b.disabled));
            grid.appendChild(b);
        });
        body.appendChild(grid);
    });
}
