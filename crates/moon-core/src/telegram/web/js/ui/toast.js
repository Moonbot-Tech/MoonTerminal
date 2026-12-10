// A trade's outcome where the trader looks: a toast over the chart, else the header line.
//
// Owns: the toast node of the mounted trade stage and its timer.
// Exports: tradeSay, setToastBox.
// Must not: word an outcome: the caller passes the text and its tone.

import { current } from "../core/nav.js";
import { showCmdLine } from "./cmd-line.js";

// The trade toast stays this long; a refusal a little longer.
const TOAST_MS = 4000;

const TOAST_ERROR_MS = 6000;

let tradeToastBox = null;

let tradeToastTimer = null;

/** The toast node over the chart of the mounted trade stage. */
export function setToastBox(box) {
    tradeToastBox = box;
}

/**
 * Say a trade's outcome where the trader looks: a toast over the chart's top (green for a
 * write the host took, red for a refusal, amber while checking), or the header's command line
 * when the Chart tab is not shown.
 */
export function tradeSay(text, tone) {
    if (!text) return;
    if (!tradeToastBox || !tradeToastBox.isConnected || current !== "chart") {
        showCmdLine(text);
        return;
    }
    tradeToastBox.textContent = text;
    tradeToastBox.className = "trade-toast " + (tone || "");
    tradeToastBox.setAttribute("data-tone", tone || "");
    tradeToastBox.hidden = false;
    if (tradeToastTimer) clearTimeout(tradeToastTimer);
    tradeToastTimer = setTimeout(function () {
        tradeToastTimer = null;
        if (tradeToastBox) tradeToastBox.hidden = true;
    }, tone === "neg" ? TOAST_ERROR_MS : TOAST_MS);
}
