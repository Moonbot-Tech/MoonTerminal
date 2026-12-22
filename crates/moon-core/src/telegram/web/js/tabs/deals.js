// The deals tab's Closed | Open switch over the trades and orders panes.
//
// Owns: the switch node.
// Exports: mountDealsSwitch, syncDealsSwitch.
// Must not: paint either pane: orders.js and trades.js do.

import { el } from "../core/dom.js";
import { tr } from "../core/i18n.js";
import { dealsSegment, selectTab } from "./shell.js";

let dealsSwitch = null;

// Closed | Open switch of the merged trades tab; it sits outside both panes like the period bar.
function dealsBar() {
    var bar = el("div", "segments");
    var segs = [["trades", "mini_deals_closed"], ["orders", "mini_deals_open"]];
    var i;
    for (i = 0; i < segs.length; i++) {
        (function (value, key) {
            var button = document.createElement("button");
            button.type = "button";
            button.textContent = tr(key);
            button.setAttribute("data-seg", value);
            button.addEventListener("click", function () {
                selectTab(value);
            });
            bar.appendChild(button);
        })(segs[i][0], segs[i][1]);
    }
    return bar;
}

function paintDealsPressed() {
    var nodes = dealsSwitch.querySelectorAll("button");
    var i;
    for (i = 0; i < nodes.length; i++) {
        var on = nodes[i].getAttribute("data-seg") === dealsSegment;
        nodes[i].className = on ? "active" : "";
        nodes[i].setAttribute("aria-pressed", on ? "true" : "false");
    }
}

/** Keep both rail captions below the switch even when translated labels wrap. */
export function mountDealsSwitch() {
    dealsSwitch = document.getElementById("deals-switch");
    if (!dealsSwitch) return;
    dealsSwitch.appendChild(dealsBar());
    new ResizeObserver(() => {
        dealsSwitch.parentElement.style.setProperty("--deals-h", dealsSwitch.offsetHeight + "px");
    }).observe(dealsSwitch);
}

/** Show the switch on the deals panes only, with the shown one pressed (a tab-change listener). */
export function syncDealsSwitch(name) {
    if (!dealsSwitch) return;
    dealsSwitch.hidden = !(name === "orders" || name === "trades");
    paintDealsPressed();
}
