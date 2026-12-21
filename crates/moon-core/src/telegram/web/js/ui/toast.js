// A trade's outcome where the trader looks: a toast over the chart, else the shared command stack.
//
// Owns: the toast node of the mounted trade stage and its timer.
// Exports: tradeSay, chartReceiptsActive, setToastBox, setToastBusy, setToastCovered.
// Must not: word an outcome: the caller passes the text and its tone.

import { current } from "../core/nav.js";
import { showCmdLine } from "./cmd-line.js";
import { onSheetToggle, sheetOpen } from "./sheet.js";

// The trade toast stays this long; a refusal a little longer.
const TOAST_MS = 4000;

const TOAST_ERROR_MS = 6000;

let tradeToastBox = null;

let timer = null;
let busy = false;
let covered = false;
const receipts = [];

/** A covered receipt gets its full reading time once the chart is visible again. */
function present() {
    if (busy || covered || sheetOpen || document.hidden || !tradeToastBox || !tradeToastBox.isConnected || current !== "chart") {
        clearTimeout(timer);
        timer = null;
        if (tradeToastBox) tradeToastBox.hidden = true;
        return;
    }
    if (timer || !receipts.length) return;
    var message = receipts[0];
    tradeToastBox.textContent = message.line();
    tradeToastBox.className = "trade-toast " + message.tone;
    tradeToastBox.setAttribute("data-tone", message.tone);
    tradeToastBox.hidden = false;
    timer = setTimeout(function () {
        timer = null;
        tradeToastBox.hidden = true;
        receipts.shift();
        present();
    }, message.tone === "neg" ? TOAST_ERROR_MS : TOAST_MS);
}

onSheetToggle(present);
document.addEventListener("visibilitychange", present);

/** Remount the receipt with the source appropriate to the new chart. */
export function setToastBox(box) {
    clearTimeout(timer);
    timer = null;
    tradeToastBox = box;
    present();
}

/** A panel opened deliberately after a result can be read without losing that result. */
export function setToastCovered(on) {
    covered = on;
    present();
}

/** The sending indicator owns the same space until the write finishes. */
export function setToastBusy(on) {
    // A fresh user command supersedes the already visible receipt, never one waiting behind it.
    if (on && !busy && timer) receipts.shift();
    busy = on;
    present();
}

/** A covered Chart queues its receipts until the trader returns. */
export function chartReceiptsActive() {
    return current === "chart" && tradeToastBox?.isConnected;
}

/** Final results queue in arrival order. Transient gesture hints can replace one another. */
export function tradeSay(text, tone, context) {
    if (!text) return;
    var line = typeof text === "function" ? text : function () { return text; };
    if (context?.until || !chartReceiptsActive()) {
        return showCmdLine(line(), tone, context);
    }
    var final = typeof text === "function" && tone !== "warn";
    if (receipts.length && !receipts[0].final) {
        clearTimeout(timer);
        timer = null;
        receipts.shift();
    }
    var message = { line: line, tone: tone || "", final: final };
    if (final) receipts.push(message);
    else {
        // A gesture that did not send needs immediate feedback. Resume the receipt afterwards.
        clearTimeout(timer);
        timer = null;
        receipts.unshift(message);
    }
    present();
}
