// Owner commands of the list tabs (switches, cancels, Panic Sell): one at a time, with shared feedback.
//
// Owns: whether a command is in flight.
// Exports: runCommand, commandBusy (read-only).
// Must not: send chart writes: trade/order.js does.

import { api, cancelPending, commandUnresolved } from "../core/api.js";
import { haptic, hapticImpact } from "../core/haptics.js";
import { tr } from "../core/i18n.js";
import { current } from "../core/nav.js";
import { askConfirm } from "../core/telegram.js";
import { showCmdLine } from "../ui/cmd-line.js";
import { commandResult, commandTarget } from "./outcomes.js";
import { reloadPane } from "./shell.js";

export let commandBusy = false;

/** Retain the disabled state of unavailable or already selected actions after a write. */
function setCommandsDisabled(disabled) {
    var nodes = document.querySelectorAll(".order-actions .cmd, .mass-actions .cmd, .strategy-row .cmd, .strategy-tools .strategy-run, .core-detail .cmd");
    var i;
    for (i = 0; i < nodes.length; i++) {
        // A chip with no known state, or a strategy awaiting its core, stays off whatever the busy flag says.
        var cls = nodes[i].className;
        nodes[i].disabled = !!disabled || cls.indexOf("unknown") >= 0 || cls.indexOf("pending") >= 0 || nodes[i].hasAttribute("data-locked");
        if (nodes[i].closest(".core-detail, .mass-actions, .order-actions")) {
            nodes[i].setAttribute("aria-disabled", String(nodes[i].disabled));
            if (!disabled && !nodes[i].classList.contains("pending")) nodes[i].removeAttribute("aria-busy");
        }
    }
}

// Reload the pane in view; a core switch or strategy toggle lands a moment later, so those read twice.
function reloadAfterCommand(silent) {
    var pane = current;
    if (!pane) return;
    reloadPane(pane, silent);
    if (pane === "cores" || pane === "strategies") {
        setTimeout(function () {
            if (current === pane) reloadPane(pane, true);
        }, 1500);
    }
}

/** Give the caller a confirmed result before refreshing the pane behind its controls. */
function finishCommand(path, body, res, context, onSuccess) {
    commandBusy = false;
    setCommandsDisabled(false);
    var success = commandResult(path, body, res, context);
    if (res.status === 401 || res.status === 403) context.denied?.(res);
    if (success && onSuccess) onSuccess(res.data);
    if (!commandUnresolved(res) && !(success && path === "/api/core/reconnect")) haptic(success ? "success" : "error");
    // Keep list rows and their timestamp while checking an unresolved command.
    reloadAfterCommand(!commandUnresolved(res) || current === "cores" || current === "orders" || current === "trades");
}

/** Confirm once unless confirmText (one text or askConfirm's wordings) is null, then report a full success to the optional caller. */
export function runCommand(confirmText, path, body, onSuccess, order, feedback) {
    if (commandBusy) return;
    var context = commandTarget(path, body, order);
    if (feedback) Object.assign(context, feedback);
    commandBusy = true;
    setCommandsDisabled(true);
    /** Keep this command through navigation and deliver its result to the original caller. */
    function send() {
        // A command must not wait behind a background read; the pane reloads after it anyway.
        cancelPending();
        hapticImpact();
        var pending = path === "/api/order/cancel" && order ? "mini_cmd_sending_cancel" : "mini_cmd_sending";
        var dismiss = showCmdLine(tr(pending), "pending", { ...context, until: () => false });
        api(path, body, true).then(function (res) {
            dismiss();
            finishCommand(path, body, res, context, onSuccess);
        });
    }
    if (confirmText == null) {
        send();
        return;
    }
    askConfirm(confirmText, function (ok) {
        if (!ok) {
            commandBusy = false;
            setCommandsDisabled(false);
            return;
        }
        send();
    });
}
