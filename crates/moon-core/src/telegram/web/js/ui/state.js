// Pane states: loading skeleton, error, stale bar and empty state.
//
// Owns: what «Retry» runs (setRetry).
// Exports: skeleton, showLoading, showError, showStale, clearStale, emptyState,
//   emptyList, setRetry.
// Must not: decide when a state shows: the shell does.

import { clear, el, svgEl } from "../core/dom.js";
import { tr } from "../core/i18n.js";
import { button, chartIcon } from "./button.js";

const paneStatus = document.getElementById("pane-status");
let warningHost = paneStatus;

/** Reflow sticky headings when a translation, scaling or rotation changes the warning. */
function sizeWarning() {
    paneStatus.parentNode.style.setProperty("--stale-h", paneStatus.offsetHeight + "px");
}

if (typeof ResizeObserver === "function") new ResizeObserver(sizeWarning).observe(paneStatus);

/** A list can supply its bar widths instead of the default summary and five rows. */
export function skeleton(host, listWidths) {
    host.appendChild(el("p", "sr-only", tr("mini_loading")));
    var card = el("div", "skeleton");
    card.setAttribute("aria-hidden", "true");
    if (!listWidths) card.appendChild(el("div", "skel skel-hero"));
    var widths = listWidths || ["72%", "48%", "64%", "40%", "56%"];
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

/** Replace the pane while retaining the shared loading announcement. */
export function showLoading(host, listWidths) {
    clear(host);
    skeleton(host, listWidths);
}

// What «Retry» runs: the shell's refresh of the shown tab, set once at startup (setRetry).
let retryAction = function () {};

/** Make every «Retry» button built from now on run `run`. */
export function setRetry(run) {
    retryAction = run;
}

/** Remove the previous pane's warning before mounting a new pane. */
export function clearStale() {
    clear(warningHost);
    warningHost = paneStatus;
    sizeWarning();
}

/** Keep the same Retry button across failed polls so a press in progress survives. */
export function showStale(res, auto, held, host = paneStatus) {
    var note = held ? tr("mini_stale_hold") : auto ? tr("mini_stale_auto") : "";
    var retry = res.retry && !held;
    var tag = JSON.stringify([res.error, note, retry]);
    if (host === warningHost && host.firstChild?.dataset.tag === tag) return;
    clearStale();
    warningHost = host;
    var bar = el("div", "stale-bar");
    bar.dataset.tag = tag;
    var line = bar.appendChild(el("div", "stale-text", tr("mini_stale_short")));
    line.appendChild(el("span", "stale-reason", res.error + (note && !held ? " · " + note : "")));
    if (held) bar.appendChild(el("span", "stale-held", note));
    if (retry) bar.appendChild(button("", tr("mini_retry"), retryAction));
    host.appendChild(bar);
    sizeWarning();
}

/** Session checks explain a failed connection without guessing why the host is unreachable. */
function problem(res, startup) {
    switch (res.kind) {
    case "expired": return ["clock", "mini_error_expired", "mini_error_reopen"];
    case "denied": return ["lock", "mini_error_denied", "mini_error_pair"];
    case "busy": return ["gauge", "mini_error_busy_title", "mini_error_later"];
    case "timeout": return ["hourglass", "mini_error_timeout", "mini_error_later"];
    case "readFailed": return ["readError", "mini_error_read", "mini_error_later"];
    default:
        if (startup) return ["noLink", "mini_shell_check_failed", "mini_shell_check_failed_note"];
        if (res.kind === "unreadable") return ["readError", "mini_error_unreadable", "mini_error_unreadable_note"];
        return ["noLink", "mini_error_noreply", res.kind === "noreply" ? "mini_error_noreply_note" : "mini_error_read"];
    }
}

/** Show the same panel at boot and in a pane, with a retry only for recoverable failures. */
export function showError(host, res, auto, restart) {
    var [icon, title, note] = problem(res, !!restart);
    var tag = JSON.stringify([title, note, auto, res.retry]);
    if (host.firstChild && host.firstChild.dataset && host.firstChild.dataset.tag === tag) return;
    clear(host);
    var box = host.appendChild(el("div", "error"));
    box.dataset.tag = tag;
    box.appendChild(chartIcon(icon));
    box.appendChild(el("h3", "", tr(title)));
    box.appendChild(el("p", "", tr(note)));
    if (auto) box.appendChild(el("p", "auto-note", tr("mini_error_auto_note")));
    if (res.retry) box.appendChild(button("retry", tr("mini_retry"), restart || retryAction));
}

/** A self-refreshing list explains what will populate it without a second Retry. */
export function emptyList(icon, title, note) {
    var box = el("div", "empty list-empty");
    box.appendChild(chartIcon(icon));
    box.appendChild(el("h3", "", tr(title)));
    if (note) box.appendChild(el("p", "", tr(note)));
    return box;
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
