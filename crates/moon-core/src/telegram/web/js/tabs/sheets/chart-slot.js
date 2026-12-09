// The chart of an open deal sheet: its chart, its pending read and the live order poll.
//
// Owns: the sheet's chart, its timer and the live poll state.
// Exports: sheetChart / sheetTimer (read-only), their setters, stopSheetChart (the sheet teardown)
//   and syncLiveSheet.
// Must not: build a sheet: trade-sheet.js and order-sheet.js do.

import { pageVisible } from "../../core/telegram.js";

// The open trade sheet's pending read, the chart of either deal sheet, and the open live
// (order) sheet's poll state; null while none is open.
export let sheetTimer = null;

export let sheetChart = null;

let liveSheet = null;

/** Hold the trade sheet's pending read timer (null once it fired or was cleared). */
export function setSheetTimer(timer) {
    sheetTimer = timer;
}

/** Hold the open deal sheet's chart (null once destroyed). */
export function setSheetChart(chart) {
    sheetChart = chart;
}

/** Hold the open order sheet's poll state. */
export function setLiveSheet(live) {
    liveSheet = live;
}

/** Stop the sheet's chart and its timers when its content goes (registered with onSheetReset). */
export function stopSheetChart() {
    if (sheetTimer) {
        clearTimeout(sheetTimer);
        sheetTimer = null;
    }
    if (liveSheet) {
        if (liveSheet.timer) clearTimeout(liveSheet.timer);
        liveSheet.timer = null;
        liveSheet.stopped = true;
        liveSheet = null;
    }
    if (sheetChart) {
        sheetChart.destroy();
        sheetChart = null;
    }
}

/** Pause the open order sheet's poll while the page is hidden, and resume it when shown. */
export function syncLiveSheet() {
    var live = liveSheet;
    if (live && !live.stopped) {
        if (!pageVisible()) {
            if (live.timer) clearTimeout(live.timer);
            live.timer = null;
        } else if (!live.timer && !live.inflight) {
            live.poll();
        }
    }
}
