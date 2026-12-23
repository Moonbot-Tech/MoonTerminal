// Page scale on this device. Auto follows the available window, a fixed choice stays put.
//
// Owns: the choice and the numeric copy of the active CSS scale used in JS.
// Exports: UI_SCALES, uiScale, setUiScale, applyUiScale, loadUiScaleFromDevice, onUiScale, uiPx,
//   tapMin.
// Must not: persist a window size or a computed factor. The stylesheet owns the sizes.

import { prefRead, prefReadDevice, prefWriteDevice } from "./storage.js";

/** Only an explicit preference overrides the responsive default. */
export const UI_SCALES = ["auto", "small", "medium", "large"];

const UI_SCALE_KEY = "mt_ui_scale";

const listeners = [];

let choice = "auto";

let factor = 1;

/** Unknown or absent values follow the same responsive default. */
function scaleOf(text) {
    return UI_SCALES.indexOf(text) >= 0 ? text : "auto";
}

/** Remember the choice in this session even if local storage is unavailable. */
export function uiScale() {
    return choice;
}

/** Notify JS layouts only when the applied size or the selected mode actually changes. */
function syncFactor(changed) {
    var read = parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--ui-scale"));
    var next = read > 0 ? read : 1;
    if (!changed && factor === next) return;
    factor = next;
    listeners.forEach(function (fn) { fn(choice); });
}

/** Medium keeps the original unqualified stylesheet, including on a wide screen. */
function paintScale(scale) {
    var root = document.documentElement;
    choice = scale;
    if (scale === "medium") root.removeAttribute("data-ui-scale");
    else root.setAttribute("data-ui-scale", scale);
    syncFactor(true);
}

/** Apply the stored choice before first paint. Resizing never writes a preference. */
export function applyUiScale() {
    paintScale(scaleOf(prefRead(UI_SCALE_KEY)));
    window.addEventListener("resize", function () {
        if (choice === "auto") syncFactor(false);
    });
}

/** The user's choice: store it on this device and apply it now. */
export function setUiScale(scale) {
    var next = scaleOf(scale);
    prefWriteDevice(UI_SCALE_KEY, next);
    if (next !== choice) paintScale(next);
}

/** Take the device store's copy when it answers: the local one goes with the tunnel's address. */
export function loadUiScaleFromDevice() {
    prefReadDevice(UI_SCALE_KEY, function (text) {
        var scale = scaleOf(text);
        if (scale !== choice) paintScale(scale);
    });
}

/**
 * `n` CSS px of the Medium page at the current scale: for the few lengths JS places next to a
 * stylesheet size (the chart's side-button column, the pull disc's resting offset).
 */
export function uiPx(n) {
    return n * factor;
}

/** The smallest target in CSS px for the pointer in use (--tap-min): a finger's or a mouse's. */
export function tapMin() {
    return parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--tap-min"));
}

/** Run `fn(scale)` after every change of the scale. */
export function onUiScale(fn) {
    listeners.push(fn);
}
