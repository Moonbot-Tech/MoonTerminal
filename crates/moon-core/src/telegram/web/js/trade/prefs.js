// The chart's preferences: market tabs, presets, the stop, the fine take, the mode, the layers and
// the scales.
//
// Owns: every preference and its parsing; each is written through its setter here.
// Exports: the preferences (read-only), their setters, the keys and bounds, and
//   loadChartPrefsFromCloud.
// Must not: paint the page: the caller repaints after a change (it only restyles the mounted
//   chart when the layers change).

import { viewLive } from "../chart/coin-view.js";
import { GRID_GAIN, SCALE_CHOICES } from "../chart/constants.js";
import { finiteNumber } from "../core/format.js";
import { cloudStorage, prefJson, prefRead, prefTouched, prefWrite } from "../core/storage.js";

// ---- Chart tab: market tabs, the presets panel and trading from the chart ----

// Preferences of this Telegram user: Telegram CloudStorage (Bot API 6.9), with a localStorage
// copy read first. CloudStorage keys allow only letters, digits, "_" and "-".
const CHART_TABS_KEY = "mt_chart_tabs";

const CHART_ACTIVE_KEY = "mt_chart_active";

export const SIZES_KEY = "mt_chart_sizes";

export const SIZE_SEL_KEY = "mt_chart_size";

export const TAKES_KEY = "mt_chart_takes";

export const TAKE_SEL_KEY = "mt_chart_take";

export const STOP_KEY = "mt_chart_stop";

export const TAKE_FINE_KEY = "mt_chart_take_fine";

// The chart's working mode (scale, sensor or cursor, spot taps) and what it draws
// (Settings → Chart), each one JSON value.
const CHART_VIEW_KEY = "mt_chart_view";

const CHART_LAYERS_KEY = "mt_chart_layers";

// Version marker of the stored chart layers (`v`). 2 made the terminal's fixed grid the
// default; see layersLegacy for what an object without it means.
const CHART_LAYERS_V = 2;

const CHART_PREF_KEYS = [CHART_TABS_KEY, CHART_ACTIVE_KEY, SIZES_KEY, SIZE_SEL_KEY, TAKES_KEY, TAKE_SEL_KEY, STOP_KEY, TAKE_FINE_KEY, CHART_VIEW_KEY, CHART_LAYERS_KEY];

// Defaults shown until the user edits them, moon-mobile's (the terminal's F1-F6 sizes). None
// is selected: an order needs a size the user chose, and no take or stop chosen means the
// core's own.
const DEFAULT_SIZES = [50, 100, 250, 500, 1000, 2500];

const DEFAULT_TAKES = [0.5, 1, 2, 3, 5, 10];

// The defaults a chip may have been chosen from before them.
const LEGACY_SIZES = [10, 25, 50, 100, 250, 500];

const LEGACY_TAKES = [0.5, 1, 1.5, 2, 3, 5];

// The tape's window choices in Settings → Chart (the host keeps 16 minutes of prints).
export const SPAN_CHOICES = [120000, 300000, 600000, 900000];

const BACKGROUNDS = ["theme", "dark_gray", "light_gray"];

const SESSIONS = ["day", "month", "never"];

export const SIZE_MAX = 10000000;

export const TAKE_MAX = 1000;

export const STOP_MIN = 0.1;

export const STOP_MAX = 20;

// The fine take (the terminal's toolbar-tp-fine-slider): a scalping take in 0.01 % steps
// below the presets' 2 %. The Mini App's own value, never the host's settings.
export const TAKE_FINE_MIN = 0.01;

export const TAKE_FINE_MAX = 1.99;

const CHART_TABS_MAX = 12;

/** Six positive finite presets up to `max`, else the defaults. */
function presetList(value, defaults, max) {
    if (!Array.isArray(value) || value.length !== defaults.length) return defaults.slice();
    var i;
    for (i = 0; i < value.length; i++) {
        if (!finiteNumber(value[i]) || value[i] <= 0 || value[i] > max) return defaults.slice();
    }
    return value.slice();
}

/**
 * The presets from the stored list text. A chip chosen before any edit was chosen from the
 * defaults before 2026-12 (`legacy`): those stay the list, so the stored index still picks
 * the value the user chose.
 */
function presetsOf(listText, selText, defaults, legacy, max) {
    if (typeof listText !== "string" && presetIndex(selText, defaults.length) >= 0) return legacy.slice();
    return presetList(prefJson(listText), defaults, max);
}

/** A selected preset index, or -1 for none. */
function presetIndex(text, count) {
    if (typeof text !== "string" || !/^-?\d+$/.test(text)) return -1;
    var n = Number(text);
    return n >= 0 && n < count ? n : -1;
}

/** Stored market tabs: {c: core id, m: market, n: coin, f: futures or null}. */
function tabList(value) {
    var out = [];
    var seen = {};
    if (!Array.isArray(value)) return out;
    value.forEach(function (t) {
        if (!t || !Number.isSafeInteger(t.c) || t.c < 0 || typeof t.m !== "string" || !t.m) return;
        var key = t.c + "|" + t.m;
        if (seen[key] || out.length >= CHART_TABS_MAX) return;
        seen[key] = true;
        out.push({ c: t.c, m: t.m, n: typeof t.n === "string" && t.n ? t.n : t.m, f: t.f === true || t.f === false ? t.f : null });
    });
    return out;
}

/**
 * The chart's working mode: {scale: a SCALE_CHOICES entry (0 "A"), cursor: cursor mode instead
 * of sensor, spotSingle: one tap on a spot book buys (else a double tap)}.
 */
function viewPref(value) {
    var v = value && typeof value === "object" ? value : {};
    return {
        scale: SCALE_CHOICES.indexOf(v.scale) >= 0 ? v.scale : 0,
        cursor: v.cursor === true,
        spotSingle: v.spotSingle !== false
    };
}

/**
 * Whether stored chart layers predate CHART_LAYERS_V: an object without the marker, whose
 * `gridStatic: false` the old dynamic default wrote (setChartLayers stores the whole object on
 * any change), never a grid the user picked.
 */
function layersLegacy(value) {
    return !!value && typeof value === "object" && !Array.isArray(value) && typeof value.v !== "number";
}

/**
 * What the chart draws (Settings → Chart): the mark line and the liquidations on, full detect
 * cards, the session reset daily, Join and Split shown, the terminal's static grid at normal
 * (the terminal's) brightness on the theme's background, a 10-minute tape. Stamped with
 * CHART_LAYERS_V: an unmarked stored object takes the static grid once (layersLegacy), a
 * marked one keeps whatever grid it holds.
 */
function layersPref(value) {
    var v = value && typeof value === "object" ? value : {};
    return {
        v: CHART_LAYERS_V,
        mark: v.mark !== false,
        liq: v.liq !== false,
        compact: v.compact === true,
        session: SESSIONS.indexOf(v.session) >= 0 ? v.session : "day",
        joinSplit: v.joinSplit !== false,
        gridStatic: layersLegacy(value) || v.gridStatic !== false,
        gridLevel: Number.isInteger(v.gridLevel) && v.gridLevel >= 0 && v.gridLevel < GRID_GAIN.length ? v.gridLevel : 1,
        background: BACKGROUNDS.indexOf(v.background) >= 0 ? v.background : "theme",
        span: SPAN_CHOICES.indexOf(v.span) >= 0 ? v.span : 600000
    };
}

/**
 * Stamp an unmarked stored copy of the layers at once, on this device only: the cloud copy is
 * stamped when it is adopted, and a cloud answer from another device still wins over this one.
 */
export function stampLegacyLayers() {
    if (layersLegacy(storedLayers)) prefWrite(CHART_LAYERS_KEY, JSON.stringify(chartLayers), true);
}

/** Store the chart's layers and draw the open chart with them; the caller repaints its buttons. */
export function setChartLayers(change) {
    var next = {};
    Object.keys(chartLayers).forEach(function (k) { next[k] = chartLayers[k]; });
    Object.keys(change).forEach(function (k) { next[k] = change[k]; });
    chartLayers = layersPref(next);
    prefWrite(CHART_LAYERS_KEY, JSON.stringify(chartLayers));
    if (viewLive && viewLive.restyle) viewLive.restyle();
}

/** Store the chart's working mode. */
export function setChartView(change) {
    var next = {};
    Object.keys(chartView).forEach(function (k) { next[k] = chartView[k]; });
    Object.keys(change).forEach(function (k) { next[k] = change[k]; });
    chartView = viewPref(next);
    prefWrite(CHART_VIEW_KEY, JSON.stringify(chartView));
}

/** The session's start for «Сес:»: today's midnight, the month's first day, or the start. */
export function sessionFromMs(now) {
    var d = new Date(now);
    if (chartLayers.session === "never") return 1;
    if (chartLayers.session === "month") return new Date(d.getFullYear(), d.getMonth(), 1).getTime();
    return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
}

/** The shown market's price scale: its own from this session, else the menu's choice. */
export function scaleOf(key) {
    return Object.prototype.hasOwnProperty.call(chartScales, key) ? chartScales[key] : chartView.scale;
}

/** The stop choice: {on, pct} with pct inside STOP_MIN..STOP_MAX, one decimal. */
export function stopPref(value) {
    var on = !!(value && value.on === true);
    var pct = value && finiteNumber(value.pct) ? Math.min(STOP_MAX, Math.max(STOP_MIN, value.pct)) : 2;
    return { on: on, pct: Math.round(pct * 10) / 10 };
}

/**
 * The fine take: {on, pct} with pct inside TAKE_FINE_MIN..TAKE_FINE_MAX, two decimals. `on`:
 * the next order takes this value, because no take preset is picked (a pick turns it off).
 */
export function takeFinePref(value) {
    var on = !!(value && value.on === true);
    var pct = value && finiteNumber(value.pct) ? Math.min(TAKE_FINE_MAX, Math.max(TAKE_FINE_MIN, value.pct)) : 0.5;
    return { on: on, pct: Math.round(pct * 100) / 100 };
}

export let chartTabs = tabList(prefJson(prefRead(CHART_TABS_KEY)));

export let chartActive = prefRead(CHART_ACTIVE_KEY) || "";

export let chartSizes = presetsOf(prefRead(SIZES_KEY), prefRead(SIZE_SEL_KEY), DEFAULT_SIZES, LEGACY_SIZES, SIZE_MAX);

export let chartSizeSel = presetIndex(prefRead(SIZE_SEL_KEY), DEFAULT_SIZES.length);

export let chartTakes = presetsOf(prefRead(TAKES_KEY), prefRead(TAKE_SEL_KEY), DEFAULT_TAKES, LEGACY_TAKES, TAKE_MAX);

export let chartTakeSel = presetIndex(prefRead(TAKE_SEL_KEY), DEFAULT_TAKES.length);

export let chartStop = stopPref(prefJson(prefRead(STOP_KEY)));

export let chartTakeFine = takeFinePref(prefJson(prefRead(TAKE_FINE_KEY)));

export let chartView = viewPref(prefJson(prefRead(CHART_VIEW_KEY)));

const storedLayers = prefJson(prefRead(CHART_LAYERS_KEY));

export let chartLayers = layersPref(storedLayers);

// A market's own price scale for this session, by tab key: a pinch or a right-button drag
// sets it, the scale menu sets it and the default for the rest.
const chartScales = {};

/** Make the tab keyed `key` the active one (not stored: saveTabs stores it). */
export function setChartActive(key) {
    chartActive = key;
}

/** Pick size preset `index` (-1: none); the caller stores it. */
export function setChartSizeSel(index) {
    chartSizeSel = index;
}

/** Pick take preset `index` (-1: none); the caller stores it. */
export function setChartTakeSel(index) {
    chartTakeSel = index;
}

/** Replace the stop choice; the caller stores it. */
export function setChartStop(stop) {
    chartStop = stop;
}

/** Replace the fine take; the caller stores it. */
export function setChartTakeFine(fine) {
    chartTakeFine = fine;
}

/** Keep `pct` as market `key`'s own price scale for this session. */
export function setChartScale(key, pct) {
    chartScales[key] = pct;
}

/**
 * Write `values` into `list`, the size or take presets the editor opened with, in place; the
 * caller stores that list. The editor's own list, not the current binding: a cloud answer that
 * replaced the presets while the sheet was open does not take the edit.
 */
export function storePresets(list, values) {
    values.forEach(function (n, i) { list[i] = n; });
}

/** Record whether market tab `t` is futures, as its market read says. */
export function setTabFutures(t, futures) {
    t.f = futures;
}

/**
 * Add market tab `t` unless one for its core and market is open, make it active and store
 * the tabs. Past the cap the oldest tabs go; the new one is last, so it stays.
 */
export function openChartTab(t) {
    var key = tabKey(t);
    if (!chartTabs.some(function (x) { return tabKey(x) === key; })) {
        chartTabs.push(t);
        if (chartTabs.length > CHART_TABS_MAX) chartTabs.splice(0, chartTabs.length - CHART_TABS_MAX);
    }
    chartActive = key;
    saveTabs();
}

/** Drop market tab `key`; its neighbour becomes active when it was. False when none is open. */
export function closeChartTab(key) {
    var at = -1;
    chartTabs.forEach(function (x, i) { if (tabKey(x) === key) at = i; });
    if (at < 0) return false;
    chartTabs.splice(at, 1);
    if (chartActive === key) {
        var next = chartTabs[Math.min(at, chartTabs.length - 1)];
        chartActive = next ? tabKey(next) : "";
    }
    return true;
}

export function tabKey(t) {
    return t.c + "|" + t.m;
}

export function activeTab() {
    var i;
    for (i = 0; i < chartTabs.length; i++) if (tabKey(chartTabs[i]) === chartActive) return chartTabs[i];
    return null;
}

export function saveTabs() {
    prefWrite(CHART_TABS_KEY, JSON.stringify(chartTabs));
    prefWrite(CHART_ACTIVE_KEY, chartActive);
}

/** Adopt the cloud copies of the chart preferences, then run `adopted()` to repaint. */
export function loadChartPrefsFromCloud(adopted) {
    var store = cloudStorage();
    if (!store || typeof store.getItems !== "function") return;
    try {
        store.getItems(CHART_PREF_KEYS, function (err, values) {
            if (err || !values) return;
            // The cloud's text for `key`, mirrored locally; null when it has none.
            function take(key) {
                if (typeof values[key] !== "string" || values[key] === "") return null;
                prefWrite(key, values[key], true);
                return values[key];
            }
            // A list and the index into it move as one: if the user changed either in this
            // popup, both stay local, so a pick never lands on another list's entry.
            function local(a, b) {
                return !!(prefTouched[a] || (b && prefTouched[b]));
            }
            var v;
            if (!local(CHART_TABS_KEY, CHART_ACTIVE_KEY)) {
                if ((v = take(CHART_TABS_KEY)) != null) chartTabs = tabList(prefJson(v));
                if ((v = take(CHART_ACTIVE_KEY)) != null) chartActive = v;
            }
            if (!local(SIZES_KEY, SIZE_SEL_KEY)) {
                var sizesText = take(SIZES_KEY);
                var sizeSelText = take(SIZE_SEL_KEY);
                if (sizesText != null || sizeSelText != null) chartSizes = presetsOf(sizesText, sizeSelText, DEFAULT_SIZES, LEGACY_SIZES, SIZE_MAX);
                if (sizeSelText != null) chartSizeSel = presetIndex(sizeSelText, DEFAULT_SIZES.length);
            }
            if (!local(TAKES_KEY, TAKE_SEL_KEY)) {
                var takesText = take(TAKES_KEY);
                var takeSelText = take(TAKE_SEL_KEY);
                if (takesText != null || takeSelText != null) chartTakes = presetsOf(takesText, takeSelText, DEFAULT_TAKES, LEGACY_TAKES, TAKE_MAX);
                if (takeSelText != null) chartTakeSel = presetIndex(takeSelText, DEFAULT_TAKES.length);
            }
            if (!local(STOP_KEY) && (v = take(STOP_KEY)) != null) chartStop = stopPref(prefJson(v));
            if (!local(TAKE_FINE_KEY) && (v = take(TAKE_FINE_KEY)) != null) chartTakeFine = takeFinePref(prefJson(v));
            if (!local(CHART_VIEW_KEY) && (v = take(CHART_VIEW_KEY)) != null) chartView = viewPref(prefJson(v));
            if (!local(CHART_LAYERS_KEY) && (v = take(CHART_LAYERS_KEY)) != null) {
                var cloudLayers = prefJson(v);
                if (layersLegacy(cloudLayers) && storedLayers && typeof storedLayers === "object" && typeof storedLayers.v === "number") {
                    // A marked copy here beats an unmarked one there: the cloud missed this
                    // version's write, and migrating it would undo a choice made since.
                    prefWrite(CHART_LAYERS_KEY, JSON.stringify(chartLayers));
                } else {
                    chartLayers = layersPref(cloudLayers);
                    // Unmarked in the cloud too: stamped there and here, once.
                    if (layersLegacy(cloudLayers)) prefWrite(CHART_LAYERS_KEY, JSON.stringify(chartLayers));
                }
                if (viewLive && viewLive.restyle) viewLive.restyle();
            }
            adopted();
        });
    } catch (err) {
        /* a client that refuses the call keeps the local copies */
    }
}
