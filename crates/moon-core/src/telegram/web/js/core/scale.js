// The page's scale (Settings → Scale): Small, Medium or Large, set on <html> as data-ui-scale.
// The scaled tokens in css/tokens.css use --ui-scale, so one attribute resizes type, spacing,
// control heights and radii while text fitted to the chart and bottom bar keeps its size.
//
// Owns: the choice, kept on this device (a phone and a desktop want different scales).
// Exports: UI_SCALES, uiScale, setUiScale, applyUiScale, loadUiScaleFromDevice, onUiScale, uiPx.
// Must not: size anything itself: the stylesheet's tokens do.

import { prefRead, prefReadDevice, prefWriteDevice } from "./storage.js";

/** The scales, smallest first; "medium" is the page's sizes before the setting existed. */
export const UI_SCALES = ["small", "medium", "large"];

// Telegram's storage keys take only A-Z, a-z, 0-9, _ and -.
const UI_SCALE_KEY = "mt_ui_scale";

// Who re-measures after the scale moved: the header's height, a canvas sized in JS.
const listeners = [];

// The factor the stylesheet applies (tokens.css --ui-scale), read back after every change so the
// numbers live in one place.
let factor = 1;

/** A known scale for `text`, or "medium" for an absent or unknown one. */
function scaleOf(text) {
    return UI_SCALES.indexOf(text) >= 0 ? text : "medium";
}

/** The scale this device chose. */
export function uiScale() {
    return scaleOf(prefRead(UI_SCALE_KEY));
}

/** Put `scale` on <html>; Medium is the stylesheet's default and carries no attribute. */
function paintScale(scale) {
    var root = document.documentElement;
    if (scale === "medium") root.removeAttribute("data-ui-scale");
    else root.setAttribute("data-ui-scale", scale);
    var read = parseFloat(getComputedStyle(root).getPropertyValue("--ui-scale"));
    factor = read > 0 ? read : 1;
    listeners.forEach(function (fn) { fn(scale); });
}

/** Apply the stored scale: called once before the first paint. */
export function applyUiScale() {
    paintScale(uiScale());
}

/** The user's choice: store it on this device and apply it now. */
export function setUiScale(scale) {
    var next = scaleOf(scale);
    prefWriteDevice(UI_SCALE_KEY, next);
    paintScale(next);
}

/** Take the device store's copy when it answers: the local one goes with the tunnel's address. */
export function loadUiScaleFromDevice() {
    prefReadDevice(UI_SCALE_KEY, function (text) {
        var scale = scaleOf(text);
        if (scale !== scaleOf(document.documentElement.getAttribute("data-ui-scale"))) paintScale(scale);
    });
}

/**
 * `n` CSS px of the Medium page at the current scale: for the few lengths JS places next to a
 * stylesheet size (the chart's side-button column, the pull disc's resting offset).
 */
export function uiPx(n) {
    return n * factor;
}

/** Run `fn(scale)` after every change of the scale. */
export function onUiScale(fn) {
    listeners.push(fn);
}
