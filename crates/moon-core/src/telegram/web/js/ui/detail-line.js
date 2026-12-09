// One label and value row of a detail card.
//
// Owns: nothing.
// Exports: detailLine.
// Must not: format the value: callers pass text.

import { el } from "../core/dom.js";

export function detailLine(card, label, value) {
    var line = el("div", "row spread");
    line.appendChild(el("span", "k", label));
    var shown = value == null || value === "" ? "—" : value;
    line.appendChild(el("span", "num", shown));
    card.appendChild(line);
}
