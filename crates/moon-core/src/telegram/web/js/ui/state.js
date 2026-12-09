// Pane states: loading skeleton, error, stale bar and empty state.
//
// Owns: what «Retry» runs (setRetry).
// Exports: skeleton, showLoading, showError, sameError, showStale, clearStale, emptyState,
//   setRetry.
// Must not: decide when a state shows: the shell does.

import { clear, el, svgEl } from "../core/dom.js";
import { tr } from "../core/i18n.js";
import { button } from "./button.js";

const paneStatus = document.getElementById("pane-status");

// One generic skeleton for every tab: a hero bar and five rows.
export function skeleton(host) {
    host.appendChild(el("p", "sr-only", tr("mini_loading")));
    var card = el("div", "card");
    card.setAttribute("aria-hidden", "true");
    card.appendChild(el("div", "skel skel-hero"));
    var widths = ["72%", "48%", "64%", "40%", "56%"];
    var i;
    for (i = 0; i < widths.length; i++) {
        var row = el("div", "skel-row");
        var bar = el("div", "skel");
        bar.style.maxWidth = widths[i];
        row.appendChild(bar);
        row.appendChild(el("div", "skel"));
        card.appendChild(row);
    }
    host.appendChild(card);
}

export function showLoading(host) {
    clear(host);
    skeleton(host);
}

// What «Retry» runs: the shell's refresh of the shown tab, set once at startup (setRetry).
let retryAction = function () {};

/** Make every «Retry» button built from now on run `run`. */
export function setRetry(run) {
    retryAction = run;
}

function retryButton(className) {
    return button(className, tr("mini_retry"), retryAction);
}

export function clearStale() {
    if (paneStatus) clear(paneStatus);
}

export function showStale(message, allowRetry) {
    if (!paneStatus) return;
    clear(paneStatus);
    var bar = el("div", "stale-bar");
    var text = tr("mini_stale_data");
    var line = el("span", "stale-text", text);
    if (message) line.appendChild(el("span", "stale-reason", message));
    bar.appendChild(line);
    if (allowRetry) bar.appendChild(retryButton(""));
    paneStatus.appendChild(bar);
}

export function showError(host, message, allowRetry) {
    clear(host);
    var box = el("div", "error");
    box.appendChild(el("p", "", message || tr("mini_error_read")));
    if (allowRetry) box.appendChild(retryButton("retry"));
    host.appendChild(box);
}

/** True when `host` already shows the error box with `message`. */
export function sameError(host, message) {
    var box = host && host.querySelector(".error > p");
    return !!box && box.textContent === (message || tr("mini_error_read"));
}

// An optional action ({label, run}) gives the empty pane a way forward.
export function emptyState(message, action) {
    var box = el("div", "empty");
    var icon = svgEl("svg");
    icon.setAttribute("viewBox", "0 0 48 48");
    icon.setAttribute("class", "empty-icon");
    icon.setAttribute("aria-hidden", "true");
    var circle = svgEl("circle");
    circle.setAttribute("cx", "24");
    circle.setAttribute("cy", "24");
    circle.setAttribute("r", "14");
    circle.setAttribute("fill", "none");
    circle.setAttribute("stroke", "currentColor");
    circle.setAttribute("stroke-width", "2");
    var path = svgEl("path");
    path.setAttribute("d", "M18 24h12");
    path.setAttribute("fill", "none");
    path.setAttribute("stroke", "currentColor");
    path.setAttribute("stroke-width", "2");
    path.setAttribute("stroke-linecap", "round");
    icon.appendChild(circle);
    icon.appendChild(path);
    box.appendChild(icon);
    box.appendChild(el("p", "", message));
    if (action && action.label) box.appendChild(button("retry", action.label, action.run));
    return box;
}
