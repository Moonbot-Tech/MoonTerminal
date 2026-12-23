// The shell: tab selection, reads and polls, pull-to-refresh, Back, and the session start.
//
// Owns: the sections and nav buttons, the load token, reads in flight, the tab registry, and the
//   tab-change, visibility and Back hooks.
// Exports: defineTab, onTabChange, onPageVisibility, addBackStop, selectTab, reloadPane,
//   refreshCurrent, onVisible, startSession, bindChrome, restoreScroll, paneBody, syncStale,
//   syncBackButton, the nav order (NAV_ORDER, navTabOf) and, read-only, main, sections,
//   dealsSegment, settingsOrigin and sessionOk.
// Must not: import a tab: tabs register with it (app.js wires them).

import { POLL_MS, REPORT_POLL_MS, api, cancelPending, clearPoll, failure, onAccessDenied, setPoll, transientFailure } from "../core/api.js";
import { clear, el } from "../core/dom.js";
import { hapticImpact, hapticSelection } from "../core/haptics.js";
import { tr } from "../core/i18n.js";
import { current, setCurrent } from "../core/nav.js";
import { forgetData, forgetRead, hasData, lastRaw, payloads, setPayload, storeRead } from "../core/store.js";
import { afterPress } from "../core/press.js";
import { pageVisible, webapp } from "../core/telegram.js";
import { reportRead } from "../ui/cmd-line.js";
import { openMore } from "../ui/more.js";
import { bindFullscreen } from "../ui/fullscreen.js";
import { anyGroupOpen, collapseOpenGroups } from "../ui/group.js";
import { bindHeaderHeight, header, nav, syncHeaderHeight } from "../ui/header.js";
import { setSpinning } from "../ui/pull.js";
import { closeSheet } from "../ui/sheet.js";
import { clearStale, showError, showLoading, showStale, skeleton } from "../ui/state.js";
import { markUpdated, paintUpdated, readState, selectClock, startUpdatedTimer, stopUpdatedTimer } from "../ui/updated.js";

const TAB_NAMES = ["report", "cores", "detects", "orders", "trades", "strategies", "chart", "settings"];

// Nav buttons by data-tab; "deals" shows the orders or trades pane.
const TAB_KEYS = {
    report: "mini_tab_report",
    cores: "mini_tab_cores",
    detects: "mini_tab_detects",
    strategies: "mini_tab_strategies",
    chart: "mini_tab_chart",
    deals: "mini_tab_trades",
    settings: "mini_tab_settings"
};

const more = document.getElementById("app-more");
let settingsSource = "report";

/** Fallback Back uses the exact Deals segment while its label names the visible tab. */
export function settingsOrigin() {
    return { tab: settingsSource, label: tr(TAB_KEYS[navTabOf(settingsSource)]) };
}
const stale = {};

const startup = document.getElementById("startup");

export const main = document.getElementById("app-main");

export const sections = {};

// Start with closed trades; later visits keep the segment the user last selected.
export let dealsSegment = "trades";

const buttons = {};

let loadToken = 0;

export let sessionOk = false;

const inFlight = {};

export function restoreScroll(y) {
    window.scrollTo(0, y || 0);
    syncBackButton();
}

/**
 * Every tab's behaviour, registered once by app.js (defineTab). The shell reads, polls and
 * paints through these hooks and never imports a tab:
 * - `paint()` draws the pane from its payload;
 * - `path`, `body()` and `pollMs` (default POLL_MS) describe its read; a `manual` tab is never
 *   polled, it reloads only when asked;
 * - `load()` replaces the read for a tab that polls its own data;
 * - `holdReads()` true keeps a read from replacing local edits;
 * - `pane()` is the node loading and errors replace, when not the whole section;
 * - `staleHost()` optionally keeps the shell warning in just the affected column;
 * - `afterStale()` refreshes local guidance when the stale warning appears or is restored;
 * - `loading()` and `failed(res)` keep local settings accessible without remote data.
 *   `valid(data)` checks the payload before dating it. A truthy `denied(res)` retains a locked sheet;
 * - `revoke(path)` retires private snapshots on access loss, even when another tab was reading;
 * - `clock()` optionally supplies [key, caption] for subviews. Mark the tab's summary with
 *   .pane-summary for the landscape rail. The shell owns age, More, Retry and stale feedback;
 * - `missing()` paints a host without the route (a 404 before any good read);
 * - `dropped()` runs when the pane loses its data; `liveFeed` keeps asking through a
 *   transient failure;
 * - `repaintSame()` asks for a paint although the bytes did not change;
 * - `patches`: the paint keeps the rows it has, so it never waits for a press inside the pane;
 * - `afterRead()` follows every good read, `shown()` every selection, `refresh()` precedes an
 *   explicit refresh, `left()` runs when another tab is selected.
 */
const tabSpecs = {};

/** Register tab `name`'s behaviour; app.js calls it once per tab before the session starts. */
export function defineTab(name, spec) {
    tabSpecs[name] = spec;
}

/** Revoke opted-in panes synchronously, before navigation can expose a cached first paint. */
function revokeSnapshots(res, path) {
    for (const [name, spec] of Object.entries(tabSpecs)) {
        if (!spec.revoke) continue;
        forgetRead(name);
        setPayload(name, null);
        syncStale(name, null);
        spec.revoke(path);
        clear(paneBody(name));
        // A direct API call has no loadTab continuation to replace the visible snapshot.
        if (name === current && path !== spec.path) {
            readState(false, res);
            showError(paneBody(name), res, false);
            syncBackButton();
        }
    }
}

onAccessDenied(revokeSnapshots);

/** True while `spec` asks the shell not to replace its pane with a read. */
function holdsReads(spec) {
    return !!(spec && spec.holdReads && spec.holdReads());
}

// Called with the new tab's name on every tab change, in registration order (onTabChange).
const tabChangeListeners = [];

/** Run `listener(name)` whenever another tab is selected, after the shell switched to it. */
export function onTabChange(listener) {
    tabChangeListeners.push(listener);
}

// Called when the page is shown or hidden, in registration order (onPageVisibility).
const visibilityListeners = [];

/** Run `listener()` whenever the page becomes visible or hidden, before any read resumes. */
export function onPageVisibility(listener) {
    visibilityListeners.push(listener);
}

/** Schedule the next read for `name` and `token`; a manual tab relies on explicit reloads. `soon`
 * asks again at the quick pace: the host is reading a newer list than the one it answered. */
function schedulePoll(name, token, soon) {
    clearPoll();
    var spec = tabSpecs[name];
    // A timer would replace a future Settings draft. holdReads is the second guard.
    if (spec.manual) return;
    if (!pageVisible()) return;
    setPoll(function () {
        if (!sessionOk || token !== loadToken || current !== name) return;
        if (!pageVisible()) return;
        loadTab(name, token, true);
    }, soon ? POLL_MS : spec.pollMs || POLL_MS);
}

/** Refresh Retry and any guidance that depends on a failed background read. */
export function syncStale(name, res) {
    if (res !== undefined) stale[name] = res;
    if (name !== current) return;
    if (!stale[name]) return clearStale();
    var spec = tabSpecs[name];
    showStale(stale[name], !spec.manual, holdsReads(spec), spec.staleHost?.());
    spec.afterStale?.();
}

/** Each report period and Deals segment owns a distinct clock and a localized caption. */
function selectPaneClock(name) {
    var caption = tr(TAB_KEYS[navTabOf(name)]);
    var clock = tabSpecs[name].clock;
    if (clock) {
        var [key, label] = clock();
        selectClock(name + ":" + key, caption + " · " + label, !!hasData[name]);
    } else {
        if (name === "orders" || name === "trades") caption += " · " + tr(name === "orders" ? "mini_deals_open" : "mini_deals_closed");
        // Chart owns its market and tick reads. Other panes can only date a held snapshot.
        selectClock(name, caption, !!tabSpecs[name].load || !!hasData[name]);
    }
}

// The node loading and errors replace: the tab's own pane (the Report's body, under its period
// bar, so they never remove the bar), else the whole section.
export function paneBody(name) {
    var spec = tabSpecs[name];
    var pane = spec && spec.pane ? spec.pane() : null;
    return pane || sections[name];
}

/** Refresh the active tab, protecting Settings edits and invalidating the Cores profit cache. */
export function refreshCurrent() {
    if (!current || inFlight[current]) return;
    var spec = tabSpecs[current];
    if (holdsReads(spec)) return;
    hapticImpact("light");
    // At scroll depth only the refreshing header is visible. The pull gap is offscreen.
    setSpinning(window.scrollY <= 0);
    if (spec.refresh) spec.refresh();
    reloadPane(current, !!hasData[current]);
}

/** Paint `name`'s new read `data`, once no finger is down inside the pane it rebuilds. */
function paintRead(name, spec, data, raw) {
    if (spec.patches) return spec.paint();
    // Until it is painted the read counts as unseen, so a pane left meanwhile paints the next one.
    storeRead(name, data, null);
    afterPress(sections[name], function () {
        if (name !== current || !hasData[name] || payloads[name] !== data) return;
        storeRead(name, data, raw);
        spec.paint();
    });
}

/** Read `name` for the current `token`, preserving good background data and Settings edits. */
function loadTab(name, token, silent) {
    if (name !== current || token !== loadToken) return;
    var spec = tabSpecs[name];
    // A tab that polls its own data (the Chart tab): showing it is a paint, not a read.
    if (spec.load) {
        setSpinning(false);
        spec.load();
        return;
    }
    if (holdsReads(spec)) return;
    clearPoll();
    if (!silent) {
        syncStale(name, null);
        if (spec.loading) spec.loading();
        else showLoading(paneBody(name));
    }
    readState(true);
    var ticket = {};
    inFlight[name] = ticket;
    api(spec.path, spec.body ? spec.body() : {}).then(function (res) {
        if (inFlight[name] === ticket) {
            inFlight[name] = null;
            if (name === current) setSpinning(false);
        }
        if (res.cancelled || token !== loadToken || name !== current) return;
        if (res.ok && spec.valid && !spec.valid(res.data)) res = failure(res.status, null, spec.path);
        if (holdsReads(spec) && res.status !== 401 && res.status !== 403) {
            readState(false);
            if (!res.ok && res.retry) syncStale(name, res);
            return;
        }
        if (!res.ok || !res.data) {
            // A host older than the tab's route (Detects) answers 404 on its first read: one
            // calm note, no poll storm. Selecting the tab again asks once more. A 404 after
            // good reads is a passing fault and takes the stale path below.
            if (spec.missing && res.status === 404 && !hasData[name]) {
                readState(false);
                forgetRead(name);
                syncStale(name, null);
                spec.missing();
                return;
            }
            readState(false, res);
            // A failed background read keeps the last good data on screen.
            if (silent && hasData[name] && res.status !== 401 && res.status !== 403) {
                syncStale(name, res);
                schedulePoll(name, token);
                return;
            }
            forgetRead(name);
            if (res.status === 401 || res.status === 403) {
                var locked = spec.denied?.(res);
                if (!locked && !document.querySelector("#sheet .chart-more-grid")) closeSheet();
            }
            syncStale(name, null);
            if (spec.dropped) spec.dropped();
            // A live feed outlives a busy channel or a dropped connection: the busy note stays
            // up, unrebuilt so a tap on Retry is not lost, and the 2 s timer keeps asking.
            var keepFeed = !!spec.liveFeed && transientFailure(res);
            if (spec.failed) spec.failed(res);
            else showError(paneBody(name), res, keepFeed);
            syncBackButton();
            if (keepFeed) schedulePoll(name, token);
            return;
        }
        syncStale(name, null);
        markUpdated(name, res.data.age_ms);
        reportRead(name, res.data);
        // The age moves on every answer. Only what it dates decides whether to paint.
        var raw = res.raw ? res.raw.replace(/"age_ms":\d+/, "") : null;
        var same = !!(hasData[name] && raw && raw === lastRaw[name]);
        storeRead(name, res.data, raw);
        if (holdsReads(spec)) return;
        if (!same || (spec.repaintSame && spec.repaintSame())) paintRead(name, spec, res.data, raw);
        if (spec.afterRead) spec.afterRead();
        schedulePoll(name, token, res.data.age_ms >= REPORT_POLL_MS);
    });
}

/** Keep a held draft's snapshot and clock until a replacement read can actually run. */
export function reloadPane(name, silent) {
    if (name !== current || holdsReads(tabSpecs[name])) return;
    cancelPending();
    loadToken += 1;
    if (!silent) {
        forgetData(name);
        selectPaneClock(name);
    }
    loadTab(name, loadToken, silent);
}

/** Show `name`, cancel disposable reads, and request its data plus Cores profit when needed. */
export function selectTab(name) {
    if (!sections[name] || name === current) return;
    if (current) hapticSelection();
    if (name === "settings") settingsSource = current || "report";
    clearStale();
    setSpinning(false);
    cancelPending();
    var from = current;
    if (from && tabSpecs[from].left) tabSpecs[from].left();
    setCurrent(name);
    closeSheet();
    loadToken += 1;
    if (name === "orders" || name === "trades") dealsSegment = name;
    var l;
    for (l = 0; l < tabChangeListeners.length; l++) tabChangeListeners[l](name);
    var i;
    for (i = 0; i < TAB_NAMES.length; i++) {
        var tab = TAB_NAMES[i];
        sections[tab].hidden = tab !== name;
        if (!buttons[tab]) continue;
        buttons[tab].classList.remove("active");
        buttons[tab].removeAttribute("aria-current");
    }
    slideIn(sections[name], from, name);
    if (buttons[name]) {
        buttons[name].classList.add("active");
        buttons[name].setAttribute("aria-current", "page");
    }
    more.classList.toggle("active", name === "settings");
    selectPaneClock(name);
    syncStale(name);
    syncHeaderHeight();
    fitNavLabels();
    syncBackButton();
    loadTab(name, loadToken, !!hasData[name]);
    if (tabSpecs[name].shown) tabSpecs[name].shown();
}

/** Resume visible-tab reads and age updates while preserving a dirty or saving Settings form. */
export function onVisible() {
    var i;
    for (i = 0; i < visibilityListeners.length; i++) visibilityListeners[i]();
    if (!sessionOk || !current) return;
    if (!pageVisible()) {
        clearPoll();
        stopUpdatedTimer();
        return;
    }
    paintUpdated();
    startUpdatedTimer();
    if (holdsReads(tabSpecs[current])) return;
    // A read still running reschedules the poll itself; a second one would only queue behind it.
    if (inFlight[current]) return;
    loadTab(current, loadToken, !!hasData[current]);
}

/** Reveal navigation only after the session is confirmed and open Report as the first tab. */
export function startSession() {
    clear(startup);
    startup.hidden = false;
    header.hidden = true;
    startup.appendChild(el("p", "", tr("mini_shell_checking")));
    var skel = el("div", "startup-skel");
    skeleton(skel);
    startup.appendChild(skel);
    main.hidden = true;
    nav.hidden = true;
    api("/api/session", {}).then(function (res) {
        if (res.cancelled) return;
        if (res.ok && res.data && res.data.ok === true) {
            clear(startup);
            startup.hidden = true;
            main.hidden = false;
            nav.hidden = false;
            sessionOk = true;
            bindFullscreen();
            header.hidden = false;
            fitNavLabels();
            syncHeaderHeight();
            startUpdatedTimer();
            selectTab("report");
            return;
        }
        showError(startup, res.ok ? { retry: true } : res, false, startSession);
    });
}

/** Measure at the regular size after the hidden bar opens and whenever the viewport changes.
 * Batch the reads so all six labels share one layout pass. */
function fitNavLabels() {
    if (nav.hidden) return;
    var labels = Array.from(nav.querySelectorAll(".nav-label"));
    labels.forEach(function (label) { label.classList.remove("compact"); });
    var wide = labels.filter(function (label) { return label.scrollWidth > label.clientWidth; });
    wide.forEach(function (label) { label.classList.add("compact"); });
}

/** Bind the translated navigation controls and section hooks before session startup. */
export function bindChrome(settingsNavigate) {
    more.textContent = tr("mini_chart_more");
    more.addEventListener("click", function () {
        var detects = current === "detects";
        openMore(function () {
            selectTab("settings");
            settingsNavigate(detects ? (holdsReads(tabSpecs.settings) ? "notifications" : "detects") : null, true);
        }, null, detects ? tr("mini_tab_detects") + " · " + tr("mini_settings_detects_atc") : "");
    });
    var nodes = nav.querySelectorAll("button[data-tab]");
    var i;
    for (i = 0; i < nodes.length; i++) {
        var button = nodes[i];
        var name = button.getAttribute("data-tab");
        if (name === "deals") {
            buttons.orders = button;
            buttons.trades = button;
        } else {
            buttons[name] = button;
        }
        var label = tr(TAB_KEYS[name]);
        var span = button.querySelector(".nav-label");
        span.textContent = label;
        button.setAttribute("aria-label", label);
        button.addEventListener("click", function (ev) {
            var tab = ev.currentTarget.getAttribute("data-tab");
            selectTab(tab === "deals" ? dealsSegment : tab);
        });
    }
    var found = document.querySelectorAll("#app-main section[data-tab]");
    for (i = 0; i < found.length; i++) {
        sections[found[i].getAttribute("data-tab")] = found[i];
        found[i].addEventListener("animationend", endSlide);
    }
    window.addEventListener("resize", paintUpdated);
    bindHeaderHeight();
    window.addEventListener("resize", fitNavLabels);
    bindBackButton();
}

// Swipes and slides follow the visible bar. Settings stays in More, off the swipe path.
export const NAV_ORDER = Array.from(nav.querySelectorAll("button[data-tab]"), function (button) {
    return button.getAttribute("data-tab");
});

export function navTabOf(name) {
    return name === "orders" || name === "trades" ? "deals" : name;
}

/** Slide the newly shown pane in from the side the user moved toward; no motion on first show. */
function slideIn(section, from, to) {
    if (!section || !from) return;
    var a = NAV_ORDER.indexOf(navTabOf(from));
    var b = NAV_ORDER.indexOf(navTabOf(to));
    if (a < 0 || b < 0 || a === b) return;
    section.classList.remove("enter-left", "enter-right");
    // Restart the animation on a quick second change.
    void section.offsetWidth;
    section.classList.add(b > a ? "enter-right" : "enter-left");
}

/** Drop a finished slide class, so a pane shown later without a slide never replays it. */
function endSlide(event) {
    if (event.target === event.currentTarget) event.currentTarget.classList.remove("enter-left", "enter-right");
}

// Local back destinations, first open one wins: {open(), close()} each (addBackStop).
const backStops = [];

/** Add a back destination after the ones already added; app.js orders them. */
export function addBackStop(stop) {
    backStops.push(stop);
}

/** Return from the first open back destination (a sheet, a panel, a detail) before collapsing groups. */
function onBack() {
    var i;
    for (i = 0; i < backStops.length; i++) {
        if (backStops[i].open()) {
            backStops[i].close();
            return;
        }
    }
    if (current === "settings") return selectTab(settingsSource);
    if (!anyGroupOpen(sections[current])) return;
    collapseOpenGroups(current);
    tabSpecs[current].paint();
}

/** Show Telegram's BackButton whenever the visible page has a local back destination. */
export function syncBackButton() {
    var button = webapp && webapp.BackButton;
    if (!button) return;
    var needed = current === "settings" || anyGroupOpen(sections[current]) || backStops.some(function (stop) { return stop.open(); });
    if (typeof button.isVisible === "boolean" && button.isVisible === needed) return;
    if (needed && typeof button.show === "function") button.show();
    else if (!needed && typeof button.hide === "function") button.hide();
}

function bindBackButton() {
    var button = webapp && webapp.BackButton;
    if (!button) return;
    if (typeof button.onClick === "function") {
        button.onClick(onBack);
        return;
    }
    if (typeof webapp.onEvent === "function") webapp.onEvent("backButtonClicked", onBack);
}
