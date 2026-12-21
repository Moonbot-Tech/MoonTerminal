// The Settings tab: the page's scale, notification, detect and chart settings, and the cloud
// copies of the preferences.
//
// Owns: the settings draft, its save state and the open category.
// Exports: SETTINGS_TAB, settingsCategoryOpen, leaveSettingsCategory, loadChartPrefs,
//   loadDetectsPrefFromCloud, syncScaleChoices, settingsNavigate.
// Must not: let a read replace a draft: SETTINGS_TAB.holdReads keeps it.

import { api } from "../core/api.js";
import { clear, el, svgEl } from "../core/dom.js";
import { inputNumber } from "../core/format.js";
import { haptic, hapticImpact, hapticSelection } from "../core/haptics.js";
import { tr, trf } from "../core/i18n.js";
import { current } from "../core/nav.js";
import { UI_SCALES, setUiScale, uiScale } from "../core/scale.js";
import { cloudStorage, prefTouched } from "../core/storage.js";
import { payloads, storeRead } from "../core/store.js";
import { headerBackAvailable } from "../core/telegram.js";
import { SPAN_CHOICES, chartLayers, loadChartPrefsFromCloud, setChartLayers } from "../trade/prefs.js";
import { button } from "../ui/button.js";
import { emptyState } from "../ui/state.js";
import { markUpdated } from "../ui/updated.js";
import { paintSideButtons } from "./chart/stage.js";
import { paintChart } from "./chart/tab.js";
import { DETECTS_PREF_KEY, detectsAddToChart, setDetectsAddToChart } from "./detects.js";
import { reloadPane, restoreScroll, sections, syncStale } from "./shell.js";

// True while the Settings draft differs from the last loaded or saved settings,
// or a save is still in flight. A reload must not replace that draft.
function settingsBusy() {
    return settingsSaving || settingsIsDirty();
}

// Settings draft. Cores and zone are display data and stay out of the snapshot.
let settingsForm = null;

let settingsBaseSnap = "";

let settingsRevision = 0;

let settingsSaving = false;

let settingsPhase = "idle";

let settingsError = "";

let settingsSavedTimer = null;

let settingsCores = [];

// Category and search are popup-local navigation, like the other tabs' detail views.
let settingsCategoryId = null;

let settingsCoreSearch = "";

let settingsCoreScroll = 0;

const SETTINGS_CATEGORIES = [
    { id: "notifications", titleKey: "mini_settings_notifications", summary: settingsNotifySummary, render: settingsNotifications },
    { id: "detects", titleKey: "mini_tab_detects", summary: settingsDetectsSummary, render: settingsDetects },
    { id: "chart", titleKey: "mini_settings_chart", summary: settingsChartSummary, render: settingsChart }
];

/** The chart's look in one line, as moon-mobile's Settings list sums it up. */
function settingsChartSummary() {
    function onOff(on) { return tr(on ? "mini_settings_on" : "mini_settings_off"); }
    return [
        tr("mini_settings_chart_mark") + " " + onOff(chartLayers.mark),
        tr("mini_settings_chart_liq") + " " + onOff(chartLayers.liq),
        tr(chartLayers.compact ? "mini_settings_chart_detects_compact_short" : "mini_settings_chart_detects_full_short"),
        tr(chartLayers.gridStatic ? "mini_settings_chart_grid_static_short" : "mini_settings_chart_grid_dynamic_short")
    ].join(" · ");
}

/**
 * Settings → Chart (moon-mobile's «График»): the mark price line, liquidations, the detect
 * cards beside the chart, the session «Сес:» counts from, Join and Split, the grid, its
 * brightness, the background and the tape's window. Kept on this device and in Telegram's
 * cloud, applied to the open chart at once.
 */
function settingsChart(host) {
    var card = el("div", "card settings-card");
    card.setAttribute("data-settings-chart", "");
    function change(patch) {
        setChartLayers(patch);
        paintSideButtons();
        hapticSelection();
        settingsRender();
    }
    function toggle(attr, on, labelKey, noteKey, patch) {
        var row = el("div", "row spread settings-row");
        var text = el("div", "grow");
        text.appendChild(el("div", "settings-label", tr(labelKey)));
        if (noteKey) text.appendChild(el("div", "settings-caption", tr(noteKey)));
        row.appendChild(text);
        row.appendChild(settingsSwitch(on, tr(labelKey), attr, function () { change(patch); }));
        card.appendChild(row);
    }
    function choices(attr, titleKey, items, current, field, short) {
        card.appendChild(el("div", "settings-label settings-sub", tr(titleKey)));
        var group = el("div", "settings-choices" + (short ? " short" : ""));
        group.setAttribute("role", "group");
        group.setAttribute("aria-label", tr(titleKey));
        items.forEach(function (item) {
            var on = item.value === current;
            var b = button("settings-choice" + (on ? " on" : ""), "", function () {
                var patch = {};
                patch[field] = item.value;
                change(patch);
            });
            b.setAttribute("aria-pressed", on ? "true" : "false");
            b.setAttribute("data-settings", attr + ":" + item.value);
            b.appendChild(el("span", "settings-label", tr(item.key)));
            if (item.note) b.appendChild(el("span", "settings-caption", tr(item.note)));
            group.appendChild(b);
        });
        card.appendChild(group);
    }
    toggle("chart-mark", chartLayers.mark, "mini_settings_chart_mark_title", "mini_settings_chart_mark_note", { mark: !chartLayers.mark });
    toggle("chart-liq", chartLayers.liq, "mini_settings_chart_liq_title", "mini_settings_chart_liq_note", { liq: !chartLayers.liq });
    choices("chart-detects", "mini_settings_chart_detects", [
        { value: false, key: "mini_settings_chart_detects_full" },
        { value: true, key: "mini_settings_chart_detects_compact" }
    ], chartLayers.compact, "compact");
    choices("chart-session", "mini_settings_chart_session", [
        { value: "day", key: "mini_settings_chart_session_day" },
        { value: "month", key: "mini_settings_chart_session_month" },
        { value: "never", key: "mini_settings_chart_session_never" }
    ], chartLayers.session, "session");
    toggle("chart-join-split", chartLayers.joinSplit, "mini_settings_chart_join_split", "", { joinSplit: !chartLayers.joinSplit });
    choices("chart-grid", "mini_settings_chart_grid", [
        { value: false, key: "mini_settings_chart_grid_dynamic" },
        { value: true, key: "mini_settings_chart_grid_static" }
    ], chartLayers.gridStatic, "gridStatic");
    choices("chart-grid-level", "mini_settings_chart_grid_level", [
        { value: 0, key: "mini_settings_chart_grid_dim" },
        { value: 1, key: "mini_settings_chart_grid_normal" },
        { value: 2, key: "mini_settings_chart_grid_bright" },
        { value: 3, key: "mini_settings_chart_grid_contrast" }
    ], chartLayers.gridLevel, "gridLevel", true);
    choices("chart-background", "mini_settings_chart_background", [
        { value: "theme", key: "mini_settings_chart_bg_theme" },
        { value: "dark_gray", key: "mini_settings_chart_bg_dark" },
        { value: "light_gray", key: "mini_settings_chart_bg_light" }
    ], chartLayers.background, "background");
    choices("chart-span", "mini_settings_chart_span", SPAN_CHOICES.map(function (ms) {
        return { value: ms, key: "mini_settings_chart_span_" + ms / 60000 };
    }), chartLayers.span, "span", true);
    host.appendChild(card);
}

/** Say whether AddToChart detects are shown; the choice is this device's, not the bot's. */
function settingsDetectsSummary() {
    return tr(detectsAddToChart ? "mini_settings_detects_shown" : "mini_settings_detects_hidden");
}

/** The Detects page: one switch for AddToChart detects, applied from the next read. */
function settingsDetects(host) {
    var card = el("div", "card settings-card");
    card.setAttribute("data-settings-detects", "");
    var row = el("div", "row spread settings-row");
    var text = el("div", "grow");
    text.appendChild(el("div", "settings-label", tr("mini_settings_detects_atc")));
    text.appendChild(el("div", "settings-caption", tr("mini_settings_detects_atc_note")));
    row.appendChild(text);
    row.appendChild(settingsSwitch(detectsAddToChart, tr("mini_settings_detects_atc"), "detects-atc", function () {
        setDetectsAddToChart(!detectsAddToChart);
        hapticSelection();
        settingsRender();
    }));
    card.appendChild(row);
    host.appendChild(card);
}

/** Summarize enabled notification kinds from the retained draft. */
function settingsNotifySummary() {
    var active = [];
    if (settingsForm.tradesOn) active.push(tr("mini_settings_summary_trades"));
    if (settingsForm.downOn) active.push(tr("mini_settings_summary_cores"));
    return active.length ? active.join(" · ") : tr("mini_settings_summary_off");
}

/** Open a registry category or return to the list without discarding unsaved edits. */
export function settingsNavigate(id) {
    settingsCategoryId = id;
    hapticSelection();
    settingsRender();
    restoreScroll(0);
    var focus = sections.settings.querySelector(id ? "[data-settings-back]" : "[data-settings-category]");
    if (focus) focus.focus({ preventScroll: true });
}

/** Append the existing notification form under its category title. */
function settingsNotifications(host) {
    host.appendChild(settingsNote());
    host.appendChild(settingsTradesCard());
    host.appendChild(settingsDownCard());
    host.appendChild(settingsSaveBlock());
}

/** Return whether the current form differs from its last adopted settings baseline. */
function settingsIsDirty() {
    if (!settingsForm || !settingsBaseSnap) return false;
    return settingsSnap(settingsForm) !== settingsBaseSnap;
}

/** Return a numerically sorted copy of `ids`, leaving the draft array untouched. */
function settingsSortedIds(ids) {
    var copy = ids.slice();
    copy.sort(function (a, b) { return a < b ? -1 : a > b ? 1 : 0; });
    return copy;
}

/** An empty field removes the threshold. A zero still requires a known amount. */
function settingsAmountOk(text) {
    return text.trim() === "" || inputNumber(text) != null;
}

/** Expand the shortest round-tripping number without rounding to a fixed number of places.
 * JS uses exponents below 1e-6 and from 1e21, both outside inputNumber's decimal grammar. */
function settingsDecimal(amount) {
    if (typeof amount !== "number") return "";
    var parts = String(amount).split("e");
    if (parts.length === 1) return parts[0];
    var digits = parts[0].replace(".", "");
    var exponent = Number(parts[1]);
    if (exponent < 0) return "0." + "0".repeat(-exponent - 1) + digits;
    return digits.padEnd(exponent + 1, "0");
}

/** Compare decimal spellings numerically, preserving invalid edits and empty fields. */
function settingsAmountCanon(text) {
    var amount = inputNumber(text);
    return amount == null ? text.trim() : settingsDecimal(amount);
}

/** Return whether `text` is an integer delay from 1 through 1440 minutes. */
function settingsMinutesOk(text) {
    var raw = String(text == null ? "" : text).trim();
    if (!/^\d+$/.test(raw)) return false;
    var n = Number(raw);
    return n >= 1 && n <= 1440;
}

/** Normalize valid delay `text` for draft comparison, retaining invalid text trimmed. */
function settingsMinutesCanon(text) {
    if (!settingsMinutesOk(text)) return String(text == null ? "" : text).trim();
    return String(Number(String(text).trim()));
}

/** Serialize `form`'s normalized rules for comparison, including thresholds retained while muted. */
function settingsSnap(form) {
    var ids = form.scopeKind === "only" ? settingsSortedIds(form.scopeIds) : [];
    return JSON.stringify({
        t: form.tradesOn === true,
        k: form.scopeKind === "only" ? "only" : "all",
        ids: ids,
        v: settingsAmountCanon(form.volumeText),
        p: settingsAmountCanon(form.profitText),
        l: settingsAmountCanon(form.lossText),
        d: form.downOn === true,
        m: settingsMinutesCanon(form.minutesText)
    });
}

/** Validate `form`'s optional thresholds, scope, and delay before allowing Save. */
function settingsFormValid(form) {
    if (!form) return false;
    if (!settingsAmountOk(form.volumeText)) return false;
    if (!settingsAmountOk(form.profitText)) return false;
    if (!settingsAmountOk(form.lossText)) return false;
    if (!settingsMinutesOk(form.minutesText)) return false;
    if (form.scopeKind === "only" && !form.scopeIds.length) return false;
    return true;
}

/** Return the wire rules for a valid `form`; empty thresholds become null. */
function settingsPayload(form) {
    var cores = form.scopeKind === "only"
        ? { kind: "only", ids: settingsSortedIds(form.scopeIds) }
        : { kind: "all" };
    return {
        trades: {
            on: form.tradesOn === true,
            cores: cores,
            min_volume_usd: inputNumber(form.volumeText),
            profit_at_least_usd: inputNumber(form.profitText),
            loss_at_least_usd: inputNumber(form.lossText)
        },
        down: {
            on: form.downOn === true,
            after_minutes: Number(String(form.minutesText).trim())
        }
    };
}

// Return a non-negative safe-integer revision, or 0 when it cannot round-trip exactly.
function settingsRevisionOf(data) {
    var value = data && data.revision;
    if (typeof value !== "number" || value !== value || value < 0 || value > 9007199254740991 || Math.floor(value) !== value) return 0;
    return value;
}

/** Adopt the server baseline, keeping an empty explicit scope distinct from All.
 * Only visible IDs can survive the host's save-time intersection. */
function settingsAdopt(data) {
    var settings = data && data.settings;
    var trades = settings && settings.trades;
    var down = settings && settings.down;
    if (!trades || !down) return false;
    var scope = trades.cores || {};
    settingsCores = Array.isArray(data.cores) ? data.cores : [];
    var selected = scope.kind === "only" && Array.isArray(scope.ids) ? new Set(scope.ids) : new Set();
    var minutes = down.after_minutes;
    var form = {
        tradesOn: trades.on === true,
        scopeKind: scope.kind === "only" ? "only" : "all",
        scopeIds: settingsCores.map(function (core) { return core.id; }).filter(function (id) { return selected.has(id); }),
        currencyRules: Array.isArray(trades.by_quote) && trades.by_quote.length > 0,
        volumeText: settingsDecimal(trades.min_volume_usd),
        profitText: settingsDecimal(trades.profit_at_least_usd),
        lossText: settingsDecimal(trades.loss_at_least_usd),
        downOn: down.on === true,
        minutesText: typeof minutes === "number" ? String(minutes) : "5"
    };
    settingsForm = form;
    settingsRevision = settingsRevisionOf(data);
    settingsBaseSnap = settingsSnap(form);
    return true;
}

/** Cancel the saved-status timer and clear completed feedback when the draft changes. */
function settingsTouch() {
    if (settingsSavedTimer) {
        clearTimeout(settingsSavedTimer);
        settingsSavedTimer = null;
    }
    if (settingsPhase === "saved" || settingsPhase === "error") {
        settingsPhase = "idle";
        settingsError = "";
    }
}

/** Hide saved feedback after two seconds unless a later edit changed its phase. */
function settingsArmSaved() {
    if (settingsSavedTimer) clearTimeout(settingsSavedTimer);
    settingsSavedTimer = setTimeout(function () {
        settingsSavedTimer = null;
        if (settingsPhase !== "saved") return;
        settingsPhase = "idle";
        settingsSyncChrome();
    }, 2000);
}

/** Refresh even a hidden Settings pane without moving the active tab's scroll position. */
function settingsRender() {
    syncStale("settings");
    var host = sections.settings;
    if (!host || !settingsForm) return;
    var y = window.pageYOffset || 0;
    clear(host);
    var category = null;
    SETTINGS_CATEGORIES.forEach(function (entry) {
        if (entry.id === settingsCategoryId) category = entry;
    });
    if (category) {
        // Telegram's header back arrow already returns to the list; the text link is only
        // for a client without that button.
        if (!headerBackAvailable()) {
            var back = button("settings-back", tr("mini_back"), function () { settingsNavigate(null); });
            back.setAttribute("data-settings-back", "");
            host.appendChild(back);
        }
        host.appendChild(el("h2", "settings-title", tr(category.titleKey)));
        category.render(host);
    } else {
        settingsCategoryId = null;
        host.appendChild(el("h2", "settings-title", tr("mini_tab_settings")));
        var list = el("div", "card settings-categories");
        SETTINGS_CATEGORIES.forEach(function (entry) {
            var row = button("settings-category", "", function () { settingsNavigate(entry.id); });
            row.setAttribute("data-settings-category", entry.id);
            var text = el("span", "settings-category-text");
            text.appendChild(el("span", "settings-category-title", tr(entry.titleKey)));
            text.appendChild(el("span", "settings-category-summary", entry.summary()));
            row.appendChild(text);
            var arrow = el("span", "chev", "›");
            arrow.setAttribute("aria-hidden", "true");
            row.appendChild(arrow);
            list.appendChild(row);
        });
        host.appendChild(list);
        settingsScale(host);
    }
    var coreList = host.querySelector(".settings-core-list");
    if (coreList) coreList.scrollTop = settingsCoreScroll;
    if (current === "settings") restoreScroll(y);
}

/**
 * Settings → Scale on the root page: Auto, Small, Medium, Large. The device choice takes
 * effect at once on every screen (core/scale.js); it is not part of the bot's settings draft.
 */
function settingsScale(host) {
    var card = el("div", "card settings-card");
    card.setAttribute("data-settings-scale", "");
    card.appendChild(el("div", "settings-label settings-sub", tr("mini_settings_scale")));
    card.appendChild(el("div", "settings-caption", tr("mini_settings_scale_note")));
    var group = el("div", "settings-choices short");
    group.setAttribute("role", "group");
    group.setAttribute("aria-label", tr("mini_settings_scale"));
    var now = uiScale();
    UI_SCALES.forEach(function (scale) {
        var on = scale === now;
        var b = button("settings-choice" + (on ? " on" : ""), "", function () {
            // An explicit choice also wins over a pending device read. Update the pressed
            // state through the scale listener so the keyboard keeps its focus.
            setUiScale(scale);
            hapticSelection();
        });
        b.setAttribute("aria-pressed", on ? "true" : "false");
        b.setAttribute("data-settings", "ui-scale:" + scale);
        b.appendChild(el("span", "settings-label", tr("mini_settings_scale_" + scale)));
        group.appendChild(b);
    });
    card.appendChild(group);
    host.appendChild(card);
}

/** Also reflect a late DeviceStorage answer without replacing a settings draft. */
export function syncScaleChoices(scale) {
    document.querySelectorAll("[data-settings-scale] .settings-choice").forEach(function (b) {
        var on = b.getAttribute("data-settings") === "ui-scale:" + scale;
        b.classList.toggle("on", on);
        b.setAttribute("aria-pressed", on ? "true" : "false");
    });
}

/** Clear old feedback, give selection feedback, and repaint after a draft toggle. */
function settingsToggleDone() {
    settingsTouch();
    hapticSelection();
    settingsRender();
}

/** Repainted switches keep keyboard focus, including the two separate notification cards. */
function settingsSwitch(on, label, attr, onClick) {
    var control = button("settings-switch", "", function () {
        if (settingsSaving) return;
        var card = control.closest("[data-settings-card]");
        var scope = card ? '[data-settings-card="' + card.dataset.settingsCard + '"] ' : "";
        onClick();
        var replacement = sections.settings.querySelector(scope + '[data-settings="' + attr + '"]');
        if (replacement) replacement.focus({ preventScroll: true });
    });
    control.setAttribute("role", "switch");
    control.setAttribute("aria-checked", String(on));
    control.setAttribute("aria-label", label);
    control.setAttribute("data-settings", attr);
    control.disabled = settingsSaving;
    return control;
}

/** Return a labelled text input; edits call `assign` and update validation without rebuilding it. */
function settingsTextInput(attr, value, disabled, invalid, label, mode, assign) {
    var input = document.createElement("input");
    input.type = "text";
    input.setAttribute("inputmode", mode);
    input.setAttribute("autocomplete", "off");
    input.className = "settings-input" + (invalid ? " invalid" : "");
    input.value = value;
    input.disabled = !!disabled;
    input.setAttribute("aria-label", label);
    input.setAttribute("aria-invalid", invalid ? "true" : "false");
    input.setAttribute("data-settings", attr);
    /** Copy this input's value into the draft unless a save is in flight. */
    function apply() {
        if (settingsSaving || !settingsForm) return;
        assign(input.value);
        settingsTouch();
        settingsSyncChrome();
    }
    input.addEventListener("input", apply);
    input.addEventListener("change", apply);
    return input;
}

/** Update `node`'s visual and accessible invalid state, ignoring an absent node. */
function settingsMarkField(node, invalid) {
    if (!node) return;
    if (invalid) node.classList.add("invalid");
    else node.classList.remove("invalid");
    node.setAttribute("aria-invalid", invalid ? "true" : "false");
}

/** Refresh field errors, Save availability, and feedback while retaining input focus. */
function settingsSyncChrome() {
    syncStale("settings");
    var host = sections.settings;
    if (!host || !settingsForm) return;
    var form = settingsForm;
    settingsMarkField(host.querySelector('[data-settings="min-volume"]'), !settingsAmountOk(form.volumeText));
    settingsMarkField(host.querySelector('[data-settings="profit"]'), !settingsAmountOk(form.profitText));
    settingsMarkField(host.querySelector('[data-settings="loss"]'), !settingsAmountOk(form.lossText));
    settingsMarkField(host.querySelector('[data-settings="minutes"]'), !settingsMinutesOk(form.minutesText));
    var hint = host.querySelector("[data-settings-hint]");
    if (hint) hint.textContent = settingsFilterSummary(form);
    var save = host.querySelector("[data-settings-save]");
    if (save) save.disabled = settingsSaving || !settingsFormValid(form) || !settingsIsDirty();
    var status = host.querySelector("[data-settings-status]");
    if (!status) return;
    if (settingsPhase === "saved") {
        status.hidden = false;
        status.className = "settings-status pos";
        status.textContent = tr("mini_settings_saved");
    } else if (settingsPhase === "error") {
        status.hidden = false;
        status.className = "settings-status neg";
        status.textContent = settingsError;
    } else {
        status.hidden = true;
        status.textContent = "";
        status.className = "settings-status";
    }
}

/** Return the localized explanation of where this chat receives notifications. */
function settingsNote() {
    var note = el("p", "settings-note", tr("mini_settings_chat_note"));
    note.setAttribute("data-settings-note", "");
    return note;
}

/** Return a card for `kind` whose localized header toggles draft field `onField`. */
function settingsCard(kind, titleKey, onField) {
    var card = el("div", "card settings-card");
    card.setAttribute("data-settings-card", kind);
    var head = el("div", "row spread settings-head");
    head.appendChild(el("div", "name", tr(titleKey)));
    head.appendChild(settingsSwitch(!!settingsForm[onField], tr(titleKey), "card-on", function () {
        settingsForm[onField] = !settingsForm[onField];
        settingsToggleDone();
    }));
    card.appendChild(head);
    return card;
}

/** Return an options container with the inactive visual state when `on` is false. */
function settingsOptions(on) {
    return el("div", "settings-options" + (on ? "" : " is-off"));
}

/** Return a compact core row whose name truncates while its check remains visible. */
function settingsCoreRow(core, disabled) {
    var id = core.id;
    var selected = settingsForm.scopeKind === "only" && settingsForm.scopeIds.indexOf(id) >= 0;
    var chip = button("settings-core-row" + (selected ? " on" : ""), "", function () {
        if (chip.disabled || settingsSaving) return;
        var list = chip.parentNode;
        settingsCoreScroll = list.scrollTop;
        settingsToggleCore(id);
        var replacement = sections.settings.querySelector('[data-settings-core="' + id + '"]');
        if (replacement) replacement.focus({ preventScroll: true });
    });
    var check = el("span", "settings-core-check", selected ? "✓" : "");
    check.setAttribute("aria-hidden", "true");
    chip.appendChild(check);
    chip.appendChild(el("span", "settings-core-name", core.name || ""));
    chip.title = (core.name || "") + " · " + (core.exchange || "");
    chip.setAttribute("aria-label", chip.title);
    chip.setAttribute("data-settings-core", String(id));
    chip.setAttribute("aria-pressed", selected ? "true" : "false");
    chip.disabled = !!disabled;
    return chip;
}

/** Populate a bounded core list, filtering names and exchanges without changing selection. */
function settingsCoreRows(list, disabled) {
    clear(list);
    var query = settingsCoreSearch.trim().toLocaleLowerCase();
    settingsCores.forEach(function (core) {
        if (((core.name || "") + " " + (core.exchange || "")).toLocaleLowerCase().indexOf(query) >= 0) {
            list.appendChild(settingsCoreRow(core, disabled));
        }
    });
    if (!list.firstChild) list.appendChild(el("p", "settings-caption", tr("mini_settings_no_cores")));
    list.scrollTop = settingsCoreScroll;
}

/** Return search, the retained selection count, and a dense scrollable multi-select list. */
function settingsCorePicker(disabled) {
    var picker = el("div", "settings-core-picker");
    var search = el("input", "settings-input settings-core-search");
    search.type = "search";
    search.placeholder = tr("mini_settings_search_cores");
    search.setAttribute("aria-label", search.placeholder);
    search.setAttribute("data-settings-search", "");
    search.value = settingsCoreSearch;
    search.disabled = disabled;
    picker.appendChild(search);
    picker.appendChild(el("p", "settings-caption", trf("mini_settings_selected", {
        n: settingsForm.scopeIds.length, m: settingsCores.length
    })));
    var list = el("div", "settings-core-list");
    search.addEventListener("input", function () {
        settingsCoreSearch = search.value;
        settingsCoreScroll = 0;
        settingsCoreRows(list, disabled);
    });
    settingsCoreRows(list, disabled);
    picker.appendChild(list);
    return picker;
}

/** Toggle `id` in the explicit scope; removing its last id restores the All scope. */
function settingsToggleCore(id) {
    if (settingsSaving || !settingsForm) return;
    var form = settingsForm;
    var ids = form.scopeIds.slice();
    if (form.scopeKind !== "only") {
        form.scopeKind = "only";
        form.scopeIds = [id];
    } else {
        var at = ids.indexOf(id);
        if (at >= 0) ids.splice(at, 1);
        else ids.push(id);
        form.scopeKind = ids.length ? "only" : "all";
        form.scopeIds = ids;
    }
    settingsToggleDone();
}

/** Describe the dollar filters and flag currencies with their own independent rules. */
function settingsFilterSummary(form) {
    if (form.scopeKind === "only" && !form.scopeIds.length) return tr("mini_settings_err_cores");
    if (!form.tradesOn) return tr("mini_settings_summary_off");
    if (![form.volumeText, form.profitText, form.lossText].every(settingsAmountOk)) return tr("mini_settings_err_invalid");
    var volume = settingsAmountCanon(form.volumeText);
    var profit = settingsAmountCanon(form.profitText);
    var loss = settingsAmountCanon(form.lossText);
    var trades;
    if (profit && loss) {
        trades = trf("mini_settings_filter_both", { profit: profit, loss: loss });
    } else if (profit) {
        trades = trf("mini_settings_filter_profit", { profit: profit });
    } else if (loss) {
        trades = trf("mini_settings_filter_loss", { loss: loss });
    }
    if (volume) {
        trades = trades
            ? trf("mini_settings_filter_combined", { trades: trades, volume: volume })
            : trf("mini_settings_filter_volume", { volume: volume });
    }
    if (form.currencyRules) {
        var note = tr("mini_settings_currency_rules");
        return trades ? trf("mini_settings_preview", { trades: trades }) + " · " + note : note;
    }
    return trf("mini_settings_preview", { trades: trades || tr("mini_settings_filter_all") });
}

/** Bind one optional dollar amount directly to the draft, with no separate enabled state. */
function settingsThresholdRow(labelKey, inputAttr, textField, locked) {
    var text = settingsForm[textField];
    var row = el("label", "settings-field");
    row.appendChild(el("span", "settings-label", tr(labelKey)));
    var input = settingsTextInput(inputAttr, text, locked, !settingsAmountOk(text),
        tr(labelKey) + " $", "decimal", function (value) { settingsForm[textField] = value; });
    input.placeholder = tr("mini_settings_any");
    row.appendChild(input);
    row.appendChild(el("span", "settings-unit", "$"));
    return row;
}

/** Return the trade card with its core picker, optional thresholds and live description. */
function settingsTradesCard() {
    var card = settingsCard("trades", "mini_settings_trades", "tradesOn");
    var options = settingsOptions(settingsForm.tradesOn);
    var locked = !settingsForm.tradesOn || settingsSaving;
    var chips = el("div", "settings-chips");
    var allOn = settingsForm.scopeKind !== "only";
    var all = button("chip" + (allOn ? " on" : ""), tr("mini_settings_all_cores"), function () {
        if (all.disabled || settingsSaving) return;
        settingsForm.scopeKind = allOn ? "only" : "all";
        settingsForm.scopeIds = [];
        settingsToggleDone();
    });
    all.setAttribute("data-settings", "scope-all");
    all.setAttribute("aria-pressed", allOn ? "true" : "false");
    all.disabled = locked;
    chips.appendChild(all);
    options.appendChild(chips);
    if (!allOn) options.appendChild(settingsCorePicker(locked));
    options.appendChild(el("div", "settings-caption", tr("mini_settings_conditions")));
    options.appendChild(settingsThresholdRow("mini_settings_volume_from", "min-volume", "volumeText", locked));
    options.appendChild(settingsThresholdRow("mini_settings_profit_from", "profit", "profitText", locked));
    options.appendChild(settingsThresholdRow("mini_settings_loss_from", "loss", "lossText", locked));
    var hint = el("p", "settings-hint", settingsFilterSummary(settingsForm));
    hint.setAttribute("data-settings-hint", "");
    hint.setAttribute("role", "status");
    options.appendChild(hint);
    card.appendChild(options);
    return card;
}

/** Return the outage card with its retained delay and save-time validation state. */
function settingsDownCard() {
    var card = settingsCard("down", "mini_settings_down", "downOn");
    var options = settingsOptions(settingsForm.downOn);
    var locked = !settingsForm.downOn || settingsSaving;
    var row = el("label", "settings-field");
    row.appendChild(el("span", "settings-label", tr("mini_settings_silence")));
    row.appendChild(settingsTextInput(
        "minutes",
        settingsForm.minutesText,
        locked,
        !settingsMinutesOk(settingsForm.minutesText),
        tr("mini_settings_silence") + " " + tr("mini_settings_minutes"),
        "numeric",
        function (value) { settingsForm.minutesText = value; }
    ));
    row.appendChild(el("span", "settings-unit", tr("mini_settings_minutes")));
    options.appendChild(row);
    card.appendChild(options);
    return card;
}

/** Return the decorative SVG used while a settings save is in flight. */
function settingsSpinner() {
    var icon = svgEl("svg");
    icon.setAttribute("viewBox", "0 0 24 24");
    icon.setAttribute("class", "settings-spin");
    icon.setAttribute("aria-hidden", "true");
    var ring = svgEl("circle");
    ring.setAttribute("cx", "12");
    ring.setAttribute("cy", "12");
    ring.setAttribute("r", "8");
    ring.setAttribute("fill", "none");
    ring.setAttribute("stroke", "currentColor");
    ring.setAttribute("stroke-width", "2");
    ring.setAttribute("stroke-dasharray", "14 36");
    icon.appendChild(ring);
    return icon;
}

/** Return Save and its status line, reflecting draft validity, dirtiness, and save progress. */
function settingsSaveBlock() {
    var wrap = el("div", "settings-save-wrap");
    var btn = button("action-btn settings-save", tr("mini_settings_save"), settingsSave);
    btn.setAttribute("data-settings-save", "");
    btn.disabled = settingsSaving || !settingsFormValid(settingsForm) || !settingsIsDirty();
    if (settingsSaving) {
        btn.appendChild(settingsSpinner());
        btn.setAttribute("aria-busy", "true");
    }
    wrap.appendChild(btn);
    var status = el("p", "settings-status");
    status.setAttribute("data-settings-status", "");
    status.setAttribute("role", "status");
    if (settingsPhase === "saved") {
        status.className = "settings-status pos";
        status.textContent = tr("mini_settings_saved");
    } else if (settingsPhase === "error") {
        status.className = "settings-status neg";
        status.textContent = settingsError;
    } else {
        status.hidden = true;
    }
    wrap.appendChild(status);
    return wrap;
}

/** Submit a valid changed draft with its revision, retaining the request across tab switches. */
function settingsSave() {
    if (settingsSaving || !settingsForm) return;
    if (!settingsFormValid(settingsForm) || !settingsIsDirty()) return;
    settingsSaving = true;
    settingsPhase = "saving";
    settingsError = "";
    hapticImpact("light");
    settingsRender();
    api("/api/notify/save", { settings: settingsPayload(settingsForm), revision: settingsRevision }, true).then(settingsSaved);
}

/** Retain a refused draft unless another window saved a newer revision.
 * A hidden pane shows this result on return, even if a read is held or byte-identical. */
function settingsSaved(res) {
    settingsSaving = false;
    if (res.cancelled) {
        settingsPhase = "idle";
    } else if (res.ok && res.data && res.data.fault === "stale" && settingsAdopt(res.data)) {
        storeRead("settings", res.data, res.raw || null);
        settingsPhase = "error";
        settingsError = String(res.data.error);
        haptic("error");
    } else if (!res.ok || !res.data || res.data.error != null || !settingsAdopt(res.data)) {
        settingsPhase = "error";
        settingsError = res.ok && res.data && res.data.error != null
            ? String(res.data.error)
            : (!res.ok && res.error) || tr("mini_settings_err_save");
        haptic("error");
    } else {
        storeRead("settings", res.data, res.raw || null);
        settingsPhase = "saved";
        settingsError = "";
        haptic("success");
        markUpdated("settings");
        syncStale("settings", null);
    }
    settingsRender();
    if (current === "settings") settingsShown();
}

/** Start the success timeout only once the user can see the completed save. */
function settingsShown() {
    if (settingsPhase === "saved" && !settingsSavedTimer) settingsArmSaved();
}

/** Adopt loaded settings only for a clean idle form, then render the retained draft. */
function paintSettings() {
    var host = sections.settings;
    if (!host) return;
    var y = window.pageYOffset || 0;
    // A dirty draft or a save in flight keeps what the user typed.
    if (!settingsSaving && !settingsIsDirty()) {
        if (!settingsAdopt(payloads.settings)) {
            settingsForm = null;
            settingsBaseSnap = "";
            clear(host);
            host.appendChild(emptyState(tr("mini_error_read")));
            // The scale is this device's and needs nothing from the bot.
            settingsScale(host);
            restoreScroll(y);
            return;
        }
    }
    settingsRender();
}

/** Back or a device-scale callback must not restore a form removed by an access failure. */
function dropSettings() {
    settingsForm = null;
    settingsBaseSnap = "";
    settingsCategoryId = null;
}

// The Settings tab: never polled, and no read replaces a draft or a save in flight.
export const SETTINGS_TAB = { paint: paintSettings, path: "/api/notify", manual: true, holdReads: settingsBusy, shown: settingsShown, denied: dropSettings };

/** True while Settings shows a category: Back returns to the category list. */
export function settingsCategoryOpen() {
    return current === "settings" && settingsCategoryId != null;
}

/** Back from a Settings category to the category list. */
export function leaveSettingsCategory() {
    settingsNavigate(null);
}

/** Load the cloud copies of the chart preferences, then repaint the page that shows them. */
export function loadChartPrefs() {
    loadChartPrefsFromCloud(function () {
        if (current === "chart") paintChart();
        if (current === "settings" && settingsCategoryId === "chart") settingsRender();
    });
}

/** Adopt the cloud copy of the AddToChart choice when it differs from the local one. */
export function loadDetectsPrefFromCloud() {
    var store = cloudStorage();
    if (!store) return;
    try {
        store.getItem(DETECTS_PREF_KEY, function (err, value) {
            // A switch the user already flipped in this popup keeps the user's choice.
            if (err || prefTouched[DETECTS_PREF_KEY] || (value !== "1" && value !== "0")) return;
            var on = value === "1";
            if (on === detectsAddToChart) return;
            setDetectsAddToChart(on, true);
            if (current === "detects") reloadPane("detects", false);
            else if (current === "settings" && !settingsBusy()) settingsRender();
        });
    } catch (err) {
        /* a client that refuses the call keeps the local copy */
    }
}
