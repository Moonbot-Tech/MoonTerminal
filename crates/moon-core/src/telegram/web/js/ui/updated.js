// The header's age line: how long ago the shown tab last read well.
//
// Owns: the last good read time per tab and the ticking timer.
// Exports: markUpdated, paintUpdated, startUpdatedTimer, stopUpdatedTimer.
// Must not: read anything: the tabs report a good read through markUpdated.

import { POLL_MS, REPORT_POLL_MS } from "../core/api.js";
import { twoDigits } from "../core/format.js";
import { tr } from "../core/i18n.js";
import { current } from "../core/nav.js";
import { pageVisible } from "../core/telegram.js";
import { headerIsNarrow } from "./header.js";

const updated = document.getElementById("app-updated");

const lastOk = {};

let updatedTimer = null;

let lastClock = "";

// Fixed clock is 24-hour HH:MM:SS. The word stays when the header is wider than 300px of the
// Medium page and is dropped at that width and under (header.js headerIsNarrow, which follows
// Settings → Scale), so the title row never wraps.
function clockNow() {
    var now = new Date();
    return twoDigits(now.getHours()) + ":" + twoDigits(now.getMinutes()) + ":" + twoDigits(now.getSeconds());
}

function staleAfter(name) {
    return name === "report" || name === "trades" ? REPORT_POLL_MS * 2 : Math.max(POLL_MS * 5, 15000);
}

// Relative age of the current tab's last good read; the fixed clock rides the tooltip.
export function paintUpdated() {
    if (!current || !lastOk[current]) {
        updated.hidden = true;
        return;
    }
    var age = Date.now() - lastOk[current];
    var secs = Math.max(0, Math.floor(age / 1000));
    var rel;
    if (secs < 5) rel = tr("mini_updated_now");
    else if (secs < 60) rel = tr("mini_updated_secs").replace("{n}", String(secs));
    else rel = tr("mini_updated_mins").replace("{n}", String(Math.floor(secs / 60)));
    var word = tr("mini_updated");
    var bare = secs < 5 || headerIsNarrow() || !word;
    updated.textContent = bare ? rel : word + " " + rel;
    updated.title = lastClock;
    updated.className = age > staleAfter(current) ? "updated updated-stale" : "updated";
    updated.hidden = false;
}

export function startUpdatedTimer() {
    if (updatedTimer || !pageVisible()) return;
    updatedTimer = setInterval(paintUpdated, 1000);
}

export function stopUpdatedTimer() {
    if (!updatedTimer) return;
    clearInterval(updatedTimer);
    updatedTimer = null;
}

export function markUpdated(name) {
    lastClock = clockNow();
    lastOk[name] = Date.now();
    paintUpdated();
}
