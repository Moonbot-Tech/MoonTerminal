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
import { payloads } from "../core/store.js";
import { headerBackAvailable } from "../core/telegram.js";
import { button } from "../ui/button.js";
import { detailLine } from "../ui/detail-line.js";
import { appendGroups, coreProblem, ensureCollapse } from "../ui/group.js";
import { balanceRevealed, eyeIcon, paintFigure, setBalanceRevealed } from "../ui/money.js";
import { emptyState } from "../ui/state.js";
import { onOffPill, stateTag } from "../ui/toggle.js";
import { commandBusy, runCommand } from "./commands.js";
import { refreshAction, restoreScroll, sections, syncBackButton } from "./shell.js";

// Which core ids have their coin list open. Survives a repaint; not persisted.
const coinsOpen = {};

// Today's realised profit on the Cores hero. A cancelled read leaves no line.
// `at` is the last completed fetch. A Cores poll or selecting the Cores tab
// reads again once that fetch is older than REPORT_POLL_MS.
let coresTodayGen = 0;

let coresTodayFlight = false;

let coresTodayShown = false;

let coresTodayPending = false;

let coresToday = { phase: "idle", line: null, at: 0 };

// Core detail screen: the open core id, and the list scroll to return to.
export let coreDetailId = null;

let coreListY = 0;

// Exchange header while the group is collapsed: online N of M, then that exchange's total.
function coreGroupSummary(items) {
    var online = 0;
    var trouble = false;
    var i;
    for (i = 0; i < items.length; i++) {
        var core = items[i];
        if (core && core.conn === "ready") online += 1;
        if (coreProblem(core)) trouble = true;
    }
    var wrap = el("span", "group-meta core-exchange-meta");
    var span = el("span", trouble ? "count num neg" : "count num");
    span.textContent = tr("mini_cores_online")
        .replace("{online}", String(online))
        .replace("{total}", String(items.length));
    wrap.appendChild(span);
    var name = items.length && items[0] ? String(items[0].exchange || "") : "";
    var found = name ? exchangeBalance(name) : null;
    if (found) {
        var fig = el("span", "");
        paintFigure(fig, found.total_text, found.total, "num balance-figure");
        wrap.appendChild(fig);
        if (found.stale > 0) {
            wrap.appendChild(el("span", "badge badge-warn", tr("mini_balance_stale")));
        }
        if (found.excluded > 0) {
            wrap.appendChild(el(
                "span",
                "badge badge-warn",
                tr("mini_partial").replace("{n}", String(found.excluded))
            ));
        }
    }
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

function dotClass(core) {
    if (core.fault || core.conn === "failed" || core.conn === "disconnected") return "dot dot-bad";
    if (core.conn === "ready") return "dot dot-ok";
    return "dot dot-wait";
}

function faultLabel(kind) {
    var specific = tr("mini_fault_" + kind);
    return specific || tr("mini_fault");
}

function metricLine(box, label, value, unit) {
    box.appendChild(el("span", "k", label));
    box.appendChild(el("span", "num", value));
    box.appendChild(el("span", "unit", unit));
}

function metricsBlock(core) {
    var box = el("div", "metrics");
    var any = false;
    if (typeof core.ping_ms === "number") {
        any = true;
        metricLine(box, tr("mini_ping"), String(core.ping_ms), tr("mini_unit_ms"));
    }
    if (typeof core.exch_ping_ms === "number") {
        any = true;
        metricLine(box, tr("mini_exch_ping"), String(core.exch_ping_ms), tr("mini_unit_ms"));
    }
    var cpu = typeof core.cpu_proc === "number" ? core.cpu_proc : core.cpu_sys;
    if (typeof cpu === "number") {
        any = true;
        metricLine(box, tr("mini_cpu"), String(Math.round(cpu * 10) / 10), tr("mini_unit_pct"));
    }
    return any ? box : null;
}

/** Build a navigable `core` row with its balance and a separate coin-list toggle. */
function coreRow(core) {
    var row = el("div", "row core-row");
    row.setAttribute("role", "button");
    row.tabIndex = 0;
    row.addEventListener("click", function () {
        openCoreDetail(core.id);
    });
    row.addEventListener("keydown", function (event) {
        if (event.target !== row) return;
        if (event.key !== "Enter" && event.key !== " ") return;
        event.preventDefault();
        openCoreDetail(core.id);
    });
    row.appendChild(el("span", dotClass(core)));
    var body = el("div", "grow");
    var coreName = el("div", "name core-name", core.name || "");
    coreName.title = core.name || "";
    body.appendChild(coreName);
    var secondary = core.fault ? faultLabel(core.fault) : tr("mini_core_" + (core.conn || ""));
    var sub = el("div", "sub core-sub");
    if (secondary) {
        sub.appendChild(el("span", "", secondary));
        sub.appendChild(el("span", "sep", "·"));
    }
    // What a trader checks first: whether this core trades. Read-only; switched on the detail screen.
    var trade = el("span", "trade-state");
    trade.appendChild(el("span", "", tr("mini_trading")));
    trade.appendChild(stateTag(core.trading));
    sub.appendChild(trade);
    body.appendChild(sub);
    row.appendChild(body);
    var metrics = metricsBlock(core);
    if (metrics) row.appendChild(metrics);
    var figure = core.balance;
    var coins = Array.isArray(core.coins) ? core.coins : [];
    if (figure || coins.length) {
        var line = el("div", "core-money");
        if (figure) {
            var money = el("div", "core-balance");
            var badge = balanceBadge(figure.state);
            if (badge) money.appendChild(badge);
            var total = el("span", "");
            paintFigure(total, figure.total_text, figure.total, "num balance-figure");
            money.appendChild(total);
            line.appendChild(money);
        }
        if (coins.length) {
            var open = !!coinsOpen[core.id];
            var toggle = document.createElement("button");
            toggle.type = "button";
            toggle.className = "coin-chev";
            toggle.setAttribute("aria-expanded", open ? "true" : "false");
            toggle.setAttribute("aria-label", coinNames(coins));
            toggle.textContent = open ? "\u25BE" : "\u25B8";
            toggle.addEventListener("click", function (event) {
                event.stopPropagation();
                coinsOpen[core.id] = !coinsOpen[core.id];
                hapticSelection();
                paintCores();
            });
            line.appendChild(toggle);
        }
        row.appendChild(line);
    }
    // Per-core controls live on the detail screen the row opens.
    row.appendChild(el("span", "row-chev", "\u203A"));
    return row;
}

/** Return the non-empty names in `coins` as the coin-toggle's accessible label. */
function coinNames(coins) {
    var names = [];
    var i;
    for (i = 0; i < coins.length; i++) {
        if (coins[i] && coins[i].coin) names.push(coins[i].coin);
    }
    return names.join(", ");
}

/** Return `core`'s row and its coin list when this popup has that list expanded. */
function coreBlock(core) {
    var coins = Array.isArray(core.coins) ? core.coins : [];
    if (!coinsOpen[core.id] || !coins.length) return coreRow(core);
    var block = el("div", "core-block");
    block.appendChild(coreRow(core));
    block.appendChild(coinList(coins, core.balance));
    return block;
}

/** Build the `coins` list using the core's `figure` to mark stale holdings. */
function coinList(coins, figure) {
    var list = el("div", "coin-list");
    var i;
    for (i = 0; i < coins.length; i++) list.appendChild(coinLine(coins[i], figure));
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

// Owner-only bar over every visible core; each action asks one confirm.
function massActions(cores) {
    var ids = [];
    var i;
    for (i = 0; i < cores.length; i++) ids.push(cores[i].id);
    var card = el("div", "card mass-actions");
    card.setAttribute("role", "group");
    card.setAttribute("aria-label", tr("mini_all_cores"));
    card.appendChild(el("span", "mass-title", tr("mini_all_cores")));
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
            btn.className = "cmd chip mass-btn" + (turnOn ? "" : " mass-stop");
            btn.textContent = tr(turnOn ? "mini_start_all" : "mini_stop_all");
            btn.setAttribute("aria-label", label + ": " + btn.textContent);
            btn.disabled = commandBusy || !ids.length;
            btn.addEventListener("click", function () {
                if (commandBusy || !ids.length) return;
                var ask = trf(turnOn ? onConfirm : offConfirm, { n: ids.length });
                runCommand(ask, "/api/cores/switch", { cores: ids, switch: key, on: turnOn });
            });
            pair.appendChild(btn);
        });
        card.appendChild(group);
    }
    addPair(tr("mini_trading"), "trading", "mini_cores_trading_on_confirm", "mini_cores_trading_off_confirm");
    addPair(tr("mini_autodetect"), "auto_detect", "mini_cores_auto_on_confirm", "mini_cores_auto_off_confirm");
    return card;
}

/** Repaint the core list or open detail, retaining scroll and requesting today's profit. */
function paintCores() {
    var host = sections.cores;
    var y = window.pageYOffset || 0;
    clear(host);
    var data = payloads.cores || {};
    var cores = Array.isArray(data.cores) ? data.cores : [];
    if (coreDetailId != null) {
        var shownCore = findCore(cores, coreDetailId);
        if (shownCore) {
            coresTodayPending = false;
            paintCoreDetail(host, shownCore, data);
            restoreScroll(y);
            return;
        }
        // The core left the list (grant or config change): back to the list at its
        // old scroll; restoreScroll below scrolls there and syncs the Back button.
        coreDetailId = null;
        y = coreListY;
    }
    var online = 0;
    var problems = 0;
    var i;
    for (i = 0; i < cores.length; i++) {
        if (cores[i].conn === "ready") online += 1;
        if (coreProblem(cores[i])) problems += 1;
    }
    if (!cores.length) {
        coresTodayPending = false;
        host.appendChild(emptyState(tr("mini_empty_cores"), refreshAction()));
        restoreScroll(y);
        return;
    }
    coresTodayPending = false;
    ensureCoresToday();
    host.appendChild(coresHero(data));
    var strip = el("div", "stat-strip");
    strip.setAttribute("role", "group");
    strip.setAttribute(
        "aria-label",
        tr("mini_cores_online").replace("{online}", String(online)).replace("{total}", String(cores.length))
    );
    strip.appendChild(el("span", "stat-value num", online + "/" + cores.length));
    strip.appendChild(el("span", "stat-label", tr("mini_online")));
    if (problems > 0) {
        strip.appendChild(el("span", "neg", tr("mini_cores_problems").replace("{n}", String(problems))));
    }
    host.appendChild(strip);
    if (data.can_control) host.appendChild(massActions(cores));
    // Exchange groups start folded; the header summary says how many cores are online.
    ensureCollapse("cores", cores, null);
    appendGroups(
        host, "cores", cores, coreProblem,
        coreBlock,
        paintCores, null, null, null, coreGroupSummary
    );
    restoreScroll(y);
}

// The Cores tab. A profit line that arrived (or is owed) since the last paint needs one even
// when the core list's bytes did not change; every read and every selection asks for today's
// profit, and an explicit refresh forgets it first.
export const CORES_TAB = {
    paint: paintCores,
    path: "/api/cores",
    repaintSame: function () {
        return !!((coreDetailId == null && coresToday.line && !coresTodayShown) || coresTodayPending);
    },
    afterRead: ensureCoresToday,
    shown: ensureCoresToday,
    refresh: resetCoresToday
};

/** Return the Cores total from `data`, trust badges, and any cached profit line. */
function coresHero(data) {
    var hero = el("div", "card hero");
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
    if (data.stale > 0 || data.excluded > 0) {
        var meta = el("div", "hero-sub badges");
        if (data.stale > 0) meta.appendChild(el("span", "badge badge-warn", tr("mini_balance_stale")));
        if (data.excluded > 0) {
            meta.appendChild(el(
                "span",
                "badge badge-warn",
                tr("mini_partial").replace("{n}", String(data.excluded))
            ));
        }
        hero.appendChild(meta);
    }
    var line = coresToday.line;
    if (line && line.text) {
        var today = el("p", "hero-sub");
        today.appendChild(document.createTextNode(tr("mini_cores_today") + ": "));
        var profit = el("span", "");
        paintFigure(profit, line.text, line.usdt, "num");
        today.appendChild(profit);
        hero.appendChild(today);
        coresTodayShown = true;
    } else {
        coresTodayShown = false;
    }
    return hero;
}

/** Invalidate old profit callbacks and clear the line before an explicit Cores refresh. */
function resetCoresToday() {
    coresTodayGen += 1;
    coresTodayFlight = false;
    coresTodayShown = false;
    coresTodayPending = true;
    coresToday = { phase: "idle", line: null, at: 0 };
}

/** Return `res`'s formatted report total, or null on failure or any unknown order. */
function todayLine(res) {
    if (!res.ok || !res.data || !res.data.total) return null;
    var total = res.data.total;
    if (typeof total.unknown_orders === "number" && total.unknown_orders > 0) return null;
    if (!total.text) return null;
    return { text: total.text, usdt: total.usdt };
}

/** Return whether a completed profit fetch is younger than REPORT_POLL_MS. */
function coresTodayFresh() {
    return coresToday.phase === "ready" && Date.now() - coresToday.at < REPORT_POLL_MS;
}

// One report read for today's profit. A cancel leaves no line. A completed read is kept
// until it is older than REPORT_POLL_MS. The Cores poll and selecting the Cores tab both
// call this. Do not start another read from the cancel callback: selectTab cancels before
// it changes the current tab, and a replacement read would outlive the switch.
function ensureCoresToday() {
    if (coresTodayFlight || coresTodayFresh()) return;
    coresTodayFlight = true;
    var gen = coresTodayGen;
    api("/api/report", { period: "today" }).then(function (res) {
        if (gen !== coresTodayGen) return;
        coresTodayFlight = false;
        if (res.cancelled) {
            coresToday = { phase: "idle", line: null, at: 0 };
            return;
        }
        var line = todayLine(res);
        var show = !!(line && line.text);
        var prev = coresToday.line;
        var textChanged = (!line) !== (!prev)
            || (!!line && !!prev && (line.text !== prev.text || line.usdt !== prev.usdt));
        coresToday = { phase: "ready", line: line, at: Date.now() };
        if (current === "cores" && coreDetailId == null && (show !== coresTodayShown || textChanged)) {
            paintCores();
        }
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
    coreListY = window.pageYOffset || 0;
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
}

/** True while a core's detail screen is open: Back returns to the list. */
export function coreDetailOpen() {
    return coreDetailId != null;
}

function unitText(value, unitKey) {
    if (typeof value !== "number") return null;
    return String(value) + " " + tr(unitKey);
}

// One core in full: state, build, memory, CPU and pings; the owner also gets its controls.
// One switch row of the detail screen: label left, ON / OFF pill right.
function detailSwitch(core, label, field, key) {
    var line = el("div", "row spread detail-switch");
    line.appendChild(el("span", "grow", label));
    var state = core[field];
    var known = state === true || state === false;
    var pill = onOffPill(known ? state : null, true, false, commandBusy);
    pill.setAttribute("aria-label", label);
    pill.addEventListener("click", function () {
        if (commandBusy || !known) return;
        runCommand(null, "/api/core/switch", { core: core.id, switch: key, on: !state });
    });
    line.appendChild(pill);
    return line;
}

// Owner controls of the detail screen: two switch rows, then full-width actions.
function detailControls(core) {
    var controls = el("div", "card detail-controls");
    controls.appendChild(detailSwitch(core, tr("mini_trading"), "trading", "trading"));
    controls.appendChild(detailSwitch(core, tr("mini_autodetect"), "auto_detect", "auto_detect"));
    var line = el("div", "detail-actions");
    var cancel = button("cmd action-btn cmd-danger", tr("mini_cancel_all"), function () {
        if (commandBusy) return;
        // The desktop asks a second click for the same action; the page asks one confirm.
        runCommand(tr("mini_cancel_all_confirm"), "/api/core/cancel_all", { core: core.id });
    });
    cancel.disabled = commandBusy;
    line.appendChild(cancel);
    var reconnect = button("cmd action-btn", tr("mini_reconnect"), function () {
        if (commandBusy) return;
        runCommand(null, "/api/core/reconnect", { core: core.id });
    });
    reconnect.disabled = commandBusy;
    line.appendChild(reconnect);
    controls.appendChild(line);
    return controls;
}

function paintCoreDetail(host, core, data) {
    var wrap = el("div", "core-detail");
    // Telegram's header back arrow already closes the screen; the text link is only for a
    // client without that button.
    if (!headerBackAvailable()) {
        wrap.appendChild(button("cmd text-btn detail-back", "‹ " + tr("mini_back"), closeCoreDetail));
    }
    var head = el("div", "card");
    var top = el("div", "row detail-head");
    top.appendChild(el("span", dotClass(core)));
    var body = el("div", "grow");
    body.appendChild(el("div", "name core-name", core.name || ""));
    var state = core.fault ? faultLabel(core.fault) : tr("mini_core_" + (core.conn || ""));
    var sub = [];
    if (core.exchange) sub.push(core.exchange);
    if (state) sub.push(state);
    if (sub.length) body.appendChild(el("div", core.fault ? "sub neg" : "sub", sub.join(" · ")));
    top.appendChild(body);
    head.appendChild(top);
    wrap.appendChild(head);
    var facts = el("div", "card");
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
    }
    host.appendChild(wrap);
}
