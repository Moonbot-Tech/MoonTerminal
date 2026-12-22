// List command outcomes. Translate host facts and follow subsequent reads, never send a command.
// Exports compactCore, commandTarget, commandResult and orderNotice for the tabs that own the actions.

import { commandUnresolved } from "../core/api.js";
import { clockAt, sideLabel } from "../core/format.js";
import { tr, trf } from "../core/i18n.js";
import { current } from "../core/nav.js";
import { payloads } from "../core/store.js";
import { showCmdLine } from "../ui/cmd-line.js";
import { sheetToken } from "../ui/sheet.js";

/** Keep the same short name in the idle scope and the two-line receipt. */
export function compactCore(name) {
    var letters = Array.from(name);
    return letters.length > 16 ? letters.slice(0, 12).join("") + "…" : name;
}

/** Freeze both identities before confirmation. Late receipts need the full core name. */
export function commandTarget(path, body, order) {
    if (order) {
        var panic = body.on ? "mini_panic_sell" : "mini_panic_off";
        var coreName = order.core_name || String(order.core);
        var coin = order.coin || order.market;
        var label = path === "/api/panic" ? coin : [coin, sideLabel(order.side)].filter(Boolean).join(" ");
        return {
            token: sheetToken,
            kind: path === "/api/panic" ? "market" : "order",
            identity: JSON.stringify([body.core, path === "/api/panic" ? body.market : body.uid]),
            action: tr(path === "/api/panic" ? panic : "mini_cmd_cancel_order"),
            target: [label, coreName].filter(Boolean).join(" · "),
            shortTarget: [label, compactCore(coreName)].filter(Boolean).join(" · ")
        };
    }
    var core = payloads.cores?.cores?.find(c => c.id === body.core);
    var strategyCore = payloads.strategies?.cores?.find(c => c.core === body.core);
    var target = core?.name || strategyCore?.core_name || "";
    var action = tr("mini_cancel_all");
    if (path === "/api/core/reconnect") action = tr("mini_reconnect");
    else if (body.switch) {
        var setting = body.switch === "trading" ? tr("mini_core_trading") : tr("mini_autodetect");
        action = trf(body.on ? "mini_core_enable" : "mini_core_disable", { setting });
        if (current === "strategies" && body.switch === "trading") {
            return { action: tr(body.on ? "mini_strategy_start" : "mini_strategy_stop"), target, alwaysLabel: true, strategySwitch: true };
        }
    } else if (path === "/api/strategy/toggle") {
        var row = strategyCore?.folders?.flatMap(folder => folder.strategies).find(s => s.id === body.id);
        return {
            action: tr("mini_strategy_toggle"),
            target: (row?.name || body.id) + " · " + (strategyCore?.core_name || target || body.core),
            alwaysLabel: true
        };
    }
    return { action, target: body.cores ? tr("mini_all_cores") : target };
}

/** Tabs report an existing decision here. These notices never perform a check or a write. */
export function orderNotice(reason, context, age) {
    var notice = {
        partial: ["mini_cancel_partial", "neg"],
        gone: ["mini_order_gone", "neg"],
        denied: ["mini_no_rights", "neg"],
        changed: ["mini_panic_changed", "warn"],
        old: ["mini_orders_old", "warn"]
    }[reason];
    showCmdLine(trf(notice[0], { age }), notice[1], context);
}

/** Wait for the specified cores, including across tab changes. */
function coresRead(ids) {
    return (pane, data) => pane === "cores" && ids.every(id => data.cores?.some(c => c.id === id));
}

/** A success acknowledges dispatch. Only a later observation can confirm the requested state. */
function followSwitch(body, context) {
    var start = Date.now();
    var { action, target: core } = context;
    if (context.slot) core = tr(body.switch === "trading" ? "mini_trading" : "mini_autodetect") + " " + core;
    context.waiting?.(true);
    var detail = core + ": " + action + " · " + tr("mini_cmd_wait_cores");
    var waiting = false;
    var lastState;
    var timer;
    /** A missing observation never justifies claiming the requested value was applied. */
    function expire() {
        dismiss();
        context.waiting(false);
        var result = lastState ? trf("mini_core_timeout", { state: lastState }) : tr("mini_read_missing");
        showCmdLine(core + ": " + result, "warn", context);
    }
    /** An explicit card can show an unknown state. Other callers wait for a definite reading. */
    function observe(pane, data) {
        if (pane !== "cores") return false;
        var value = data.cores?.find(c => c.id === body.core)?.[body.switch];
        if (typeof value !== "boolean") {
            if (!context.waiting) return false;
            clearTimeout(timer);
            context.waiting(false);
            showCmdLine(core + ": " + tr("mini_read_missing"), "warn", context);
            return true;
        }
        var state = tr(value ? "mini_settings_on" : "mini_settings_off");
        lastState = state;
        if (value === body.on) {
            showCmdLine(trf("mini_core_read", { core, state, time: clockAt(Date.now()) }), "pos", context);
        } else if (Date.now() - start >= 10000) {
            showCmdLine(core + ": " + trf("mini_core_timeout", { state }), "warn", context);
        } else if (!waiting) {
            waiting = true;
            dismiss = showCmdLine(trf("mini_core_still", { core, state }), "warn", { ...context, until: observe });
            return true;
        } else return false;
        clearTimeout(timer);
        context.waiting?.(false);
        return true;
    }
    var dismiss = showCmdLine(tr("mini_cmd_sent"), "pos", { ...context, detail, until: observe });
    if (context.waiting) timer = setTimeout(expire, 10000);
}

/** Unknown ids are outside the host count. Offline targets are distinct from refusals. */
function scopeResult(body, data, context) {
    var { sent, already, requested: n, offline = 0 } = data;
    var selected = new Set(body.cores).size;
    var k = selected - n;
    if (k > 0) showCmdLine(trf(k === 1 ? "mini_cmd_vanished" : "mini_cmd_vanished_many", { k, n: selected }), "warn", context);
    if (!n) {
        if (!k) showCmdLine(tr("mini_cmd_core_not_found"), "neg", context);
        return false;
    }
    var done = sent + (already || 0);
    var failed = n - done - offline;
    if (offline && failed > 0) {
        showCmdLine(trf("mini_cmd_mixed", { sent, already: already || 0, offline, failed, n }), "warn", context);
    } else if (offline) {
        showCmdLine(trf("mini_cmd_partial_offline", { sent: done, n, offline }), "warn", context);
    } else if (data.ok && !failed && !already) {
        showCmdLine(trf("mini_cmd_sent_count", { sent }), "pos", context);
    } else if (already == null && failed) {
        showCmdLine(trf("mini_cmd_partial", { sent, n }), "warn", context);
    } else {
        var key = failed ? "mini_cmd_partial_split" : "mini_cmd_split";
        showCmdLine(trf(key, { sent, already: already || 0, failed, n }), failed ? "warn" : "pos", context);
    }
    return data.ok && !failed && !offline && !k;
}

/** A core status alone cannot tell the owner whether a particular strategy changed. */
function strategyRead(body) {
    return (pane, data) => pane === "strategies" && data.cores?.some(core =>
        core.core === body.core && core.folders?.some(folder =>
            folder.strategies?.some(strategy => strategy.id === body.id)));
}

/** Match the original order or market even if the sheet closed before the reply. */
function orderRead(path, body) {
    return (pane, data) => {
        if (pane !== "orders" || !Array.isArray(data.orders)) return false;
        if (path === "/api/panic") return data.orders.some(order =>
            order.core === body.core && order.market === body.market && order.panic_armed === body.on);
        return !data.orders.some(order => order.core === body.core && order.uid === body.uid);
    };
}

/** Follow the original target without replaying a write that can still take effect. */
function followUnknown(path, body, context, timeout) {
    if (path === "/api/strategy/toggle") {
        showCmdLine(tr("mini_strategy_check"), "neg", {
            ...context, until: strategyRead(body),
            refreshing: { pane: "strategies", text: tr("mini_strategy_unknown") }
        });
        return;
    }
    var cancelAll = path === "/api/core/cancel_all";
    var core = path.startsWith("/api/core");
    var until = core ? coresRead(body.cores || [body.core]) : orderRead(path, body);
    if (cancelAll) {
        // The core card polls while Open is hidden. An empty order list also settles a
        // cancellation after navigation, but a position alone says nothing about pending buys.
        until = (pane, data) => pane === "cores"
            ? data.cores?.some(c => c.id === body.core && c.pending_buys === 0)
            : pane === "orders" && Array.isArray(data.orders) && !data.orders.some(o => o.core === body.core);
    }
    // A reply timeout follows admission. A dropped connection cannot even confirm that much.
    var sent = timeout && !body.switch;
    var unknown = core && !cancelAll ? "mini_cmd_unknown_core" : "mini_cmd_unknown";
    var detail = core ? tr("mini_cmd_wait_cores") : context.action + " · " + tr("mini_cmd_wait_orders");
    if (context.strategySwitch) detail = "";
    else if (core) context = { ...context, alwaysLabel: true };
    showCmdLine(tr(sent ? "mini_cmd_sent" : unknown), sent ? "warn" : "neg", { ...context, detail, until });
}

/** Keep an admitted timeout in observation, without reporting success to the caller. */
export function commandResult(path, body, res, context) {
    var core = path.startsWith("/api/core") || path === "/api/strategy/toggle";
    var toggle = path === "/api/strategy/toggle";
    var cancelAll = path === "/api/core/cancel_all";
    if (context.kind === "market" || context.kind === "order") {
        var target = context.shortTarget || context.target;
        var named = path === "/api/panic" && res.ok && res.data?.ok && typeof res.data.armed === "boolean";
        context = { ...context, receipt: named ? target : context.action + " · " + target };
    }
    if (commandUnresolved(res)) {
        followUnknown(path, body, context, res.status === 504);
        return false;
    }
    if (!res.ok) {
        var rejected = res.status >= 400 && res.status < 500 && res.status !== 401 && res.status !== 403;
        showCmdLine(rejected ? tr("mini_cmd_failed") : res.error, "neg", context);
        return false;
    }
    var data = res.data || {};
    if (body.cores && typeof data.sent === "number" && typeof data.requested === "number") return scopeResult(body, data, context);
    if (!data.ok) {
        var key = "mini_cmd_failed";
        if (cancelAll && data.error === "unavailable") {
            var check = trf("mini_check_buys", { core: context.target || body.core });
            showCmdLine(tr("mini_cancel_partial") + " " + check, "neg", context);
            return false;
        }
        if (data.error === "offline") key = "mini_cmd_offline";
        if (data.error === "not_found") key = toggle ? "mini_strategy_missing" : core ? "mini_cmd_core_not_found" : "mini_cmd_not_found";
        showCmdLine(tr(key), "neg", context);
        return false;
    }
    if (path === "/api/core/switch" && !context.strategySwitch) followSwitch(body, context);
    else if (path === "/api/core/reconnect") {
        var detail = context.action + " " + context.target + " · " + tr("mini_cmd_wait_core");
        showCmdLine(tr("mini_cmd_sent"), "pos", { ...context, detail, until: coresRead([body.core]) });
    } else if (cancelAll) {
        showCmdLine(tr("mini_cmd_sent") + " · " + tr("mini_check_open"), "pos", context);
    } else if (path === "/api/panic" && typeof data.armed === "boolean" && context.kind === "market") {
        showCmdLine(tr("mini_cmd_sent") + " · " + tr(data.armed ? "mini_panic_armed" : "mini_panic_disabled"), "pos", context);
    } else showCmdLine(tr("mini_cmd_sent"), "pos", context);
    return true;
}
