// The age and More clock share one successful read per pane, including each report period.
// Exports the pane selection, read lifecycle and visibility timer. Never initiates reads.

import { el } from "../core/dom.js";
import { clockAt } from "../core/format.js";
import { tr, trf } from "../core/i18n.js";
import { current } from "../core/nav.js";
import { pageVisible } from "../core/telegram.js";
import { syncReadFeedback } from "./cmd-line.js";

const updated = document.getElementById("app-updated");
const lastOk = new Map();
const chartDenied = new Set();
let pane = "";
let caption = "";
let reading = false;
let failed = false;
let updatedTimer = null;

/** Discard a pane's stamp when it no longer holds the matching snapshot. */
export function selectClock(key, name, hasSnapshot = true) {
    if (!hasSnapshot) lastOk.delete(key);
    pane = key;
    caption = name;
    reading = false;
    failed = false;
    syncReadFeedback(null);
    paintUpdated();
}

/** A temporary refresh does not reset or recolour an overdue number. */
export function readState(busy, error) {
    reading = busy;
    syncReadFeedback(busy ? current : null);
    failed = !!error && error.retry;
    if (error && (error.status === 401 || error.status === 403)) lastOk.delete(pane);
    paintUpdated();
}

/** A healthy stream cannot restore the clock while the other chart read is forbidden. */
export function chartRead(source, status) {
    if (status === 401 || status === 403) {
        chartDenied.add(source);
        lastOk.delete("chart");
        if (current === "chart") paintUpdated();
    } else if (status === 200 && current === "chart") {
        chartDenied.delete(source);
        if (!chartDenied.size) markUpdated("chart");
    }
}

/** Keep elapsed time compact and independent of the longer Detects captions. */
function elapsed(ms) {
    if (ms < 5000) return tr("mini_age_now");
    if (ms < 60000) return trf("mini_age_secs", { n: Math.floor(ms / 1000) });
    return trf("mini_age_mins", { n: Math.floor(ms / 60000) });
}

/** Refresh the open sheet too, including a first successful read or loss of access. */
export function paintUpdated() {
    var stamp = lastOk.get(pane);
    var age = Date.now() - stamp;
    var manual = current === "settings";
    var limit = ["report", "trades", "orders"].includes(current) ? 30000 : 15000;
    var overdue = !manual && age > limit;
    var menu = document.getElementById("app-more");
    var more = menu.getAttribute("aria-expanded") === "true";
    menu.hidden = manual && document.getElementById("app-fullscreen").hidden && !more;
    var word = !stamp ? (more && !manual ? "none" : reading ? "loading" : failed ? "failed" : "none")
        : reading ? "refreshing" : manual ? "read" : "fresh";
    updated.className = "updated " + word + (overdue ? " overdue" : "") + (manual ? " manual" : "");
    updated.replaceChildren(el("span", "age-label", tr(word === "fresh" ? "mini_age_updated" : "mini_age_" + word)));
    if (stamp) updated.appendChild(el("b", "num", elapsed(age)));
    updated.title = stamp ? clockAt(stamp) : "";
    if (menu.hidden && stamp) updated.appendChild(el("span", "num", updated.title));
    var clock = document.querySelector("#sheet .chart-updated");
    if (clock) {
        var text = stamp ? trf("mini_more_clock", { time: updated.title, tab: caption }) : tr("mini_more_no_read");
        if (clock.textContent !== text) clock.textContent = text;
    }
}

/** Update only while the host considers the page visible. */
export function startUpdatedTimer() {
    if (!updatedTimer && pageVisible()) updatedTimer = setInterval(paintUpdated, 1000);
}

/** Release the ticker while hidden. */
export function stopUpdatedTimer() {
    clearInterval(updatedTimer);
    updatedTimer = null;
}

/** A save can finish after leaving Settings. Never stamp the tab that replaced it. `age` is how
 * old the host says the data already was, for a list it answers while reading a newer one. */
export function markUpdated(name, age) {
    lastOk.set(name === current ? pane : name, Date.now() - (age || 0));
    if (name === current) readState(false);
}
