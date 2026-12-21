// An order's owner actions: cancel and Panic Sell, in its sheet.
//
// Owns: the sheet's last confirmed Panic Sell state.
// Exports: orderActions.
// Must not: decide the outcome line: commands.js does.

import { el } from "../core/dom.js";
import { withCoin } from "../core/format.js";
import { tr } from "../core/i18n.js";
import { commandBusy, runCommand } from "./commands.js";

/** Keep the same sheet's label, confirmation and next target on the confirmed market state. */
export function orderActions(host, order) {
    var slot = host.appendChild(el("div", "sheet-outcomes"));
    slot.setAttribute("role", "status");
    slot.dataset.order = JSON.stringify([order.core, order.uid]);
    slot.dataset.market = JSON.stringify([order.core, order.market]);
    var line = el("div", "order-actions");
    var cancel = document.createElement("button");
    cancel.type = "button";
    cancel.className = "cmd cmd-cancel";
    cancel.textContent = "✕ " + tr("mini_cancel");
    cancel.disabled = commandBusy;
    var panic = document.createElement("button");
    panic.type = "button";
    panic.className = "cmd cmd-danger";
    var armed = order.panic_armed;
    /** Update only this button, preserving the sheet's live chart and focus. */
    function paintPanic() {
        panic.textContent = (armed ? "↺ " : "⚡ ") + tr(armed ? "mini_panic_off" : "mini_panic_sell");
    }
    paintPanic();
    panic.disabled = commandBusy;
    cancel.addEventListener("click", function () {
        if (commandBusy) return;
        runCommand(
            withCoin(tr("mini_cancel_confirm"), order.coin),
            "/api/order/cancel",
            { core: order.core, uid: order.uid }, null, order
        );
    });
    panic.addEventListener("click", function () {
        if (commandBusy) return;
        var key = armed ? "mini_panic_off_confirm" : "mini_panic_confirm";
        runCommand(
            withCoin(tr(key), order.coin),
            "/api/panic",
            { core: order.core, market: order.market, on: !armed },
            function (result) {
                if (typeof result.armed !== "boolean") return;
                armed = result.armed;
                paintPanic();
            }, order
        );
    });
    line.appendChild(cancel);
    line.appendChild(panic);
    host.appendChild(line);
}
