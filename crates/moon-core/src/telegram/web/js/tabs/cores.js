// The Cores tab: the cores list, their coins, today's profit, and a core's detail screen.
//
// Owns: the open coins lists, today's profit read, and the open core detail.
// Exports: CORES_TAB, closeCoreDetail, dropCoreDetail, coreDetailOpen, coreDetailId (read-only).
// Must not: read the list by itself: the shell reads through CORES_TAB.

import { REPORT_POLL_MS, api } from "../core/api.js";
import { clear, el } from "../core/dom.js";
import { hapticSelection } from "../core/haptics.js";
import { tr, trf } from "../core/i18n.js";
import { current } from "../core/nav.js";
import { afterPress } from "../core/press.js";
import { hasData, payloads } from "../core/store.js";
import { headerBackAvailable } from "../core/telegram.js";
import { button, chartIcon } from "../ui/button.js";
import { detailLine } from "../ui/detail-line.js";
import { appendGroups, coreProblem, ensureCollapse, revealGroups } from "../ui/group.js";
import { balanceRevealed, eyeIcon, paintFigure, setBalanceRevealed } from "../ui/money.js";
import { emptyList } from "../ui/state.js";
import { syncInlineFeedback } from "../ui/cmd-line.js";
import { listSplit } from "./list-split.js";
import { commandBusy, runCommand } from "./commands.js";
import { restoreScroll, sections, syncBackButton } from "./shell.js";

// Which core ids have their coin list open. Survives a repaint; not persisted.
const coinsOpen = {};
const waitingForRead = new Set();

// Today's realised profit on the Cores hero. A cancelled read leaves no line.
// `at` is the last completed fetch. A Cores poll or selecting the Cores tab
// reads again once that fetch is older than REPORT_POLL_MS.
let coresTodayGen = 0;

let coresTodayFlight = false;

let missingCore = false;

let coresToday = { phase: "idle", line: null, at: 0 };

// Core detail screen: the open core id, and the list scroll to return to.
export let coreDetailId = null;

let coreListY = 0;

/** Keep the exchange figures together and put its warnings below the name. */
function coreGroupSummary(items) {
    var online = 0;
    var trouble = false;
    var i;
    for (i = 0; i < items.length; i++) {
        var core = items[i];
        if (core && core.conn === "ready") online += 1;
        if (coreProblem(core)) trouble = true;
    }
    var wrap = el("span", "core-exchange-meta");
    var figures = wrap.appendChild(el("span", "exchange-figures"));
    var span = el("span", trouble ? "count neg" : "count");
    span.textContent = tr("mini_cores_online")
        .replace("{online}", String(online))
        .replace("{total}", String(items.length));
    figures.appendChild(span);
    var name = items.length && items[0] ? String(items[0].exchange || "") : "";
    var found = name ? exchangeBalance(name) : null;
    if (found) {
        var fig = el("span", "");
        paintFigure(fig, found.total_text, found.total, "num balance-figure");
        figures.appendChild(fig);
        var warnings = el("span", "exchange-warnings");
        if (found.stale > 0) {
            warnings.appendChild(el("span", "badge badge-warn", tr("mini_balance_stale")));
        }
        if (found.excluded > 0) {
            warnings.appendChild(el(
                "span",
                "badge badge-warn exchange-excluded",
                tr("mini_partial").replace("{n}", String(found.excluded))
            ));
        }
        if (warnings.childNodes.length) wrap.appendChild(warnings);
    }
    if (!found) figures.appendChild(el("span", "hint", tr("mini_unvalued")));
    return wrap;
}

/** Return the Cores response's exchange total for `name`, or null when absent. */
function exchangeBalance(name) {
    var data = payloads.cores || {};
    var rows = Array.isArray(data.per_exchange) ? data.per_exchange : [];
    var i;
    for (i = 0; i < rows.length; i++) {
        if (rows[i] && rows[i].exchange === name) return rows[i];
    }
    return null;
}

/** A pending connection needs attention without the red used for an actual failure. */
function failedCore(core) {
    return !!core.fault || core.conn === "failed" || core.conn === "disconnected";
}

/** Match connection dots to the current fault or lifecycle state. */
function dotClass(core) {
    if (failedCore(core)) return "dot dot-bad";
    if (core.conn === "ready") return "dot dot-ok";
    return "dot dot-wait";
}

function faultLabel(kind) {
    var specific = tr("mini_fault_" + kind);
    return specific || tr("mini_fault");
}

/** Give the fault precedence over the transport state in every summary. */
function stateText(core) {
    return core.fault ? faultLabel(core.fault) : tr("mini_core_" + (core.conn || ""));
}

/** List available readings in order, mentioning trading only when off or unknown. */
function coreStatus(core) {
    var state = stateText(core);
    var sub = el("span", "sub core-sub");
    if (state) sub.appendChild(el("span", failedCore(core) ? "neg" : "", state));
    if (typeof core.ping_ms === "number") {
        sub.append((state ? " · " : "") + tr("mini_ping").toLowerCase() + " " + unitText(core.ping_ms, "mini_unit_ms"));
    }
    if (core.trading !== true) {
        if (sub.textContent) sub.append(" · ");
        var off = core.trading === false;
        sub.appendChild(el("span", off ? "trading-off" : "",
            tr("mini_trading").toLowerCase() + " " + (off ? tr("mini_settings_off") : "—")));
    }
    return sub;
}

/** Keep the labelled coin toggle separate from the button that opens the core. */
function coinToggle(core) {
    var coins = core.coins || [];
    if (!coins.length) return null;
    var toggle = button("coin-chev", tr("mini_coins"), function () {
        coinsOpen[core.id] = !coinsOpen[core.id];
        hapticSelection();
        paintCores();
    });
    toggle.appendChild(el("b", "num", coins.length));
    toggle.setAttribute("aria-expanded", String(!!coinsOpen[core.id]));
    toggle.setAttribute("aria-label", tr("mini_coins") + " · " + coins.map(c => c.coin).join(", "));
    return toggle;
}

/** A row selects a stable id even if two cores share their name. */
function coreRow(core) {
    var row = button("core-row", "", () => openCoreDetail(core.id));
    row.dataset.core = core.id;
    row.appendChild(el("span", dotClass(core)));
    var top = row.appendChild(el("span", "core-top"));
    top.appendChild(el("span", "name core-name", core.name));
    var figure = core.balance || {};
    var badge = balanceBadge(figure.state);
    if (badge) top.appendChild(badge);
    var total = row.appendChild(el("span"));
    paintFigure(total, figure.total_text, figure.total, "num balance-figure");
    row.appendChild(coreStatus(core));
    return row;
}

/** Keep the coin list under the row when expanding it in either orientation. */
function coreBlock(core) {
    var block = el("div", "core-block");
    var line = block.appendChild(el("div", "core-line"));
    line.classList.toggle("selected-row", core.id === coreDetailId);
    line.appendChild(coreRow(core));
    var toggle = coinToggle(core);
    if (toggle) line.appendChild(toggle);
    line.appendChild(el("span", "row-chev", "›"));
    if (toggle && coinsOpen[core.id]) block.appendChild(coinList(core.coins, core.balance));
    return block;
}

/** Build the `coins` list using the core's `figure` to mark stale holdings. */
function coinList(coins, figure) {
    var list = el("div", "coin-list");
    var i;
    var ordered = coins.slice().sort((a, b) => Number(a.value == null) - Number(b.value == null));
    for (i = 0; i < ordered.length; i++) list.appendChild(coinLine(ordered[i], figure));
    return list;
}

/** Render `row`'s quantity and masked value, preserving unpriced and stale states. */
function coinLine(row, figure) {
    var unpriced = !row || row.value == null;
    var classes = "coin-row";
    if (unpriced) classes += " coin-unpriced";
    if (figure && figure.state && figure.state !== "live") classes += " coin-stale";
    var line = el("div", classes);
    var id = el("span", "coin-id");
    id.appendChild(el("span", "name", row && row.coin ? row.coin : ""));
    id.appendChild(el("span", "num coin-qty", row && row.qty_text ? row.qty_text : ""));
    line.appendChild(id);
    if (unpriced) {
        var word = row && row.value_text ? row.value_text : tr("mini_coin_unpriced");
        line.appendChild(el("span", "num hint", word));
    } else {
        var fig = el("span", "");
        paintFigure(fig, row.value_text, row.value, "num balance-figure");
        line.appendChild(fig);
    }
    return line;
}

function balanceBadge(state) {
    if (!state || state === "live") return null;
    var text = tr("mini_balance_" + state);
    if (!text) return null;
    return el("span", "badge badge-warn", text);
}

/** Build the owner actions over every visible core, each with its own confirmation. */
function massActions(cores) {
    var ids = [];
    var i;
    for (i = 0; i < cores.length; i++) ids.push(cores[i].id);
    var card = el("div", "card mass-actions");
    card.setAttribute("role", "group");
    card.setAttribute("aria-label", tr("mini_all_cores"));
    card.appendChild(el("span", "mass-title", tr("mini_all_cores") + " · " + ids.length));
    // One line per switch: its name and how many cores have it on, then two actions for
    // every core. Neither button is a selected state; Stop only carries the danger tone.
    function addPair(label, key, onConfirm, offConfirm) {
        var group = el("div", "mass-group");
        var text = el("div", "mass-text");
        text.appendChild(el("span", "mass-label", label));
        var on = 0;
        for (var c = 0; c < cores.length; c++) {
            if (cores[c][key] === true) on += 1;
        }
        text.appendChild(el("span", "mass-state", trf("mini_on_of", { on: on, total: ids.length })));
        group.appendChild(text);
        var pair = el("span", "mass-pair");
        group.appendChild(pair);
        [true, false].forEach(function (turnOn) {
            var btn = document.createElement("button");
            btn.type = "button";
            btn.className = "cmd group-action" + (turnOn ? "" : " cmd-danger");
            btn.textContent = key === "trading" ? tr(turnOn ? "mini_command_start" : "mini_command_stop")
                : tr(turnOn ? "mini_start_all" : "mini_stop_all");
            btn.setAttribute("aria-label", label + ": " + btn.textContent);
            btn.disabled = commandBusy || !ids.length;
            btn.setAttribute("aria-disabled", String(commandBusy));
            btn.addEventListener("click", function () {
                if (commandBusy || !ids.length) return;
                var ask = trf(turnOn ? onConfirm : offConfirm, { n: ids.length });
                runCommand(ask, "/api/cores/switch", { cores: ids, switch: key, on: turnOn }, null, null, feedbackFor("all"));
            });
            pair.appendChild(btn);
        });
        card.appendChild(group);
    }
    addPair(tr("mini_core_trade_label"), "trading", "mini_cores_trading_on_confirm", "mini_cores_trading_off_confirm");
    addPair(tr("mini_autodetect"), "auto_detect", "mini_cores_auto_on_confirm", "mini_cores_auto_off_confirm");
    card.appendChild(feedbackSlot("all"));
    card.appendChild(el("div", "mass-scope", trf("mini_all_scope", { n: ids.length })));
    return card;
}

/** A late result belongs to its original card, never to the next selected core. */
function feedbackFor(key) {
    /** Only the currently visible card can host the result. */
    function slot() {
        if (current !== "cores") return null;
        return Array.from(sections.cores.querySelectorAll(".core-outcomes"))
            .find(slot => slot.dataset.target === String(key) && slot.parentElement.getClientRects().length);
    }
    if (key === "all") return { slot };
    /** Recheck the latest grant by ID, never by row position or display name. */
    function canReturn() {
        return current === "cores" && hasData.cores && coreDetailId !== key && !!findCore(payloads.cores.cores || [], key);
    }
    /** Navigation only. The original write must never be repeated. */
    function returnToTarget() {
        if (!canReturn()) return;
        openCoreDetail(key);
        var target = sections.cores.querySelector(".core-overview");
        target.tabIndex = -1;
        target.focus({ preventScroll: true });
    }
    return { slot, canReturn, returnToTarget };
}

/** Keep the idle scope out of the result stack so that pending messages replace it. */
function feedbackSlot(key) {
    var slot = el("div", "core-outcomes");
    slot.dataset.target = key;
    slot.setAttribute("role", "status");
    return slot;
}

/** Reveal all affected exchanges or jump straight to the only unhealthy core. */
function attention(problems) {
    var link = button("core-attention", "", function () {
        if (problems.length === 1) return openCoreDetail(problems[0].id);
        revealGroups("cores", problems.map(c => c.exchange || ""));
        paintCores();
        var rows = sections.cores.querySelectorAll(".core-row");
        var first = Array.from(rows).find(row => row.dataset.core === String(problems[0].id));
        first.scrollIntoView({ block: "center" });
        first.focus({ preventScroll: true });
    });
    link.appendChild(chartIcon("warn"));
    var caption = link.appendChild(el("span", "", trf("mini_attention", { n: problems.length })));
    caption.appendChild(el("span", "", problems.map(c => [c.name, stateText(c).toLowerCase()].filter(Boolean).join(" — ")).join(" · ")));
    link.appendChild(el("span", "", "›"));
    return link;
}

/** Rebuild the snapshots inside stable scroll owners, preserving focus and scroll across polls. */
function paintCores() {
    var host = sections.cores;
    var y = window.scrollY;
    var data = payloads.cores || {};
    var cores = data.cores || [];
    var shown = coreDetailId == null ? null : findCore(cores, coreDetailId);
    if (coreDetailId != null && !shown) {
        coreDetailId = null;
        missingCore = true;
        y = coreListY;
    }
    if (!cores.length) {
        clear(host);
        host.appendChild(data.can_control ? emptyList("plug", "mini_empty_cores", "mini_empty_cores_note")
            : emptyList("plug", "mini_no_grants"));
        syncInlineFeedback();
        restoreScroll(y);
        return;
    }
    if (!host.querySelector(".list-split")) clear(host);
    var root = listSplit(host, 320, paintCores);
    var list = root.querySelector(".split-list");
    var detail = root.querySelector(".split-detail");
    var split = root.classList.contains("split");
    var listY = list.scrollTop;
    var detailY = detail.dataset.core === String(coreDetailId) ? detail.scrollTop : 0;
    var active = document.activeElement;
    var focusKey = host.contains(active) ? active.dataset.focus : null;
    host.querySelector(".pane-summary")?.remove();
    if (!shown || split) {
        var summary = el("div", "pane-summary");
        summary.appendChild(coresHero(data, cores));
        host.prepend(summary);
    }
    clear(list);
    clear(detail);
    detail.dataset.core = coreDetailId;
    var problems = cores.filter(coreProblem);
    if (problems.length) list.appendChild(attention(problems));
    if (data.can_control) list.appendChild(massActions(cores));
    list.appendChild(el("h2", "section-label", tr("mini_picker_exchange")));
    ensureCollapse("cores", cores, null);
    appendGroups(list, "cores", cores, coreProblem, coreBlock, paintCores, null, null, null, coreGroupSummary);
    if (shown) paintCoreDetail(detail, shown, data);
    else if (split) {
        detail.appendChild(el("p", "choose-item", tr(missingCore ? "mini_core_removed" : "mini_choose_core")));
    }
    for (var node of host.querySelectorAll("button")) {
        var row = node.closest(".core-block")?.querySelector(".core-row");
        node.dataset.focus = [row?.dataset.core, node.className, node.getAttribute("aria-label") || node.dataset.value,
            node.querySelector(".name")?.textContent].join("|");
        if (node.dataset.focus === focusKey && !node.disabled) node.focus({ preventScroll: true });
    }
    list.scrollTop = listY;
    detail.scrollTop = detailY;
    var pin = detail.querySelector(".core-pin");
    /** Pin the name only after the overview has left the reading area. */
    function pinTarget() {
        pin.classList.toggle("stuck", detail.scrollTop > detail.querySelector(".detail-head").offsetHeight);
    }
    detail.onscroll = split && pin ? pinTarget : null;
    if (detail.onscroll) pinTarget();
    syncInlineFeedback();
    restoreScroll(y);
}

/** Snapshot reads and explicit refreshes share the same profit cache. */
export const CORES_TAB = {
    paint: paintCores,
    path: "/api/cores",
    afterRead: ensureCoresToday,
    shown: function () {
        if (hasData.cores) paintCores();
        ensureCoresToday();
    },
    dropped: function () {
        dropCoreDetail();
        resetCoresToday();
        queueMicrotask(syncInlineFeedback);
    },
    refresh: resetCoresToday
};

/** Return the Cores total from `data`, trust badges, and any cached profit line. */
function coresHero(data, cores) {
    var hero = el("div", "card hero cores-hero");
    var head = el("div", "hero-head");
    head.appendChild(el("p", "label", tr("mini_cores_total")));
    var eye = document.createElement("button");
    eye.type = "button";
    eye.className = "eye-btn";
    eye.setAttribute("aria-pressed", balanceRevealed ? "true" : "false");
    eye.setAttribute("aria-label", tr(balanceRevealed ? "mini_balances_hide" : "mini_balances_show"));
    eye.appendChild(eyeIcon(balanceRevealed));
    eye.addEventListener("click", function () {
        setBalanceRevealed(!balanceRevealed);
        hapticSelection();
        paintCores();
        // The repaint rebuilds the button; hand keyboard focus to the new one.
        var again = sections.cores.querySelector(".eye-btn");
        if (again) again.focus();
    });
    head.appendChild(eye);
    hero.appendChild(head);
    var big = el("p", "");
    paintFigure(big, data.total_text, data.total, "hero-value num");
    hero.appendChild(big);
    var today = hero.appendChild(el("div", "core-today", tr("mini_cores_today") + " "));
    var line = coresToday.line;
    var value = today.appendChild(el("span"));
    if (coresToday.phase !== "ready") value.textContent = tr("mini_counting");
    else if (!line) value.textContent = tr("mini_today_failed");
    else if (!balanceRevealed && (line.unknown_orders > 0 || line.text)) paintFigure(value, line.text || String(line.unknown_orders), null, "num");
    else if (line.unknown_orders > 0) value.textContent = trf("mini_today_unpriced", { n: line.unknown_orders });
    else if (!line.text || line.usdt == null) value.textContent = tr("mini_unvalued");
    else paintFigure(value, line.text, line.usdt, "num");
    var online = cores.filter(c => c.conn === "ready").length;
    var meta = hero.appendChild(el("div", "hero-sub badges"));
    meta.appendChild(el("span", "", online + "/" + cores.length + " " + tr("mini_online")));
    if (data.stale > 0) meta.appendChild(el("span", "badge badge-warn", tr("mini_balance_stale")));
    if (data.excluded > 0) meta.appendChild(el("span", "badge badge-warn", trf("mini_partial", { n: data.excluded })));
    return hero;
}

/** Invalidate pending callbacks when the user explicitly refreshes or loses access. */
function resetCoresToday() {
    coresTodayGen++;
    coresTodayFlight = false;
    coresToday = { phase: "idle", line: null, at: 0 };
}

/** Reserve the profit row during a read. Never rebuild a live control for an unrelated total. */
function ensureCoresToday() {
    if (coresTodayFlight || Date.now() - coresToday.at < REPORT_POLL_MS) return;
    coresTodayFlight = true;
    var gen = coresTodayGen;
    api("/api/report", { period: "today" }).then(function (res) {
        if (gen !== coresTodayGen) return;
        coresTodayFlight = false;
        if (res.cancelled) return;
        coresToday = { phase: "ready", line: res.ok && res.data?.total, at: Date.now() };
        var shown = sections.cores.querySelector(".cores-hero");
        if (shown) afterPress(shown, function () {
            var hero = sections.cores.querySelector(".cores-hero");
            if (current !== "cores" || !hero || !hasData.cores) return;
            hero.replaceWith(coresHero(payloads.cores, payloads.cores.cores));
        });
    });
}

function findCore(cores, id) {
    var i;
    for (i = 0; i < cores.length; i++) {
        if (cores[i] && cores[i].id === id) return cores[i];
    }
    return null;
}

function openCoreDetail(id) {
    if (coreDetailId === id) return;
    hapticSelection();
    missingCore = false;
    if (coreDetailId == null) coreListY = window.pageYOffset || 0;
    coreDetailId = id;
    paintCores();
    window.scrollTo(0, 0);
    syncBackButton();
}

export function closeCoreDetail() {
    if (coreDetailId == null) return;
    coreDetailId = null;
    if (current === "cores") {
        paintCores();
        window.scrollTo(0, coreListY);
    }
    syncBackButton();
}

/** Forget the open core detail when another tab is selected (a tab-change listener). */
export function dropCoreDetail() {
    coreDetailId = null;
    missingCore = false;
}

/** True while a core's detail screen is open: Back returns to the list. */
export function coreDetailOpen() {
    return coreDetailId != null;
}

function unitText(value, unitKey) {
    if (typeof value !== "number") return null;
    return String(value) + " " + tr(unitKey);
}

/** Keep the last host state selected while the opposite action waits for a new snapshot. */
function detailSwitch(core, label, key) {
    var line = el("div", "detail-switch");
    var name = line.appendChild(el("span", "", label));
    var state = core[key];
    var known = typeof state === "boolean";
    if (!known) name.appendChild(el("small", "", tr("mini_state_unknown")));
    var pair = line.appendChild(el("div", "switch-pair"));
    for (let on of [true, false]) {
        let text = tr(on ? "mini_settings_on" : "mini_settings_off");
        let target = JSON.stringify([core.id, key, on]);
        /** The acknowledgement releases the global lock. Only this segment awaits its read. */
        function waiting(active) {
            if (active) waitingForRead.add(target);
            else waitingForRead.delete(target);
            if (coreDetailId !== core.id || current !== "cores") return;
            var displayed = sections.cores.querySelector('[data-value="' + key + on + '"]');
            if (!displayed) return;
            displayed.setAttribute("aria-busy", String(active));
            displayed.classList.toggle("pending", active);
            displayed.disabled = active || commandBusy || displayed.hasAttribute("data-locked");
            displayed.setAttribute("aria-disabled", String(displayed.disabled));
        }
        let control = button("cmd", text, function () {
            control.setAttribute("aria-busy", "true");
            runCommand(null, "/api/core/switch", { core: core.id, switch: key, on }, null, null, { ...feedbackFor(core.id), waiting });
        });
        control.dataset.value = key + on;
        control.setAttribute("aria-label", label + " · " + text);
        control.setAttribute("aria-pressed", String(state === on));
        if (!known || state === on) control.dataset.locked = "";
        if (waitingForRead.has(target)) {
            control.classList.add("pending");
            control.setAttribute("aria-busy", "true");
        }
        control.disabled = commandBusy || !known || state === on || waitingForRead.has(target);
        control.setAttribute("aria-disabled", String(control.disabled));
        if (!known) control.setAttribute("aria-description", tr("mini_state_unknown"));
        pair.appendChild(control);
    }
    return line;
}

/** Reveal a cancellation warning above the switches, respecting the detail pane's sticky name. */
function revealCancelWarning(node) {
    if (!node.matches(".neg") || !window.matchMedia("(max-height: 360px)").matches) return;
    var detail = node.closest('[data-ui-scale="large"] .side-nav .split-detail');
    if (!detail) return;
    var port = detail.getBoundingClientRect();
    var start = detail.querySelector(".core-pin.stuck > div")?.getBoundingClientRect().bottom || port.top;
    var row = node.getBoundingClientRect();
    if (row.top < start) detail.scrollTop += Math.floor(row.top - start);
    else if (row.bottom > port.bottom) detail.scrollTop += Math.ceil(row.bottom - port.bottom);
}

/** One-tap switches and reconnect retain their original semantics. Cancel still asks once. */
function detailControls(core) {
    var controls = el("div", "card detail-controls");
    controls.appendChild(el("div", "core-live", tr("mini_switch_live")));
    controls.appendChild(feedbackSlot(core.id));
    controls.appendChild(detailSwitch(core, tr("mini_trading"), "trading"));
    controls.appendChild(detailSwitch(core, tr("mini_autodetect"), "auto_detect"));
    var line = controls.appendChild(el("div", "detail-actions"));
    var cancel = button("cmd action-btn cmd-danger", tr("mini_cancel_all"), function () {
        runCommand(tr("mini_cancel_all_confirm"), "/api/core/cancel_all", { core: core.id }, null, null,
            { ...feedbackFor(core.id), reveal: revealCancelWarning });
    });
    line.appendChild(cancel);
    if (core.conn !== "ready") {
        cancel.dataset.locked = "";
        cancel.setAttribute("aria-description", tr("mini_cancel_offline"));
        line.appendChild(el("small", "", tr("mini_cancel_offline")));
    }
    var reconnect = button("cmd action-btn", tr("mini_reconnect"), function () {
        runCommand(null, "/api/core/reconnect", { core: core.id }, null, null, feedbackFor(core.id));
    });
    line.appendChild(reconnect);
    for (var action of [cancel, reconnect]) {
        action.disabled = commandBusy || action.hasAttribute("data-locked");
        action.setAttribute("aria-disabled", String(action.disabled));
    }
    return controls;
}

/** Keep the selected core's identity above the controls when its balance scrolls out of view. */
function paintCoreDetail(host, core, data) {
    var wrap = el("div", "core-detail");
    // Telegram's header back arrow already closes the screen; the text link is only for a
    // client without that button.
    if (!headerBackAvailable()) {
        wrap.appendChild(button("cmd text-btn detail-back", "‹ " + tr("mini_back"), closeCoreDetail));
    }
    var head = el("div", "card core-overview");
    var top = el("div", "row detail-head");
    top.appendChild(el("span", dotClass(core)));
    var body = el("div", "grow");
    body.appendChild(el("div", "name core-name", core.name || ""));
    var state = stateText(core);
    if (core.exchange || state) {
        var sub = body.appendChild(el("div", "sub", core.exchange || ""));
        if (core.exchange && state) sub.append(" · ");
        if (state) sub.appendChild(el("span", failedCore(core) ? "neg" : "", state));
    }
    top.appendChild(body);
    head.appendChild(top);
    var balance = core.balance || {};
    var money = head.appendChild(el("div", "detail-money"));
    var badge = balanceBadge(balance.state);
    if (badge) money.appendChild(badge);
    paintFigure(money.appendChild(el("span")), balance.total_text, balance.total, "num balance-figure");
    if (core.coins?.length) money.appendChild(el("span", "sub", core.coins.map(c => c.coin).join(" · ")));
    wrap.appendChild(head);
    var identity = el("div", "core-pin");
    wrap.prepend(identity);
    var pin = identity.appendChild(el("div", "", core.name));
    pin.appendChild(el("small", "", core.exchange));
    var facts = el("div", "card core-facts");
    detailLine(facts, tr("mini_version"), core.version);
    detailLine(facts, tr("mini_memory"), unitText(core.mem_mb, "mini_unit_mb"));
    detailLine(facts, tr("mini_free_memory"), unitText(core.free_mem_mb, "mini_unit_mb"));
    var cpu = typeof core.cpu_proc === "number" ? core.cpu_proc : core.cpu_sys;
    detailLine(facts, tr("mini_cpu"), typeof cpu === "number" ? unitText(Math.round(cpu * 10) / 10, "mini_unit_pct") : null);
    detailLine(facts, tr("mini_ping"), unitText(core.ping_ms, "mini_unit_ms"));
    detailLine(facts, tr("mini_exch_ping"), unitText(core.exch_ping_ms, "mini_unit_ms"));
    wrap.appendChild(facts);
    if (data && data.can_control) {
        wrap.appendChild(detailControls(core));
    } else wrap.appendChild(el("p", "view-only", tr("mini_view_only")));
    host.appendChild(wrap);
}
