// The Settings tab: the page's scale, notification, detect and chart settings, and the cloud
// copies of the preferences.
//
// Owns: the settings draft, its save state and the open category.
// Exports: SETTINGS_TAB, settingsCategoryOpen, leaveSettingsCategory, loadChartPrefs,
//   loadDetectsPrefFromCloud, syncScaleChoices, settingsNavigate.
// Must not: let a read replace a draft: SETTINGS_TAB.holdReads keeps it.

import { api, commandUnresolved } from "../core/api.js";
import { clear, el, svgEl } from "../core/dom.js";
import { inputNumber } from "../core/format.js";
import { haptic, hapticImpact, hapticSelection } from "../core/haptics.js";
import { tr, trf } from "../core/i18n.js";
import { current } from "../core/nav.js";
import { UI_SCALES, setUiScale, uiScale } from "../core/scale.js";
import { cloudStorage, prefTouched } from "../core/storage.js";
import { forgetRead, payloads, storeRead } from "../core/store.js";
import { headerBackAvailable } from "../core/telegram.js";
import { SPAN_CHOICES, chartLayers, loadChartPrefsFromCloud, setChartLayers } from "../trade/prefs.js";
import { button } from "../ui/button.js";
import { markUpdated, readState } from "../ui/updated.js";
import { paintSideButtons } from "./chart/stage.js";
import { paintChart } from "./chart/tab.js";
import { DETECTS_PREF_KEY, detectsAddToChart, setDetectsAddToChart } from "./detects.js";
import { disable, searchBox, splitColumns } from "./settings-controls.js";
import { refreshCurrent, reloadPane, restoreScroll, sections, selectTab, settingsOrigin, syncStale } from "./shell.js";

// True while the Settings draft differs from the last loaded or saved settings,
// or a save is still in flight. A reload must not replace that draft.
function settingsBusy() {
    return settingsSaving || !!unconfirmed || settingsIsDirty();
}

// Settings draft. Cores and zone are display data and stay out of the snapshot.
let settingsForm = null;

let savedForm = null;
let unconfirmed = null;
let unavailable = "";
let reverted = {};
let readError = null;
let split = false;
let divider;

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
    return tr(chartLayers.compact ? "mini_settings_chart_detects_compact_short" : "mini_settings_chart_detects_full_short");
}

/** Reflect late cloud reads without replacing the focused choice or either scroll container. */
function syncChartSettings() {
    var host = sections.settings;
    var summary = host.querySelector('[data-settings-category="chart"] .settings-category-summary');
    if (summary) summary.textContent = settingsChartSummary();
    for (var control of host.querySelectorAll("[data-chart-layer]")) {
        var value = chartLayers[control.dataset.chartLayer];
        if (control.getAttribute("role") === "switch") control.setAttribute("aria-checked", String(value));
        else {
            var on = control.value === String(value);
            control.classList.toggle("on", on);
            control.setAttribute("aria-pressed", String(on));
        }
    }
    var note = host.querySelector(".settings-compact-note");
    if (note) note.textContent = tr(chartLayers.compact ? "mini_settings_chart_compact_note" : "mini_settings_chart_detects_note");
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
        syncChartSettings();
    }
    /** Read the live layer when pressed, including any cloud update since rendering. */
    function toggle(attr, field, labelKey, noteKey) {
        var row = el("div", "row spread settings-row");
        var text = el("div", "grow");
        text.appendChild(el("div", "settings-label", tr(labelKey)));
        if (noteKey) text.appendChild(el("div", "settings-caption", tr(noteKey)));
        row.appendChild(text);
        var control = settingsSwitch(chartLayers[field], tr(labelKey), attr, () => change({ [field]: !chartLayers[field] }));
        control.dataset.chartLayer = field;
        row.appendChild(control);
        card.appendChild(row);
    }
    /** Keep a typed value for the write and a string value for matching subsequent reads. */
    function choices(attr, titleKey, items, field, short) {
        var block = card.appendChild(el("div", "settings-block"));
        block.appendChild(el("div", "settings-label settings-sub", tr(titleKey)));
        var group = el("div", "settings-choices" + (short ? " short" : ""));
        group.setAttribute("role", "group");
        group.setAttribute("aria-label", tr(titleKey));
        items.forEach(function (item) {
            var b = button("settings-choice", "", () => change({ [field]: item.value }));
            b.dataset.chartLayer = field;
            b.value = item.value;
            b.setAttribute("data-settings", attr + ":" + item.value);
            b.appendChild(el("span", "settings-label", tr(item.key)));
            if (item.note) b.appendChild(el("span", "settings-caption", tr(item.note)));
            group.appendChild(b);
        });
        block.appendChild(group);
        if (field === "compact") block.appendChild(el("div", "settings-caption settings-compact-note"));
    }
    toggle("chart-mark", "mark", "mini_settings_chart_mark_title", "mini_settings_chart_mark_note");
    toggle("chart-liq", "liq", "mini_settings_chart_liq_title", "mini_settings_chart_liq_note");
    choices("chart-detects", "mini_settings_chart_detects", [
        { value: false, key: "mini_settings_chart_detects_full" },
        { value: true, key: "mini_settings_chart_detects_compact" }
    ], "compact");
    choices("chart-session", "mini_settings_chart_session", [
        { value: "day", key: "mini_settings_chart_session_day" },
        { value: "month", key: "mini_settings_chart_session_month" },
        { value: "never", key: "mini_settings_chart_session_never" }
    ], "session");
    toggle("chart-join-split", "joinSplit", "mini_settings_chart_join_split", "");
    choices("chart-grid", "mini_settings_chart_grid", [
        { value: false, key: "mini_settings_chart_grid_dynamic" },
        { value: true, key: "mini_settings_chart_grid_static" }
    ], "gridStatic");
    choices("chart-grid-level", "mini_settings_chart_grid_level", [
        { value: 0, key: "mini_settings_chart_grid_dim" },
        { value: 1, key: "mini_settings_chart_grid_normal" },
        { value: 2, key: "mini_settings_chart_grid_bright" },
        { value: 3, key: "mini_settings_chart_grid_contrast" }
    ], "gridLevel", true);
    choices("chart-background", "mini_settings_chart_background", [
        { value: "theme", key: "mini_settings_chart_bg_theme" },
        { value: "dark_gray", key: "mini_settings_chart_bg_dark" },
        { value: "light_gray", key: "mini_settings_chart_bg_light" }
    ], "background");
    choices("chart-span", "mini_settings_chart_span", SPAN_CHOICES.map(function (ms) {
        return { value: ms, key: "mini_settings_chart_span_" + ms / 60000 };
    }), "span", true);
    host.appendChild(card);
    syncChartSettings();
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
    if (!settingsForm) return tr("mini_settings_summary_off");
    if (settingsForm.tradesOn) active.push(tr("mini_settings_summary_trades"));
    if (settingsForm.downOn) active.push(tr("mini_settings_summary_cores"));
    return active.length ? active.join(" · ") : tr("mini_settings_summary_off");
}

/** Open a registry category or return to the list without discarding unsaved edits. */
export function settingsNavigate(id, entering = false) {
    if (entering && settingsForm && (settingsSaving || settingsPhase !== "idle")) id = "notifications";
    settingsCategoryId = id;
    hapticSelection();
    settingsRender();
    restoreScroll(0);
    var focus = sections.settings.querySelector(id ? ".settings-detail h2" : ".settings-category");
    if (focus) focus.focus({ preventScroll: true });
}

/** Keep Save outside the independently scrolling notification form. */
function settingsNotifications(host) {
    host.append(settingsNote(), settingsTradesCard(), settingsDownCard());
}

/** Compare against the last accepted snapshot, even after temporarily muting a card. */
function settingsIsDirty() {
    return savedForm && settingsSnap(settingsForm) !== settingsSnap(savedForm);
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

/** Reject incomplete reads before the shell gives them a clock or caches them. */
function validNotify(data) {
    return !!data?.settings?.trades && !!data.settings.down && Array.isArray(data.cores);
}

/** Convert the wire snapshot without changing the editable draft during verification. */
function fromNotify(data) {
    var { trades, down } = data.settings;
    var scope = trades.cores || {};
    return {
        tradesOn: trades.on === true,
        scopeKind: scope.kind === "only" ? "only" : "all",
        scopeIds: scope.kind === "only" && Array.isArray(scope.ids) ? scope.ids.slice() : [],
        currencyRules: !!trades.by_quote?.length,
        volumeText: settingsDecimal(trades.min_volume_usd),
        profitText: settingsDecimal(trades.profit_at_least_usd),
        lossText: settingsDecimal(trades.loss_at_least_usd),
        downOn: down.on === true,
        minutesText: String(down.after_minutes ?? 5)
    };
}

/** Compare against the draft's original list, even after accepting a different baseline. */
function reconcileCores(cores, previous = settingsCores) {
    var ids = new Set(cores.map(core => core.id));
    var selected = settingsForm.scopeIds;
    var gone = previous.filter(core => selected.includes(core.id) && !ids.has(core.id));
    settingsCores = cores;
    settingsForm.scopeIds = selected.filter(id => ids.has(id));
    unavailable = gone.length ? trf("mini_settings_gone", { names: gone.map(c => c.name).join(", ") })
        : selected.length && !settingsForm.scopeIds.length ? tr("mini_settings_missing") : "";
    return gone.map(c => c.name).join(", ");
}

/** Adopt only an authoritative read. A missing selection remains explicit, even at zero. */
function settingsAdopt(data) {
    readError = null;
    unconfirmed = null;
    reverted = {};
    settingsForm = fromNotify(data);
    reconcileCores(data.cores, []);
    settingsRevision = settingsRevisionOf(data);
    savedForm = { ...settingsForm };
}

/** Cancel the saved-status timer and clear completed feedback when the draft changes. */
function settingsTouch() {
    if (unconfirmed) return;
    if (settingsSavedTimer) {
        clearTimeout(settingsSavedTimer);
        settingsSavedTimer = null;
    }
    if (settingsPhase !== "idle") {
        unconfirmed = null;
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
        settingsError = "";
        settingsSyncChrome();
    }, 2000);
}

/** One menu in both layouts. Only the remote category depends on the read. */
function settingsMenu() {
    var menu = el("div", "settings-menu");
    if (!headerBackAvailable()) {
        var origin = settingsOrigin();
        menu.appendChild(button("settings-back", "‹ " + origin.label, () => selectTab(origin.tab)));
    }
    menu.appendChild(el("h2", "settings-title", tr("mini_tab_settings")));
    var list = menu.appendChild(el("div", "card settings-categories"));
    for (let entry of SETTINGS_CATEGORIES) {
        var remote = entry.id === "notifications";
        var failed = remote && readError;
        var row = failed ? el("div", "settings-category-error")
            : button("settings-category", "", () => settingsNavigate(entry.id));
        var text = row.appendChild(el("span", "settings-category-text"));
        text.appendChild(el("span", "settings-category-title", tr(entry.titleKey)));
        var reason = failed && readError.kind === "noreply"
            ? trf("mini_settings_failed", { reason: readError.error }) : readError?.error;
        text.appendChild(el("span", "settings-category-summary", failed ? reason : entry.summary()));
        if (failed) {
            if (readError.retry) row.appendChild(button("retry", tr("mini_retry"), refreshCurrent));
        }
        else {
            row.dataset.settingsCategory = entry.id;
            row.appendChild(el("span", "chev", "›")).setAttribute("aria-hidden", "true");
            if (split && entry.id === settingsCategoryId) row.setAttribute("aria-current", "page");
            if (remote && !settingsForm) disable(row, tr("mini_loading"));
        }
        list.appendChild(row);
    }
    settingsScale(menu);
    if (!settingsForm && !readError) {
        list.inert = true;
        menu.querySelector("[data-settings-scale]").inert = true;
    }
    return menu;
}

/** Reflow amounts after divider, font or viewport changes. Ignore our own height writes. */
const formSizes = new ResizeObserver(entries => {
    for (var { target, contentRect } of entries) {
        if (!target.isConnected || !target.offsetWidth) continue;
        if (target.matches(".settings-save-wrap")) {
            document.documentElement.style.setProperty("--settings-footer-h", target.offsetHeight + "px");
        } else if (target.dataset.measuredWidth !== String(contentRect.width)) {
            target.dataset.measuredWidth = contentRect.width;
            fitAmount(target);
        }
    }
});

/** Preserve both scroll positions across switches, validation and the save lifecycle. */
function settingsRender() {
    syncStale("settings");
    var host = sections.settings;
    if (!host) return;
    if (!divider) divider = splitColumns(host, "mt_notify_width", tr("mini_tab_settings"), 180, 260, 220, 300, 0, function (wide) {
        split = wide;
        settingsRender();
    });
    var menuY = host.querySelector(".settings-menu")?.scrollTop || 0;
    var prev = host.querySelector(".settings-content");
    var list = host.querySelector(".settings-core-list");
    if (list && settingsForm) settingsCoreScroll = list.scrollTop;
    var y = prev?.dataset.id === settingsCategoryId ? prev.scrollTop : 0;
    if (split && !settingsCategoryId) settingsCategoryId = readError ? "chart" : "notifications";
    var category = SETTINGS_CATEGORIES.find(entry => entry.id === settingsCategoryId);
    formSizes.disconnect();
    clear(host);
    host.classList.toggle("settings-loading", !settingsForm && !readError);
    if (!category || split) {
        var menu = host.appendChild(settingsMenu());
        menu.scrollTop = menuY;
    }
    if (split) host.appendChild(divider);
    if (category) {
        var detail = host.appendChild(el("div", "settings-detail"));
        var content = detail.appendChild(el("div", "settings-content"));
        content.dataset.id = category.id;
        if (!headerBackAvailable() && !split) {
            var back = button("settings-back", "‹ " + tr("mini_back"), leaveSettingsCategory);
            back.dataset.settingsBack = "";
            content.appendChild(back);
        }
        var heading = content.appendChild(el("h2", "settings-title", tr(category.titleKey)));
        heading.tabIndex = -1;
        if (category.id !== "notifications" || settingsForm) category.render(content);
        if (category.id === "notifications" && settingsForm) {
            formSizes.observe(detail.appendChild(settingsSaveBlock()), { box: "border-box" });
            for (var amount of detail.querySelectorAll("textarea.settings-input")) formSizes.observe(amount);
            settingsSyncChrome();
            settingsShown();
        }
        content.scrollTop = y;
    }
    var coreList = host.querySelector(".settings-core-list");
    if (coreList) coreList.scrollTop = settingsCoreScroll;
}

/**
 * Settings → Scale on the root page: Auto, Small, Medium, Large. The device choice takes
 * effect at once on every screen (core/scale.js); it is not part of the bot's settings draft.
 */
function settingsScale(host) {
    var card = el("div", "card settings-card settings-block");
    card.setAttribute("data-settings-scale", "");
    card.appendChild(el("div", "settings-label settings-sub", tr("mini_settings_scale")));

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
    card.append(group, el("div", "settings-caption", tr("mini_settings_scale_note")));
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
        if (control.disabled) return;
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
    if (attr === "card-on") disable(control, lockedReason());
    return control;
}

/** Return a labelled text input; edits call `assign` and update validation without rebuilding it. */
function settingsTextInput(attr, value, disabled, invalid, label, mode, assign) {
    var input = document.createElement(mode === "numeric" ? "input" : "textarea");
    if (mode === "decimal") input.rows = 1;
    input.setAttribute("inputmode", mode);
    input.setAttribute("autocomplete", "off");
    input.className = "settings-input" + (invalid ? " invalid" : "");
    input.value = value;
    disable(input, disabled ? lockedReason() || tr("mini_settings_summary_off") : "");
    input.setAttribute("aria-label", label);
    input.setAttribute("aria-invalid", invalid ? "true" : "false");
    input.setAttribute("data-settings", attr);
    /** Copy this input's value into the draft unless a save is in flight. */
    function apply() {
        if (settingsSaving || !settingsForm || !input.isConnected) return;
        assign(input.value);
        delete reverted[attr];
        settingsTouch();
        settingsSyncChrome();
    }
    input.addEventListener("input", apply);
    return input;
}

/** Measure the wrapped text at its current width, allowing the field to shrink again. */
function fitAmount(node) {
    node.style.height = "auto";
    node.style.height = node.scrollHeight + 2 + "px";
}

/** Update `node`'s visual and accessible invalid state, ignoring an absent node. */
function settingsMarkField(node, invalid) {
    if (!node) return;
    node.classList.toggle("invalid", invalid);
    node.setAttribute("aria-invalid", String(invalid));
    var warning = node.closest("label").querySelector(".settings-field-error");
    warning.hidden = !invalid;
    var long = node.value.length > 11;
    node.closest("label").classList.toggle("long", long);
    if (node.tagName === "TEXTAREA") fitAmount(node);
}

/** Only the write locks the draft. A verification read holds Save alone. */
function lockedReason() {
    return settingsSaving ? tr("mini_editor_saving") : "";
}

/** Refresh field errors, Save availability and feedback without interrupting typing. */
function settingsSyncChrome() {
    syncStale("settings");
    var host = sections.settings;
    var form = settingsForm;
    var save = host.querySelector("[data-settings-save]");
    if (!save || !form) return;
    for (var [attr, key] of Object.entries(amounts)) {
        settingsMarkField(host.querySelector('[data-settings="' + attr + '"]'), !settingsAmountOk(form[key]));
    }
    settingsMarkField(host.querySelector('[data-settings="minutes"]'), !settingsMinutesOk(form.minutesText));
    var hint = host.querySelector("[data-settings-hint]");
    hint.textContent = settingsFilterSummary(form);
    hint.classList.toggle("invalid", !settingsCores.length || !Object.values(amounts).every(key => settingsAmountOk(form[key])));
    var pending = settingsPhase === "checking" ? tr("mini_settings_checking") : lockedReason();
    disable(save, pending || (!settingsFormValid(form) ? tr(form.scopeKind === "only" && !form.scopeIds.length
        ? "mini_settings_err_cores" : "mini_settings_err_invalid") : !settingsIsDirty() ? tr("mini_no_changes") : ""));
    var status = host.querySelector("[data-settings-status]");
    status.className = "settings-status " + settingsPhase;
    status.textContent = pending || settingsError;
    if (pending) status.prepend(settingsSpinner());
    if (unconfirmed && !pending) status.appendChild(button("", tr("mini_settings_check"), verifySave));
}

const amounts = { "min-volume": "volumeText", profit: "profitText", loss: "lossText" };

/** A muted card is still submitted. Restore invalid values only, never broaden the core selection. */
function toggleCard(kind, onField) {
    var form = settingsForm;
    form[onField] = !form[onField];
    var fields = kind === "down" ? { minutes: "minutesText" } : amounts;
    for (var [attr, key] of Object.entries(fields)) {
        delete reverted[attr];
        var minutes = attr === "minutes";
        if (form[onField] || (minutes ? settingsMinutesOk : settingsAmountOk)(form[key])) continue;
        form[key] = savedForm[key];
        reverted[attr] = form[key] ? form[key] + (minutes ? " " + tr("mini_settings_minutes") : " $") : tr("mini_settings_any");
    }
    settingsToggleDone();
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
        toggleCard(kind, onField);
    }));
    card.appendChild(head);
    return card;
}

/** Attach validation and a fully legible restoration message to the affected field. */
function fieldHints(row, attr) {
    var error = row.appendChild(el("span", "settings-field-error",
        tr(attr === "minutes" ? "mini_settings_minutes_error" : "mini_settings_amount_error")));
    error.hidden = true;
    if (reverted[attr]) {
        var notice = row.appendChild(el("span", "settings-reverted", trf("mini_settings_reverted", { value: reverted[attr] })));
        notice.setAttribute("role", "status");
    }
}

/** Return a compact core row with independently wrapping name and exchange. */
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
    chip.appendChild(el("span", "settings-exchange", core.exchange));
    disable(chip, disabled ? lockedReason() : "");
    return chip;
}

/** Populate a bounded core list, filtering names and exchanges without changing selection. */
function settingsCoreRows(list, disabled) {
    clear(list);
    var query = settingsCoreSearch.trim().toLocaleLowerCase();
    var hidden = 0;
    settingsCores.forEach(function (core) {
        if (((core.name || "") + " " + (core.exchange || "")).toLocaleLowerCase().indexOf(query) >= 0) {
            list.appendChild(settingsCoreRow(core, disabled));
        } else if (settingsForm.scopeIds.includes(core.id)) hidden++;
    });
    var count = list.parentElement.querySelector(".settings-count");
    count.textContent = trf("mini_settings_selected", { n: settingsForm.scopeIds.length, m: settingsCores.length }) +
        (hidden ? " · " + trf("mini_settings_hidden", { n: hidden }) : "");
    list.parentElement.querySelector(".settings-core-error")?.remove();
    if (unavailable || !settingsForm.scopeIds.length) {
        count.after(el("div", "settings-core-error", unavailable || tr("mini_settings_err_cores")));
    }
    if (!list.firstChild && settingsCores.length) list.appendChild(el("p", "settings-caption", tr("mini_settings_no_cores")));
    list.scrollTop = settingsCoreScroll;
}

/** Keep typing and the current scroll position through a change in access during Check. */
function refreshCorePicker() {
    var picker = sections.settings.querySelector(".settings-core-picker");
    if (!picker) return;
    var list = picker.querySelector(".settings-core-list");
    if (!list || !settingsCores.length) {
        picker.replaceWith(settingsCorePicker(false));
        return;
    }
    settingsCoreScroll = list.scrollTop;
    var focused = document.activeElement.dataset.settingsCore;
    settingsCoreRows(list, false);
    if (focused) {
        var row = list.querySelector('[data-settings-core="' + focused + '"]');
        (row || picker.querySelector("[data-settings-search]")).focus({ preventScroll: true });
    }
}

/** Return search, the retained selection count, and a dense scrollable multi-select list. */
function settingsCorePicker(disabled) {
    var picker = el("div", "settings-core-picker");
    if (!settingsCores.length) {
        picker.appendChild(el("div", "settings-core-error",
            tr(savedForm.scopeKind === "only" ? "mini_settings_no_access" : "mini_empty_cores")));
        return picker;
    }
    var search = el("input", "settings-input settings-core-search");
    search.type = "search";
    search.placeholder = tr("mini_settings_search_cores");
    search.setAttribute("aria-label", search.placeholder);
    search.setAttribute("data-settings-search", "");
    search.value = settingsCoreSearch;
    disable(search, disabled ? lockedReason() : "");
    var list = el("div", "settings-core-list");
    picker.appendChild(searchBox(search, function (value) {
        settingsCoreSearch = value;
        settingsCoreScroll = 0;
        settingsCoreRows(list, disabled);
    }));
    picker.appendChild(el("div", "settings-count"));
    picker.appendChild(list);
    settingsCoreRows(list, disabled);
    return picker;
}

/** Deselecting the final core must never opt the chat into all cores. */
function settingsToggleCore(id) {
    if (settingsSaving || !settingsForm) return;
    var ids = settingsForm.scopeIds;
    settingsForm.scopeIds = ids.includes(id) ? ids.filter(item => item !== id) : ids.concat(id);
    unavailable = "";
    settingsToggleDone();
}

/** Describe the dollar filters and flag currencies with their own independent rules. */
function settingsFilterSummary(form) {
    var preview = settingsIsDirty() || unconfirmed ? "mini_settings_after" : "mini_settings_preview";
    if (!settingsCores.length) return tr("mini_settings_none");
    if (!form.tradesOn) return trf(preview, { trades: tr("mini_settings_summary_off") });
    if (form.scopeKind === "only" && !form.scopeIds.length) return "";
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
    trades = trades ? trf("mini_settings_filter_rule", { trades })
        : tr(form.currencyRules ? "mini_settings_no_usd" : "mini_settings_filter_all");
    return trf(preview, { trades }) + (form.currencyRules ? "\n" + tr("mini_settings_currency_rules") : "");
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
    fieldHints(row, inputAttr);
    return row;
}

/** Return the trade card with its core picker, optional thresholds and live description. */
function settingsTradesCard() {
    var card = settingsCard("trades", "mini_settings_trades", "tradesOn");
    var locked = !settingsForm.tradesOn || settingsSaving;
    card.appendChild(el("div", "settings-label settings-scope-title", tr("mini_tab_cores")));
    var chips = card.appendChild(el("div", "settings-chips settings-choices"));
    for (let kind of ["all", "only"]) {
        var on = settingsForm.scopeKind === kind;
        var choice = button("settings-choice" + (on ? " on" : ""), tr(kind === "all" ? "mini_settings_all_cores" : "mini_settings_only"), function () {
            if (settingsForm.scopeKind === kind) return;
            settingsForm.scopeKind = kind;
            unavailable = "";
            settingsToggleDone();
        });
        choice.dataset.settings = "scope-" + kind;
        choice.setAttribute("aria-pressed", String(on));
        chips.appendChild(disable(choice, lockedReason()));
    }
    if (settingsForm.scopeKind === "only") card.appendChild(settingsCorePicker(settingsSaving));
    var options = card.appendChild(el("div", "settings-options"));
    options.appendChild(el("div", "settings-label", tr("mini_settings_conditions")));

    options.appendChild(settingsThresholdRow("mini_settings_volume_from", "min-volume", "volumeText", locked));
    options.appendChild(settingsThresholdRow("mini_settings_profit_from", "profit", "profitText", locked));
    options.appendChild(settingsThresholdRow("mini_settings_loss_from", "loss", "lossText", locked));
    var hint = el("p", "settings-hint", settingsFilterSummary(settingsForm));
    hint.setAttribute("data-settings-hint", "");
    hint.setAttribute("role", "status");
    card.appendChild(hint);
    return card;
}

/** Return the outage card with its retained delay and save-time validation state. */
function settingsDownCard() {
    var card = settingsCard("down", "mini_settings_down", "downOn");
    var options = el("div", "settings-options");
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
    fieldHints(row, "minutes");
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
    if (settingsSaving) btn.setAttribute("aria-busy", "true");
    var status = el("div", "settings-status");
    status.dataset.settingsStatus = "";
    status.setAttribute("role", "status");
    wrap.append(status, btn);
    return wrap;
}

/** Commit a verified baseline and clear a stale warning only after an authoritative response. */
function accepted(res, message, phase = "saved") {
    settingsAdopt(res.data);
    storeRead("settings", res.data, res.raw || null);
    settingsPhase = phase;
    settingsError = message;
    markUpdated("settings");
    syncStale("settings", null);
}

/** Submit once. Keep an exact normalized copy to compare if the response goes missing. */
async function settingsSave() {
    if (settingsSaving || settingsPhase === "checking" || !settingsFormValid(settingsForm) || !settingsIsDirty()) return;
    unconfirmed = null;
    settingsTouch();
    settingsSaving = true;
    settingsPhase = "saving";
    var sent = settingsSnap(settingsForm);
    hapticImpact("light");
    settingsRender();
    var res = await api("/api/notify/save", { settings: settingsPayload(settingsForm), revision: settingsRevision }, true);
    settingsSaving = false;
    if (res.status === 401 || res.status === 403) return dropSettings(res);
    if (!settingsForm) return;
    var data = res.data;
    settingsPhase = "failed";
    if (res.cancelled) {
        settingsPhase = "idle";
    } else if (commandUnresolved(res) || res.kind === "unreadable") {
        unconfirmed = sent;
        settingsPhase = "warning";
        settingsError = tr("mini_settings_unconfirmed");
    } else if (res.ok && data?.fault === "cores" && Array.isArray(data.cores)) {
        reconcileCores(data.cores);
        settingsPhase = "idle";
    } else if (res.ok && validNotify(data) && data.fault === "stale") {
        accepted(res, tr("mini_settings_changed"), "warning");
    } else if (!res.ok || data?.error != null || data?.fault) {
        settingsError = res.error || tr(data?.fault === "invalid" ? "mini_settings_err_invalid" : "mini_settings_err_save");
    } else if (!validNotify(data)) {
        unconfirmed = sent;
        settingsPhase = "warning";
        settingsError = tr("mini_settings_unconfirmed");
    } else {
        var gone = reconcileCores(data.cores);
        accepted(res, gone && settingsForm.scopeKind === "only"
            ? trf("mini_settings_narrowed", { core: gone, n: settingsForm.scopeIds.length }) : tr("mini_settings_saved"));
    }
    if (!res.cancelled) haptic(settingsPhase === "saved" ? "success" : "error");
    settingsRender();
}

/** A check is a read, never a second write. An unrelated revision cannot authorize overwriting it. */
async function verifySave() {
    if (!unconfirmed || settingsSaving || settingsPhase === "checking") return;
    var sent = unconfirmed;
    settingsPhase = "checking";
    settingsSyncChrome();
    var res = await api("/api/notify", {}, true);
    if (unconfirmed !== sent) return;
    if (res.status === 401 || res.status === 403) return dropSettings(res);
    if (!settingsForm) return;
    settingsPhase = "failed";
    if (!res.ok || !validNotify(res.data) || res.data.error || res.data.fault) {
        settingsError = tr("mini_settings_check_failed");
    } else if (settingsSnap(fromNotify(res.data)) === sent) {
        var draft = settingsForm;
        var previous = settingsCores;
        var notices = reverted;
        accepted(res, tr("mini_settings_verified"));
        settingsForm = draft;
        reverted = notices;
        settingsForm.currencyRules = savedForm.currencyRules;
        reconcileCores(res.data.cores, previous);
    } else {
        settingsPhase = "warning";
        settingsError = tr(settingsRevisionOf(res.data) === settingsRevision ? "mini_settings_not_saved" : "mini_settings_other");
        unconfirmed = null;
    }
    if (sections.settings.querySelector(".settings-content")?.contains(document.activeElement)) {
        if (settingsPhase === "saved") refreshCorePicker();
        settingsSyncChrome();
        settingsShown();
    } else settingsRender();
}

/** Start the success timeout only while the result is visible. */
function settingsShown() {
    if (current === "settings" && settingsCategoryId === "notifications" && settingsPhase === "saved" && !settingsSavedTimer) settingsArmSaved();
}

/** Paint local preferences even before the notification endpoint answers. */
function showMenu(error) {
    readError = error;
    if (settingsCategoryId === "notifications") settingsCategoryId = null;
    settingsRender();
}

/** Only a clean form can be replaced by a shell read. */
function paintSettings() {
    if (!settingsBusy()) settingsAdopt(payloads.settings);
    settingsRender();
}

/** Navigation and device callbacks cannot restore a form removed by an access failure. */
function dropSettings(res) {
    forgetRead("settings");
    if (current === "settings") readState(false, res);
    syncStale("settings", null);
    settingsForm = savedForm = unconfirmed = null;
    settingsCores = [];
    settingsCoreSearch = "";
    settingsCoreScroll = 0;
    settingsCategoryId = null;
    settingsTouch();
    showMenu(res);
}

// Errors stay in the notification row. Access denials clear all remote settings without Retry.
export const SETTINGS_TAB = {
    paint: paintSettings, path: "/api/notify", manual: true, holdReads: settingsBusy,
    shown: settingsShown, valid: validNotify,
    loading: () => showMenu(null), failed: res => res.retry ? showMenu(res) : dropSettings(res),
    left: function () {
        clearTimeout(settingsSavedTimer);
        settingsSavedTimer = null;
    }
};

/** True while Settings shows a category: Back returns to the category list. */
export function settingsCategoryOpen() {
    return current === "settings" && !split && settingsCategoryId != null;
}

/** Back from a Settings category to the category list. */
export function leaveSettingsCategory() {
    settingsNavigate(null);
}

/** Load the cloud copies of the chart preferences, then repaint the page that shows them. */
export function loadChartPrefs() {
    loadChartPrefsFromCloud(function () {
        if (current === "chart") paintChart();
        if (current === "settings") syncChartSettings();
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
            else if (current === "settings") {
                var summary = sections.settings.querySelector('[data-settings-category="detects"] .settings-category-summary');
                if (summary) summary.textContent = settingsDetectsSummary();
                sections.settings.querySelector('[data-settings="detects-atc"]')?.setAttribute("aria-checked", String(on));
            }
        });
    } catch (err) {
        /* a client that refuses the call keeps the local copy */
    }
}
