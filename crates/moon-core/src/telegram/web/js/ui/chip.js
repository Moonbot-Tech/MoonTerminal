// Chips: a row of choice chips and the pressed state of one.
//
// Owns: nothing.
// Exports: chartChips, pressChip.
// Must not: decide what a choice does: the caller passes that in.

import { el } from "../core/dom.js";
import { tr } from "../core/i18n.js";
import { button } from "./button.js";

// A row of view chips; `extra` (the follow button) sits at the far end.
export function chartChips(host, items, active, onPick, extra) {
    var row = el("div", "chart-tf");
    var i;
    for (i = 0; i < items.length; i++) {
        (function (key, labelKey) {
            var chip = button("chart-chip", tr(labelKey), function () { onPick(key); });
            chip.setAttribute("data-range", key);
            row.appendChild(chip);
        })(items[i][0], items[i][1]);
    }
    if (extra) {
        row.appendChild(el("span", "chart-spacer"));
        row.appendChild(extra);
    }
    pressChip(row, active);
    host.appendChild(row);
    return row;
}

export function pressChip(row, key) {
    var nodes = row.querySelectorAll("[data-range]");
    var i;
    for (i = 0; i < nodes.length; i++) {
        var on = nodes[i].getAttribute("data-range") === key;
        nodes[i].classList.toggle("on", on);
        nodes[i].setAttribute("aria-pressed", on ? "true" : "false");
    }
}
