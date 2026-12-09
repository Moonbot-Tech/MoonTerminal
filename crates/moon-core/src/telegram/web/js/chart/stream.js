// The live WebSocket stream of a market's prints.
//
// Owns: nothing beyond each stream's own socket state.
// Exports: liveStream.
// Must not: merge or draw: it hands batches to its caller.

import { finiteNumber } from "../core/format.js";
import { initData } from "../core/telegram.js";
import { STREAM_FINAL_CODES, STREAM_READY_MS, STREAM_RETRY_MS, STREAM_SILENCE_MS } from "./constants.js";

/**
 * The Chart tab's live push socket for one market (`GET /api/live`). It opens while `want()`
 * holds, sends the launch's initData as its first message (a browser cannot put a header on a
 * WebSocket, and a URL would land in proxy logs), and hands each prints frame to `on.frame`.
 * `on.up()` says the prints flow over it, `on.down()` that the poll must carry them again; a
 * drop is reopened after STREAM_RETRY_MS, silently. A close the host means for good
 * (STREAM_FINAL_CODES) ends it: the poll then meets the same refusal and shows it.
 * @param {object} ref The market: {core, market}.
 * @param {function(): ?number} since The tape cursor to resume from (host ms), or null.
 * @param {function(): boolean} want Whether the socket should be open now.
 * @param {object} on Callbacks: up(), down(), frame(msg).
 * @returns {object} sync() to open or close it as `want()` says, stop() to end it, up().
 */
export function liveStream(ref, since, want, on) {
    var s = { ws: null, up: false, done: false, tries: 0, timer: null, watchdog: null };
    function watch(ms) {
        if (s.watchdog) clearTimeout(s.watchdog);
        var ws = s.ws;
        s.watchdog = setTimeout(function () {
            s.watchdog = null;
            if (ws && s.ws === ws) ws.close();
        }, ms);
    }
    function lost(ws, code) {
        if (s.ws !== ws) return;
        s.ws = null;
        if (s.watchdog) clearTimeout(s.watchdog);
        s.watchdog = null;
        var was = s.up;
        s.up = false;
        if (was) on.down();
        if (STREAM_FINAL_CODES[code]) {
            s.done = true;
            return;
        }
        retry();
    }
    function connect() {
        s.timer = null;
        if (s.done || s.ws || !want()) return;
        var ws;
        try {
            ws = new WebSocket((location.protocol === "https:" ? "wss://" : "ws://") + location.host + "/api/live");
        } catch (err) {
            retry();
            return;
        }
        s.ws = ws;
        watch(STREAM_READY_MS);
        ws.onopen = function () {
            if (s.ws !== ws) return;
            var hello = { init_data: initData(), core: ref.core, market: ref.market };
            var cursor = since();
            if (finiteNumber(cursor)) hello.since_ms = cursor;
            ws.send(JSON.stringify(hello));
        };
        ws.onmessage = function (event) {
            if (s.ws !== ws) return;
            var msg = null;
            try {
                msg = JSON.parse(event.data);
            } catch (err) {
                msg = null;
            }
            if (!msg || typeof msg !== "object") return;
            watch(STREAM_SILENCE_MS);
            if (msg.t === "ready" && !s.up) {
                s.up = true;
                s.tries = 0;
                on.up();
            } else if (msg.t === "ticks" && s.up) {
                on.frame(msg);
            }
        };
        ws.onclose = function (event) { lost(ws, event.code); };
    }
    function retry() {
        if (s.done || s.timer || !want()) return;
        var ms = STREAM_RETRY_MS[Math.min(s.tries, STREAM_RETRY_MS.length - 1)];
        s.tries += 1;
        s.timer = setTimeout(connect, ms);
    }
    // Close without a retry: the page let the socket go (another tab, a hidden page, candles).
    function release() {
        if (s.timer) clearTimeout(s.timer);
        s.timer = null;
        var ws = s.ws;
        if (!ws) return;
        lost(ws, 1000);
        if (s.timer) clearTimeout(s.timer);
        s.timer = null;
        s.tries = 0;
        ws.onclose = null;
        ws.close(1000);
    }
    return {
        sync: function () {
            if (s.done) return;
            if (!want()) release();
            else if (!s.ws && !s.timer) connect();
        },
        stop: function () {
            release();
            s.done = true;
        },
        up: function () { return s.up; }
    };
}
