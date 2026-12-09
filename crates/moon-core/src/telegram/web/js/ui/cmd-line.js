// The header's command line: one line of feedback that fades after four seconds.
//
// Owns: its fade timer.
// Exports: showCmdLine.
// Must not: decide what to say: callers pass the text.

import { el } from "../core/dom.js";
import { header, observesHeader, syncHeaderHeight } from "./header.js";

let cmdTimer = null;

export function showCmdLine(text) {
    var node = document.getElementById("cmd-status");
    if (!node) {
        node = el("p", "cmd-status", "");
        node.id = "cmd-status";
        if (header) header.appendChild(node);
        else document.body.appendChild(node);
    }
    if (cmdTimer) {
        clearTimeout(cmdTimer);
        cmdTimer = null;
    }
    node.textContent = text || "";
    node.hidden = !text;
    if (!observesHeader) syncHeaderHeight();
    if (!text) return;
    cmdTimer = setTimeout(function () {
        cmdTimer = null;
        node.textContent = "";
        node.hidden = true;
        if (!observesHeader) syncHeaderHeight();
    }, 4000);
}
