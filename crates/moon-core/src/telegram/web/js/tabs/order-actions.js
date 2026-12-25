// The selected order owns the two existing actions. The shared command layer owns delivery.
// Export orderActions. Never start a second read or change a target after confirmation.

import { el } from "../core/dom.js";
import { sideLabel, withCoin } from "../core/format.js";
import { tr, trf } from "../core/i18n.js";
import { payloads } from "../core/store.js";
import { button } from "../ui/button.js";
import { groupBy } from "../ui/group.js";
import { commandBusy, runCommand } from "./commands.js";
import { compactCore } from "./outcomes.js";

/** Only a returned boolean may update the whole market before the next snapshot. */
function reflectPanic(order, armed) {
    var market = JSON.stringify([order.core, order.market]);
    for (var row of document.querySelectorAll(".order-row")) {
        if (row.dataset.market !== market) continue;
        var badge = row.querySelector(".order-armed");
        if (!armed) badge?.remove();
        else if (!badge) row.querySelector(".order-top").appendChild(el("span", "badge order-armed", tr("mini_panic_armed")));
    }
}

/** Reconcile badges even when the response bytes match the previous, pre-command read. */
export function syncPanicRows(orders) {
    var byOrder = new Map(orders.map(o => [JSON.stringify([o.core, o.uid]), o]));
    for (var row of document.querySelectorAll(".order-row")) {
        var order = byOrder.get(row.dataset.order);
        if (order && !!order.panic_armed !== !!row.querySelector(".order-armed")) reflectPanic(order, order.panic_armed);
    }
}

/**
 * Panic's question, from the fullest wording to the shortest (askConfirm picks): every order of the
 * market, then their count by side, then the scope alone, which still names the coin and the core.
 */
function panicQuestion(rows, coin, core) {
    var ask = trf("mini_panic_confirm", { coin, core }) + "\n\n";
    var scope = trf("mini_panic_scope", { coin, core });
    var others = "\n" + trf("mini_panic_other_cores", { coin });
    if (rows.length < 2) return [ask + scope + others, scope + others];
    var list = rows.map(o => [sideLabel(o.side), o.entry_text, o.emulator ? "(E)" : ""].filter(Boolean).join(" "));
    var sides = groupBy(rows, o => sideLabel(o.side)).map(side => side.key + " " + side.items.length);
    var counted = scope + "\n" + trf("mini_panic_orders", { list: sides.join(", ") }) + others;
    return [ask + scope + ": " + list.join(", ") + others, ask + counted, counted];
}

/** Keep an outcome slot mounted even after the host stops offering actions. */
export function orderActions(host, order, owner, denied) {
    var slot = host.appendChild(el("div", "sheet-outcomes"));
    slot.setAttribute("role", "status");
    slot.dataset.order = JSON.stringify([order.core, order.uid]);
    slot.dataset.market = JSON.stringify([order.core, order.market]);
    var scope = host.appendChild(el("div", "order-scope"));
    var line = host.appendChild(el("div", "order-actions"));
    var armed = order.panic_armed;
    var core = order.core_name || String(order.core);
    var coin = order.coin || order.market;
    var marker = order.emulator ? " (E)" : "";
    var cancel = button("cmd cmd-cancel", tr("mini_cancel"), function () {
        var same = payloads.orders?.orders?.some(o => o.core === order.core && o.market === order.market &&
            o.uid !== order.uid && o.side === order.side);
        var target = coin + " " + sideLabel(order.side);
        if (same && order.entry_text) target = trf("mini_at_price", { coin: target, price: order.entry_text });
        var ask = withCoin(trf("mini_cancel_confirm", { core }), target + marker);
        // The phase the owner saw goes along: an entry that fills behind the question is not cancelled as a take.
        runCommand(ask, "/api/order/cancel", { core: order.core, uid: order.uid, phase: order.phase }, null, order, { denied });
    });
    var panic = button("cmd cmd-danger", "", function () {
        // The core applies Panic to the whole market, even when opened from an emulator row.
        var rows = (payloads.orders?.orders || []).filter(o => o.core === order.core && o.market === order.market);
        var ask = armed ? trf("mini_panic_off_confirm", { coin, core }) : panicQuestion(rows, coin, core);
        runCommand(ask, "/api/panic", { core: order.core, market: order.market, on: !armed },
            function (result) {
                if (typeof result.armed !== "boolean") return;
                reflectPanic(order, result.armed);
                paintPanic(result.armed);
            }, order, { denied });
    });
    /** Preserve focus while the next poll confirms or rolls back the market flag. */
    function paintPanic(value) {
        armed = value;
        panic.textContent = tr(armed ? "mini_panic_off" : "mini_panic_sell");
        panic.classList.toggle("armed", !!armed);
    }
    /** Explain marketless orders without offering a command the host cannot address. */
    function update(row, allowed, stopped) {
        if (stopped || !row || !allowed) {
            line.remove();
            scope.textContent = stopped ? "" : tr(row ? "mini_view_only" : "mini_order_gone");
            return;
        }
        order = row;
        if (!line.isConnected || !line.childNodes.length) {
            line.replaceChildren(cancel);
            if (order.market) line.appendChild(panic);
            for (var control of line.children) {
                control.disabled = commandBusy;
                control.setAttribute("aria-disabled", String(commandBusy));
            }
            host.appendChild(line);
        }
        paintPanic(row.panic_armed);
        scope.textContent = tr("mini_cancel_scope") + marker + " · " +
            (order.market ? trf("mini_panic_scope", { coin, core: compactCore(core) }) : tr("mini_order_no_market"));
    }
    update(order, owner);
    return update;
}
