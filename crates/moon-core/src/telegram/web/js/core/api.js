// The host API client: one POST at a time through a FIFO queue, retries, and the write intent ids.
//
// Owns: the request queue and the job in flight, the one scheduled background read (setPoll), the
//   read cadence (POLL_MS, REPORT_POLL_MS) and the retry policy.
// Exports: api, cancelPending, cancelChartReads, setPoll / clearPoll, the failure tests (transientFailure,
//   commandUnresolved), onAccessDenied, newIntent and the timing constants.
// Must not: paint anything or know a tab: callers decide what a reply means.

import { tr } from "./i18n.js";
import { initData } from "./telegram.js";

export const POLL_MS = 2000;

// The backend keeps a finished report for 15 s, so a faster report poll returns the same data.
export const REPORT_POLL_MS = 15000;

const RETRY_MS = [1000, 2000, 4000];

const REPORT_RETRY_LIMIT = 6;

const REPORT_RETRY_MS = 2000;

// The server answers within 5 s; a request still open well past that is dead, and the queue is serial.
export const FETCH_TIMEOUT_MS = 12000;

let queue = [];

let busy = false;

let currentJob = null;

let pollTimer = null;

let accessDenied;

/** Notify the shell even when a chart, sheet or command bypasses the tab reader. */
export function onAccessDenied(listener) {
    accessDenied = listener;
}

// One POST at a time. 503 and 504 retry three times (1s, 2s, 4s) before reporting the final failure.
// /api/report retries six times, two seconds apart, so a slow month read can land in the cache.
// The tick polls and /api/detects never retry here: they ask again on their own timers.
export function api(path, body, keep) {
    return new Promise(function (resolve) {
        queue.push({
            path: path,
            body: body || {},
            resolve: resolve,
            cancelled: false,
            keep: !!keep,
            attempt: 0,
            waiting: false,
            timer: null,
            abort: null
        });
        pump();
    });
}

/** Start the oldest retained request once the active job has settled. */
function pump() {
    if (busy) return;
    if (!queue.length) return;
    busy = true;
    currentJob = queue.shift();
    runJob(currentJob);
}

function settle(job) {
    if (currentJob !== job) return;
    currentJob = null;
    busy = false;
    pump();
}

/** Settle dropped reads immediately so their owners can release in-flight guards. */
export function cancelPending() {
    clearPoll();
    cancelReads(function () { return true; });
}

/** Leave unrelated requests and the current market's metadata alone on a timeframe switch. */
export function cancelChartReads(leavingMarket) {
    cancelReads(function (path) {
        return path === "/api/coin/ticks" || path === "/api/coin/history" || (leavingMarket && path === "/api/chart/market");
    });
}

/** Drop only the selected reads, preserving the queue order of all other jobs. */
function cancelReads(matches) {
    var kept = [];
    var i;
    for (i = 0; i < queue.length; i++) {
        if (queue[i].keep || !matches(queue[i].path)) kept.push(queue[i]);
        else queue[i].resolve({ ok: false, status: 0, cancelled: true, retry: false, error: "" });
    }
    queue = kept;
    var job = currentJob;
    if (!job || job.keep || !matches(job.path)) return;
    job.cancelled = true;
    if (job.timer) {
        clearTimeout(job.timer);
        job.timer = null;
    }
    if (job.abort) job.abort();
    if (job.waiting) {
        job.waiting = false;
        job.resolve({ ok: false, status: 0, cancelled: true, retry: false, error: "" });
        settle(job);
    }
}

/** Revoke before any promise continuation can expose the previous grant's data. */
function finish(job, result) {
    job.resolve(result);
    settle(job);
    if (result.status === 401 || result.status === 403) accessDenied?.(result, job.path);
}

/** Send the active job and settle a cancelled read even if the transport completed. */
function runJob(job) {
    var controller = typeof AbortController === "function" ? new AbortController() : null;
    job.abort = controller ? function () { controller.abort(); } : null;
    var opts = {
        method: "POST",
        headers: {
            "Content-Type": "application/json",
            "X-Telegram-Init-Data": initData()
        },
        body: JSON.stringify(job.body)
    };
    if (controller) opts.signal = controller.signal;
    var deadline = controller ? setTimeout(function () { controller.abort(); }, FETCH_TIMEOUT_MS) : null;
    fetch(job.path, opts).then(function (response) {
        return response.text().then(function (text) {
            if (deadline) clearTimeout(deadline);
            var parsed = null;
            if (text) {
                try {
                    parsed = JSON.parse(text);
                } catch (err) {
                    parsed = null;
                }
            }
            return { status: response.status, ok: response.ok, parsed: parsed, text: text };
        });
    }).then(function (pack) {
        if (job.cancelled) {
            finish(job, { ok: false, status: 0, cancelled: true, retry: false, error: "" });
            return;
        }
        // Tick polls ask again on their own timer and judge a 503/504 themselves.
        if ((pack.status === 503 || pack.status === 504) && job.path !== "/api/trade/ticks" && job.path !== "/api/order/ticks" && job.path !== "/api/coin/ticks") {
            if (job.attempt < retryLimit(job)) {
                var wait = retryWait(job);
                job.attempt += 1;
                job.waiting = true;
                job.timer = setTimeout(function () {
                    job.timer = null;
                    job.waiting = false;
                    runJob(job);
                }, wait);
                return;
            }
        }
        if (!pack.ok || !pack.parsed || typeof pack.parsed !== "object" || Array.isArray(pack.parsed)) {
            finish(job, failure(pack.status, pack.parsed, job.path));
            return;
        }
        finish(job, { ok: true, status: pack.status, data: pack.parsed, raw: pack.text });
    }).catch(function () {
        if (deadline) clearTimeout(deadline);
        if (job.cancelled) {
            finish(job, { ok: false, status: 0, cancelled: true, retry: false, error: "" });
            return;
        }
        finish(job, failure(0, null, job.path));
    });
}

/** Only an explicit queue rejection means busy. Keep the final reason after retries. */
export function failure(status, data, path) {
    var reason = data && data.error;
    var retry = status !== 401 && status !== 403;
    var error = tr("mini_error_read");
    var kind = "read";
    if (status === 401) {
        kind = "expired";
        error = tr("mini_error_stale_session");
    } else if (status === 403) {
        kind = "denied";
        error = tr("mini_shell_denied");
    } else if (!status || (status === 503 && reason === "unavailable")) {
        var write = TRADE_WRITES[path] || path === "/api/core/reconnect" ||
            path === "/api/strategy/edit" || path === "/api/notify/save";
        kind = status && write ? "rejected" : "noreply";
        error = tr(kind === "rejected" ? "mini_cmd_failed" : "mini_error_noreply_note");
    } else if (status === 503 && reason === "busy") {
        kind = "busy";
        error = tr("mini_error_busy");
    } else if (status === 504 || status === 503) {
        kind = "timeout";
        error = tr("mini_error_timeout") + ". " + tr("mini_error_later") + ".";
    } else if (status === 500 && path === "/api/strategies") {
        kind = "readFailed";
    } else if ((status >= 200 && status < 300) || (status === 500 && (slowRead(path) || path === "/api/detects"))) {
        kind = "unreadable";
        error = tr("mini_error_unreadable");
    }
    return { ok: false, status, data, kind, error, retry };
}

// Database reads (report, trades) get the long retry so a slow read can land in the cache.
function slowRead(path) {
    return path === "/api/report" || path === "/api/trades";
}

// A lost response does not imply a failed trade. Only chart writes with an intent can
// check the result, and replaying a cancellation could affect newly opened orders.
const TRADE_WRITES = {
    "/api/panic": true,
    "/api/order/cancel": true,
    "/api/core/cancel_all": true,
    "/api/core/switch": true,
    "/api/cores/switch": true,
    "/api/strategy/toggle": true,
    "/api/chart/order": true,
    "/api/chart/move": true,
    "/api/chart/take": true,
    "/api/chart/cancel_buys": true,
    "/api/chart/join": true,
    "/api/chart/split": true,
    "/api/chart/leverage": true
};

/** Keep trade commands single-shot and leave scheduled reads to their own timers. */
function retryLimit(job) {
    if (job.path === "/api/detects" || job.path === "/api/chart/intent" || TRADE_WRITES[job.path]) return 0;
    // Both editors verify lost writes by reading. Replaying a save could conflict with itself.
    if (job.path === "/api/strategy/edit" || job.path === "/api/notify/save") return 0;
    // The chart retries history and market metadata on its own timers. Sleeping in the
    // shared queue would hold up the price stream behind a busy market.
    if (job.path === "/api/coin/history" || job.path === "/api/chart/market") return 0;
    return slowRead(job.path) ? REPORT_RETRY_LIMIT : RETRY_MS.length;
}

/** A read failure that may pass by itself: busy (503), late (504) or no connection (0). */
export function transientFailure(res) {
    return !res.cancelled && (res.status === 0 || res.status === 503 || res.status === 504);
}

function retryWait(job) {
    if (slowRead(job.path)) return REPORT_RETRY_MS;
    return RETRY_MS[job.attempt];
}

export function clearPoll() {
    if (pollTimer) {
        clearTimeout(pollTimer);
        pollTimer = null;
    }
}

/** Arm the one scheduled background read; cancelPending drops it with the queued reads. */
export function setPoll(run, ms) {
    pollTimer = setTimeout(function () {
        pollTimer = null;
        run();
    }, ms);
}

/** A fresh write id: 8-64 of [A-Za-z0-9_-], never reused, so a host never runs a write twice. */
export function newIntent() {
    var bytes = null;
    try {
        if (window.crypto && typeof window.crypto.getRandomValues === "function") bytes = window.crypto.getRandomValues(new Uint8Array(12));
    } catch (err) {
        bytes = null;
    }
    var tail = "";
    var i;
    for (i = 0; i < 12; i++) {
        var b = bytes ? bytes[i] : Math.floor(Math.random() * 256);
        tail += (b % 36).toString(36);
    }
    return "mt-" + Date.now().toString(36) + "-" + tail;
}

// Cancelled, a dropped connection, or 504: the page cannot tell whether the command landed.
export function commandUnresolved(res) {
    return !!(res && (res.cancelled || res.status === 0 || res.status === 504));
}
