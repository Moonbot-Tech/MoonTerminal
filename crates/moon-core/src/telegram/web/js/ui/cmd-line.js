// Short status messages in the Mini App header.
//
// Owns: a separate expiry timer for each line.
// Exports: showCmdLine, showScreenStatus.
// Must not: let a delayed window notification replace a command outcome.

import { observesHeader, syncHeaderHeight } from "./header.js";

/** Keep the live region mounted so assistive technology announces each change. */
function statusLine(id) {
    var node = document.getElementById(id);
    var timer = null;
    return function show(text) {
        clearTimeout(timer);
        node.textContent = text || "";
        if (!observesHeader) syncHeaderHeight();
        if (text) timer = setTimeout(function () { show(""); }, 4000);
    };
}

/** The latest command result, also used for trading feedback outside the chart. */
export const showCmdLine = statusLine("cmd-status");

/** Window feedback can arrive after the user has moved on to another action. */
export const showScreenStatus = statusLine("fullscreen-status");
