// Owner commands of the list tabs (switches, cancels, Panic Sell): one at a time, with the header
// line.
//
// Owns: whether a command is in flight.
// Exports: runCommand, commandBusy (read-only).
// Must not: send chart writes: trade/order.js does.

import { api, cancelPending, commandUnresolved } from "../core/api.js";
import { haptic, hapticImpact } from "../core/haptics.js";
import { tr, trf } from "../core/i18n.js";
import { current } from "../core/nav.js";
import { forgetData } from "../core/store.js";
import { askConfirm } from "../core/telegram.js";
import { showCmdLine } from "../ui/cmd-line.js";
import { reloadPane } from "./shell.js";

export let commandBusy = false;

function setCommandsDisabled(disabled) {
    var nodes = document.querySelectorAll(".order-actions .cmd, .mass-actions .cmd, .strategy-row .cmd, .strategy-tools .strategy-run, .core-detail .cmd");
    var i;
    for (i = 0; i < nodes.length; i++) {
        // A chip with no known state, or a strategy awaiting its core, stays off whatever the busy flag says.
        var cls = nodes[i].className;
        nodes[i].disabled = !!disabled || cls.indexOf("unknown") >= 0 || cls.indexOf("pending") >= 0;
    }
}

// Reload the pane in view; a core switch or strategy toggle lands a moment later, so those read twice.
function reloadAfterCommand(silent) {
    var pane = current;
    if (!pane) return;
    if (!silent) forgetData(pane);
    reloadPane(pane, silent);
    if (pane === "cores" || pane === "strategies") {
        setTimeout(function () {
            if (current === pane) reloadPane(pane, true);
        }, 1500);
    }
}

/** Give the caller a confirmed result before refreshing the pane behind its controls. */
function finishCommand(path, res, onSuccess) {
    commandBusy = false;
    setCommandsDisabled(false);
    if (commandUnresolved(res)) {
        showCmdLine(tr("mini_cmd_unknown"));
        reloadAfterCommand(false);
        return;
    }
    if (!res.ok) {
        // A rejected command (4xx other than the session ones) never reads as a read error.
        haptic("error");
        var rejected = res.status >= 400 && res.status < 500 && res.status !== 401 && res.status !== 403;
        showCmdLine(rejected ? tr("mini_cmd_failed") : (res.error || tr("mini_error_read")));
        reloadAfterCommand(true);
        return;
    }
    var data = res.data || {};
    // A scope result: cores already in the asked state count as done; cores that are not
    // connected were skipped, never queued.
    var done = typeof data.sent === "number" ? data.sent + (data.already || 0) : null;
    var offline = data.offline || 0;
    // Partial when part of the scope was done, or part of it (not all) was offline: the
    // offline count is shown even when the rest was refused.
    var partial = done != null && typeof data.requested === "number"
        && done !== data.requested && (done > 0 || (offline > 0 && offline < data.requested));
    // A reconnect only starts one; the next cores poll shows whether it came back.
    if (data.ok === true && path === "/api/core/reconnect") {
        showCmdLine("");
        reloadAfterCommand(true);
        return;
    }
    if (data.ok === true && !partial) {
        if (onSuccess) onSuccess(data);
        haptic("success");
        showCmdLine(tr("mini_cmd_sent"));
        reloadAfterCommand(true);
        return;
    }
    haptic("error");
    if (partial) {
        showCmdLine(offline
            ? trf("mini_cmd_partial_offline", { sent: done, n: data.requested, offline: offline })
            : trf("mini_cmd_partial", { sent: done, n: data.requested }));
        reloadAfterCommand(true);
        return;
    }
    var failed = tr("mini_cmd_failed");
    if (data.error === "offline") {
        failed = tr("mini_cmd_offline");
    } else if (data.error === "not_found") {
        failed = path.indexOf("/api/core") === 0 ? tr("mini_cmd_core_not_found") : tr("mini_cmd_not_found");
    }
    showCmdLine(failed);
    reloadAfterCommand(true);
}

/** Confirm once unless confirmText is null, then report a full success to the optional caller. */
export function runCommand(confirmText, path, body, onSuccess) {
    if (commandBusy) return;
    commandBusy = true;
    setCommandsDisabled(true);
    /** Keep this command through navigation and deliver its result to the original caller. */
    function send() {
        // A command must not wait behind a background read; the pane reloads after it anyway.
        cancelPending();
        hapticImpact();
        api(path, body, true).then(function (res) { finishCommand(path, res, onSuccess); });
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
