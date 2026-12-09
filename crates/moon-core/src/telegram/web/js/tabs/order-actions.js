// An order's owner actions: cancel and Panic Sell, in a row and in its sheet.
//
// Owns: nothing.
// Exports: orderActions.
// Must not: decide the outcome line: commands.js does.

import { el } from "../core/dom.js";
import { withCoin } from "../core/format.js";
import { tr } from "../core/i18n.js";
import { commandBusy, runCommand } from "./commands.js";

// Owner order actions, a labelled pair on their own line under the figures. Colours name the
// action, never the side: cancel is neutral, Panic Sell the danger tone on every row.
// Drawn only when can_control is true.
export function orderActions(row, order) {
    var line = el("div", "order-actions");
    var cancel = document.createElement("button");
    cancel.type = "button";
    cancel.className = "cmd cmd-cancel";
    cancel.textContent = "✕ " + tr("mini_cancel");
    cancel.disabled = commandBusy;
    var panic = document.createElement("button");
    panic.type = "button";
    panic.className = "cmd cmd-danger";
    var panicLabel = tr(order.panic_armed ? "mini_panic_off" : "mini_panic_sell");
    panic.textContent = (order.panic_armed ? "↺ " : "⚡ ") + panicLabel;
    panic.disabled = commandBusy;
    // A whole-row tap opens the chart; the action line is its own zone, so neither a button
    // press nor a tap in the gap around the buttons ever reaches the row.
    line.addEventListener("click", function (event) {
        event.stopPropagation();
    });
    line.addEventListener("keydown", function (event) {
        event.stopPropagation();
    });
    cancel.addEventListener("click", function () {
        if (commandBusy) return;
        runCommand(
            withCoin(tr("mini_cancel_confirm"), order.coin),
            "/api/order/cancel",
            { core: order.core, uid: order.uid }
        );
    });
    panic.addEventListener("click", function () {
        if (commandBusy) return;
        var key = order.panic_armed ? "mini_panic_off_confirm" : "mini_panic_confirm";
        runCommand(
            withCoin(tr(key), order.coin),
            "/api/panic",
            { core: order.core, market: order.market, on: !order.panic_armed }
        );
    });
    line.appendChild(cancel);
    line.appendChild(panic);
    row.appendChild(line);
}
