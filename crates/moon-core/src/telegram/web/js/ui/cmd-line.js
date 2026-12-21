// Short status messages in the Mini App header.
//
// Owns: a separate expiry timer for each line.
// Exports: showCmdLine, showScreenStatus.
// Must not: let a delayed window notification replace a command outcome.

import { observesHeader, syncHeaderHeight } from "./header.js";

/** Count visible time separately and discard window feedback once it is too old to help. */
function statusLine(id, maxAge) {
    var revealBy = null;
    var node = document.getElementById(id);
    var timer = null;
    var visibility = typeof ResizeObserver === "function" ? new ResizeObserver(syncExpiry) : null;
    /** A chart may temporarily hide the header during a price pick or a receipt. */
    function syncExpiry() {
        if (!node.textContent || !node.getClientRects().length) {
            clearTimeout(timer);
            timer = !visibility && node.textContent ? setTimeout(syncExpiry, 500) : null;
        } else if (timer === null || !visibility) {
            // Age limits admission only. A fresh reveal gets its full four seconds.
            if (revealBy !== null && Date.now() >= revealBy) {
                show("");
                return;
            }
            timer = setTimeout(function () {
                if (!node.getClientRects().length) syncExpiry();
                else show("");
            }, 4000);
        }
    }
    /** Replace any deferred message and observe only while there is feedback to show. */
    function show(text) {
        clearTimeout(timer);
        timer = null;
        revealBy = text && maxAge ? Date.now() + maxAge : null;
        node.textContent = text || "";
        if (!observesHeader) syncHeaderHeight();
        if (visibility) {
            visibility.disconnect();
            if (text) visibility.observe(node);
        }
        syncExpiry();
    }
    return show;
}

/** The latest command result, also used for trading feedback outside the chart. */
export const showCmdLine = statusLine("cmd-status");

/** Window feedback can arrive after the user has moved on to another action. */
export const showScreenStatus = statusLine("fullscreen-status", 10000);
