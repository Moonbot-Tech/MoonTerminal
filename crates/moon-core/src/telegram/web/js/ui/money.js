// Money figures: signed tones, the unvalued note, and the balance mask.
//
// Owns: whether balances are revealed (masked until the eye is pressed).
// Exports: applyMoney, paintFigure, eyeIcon, tradePct, balanceRevealed (read-only) and
//   setBalanceRevealed.
// Must not: compute a figure: the host formats, this only shows.

import { el, svgEl } from "../core/dom.js";
import { signClass } from "../core/format.js";
import { tr } from "../core/i18n.js";

// Cores balance and profit figures start masked; one eye toggle reveals them
// together. Kept for the popup's life like a toggled group, never persisted.
export let balanceRevealed = false;

const BALANCE_MASK = "******";

/** Show (true) or mask (false) every balance and profit figure. */
export function setBalanceRevealed(on) {
    balanceRevealed = on;
}

export function applyMoney(node, baseClass, text, value) {
    if (text == null || text === "") {
        node.className = baseClass + " hint";
        node.textContent = tr("mini_unvalued");
        return;
    }
    var tone = signClass(value);
    node.className = baseClass + (tone ? " " + tone : "");
    node.textContent = text;
}

// A hidden balance figure: the mask replaces the amount, never an unvalued note.
function maskMoney(node, baseClass) {
    node.className = baseClass + " masked";
    node.textContent = BALANCE_MASK;
}

// Mask a real amount. An empty text stays the unvalued note, masked or not.
export function paintFigure(node, text, value, baseClass) {
    if (!balanceRevealed && text) maskMoney(node, baseClass);
    else applyMoney(node, baseClass, text, value);
}

// Open eye while the figures are hidden (tap to show), crossed eye while they are shown.
export function eyeIcon(crossed) {
    var icon = svgEl("svg");
    icon.setAttribute("viewBox", "0 0 24 24");
    icon.setAttribute("aria-hidden", "true");
    icon.setAttribute("class", "eye-icon");
    var lid = svgEl("path");
    lid.setAttribute("d", "M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7S2 12 2 12z");
    icon.appendChild(lid);
    var pupil = svgEl("circle");
    pupil.setAttribute("cx", "12");
    pupil.setAttribute("cy", "12");
    pupil.setAttribute("r", "3");
    icon.appendChild(pupil);
    if (crossed) {
        var slash = svgEl("path");
        slash.setAttribute("d", "M4 4l16 16");
        icon.appendChild(slash);
    }
    return icon;
}

export function tradePct(trade, baseClass) {
    var node = el("span", baseClass);
    if (trade.profit_pct_text) {
        var tone = signClass(trade.profit_pct);
        node.className = baseClass + (tone ? " " + tone : "");
        node.textContent = trade.profit_pct_text;
    } else {
        node.className = baseClass + " hint";
        node.textContent = "—";
    }
    return node;
}
