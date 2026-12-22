// A trade's outcome where the trader looks: a toast over the chart, else the shared command stack.
//
// Owns: the FIFO of receipts and the visible lifetime of its head on either surface.
// Exports: tradeSay, chartReceiptsActive, setToastBox, setToastBusy, setToastCovered, syncReceipts.
// Must not: word an outcome: the caller passes the text and its tone.

import { current } from "../core/nav.js";
import { pageVisible } from "../core/telegram.js";
import { revealReceipt, showCmdLine } from "./cmd-line.js";
import { onSheetToggle, sheetOpen } from "./sheet.js";

// The trade toast stays this long; a refusal a little longer.
const TOAST_MS = 4000;

const TOAST_ERROR_MS = 6000;

let tradeToastBox = null;

let display = null;
let busy = false;
let covered = false;
const receipts = [];

/** Release only our stack entry. Other command results have independent lifetimes. */
function hideReceipt() {
    if (!display) return;
    clearTimeout(display.timer);
    display.resize?.disconnect();
    if (display.timer != null) display.message.remaining = Math.max(0, display.until - performance.now());
    if (display.dismiss) display.dismiss();
    else display.node.hidden = true;
    display = null;
}

/** Fit a long target to the current plot. A scrollable receipt leads with its result. */
function revealToast(node, message) {
    if (!node.clientHeight) return false;
    if (node.scrollHeight > node.clientHeight) {
        if (!node.classList.contains("compact")) {
            node.classList.add("compact");
            return false;
        }
        if (!node.classList.contains("scrollable")) {
            if (message.context) node.textContent = message.text + " · " + message.context.label;
            node.classList.add("scrollable");
            node.tabIndex = 0;
            node.scrollTop = 0;
            return false;
        }
    }
    return true;
}

/** Present the same queue head over the chart or in the shared command stack. */
export function syncReceipts() {
    var chart = chartReceiptsActive();
    var message = receipts[0];
    if (!message || !pageVisible() || (current === "chart" && (sheetOpen || busy || covered))) {
        hideReceipt();
        return;
    }
    if (display && display.chart === chart) return;
    hideReceipt();
    var { text, tone, context } = message;
    var node = tradeToastBox;
    var dismiss;
    if (chart) {
        node.textContent = context ? context.label + " · " + text : text;
        node.className = "trade-toast " + tone;
        node.removeAttribute("tabindex");
        node.setAttribute("data-tone", tone);
        node.hidden = false;
    } else {
        // The FIFO owns expiry. Neither a pending command nor an Orders read can erase
        // a final receipt before it has had a frame, and the stack owns its placement.
        var target = current === "chart" ? context?.label : context?.target;
        dismiss = showCmdLine(context?.stackText || text, tone, { action: context?.action, target, kind: "trade", until: () => false });
        node = document.getElementById("cmd-status").lastElementChild;
    }

    // Closing a sheet and sending the next write can happen in the same click. Only
    // count a receipt as read after the browser has had a frame to show this exact line.
    var shown = { chart, node, dismiss, message, timer: null };
    display = shown;
    var ready = false;
    requestAnimationFrame(function checkFrame() {
        if (display !== shown) return;
        if (!pageVisible() || !node.isConnected || chart !== chartReceiptsActive()) {
            hideReceipt();
            syncReceipts();
            return;
        }
        var visible = chart ? revealToast(node, message) : revealReceipt(node);
        if (!visible || !ready) {
            ready = visible;
            requestAnimationFrame(checkFrame);
            return;
        }
        // Rotation and a late book can shrink an already visible toast. Refit on
        // the next frame without resetting its deadline or watching the command stack.
        if (chart && !shown.resize) {
            if (typeof ResizeObserver === "function") {
                shown.resize = new ResizeObserver(function () { requestAnimationFrame(checkFrame); });
                shown.resize.observe(node);
            } else requestAnimationFrame(checkFrame);
        }
        if (shown.timer != null) return;
        message.remaining ??= chart && tone === "neg" ? TOAST_ERROR_MS : TOAST_MS;
        shown.until = performance.now() + message.remaining;
        shown.timer = setTimeout(function () {
            if (display !== shown) return;
            hideReceipt();
            if (pageVisible()) receipts.shift();
            syncReceipts();
        }, message.remaining);
    });
}

onSheetToggle(syncReceipts);

/** Carry any pending receipt over to the new chart. */
export function setToastBox(box) {
    hideReceipt();
    tradeToastBox = box;
    syncReceipts();
}

/** A panel opened deliberately after a result can be read without losing that result. */
export function setToastCovered(on) {
    covered = on;
    syncReceipts();
}

/** The sending indicator owns the same space until the write finishes. */
export function setToastBusy(on) {
    // A fresh user command supersedes the already visible receipt, never one waiting behind it.
    if (on && !busy && display && display.timer) {
        hideReceipt();
        receipts.shift();
    }
    busy = on;
    syncReceipts();
}

/** A covered Chart queues its receipts until the trader returns. */
export function chartReceiptsActive() {
    return current === "chart" && !!tradeToastBox?.isConnected;
}

/** Final results queue in arrival order. Transient gesture hints can replace one another. */
export function tradeSay(text, tone, context) {
    if (!text) return;
    if (context?.until) return showCmdLine(text, tone, context);
    if (!context && !chartReceiptsActive()) return showCmdLine(text, tone);
    if (receipts.length && !receipts[0].context) {
        hideReceipt();
        receipts.shift();
    }
    var message = { text, tone: tone || "", context };
    if (context) receipts.push(message);
    else {
        // A gesture that did not send needs immediate feedback. Resume the receipt afterwards.
        hideReceipt();
        receipts.unshift(message);
    }
    syncReceipts();
}
