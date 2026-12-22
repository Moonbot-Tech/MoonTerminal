// The strategy editor: the settings of one strategy, or the shared settings of a selection on one
// core, in the core schema's sections, with search, folding, drafts and the save. It draws into a
// sheet on a narrow screen, or into the Strategies tab's side pane on a wide one, as the
// terminal's Strategies window keeps its editor beside the tree; everything else is the same.
//
// Owns: the open editor (its core, targets, read, drafts and host), the drafts of editors closed
//   unsaved (per core and selection, for the popup's lifetime), and the folded section titles.
// Exports: openStrategyEditor, closeStrategyEditor, strategyEditorShown, refreshStrategyEditor, lockStrategyEditor.
// Must not: paint the Strategies list: strategies.js does, and is told after a save.
//
// A save sends every draft to every target with the revision each was read at; the host refuses
// the whole save when one moved (the terminal or another client edited it), so nothing the page
// never showed is overwritten. While the core has not confirmed a sent edit the host reads back
// the sent values and marks the strategy pending; the editor re-reads until it settles.

import { api, cancelPending, commandUnresolved } from "../core/api.js";
import { clear, el } from "../core/dom.js";
import { haptic, hapticImpact, hapticSelection } from "../core/haptics.js";
import { pluralForm, tr, trf } from "../core/i18n.js";
import { prefJson, prefRead, prefWrite } from "../core/storage.js";
import { askConfirm } from "../core/telegram.js";
import { disable, searchBox } from "./settings-controls.js";
import { button } from "../ui/button.js";
import { closeSheet, onSheetReset, resetSheet, sheet, sheetToken, showSheet } from "../ui/sheet.js";

const FOLDED_KEY = "mt_strategy_editor_folded";

// While a sent edit is unconfirmed the editor reads again at this pace.
const PENDING_REREAD_MS = 2000;

// A sent edit usually lands within a second; the first re-read waits that long.
const SAVED_REREAD_MS = 1200;

const NUMERIC_TYPES = {
    Int32: "int", Int64: "int", UInt32: "uint", UInt64: "uint", Byte: "uint", Word: "uint",
    Double: "float", Single: "float"
};

// The open editor, or null. `drafts` maps a setting name to the text typed; `invalid` holds the
// names the host refused on the last save.
let ed = null;

// Drafts of editors closed unsaved, by core and selection, so a swipe that closes the sheet (or
// another strategy opened in the pane) does not cost what was typed.
const keptDrafts = {};

let folded = readFolded();

function readFolded() {
    // Before the key took Telegram's characters it was "mini.strategy_editor.folded", kept only
    // locally (the cloud refused the dot).
    var list = prefJson(prefRead(FOLDED_KEY) || prefRead("mini.strategy_editor.folded"));
    var out = {};
    var i;
    if (Array.isArray(list)) {
        for (i = 0; i < list.length; i++) if (typeof list[i] === "string") out[list[i]] = true;
    }
    return out;
}

function toggleFolded(title) {
    if (folded[title]) delete folded[title];
    else folded[title] = true;
    prefWrite(FOLDED_KEY, JSON.stringify(Object.keys(folded)));
}

/** A list reorder must not orphan the draft of the same selection. */
function draftKey(core, ids) {
    return String(core) + ":" + ids.slice().sort().join(",");
}

function draftCount() {
    return ed ? Object.keys(ed.drafts).length : 0;
}

// Free text of a numeric type that the core would refuse: the host checks it again on save.
function badNumber(typeName, text) {
    var kind = NUMERIC_TYPES[typeName];
    if (!kind) return false;
    var t = String(text).trim().replace(",", ".");
    if (kind === "float") return !/^[-+]?(\d+\.?\d*|\.\d+)([eE][-+]?\d+)?$/.test(t);
    if (kind === "uint") return !/^\+?\d+$/.test(t);
    return !/^[-+]?\d+$/.test(t);
}

function isOn(text) {
    return /^(yes|true|1|on)$/i.test(String(text || "").trim());
}

function hasBadDraft() {
    var name;
    for (name in ed.drafts) {
        if (!Object.prototype.hasOwnProperty.call(ed.drafts, name)) continue;
        var field = ed.fieldsByName[name];
        if (field && field.control === "text" && badNumber(field.type_name, ed.drafts[name])) return true;
    }
    return false;
}

function say(text, tone) {
    if (!ed || !ed.msg) return;
    ed.msg.textContent = text || "";
    ed.msg.className = "sub strategy-editor-msg" + (tone ? " " + tone : "");
}

function targetState(target) {
    if (target.pending) return tr("mini_strategy_pending");
    if (target.active === true) return tr("mini_strategy_running");
    return tr(target.checked ? "mini_editor_on" : "mini_editor_off");
}

function paintHead() {
    var head = el("div", "sheet-head");
    var box = el("div", "grow");
    var targets = ed.read ? ed.read.targets : [];
    var title;
    var sub = [];
    if (ed.ids.length === 1) {
        var only = targets[0];
        title = only ? only.name : "";
        if (only) {
            if (only.kind) sub.push(only.kind);
            sub.push(only.path || tr("mini_strategy_root"));
            sub.push(targetState(only));
        }
    } else {
        title = trf("mini_editor_group_" + pluralForm(ed.ids.length), { n: ed.ids.length });
        var waiting = 0;
        var i;
        for (i = 0; i < targets.length; i++) if (targets[i].pending) waiting += 1;
        if (waiting) sub.push(tr("mini_strategy_pending"));
    }
    var name = el("div", "name strategy-editor-title", title);
    // The sheet names itself by this id; the pane carries its own label (strategies.js).
    if (!ed.pane) name.id = "sheet-title";
    box.appendChild(name);
    sub.unshift(ed.coreName);
    box.appendChild(el("div", "sub", sub.join(" · ")));
    head.appendChild(box);
    var closeBtn = button("cmd text-btn sheet-close", tr("mini_close"), closeStrategyEditor);
    head.appendChild(closeBtn);
    return { head: head, close: closeBtn };
}

/** Build a control that reports draft changes without rebuilding the focused field. */
function fieldControl(field, onDraft) {
    if (!ed.read.can_edit && field.control !== "check") {
        var plain = field.value === null ? tr("mini_editor_mixed") : field.value || "—";
        return el("span", "strategy-read-value", plain);
    }
    var drafted = ed.read.can_edit && Object.prototype.hasOwnProperty.call(ed.drafts, field.name);
    var mixed = field.value === null && !drafted;
    var value = drafted ? ed.drafts[field.name] : (mixed ? "" : field.value);
    var locked = ed.denied || (ed.busy ? tr("mini_editor_saving") : "");
    var node;
    if (field.control === "check") {
        // A plain checkbox, as the terminal's editor draws it; a mixed selection shows the dash
        // and its first tap sets every strategy on.
        node = document.createElement("input");
        node.type = "checkbox";
        node.className = "strategy-field-check";
        node.checked = !mixed && isOn(value);
        node.indeterminate = mixed;
        disable(node, ed.read.can_edit ? locked : ed.denied || tr("mini_editor_read_only"));
        node.setAttribute("aria-label", field.name);
        node.addEventListener("change", function () {
            hapticSelection();
            onDraft(node.checked ? "Yes" : "No");
        });
        return node;
    }
    if (field.control === "pick") {
        node = document.createElement("select");
        node.className = "strategy-field-input";
        var options = field.choices.slice();
        if (!mixed && options.indexOf(value) < 0) options.unshift(value);
        if (mixed) {
            var hint = document.createElement("option");
            hint.value = "";
            hint.textContent = tr("mini_editor_mixed");
            hint.disabled = true;
            hint.selected = true;
            node.appendChild(hint);
        }
        var i;
        for (i = 0; i < options.length; i++) {
            var opt = document.createElement("option");
            opt.value = options[i];
            opt.textContent = options[i];
            if (!mixed && options[i] === value) opt.selected = true;
            node.appendChild(opt);
        }
        disable(node, locked);
        node.setAttribute("aria-label", field.name);
        node.addEventListener("change", function () {
            onDraft(node.value);
        });
        return node;
    }
    // Wrap long values without changing the single-line wire format.
    node = document.createElement("textarea");
    node.rows = 1;
    node.addEventListener("keydown", event => {
        if (event.key === "Enter") event.preventDefault();
    });
    node.className = "strategy-field-input";
    if (NUMERIC_TYPES[field.type_name]) {
        node.inputMode = "decimal";
        node.classList.add("num");
    }
    node.value = value;
    node.autocomplete = "off";
    node.spellcheck = false;
    // Search and folding rebuild a drafted control. The read still determines what erasing
    // means, even when an explicit Empty draft currently hides the mixed hint.
    var mixedText = field.value === null;
    if (mixedText && (!drafted || value !== "")) node.placeholder = tr("mini_editor_mixed");
    disable(node, locked);
    node.setAttribute("aria-label", field.name);
    /** A local syntax error or a named host refusal belongs to this field alone. */
    var bad = function () {
        var now = Object.prototype.hasOwnProperty.call(ed.drafts, field.name);
        return !!ed.invalid[field.name] || (now && field.control === "text" && badNumber(field.type_name, ed.drafts[field.name]));
    };
    node.classList.toggle("invalid", bad());
    node.addEventListener("input", function () {
        node.value = node.value.replace(/[\r\n]/g, "");
        var reverted = mixedText && node.value === "";
        if (reverted) node.placeholder = tr("mini_editor_mixed");
        onDraft(reverted ? null : node.value);
        node.classList.toggle("invalid", bad());
    });
    if (!mixedText || field.type_name !== "String") return node;
    var wrap = el("div", "strategy-field-pair");
    wrap.appendChild(node);
    var empty = wrap.appendChild(button("cmd strategy-field-empty", tr("mini_editor_empty"), function () {
        onDraft("");
        paintForm();
    }));
    disable(empty, locked);
    if (drafted && value === "") wrap.appendChild(el("small", "", trf("mini_editor_clear_all", { n: ed.ids.length })));
    return wrap;
}

/** Format the section total and localized draft count, including fields hidden by a search. */
function sectionNote(section) {
    var changed = section.fields.filter(function (field) {
        return Object.prototype.hasOwnProperty.call(ed.drafts, field.name);
    }).length;
    var query = ed.query.trim().toLowerCase();
    var total = section.fields.length;
    var note = query ? trf("mini_editor_found", {
        n: section.fields.filter(field => field.name.toLowerCase().includes(query)).length, total
    }) : String(total);
    if (changed) note += " · " + trf("mini_editor_changed_" + pluralForm(changed), { n: changed });
    return note;
}

/** The refusal always lists exactly the fields that still carry the host's red frame. */
function showRefusedFields() {
    var names = Object.keys(ed.invalid);
    if (names.length) say(trf("mini_editor_invalid", { names: names.join(", ") }), "neg");
    else say("");
}

/** Keep the row, its section count and the footer in sync as the draft changes. */
function fieldRow(field, section, note) {
    var row = el("tr", "strategy-field");
    if (Object.prototype.hasOwnProperty.call(ed.drafts, field.name)) row.classList.add("edited");
    if (field.default) row.classList.add("dflt");
    var label = el("td", "strategy-field-name", field.name);
    if (field.default) label.title = tr("mini_editor_default");
    row.appendChild(label);
    var cell = el("td", "strategy-field-value");
    cell.appendChild(fieldControl(field, function (text) {
        var edited = text !== field.value;
        if (edited) ed.drafts[field.name] = text;
        else delete ed.drafts[field.name];
        delete ed.invalid[field.name];
        row.classList.remove("refused");
        if (!ed.follow) showRefusedFields();
        cell.querySelector("small")?.remove();
        if (row.classList.contains("edited") !== edited) {
            row.classList.toggle("edited", edited);
            note.textContent = sectionNote(section);
        }
        fitForm([row]);
        paintFooter();
    }));
    row.classList.toggle("refused", !!ed.invalid[field.name]);
    row.appendChild(cell);
    return row;
}

/** Measure the actual value columns, including the Empty button and mixed placeholders.
 * Batch writes and measurements across the schema so a resize costs a few layouts per
 * form, independent of how many fields the core reports. */
function fitForm(rows) {
    if (!ed?.form?.clientWidth) return;
    var fields = [];
    for (var row of rows || ed.form.querySelectorAll(".strategy-field")) {
        var control = row.querySelector(".strategy-field-input, .strategy-read-value");
        if (!control) continue;
        var select = control.tagName === "SELECT";
        var textarea = control.tagName === "TEXTAREA";
        var value = select ? control.selectedOptions[0]?.textContent
            : textarea ? control.value || control.placeholder : control.textContent;
        if (select) {
            var label = row.querySelector(".strategy-selected");
            if (!label) label = control.parentElement.appendChild(el("span", "strategy-selected"));
            label.textContent = value;
        } else if (textarea) control.style.height = "auto";
        row.classList.remove("long");
        var measure = row.appendChild(el("span", "strategy-measure", value));
        measure.classList.toggle("mixed", select || control.matches(":placeholder-shown"));
        fields.push({ row, control, measure, textarea });
    }
    for (var field of fields) {
        var column = field.control.classList.contains("strategy-read-value") ? field.control.parentElement : field.control;
        field.wide = field.measure.offsetWidth > column.clientWidth || !!field.row.querySelector("small");
    }
    for (var field of fields) {
        field.measure.remove();
        field.row.classList.toggle("long", field.wide);
    }
    for (var field of fields) {
        if (field.textarea) field.height = field.control.scrollHeight + 2;
    }
    for (var field of fields) {
        if (field.textarea) field.control.style.height = field.height + "px";
    }
}

/** Render matching fields with their section headers and restore the editor scroll position. */
function paintForm() {
    if (!ed || !ed.form) return;
    var y = ed.form.scrollTop;
    clear(ed.form);
    var read = ed.read;
    if (!read.schema) {
        ed.form.appendChild(el("div", "sub strategy-editor-empty", tr("mini_editor_no_schema")));
        paintFooter();
        return;
    }
    var q = ed.query.trim().toLowerCase();
    var shown = 0;
    var table = el("table", "strategy-form");
    var body = table.appendChild(el("tbody", ""));
    var s;
    for (s = 0; s < read.sections.length; s++) {
        let section = read.sections[s];
        var hits = [];
        var f;
        for (f = 0; f < section.fields.length; f++) {
            var field = section.fields[f];
            if (!q || field.name.toLowerCase().indexOf(q) >= 0) hits.push(field);
        }
        if (!hits.length) continue;
        shown += hits.length;
        // A search opens every section it found something in.
        var shut = !q && !!folded[section.title];
        // The section is a thin band across the table, as in the terminal's editor.
        var band = el("tr", "strategy-sec");
        var bandCell = el("td", "");
        bandCell.colSpan = 2;
        var head = document.createElement(q ? "div" : "button");
        if (!q) head.type = "button";
        head.className = "strategy-sec-head";
        if (!q) head.setAttribute("aria-expanded", shut ? "false" : "true");
        if (!q) head.appendChild(el("span", "strategy-sec-caret", shut ? "\u25B8" : "\u25BE"));
        head.appendChild(el("span", "", section.title));
        var note = head.appendChild(el("span", "strategy-sec-note", sectionNote(section)));
        if (!q) head.addEventListener("click", function () {
            hapticSelection();
            toggleFolded(section.title);
            paintForm();
        });
        bandCell.appendChild(head);
        band.appendChild(bandCell);
        body.appendChild(band);
        if (!shut) {
            for (f = 0; f < hits.length; f++) body.appendChild(fieldRow(hits[f], section, note));
        }
    }
    if (shown) ed.form.appendChild(table);
    if (!shown) {
        var none = read.sections.length ? tr("mini_editor_no_match") : tr("mini_editor_no_common");
        ed.form.appendChild(el("div", "sub strategy-editor-empty", none));
    }
    fitForm();
    ed.form.scrollTop = y;
    paintFooter();
}

/** Discard immediately so a failed or cancelled reload leaves the last read on screen. */
function discardDrafts() {
    ed.drafts = {};
    ed.invalid = {};
    say("");
    paintForm();
}

/** Rebuild actions from the current drafts and block Save while edits are invalid or busy. */
function paintFooter() {
    if (!ed || !ed.footer) return;
    clear(ed.footer);
    if (!ed.read) {
        if (ed.denied) return;
        // A first read that failed: nothing to edit yet, only another read.
        ed.footer.appendChild(button("cmd chip", tr("mini_editor_reload"), function () { readParams(ed, false); }));
        return;
    }
    if (!ed.read.can_edit) {
        ed.footer.appendChild(el("div", "sub hint", tr("mini_editor_read_only")));
        return;
    }
    var n = draftCount();
    var reset = button("cmd chip", tr("mini_editor_reset"), discardDrafts);
    var lock = ed.denied || (ed.busy ? tr("mini_editor_saving") : "");
    disable(reset, lock || (!n ? tr("mini_no_changes") : ""));
    var reload = button("cmd chip", tr("mini_editor_reload"), function () {
        if (!draftCount()) {
            readParams(ed, false);
            return;
        }
        var state = ed;
        askConfirm(tr("mini_editor_discard_confirm"), function (ok) {
            if (!ok || ed !== state) return;
            discardDrafts();
            readParams(ed, false);
        });
    });
    disable(reload, lock);
    var save = button("cmd chip strategy-editor-save", n ? trf("mini_editor_save_n", { n: n }) : tr("mini_editor_save"), saveDrafts);
    disable(save, lock || (!ed.read.schema ? tr("mini_editor_no_schema") : !n ? tr("mini_no_changes")
        : hasBadDraft() ? tr("mini_settings_err_invalid") : ""));
    ed.footer.appendChild(reset);
    ed.footer.appendChild(reload);
    ed.footer.appendChild(save);
}

function indexFields(read) {
    var out = {};
    var s;
    var f;
    for (s = 0; s < read.sections.length; s++) {
        for (f = 0; f < read.sections[s].fields.length; f++) {
            out[read.sections[s].fields[f].name] = read.sections[s].fields[f];
        }
    }
    return out;
}

function anyPending(read) {
    var i;
    for (i = 0; i < read.targets.length; i++) if (read.targets[i].pending) return true;
    return false;
}

/**
 * Whether `state` is still the open editor an answer was asked for: a sheet editor also needs the
 * sheet it opened (`token`); a pane editor is not the sheet's, so another sheet opening over the
 * page does not orphan its answers.
 */
function stillOpen(state, token) {
    return ed === state && (state.pane || sheetToken === token);
}

/** Loss of access wins over any earlier request still in flight. */
export function lockStrategyEditor(res) {
    if (!ed) return false;
    clearTimeout(ed.timer);
    ed.denied = res.error;
    ed.nextRead = null;
    disable(ed.host.querySelector(".strategy-editor-search"), ed.denied);
    ed.host.querySelector(".settings-search button").hidden = true;
    if (ed.read) paintForm();
    else {
        clear(ed.form);
        paintFooter();
    }
    say(ed.denied, "neg");
    return !ed.pane;
}

/** Never mistake the host's pending echo for a confirmed edit. Mixed values follow target order. */
function confirmEdit(state, read) {
    var follow = state.follow;
    if (!follow) return;
    if (anyPending(read)) {
        say(tr("mini_editor_sent"), "info");
        return;
    }
    state.follow = null;
    var fields = indexFields(read);
    var names = Object.keys(follow.fields);
    var unchanged = true;
    var missed = [];
    for (var [i, target] of read.targets.entries()) {
        var match = true;
        for (var name of names) {
            var field = fields[name];
            var before = follow.before[name];
            var actual = field?.value ?? field?.values?.[i];
            if (actual == null || actual !== (before?.value ?? before?.values?.[i])) unchanged = false;
            if (actual !== follow.fields[name]) match = false;
        }
        if (!match) missed.push(target.name);
    }
    var m = read.targets.length;
    if (!m || !read.schema || m !== state.ids.length) say(tr("mini_editor_mismatch"), "warn");
    else if (!missed.length) say(tr(follow.lost ? "mini_editor_delivered" : "mini_editor_applied"), "pos");
    else if (missed.length < m) say(trf("mini_editor_partial", { n: m - missed.length, m, name: missed.join(", ") }), "warn");
    else say(tr(unchanged ? "mini_editor_unconfirmed" : "mini_editor_mismatch"), "neg");
}

// Read the editor; `quiet` keeps the form and the message while it loads.
function readParams(state, quiet) {
    if (state.denied || state.busy) return;
    var request = state.request = {};
    var token = sheetToken;
    if (state.timer) clearTimeout(state.timer);
    state.timer = null;
    if (!quiet) {
        say(tr("mini_loading"));
        if (!state.read) {
            clear(state.footer);
            clear(state.form);
            for (var i = 0; i < 5; i++) {
                var row = state.form.appendChild(el("div", "strategy-placeholder"));
                row.append(el("span", "skel"), el("span", "skel"));
            }
        }
    }
    api("/api/strategy/params", { core: state.core, ids: state.ids }).then(function (res) {
        if (!stillOpen(state, token) || state.denied || state.request !== request) return;
        // Another request cancelled this read to go first (a save, a list reload): it is no
        // failure. A first read is asked again; a waiting edit keeps its re-read going.
        if (res.cancelled) {
            if (!state.read) readParams(state, quiet);
            else if (state.follow || anyPending(state.read)) state.timer = setTimeout(function () { readParams(state, true); }, PENDING_REREAD_MS);
            return;
        }
        if (res.status === 401 || res.status === 403) return lockStrategyEditor(res);
        if (!res.ok) {
            if (!state.read) clear(state.form);
            say(res.status === 404 ? tr("mini_editor_gone") : (res.error || tr("mini_error_read")), "neg");
            state.readFailed = true;
            paintFooter();
            return;
        }
        // A read that works again takes back the failure line a quiet one left.
        if (state.readFailed) {
            state.readFailed = false;
            say("");
        }
        confirmEdit(state, res.data);
        if (anyPending(res.data)) {
            state.timer = setTimeout(function () { readParams(state, true); }, PENDING_REREAD_MS);
        }
        if (quiet && state.read && JSON.stringify(state.read) === JSON.stringify(res.data)) {
            state.nextRead = null;
            // A background re-read that brought nothing new leaves the form as it is.
            return;
        }
        if (quiet && state.form.contains(document.activeElement)) {
            // A setting is being typed: rebuilding the form would take the keyboard away. The
            // read waits whole, revisions included, so a save still guards what is on screen.
            state.nextRead = res.data;
            return;
        }
        adopt(state, res.data);
        if (!quiet && state.msg.textContent === tr("mini_loading")) say("");
        repaint();
    });
}

/** Keep only drafts that would change a field still shared by the latest selection. */
function adopt(state, read) {
    state.read = read;
    state.nextRead = null;
    state.fieldsByName = indexFields(read);
    Object.keys(state.drafts).forEach(function (name) {
        var field = state.fieldsByName[name];
        if (!field || field.value === state.drafts[name]) {
            delete state.drafts[name];
            delete state.invalid[name];
        }
    });
}

function repaint() {
    var parts = paintHead();
    ed.host.replaceChild(parts.head, ed.head);
    ed.head = parts.head;
    paintForm();
}

/** Send the edited values once, then verify the exact submitted strings against a settled read. */
function saveDrafts() {
    if (!ed || ed.denied || !ed.read?.can_edit || ed.busy || !draftCount() || hasBadDraft()) return;
    var state = ed;
    var token = sheetToken;
    var targets = [];
    var i;
    for (i = 0; i < state.read.targets.length; i++) {
        targets.push({ id: state.read.targets[i].id, revision: state.read.targets[i].revision });
    }
    var fields = {};
    var name;
    for (name in state.drafts) {
        if (Object.prototype.hasOwnProperty.call(state.drafts, name)) fields[name] = state.drafts[name];
    }
    state.request = state.nextRead = state.follow = null;
    clearTimeout(state.timer);
    state.busy = true;
    paintForm();
    say(tr("mini_editor_saving"));
    // A save must not wait behind a background read.
    cancelPending();
    hapticImpact();
    api("/api/strategy/edit", { core: state.core, targets: targets, fields: fields }, true).then(function (res) {
        state.busy = false;
        // The list reads again whether or not the editor is still open: the save's
        // cancelPending() stopped its scheduled poll.
        if (state.onSaved) state.onSaved();
        if (!stillOpen(state, token) || state.denied) {
            // The editor closed mid-save and kept these drafts; a save that landed sent them.
            var key = draftKey(state.core, state.ids);
            if (res.ok && res.data && res.data.ok === true && keptDrafts[key] === state.drafts) delete keptDrafts[key];
            return;
        }
        if (res.status === 401 || res.status === 403) return lockStrategyEditor(res);
        if (commandUnresolved(res)) {
            state.follow = { fields, before: state.fieldsByName, lost: true };
            haptic("error");
            say(tr("mini_editor_unknown"), "neg");
            paintForm();
            readParams(state, true);
            return;
        }
        var data = res.data || {};
        if (res.ok && data.ok === true) {
            haptic("success");
            state.follow = { fields, before: state.fieldsByName };
            state.drafts = {};
            state.invalid = {};
            say(tr("mini_editor_sent"), "info");
            paintForm();
            state.timer = setTimeout(function () { readParams(state, true); }, SAVED_REREAD_MS);
            return;
        }
        haptic("error");
        if (!res.ok) {
            say(res.status >= 400 && res.status < 500 ? tr("mini_cmd_failed") : (res.error || tr("mini_error_read")), "neg");
        } else if (data.error === "stale") {
            var stale = new Set(Array.isArray(data.stale) ? data.stale : []);
            var changed = state.read.targets.filter(target => stale.has(target.id)).map(target => target.name || target.id);
            say((changed.length ? changed.join(", ") + " — " : "") + tr("mini_editor_stale"), "neg");
        } else if (data.error === "invalid") {
            var names = Array.isArray(data.invalid) ? data.invalid : [];
            for (i = 0; i < names.length; i++) state.invalid[names[i]] = true;
            showRefusedFields();
        } else if (data.error === "offline") {
            say(tr("mini_cmd_offline"), "neg");
        } else if (data.error === "not_found") {
            say(tr("mini_editor_gone"), "neg");
        } else {
            say(tr("mini_cmd_failed"), "neg");
        }
        paintForm();
    });
}

/** Release timers and geometry observers but retain drafts for this selection. */
function teardown() {
    if (!ed) return;
    if (ed.timer) clearTimeout(ed.timer);
    ed.size.disconnect();
    // Unsaved drafts wait for the same selection to be opened again.
    if (draftCount()) keptDrafts[draftKey(ed.core, ed.ids)] = ed.drafts;
    else delete keptDrafts[draftKey(ed.core, ed.ids)];
    if (ed.pane) clear(ed.host);
    else sheet.classList.remove("strategy-sheet");
    ed = null;
}

// A sheet that resets (closed, or replaced by another sheet) takes a sheet editor with it; an
// editor in the side pane is not the sheet's.
onSheetReset(function () {
    if (ed && !ed.pane) teardown();
});

/**
 * Close the open editor, keeping unsaved drafts for the same selection: a sheet closes as any
 * sheet does, a pane empties and its owner is told (`onClose`).
 */
export function closeStrategyEditor() {
    if (!ed) return;
    if (!ed.pane) {
        closeSheet();
        return;
    }
    var after = ed.onClose;
    teardown();
    if (typeof after === "function") after();
}

/**
 * Read the pane's editor again, quietly: the list beside it changed (a strategy switched, an
 * edit landed elsewhere), so its head and values follow. Only with no drafts: a re-read takes the
 * new revisions, and drafts saved at those would overwrite an edit the page never showed — with
 * drafts the save's stale refusal keeps that guard. A sheet editor needs none: the list is behind
 * it.
 */
export function refreshStrategyEditor() {
    if (ed && ed.pane && ed.read && !ed.busy && !ed.timer && !draftCount()) readParams(ed, true);
}

/** The open editor's core, name, targets and whether it is in the side pane, or null. */
export function strategyEditorShown() {
    return ed ? { core: ed.core, coreName: ed.coreName, ids: ed.ids.slice(), pane: !!ed.pane } : null;
}

/**
 * Open the editor of `ids` (decimal strings) on `core`. `opts.onSaved` runs after every answered
 * save, so the list reads the new state. With `opts.pane` the editor draws into that element
 * instead of the sheet, and `opts.onClose` runs when it is closed there; a pane editor already
 * open keeps its drafts for its own selection.
 */
export function openStrategyEditor(core, coreName, ids, opts) {
    var pane = opts && opts.pane ? opts.pane : null;
    // The same selection tapped again in the pane: it is already open, drafts and a save in
    // flight included.
    if (pane && ed && !ed.denied && ed.pane && draftKey(ed.core, ed.ids) === draftKey(core, ids)) return;
    if (pane) {
        if (ed) {
            if (ed.pane) teardown();
            else closeSheet();
        }
    } else {
        if (ed && ed.pane) teardown();
        resetSheet();
    }
    var host = pane || sheet;
    var key = draftKey(core, ids);
    ed = {
        core: core,
        coreName: coreName || "",
        ids: ids.slice(),
        onSaved: opts && opts.onSaved,
        onClose: opts && opts.onClose,
        pane: !!pane,
        host: host,
        read: null,
        fieldsByName: {},
        drafts: keptDrafts[key] || {},
        invalid: {},
        query: "",
        busy: false,
        timer: null,
        head: null,
        msg: null,
        form: null,
        footer: null,
        nextRead: null
    };
    delete keptDrafts[key];
    if (pane) clear(pane);
    else sheet.classList.add("strategy-sheet");
    var parts = paintHead();
    ed.head = parts.head;
    host.appendChild(parts.head);
    var tools = el("div", "strategy-editor-tools");
    var search = document.createElement("input");
    search.type = "search";
    search.className = "strategy-editor-search";
    search.placeholder = tr("mini_editor_search");
    search.setAttribute("aria-label", tr("mini_editor_search"));
    search.autocomplete = "off";
    tools.appendChild(searchBox(search, function () {
        if (!ed) return;
        ed.query = search.value;
        if (ed.read) paintForm();
    }));
    host.appendChild(tools);
    ed.form = host.appendChild(el("div", "strategy-editor-form sheet-scroll"));
    ed.size = new ResizeObserver(() => {
        fitForm();
        var field = document.activeElement;
        if (!ed?.form.contains(field) || !field.matches(".strategy-field-input")) return;
        var box = ed.form.getBoundingClientRect();
        var input = field.getBoundingClientRect();
        if (input.top < box.top) ed.form.scrollTop += input.top - box.top;
        else if (input.bottom > box.bottom) ed.form.scrollTop += input.bottom - box.bottom;
    });
    ed.size.observe(ed.form);
    ed.msg = el("div", "sub strategy-editor-msg");
    ed.msg.setAttribute("role", "status");
    host.appendChild(ed.msg);
    // A re-read that arrived while a setting was being typed is drawn once the typing stops.
    ed.form.addEventListener("focusout", function (e) {
        // Leaving for a footer button: that button repaints itself, and rebuilding the footer
        // under the pointer would swallow the click.
        if (e.relatedTarget && ed.footer.contains(e.relatedTarget)) return;
        setTimeout(function () {
            if (!ed || !ed.nextRead || ed.form.contains(document.activeElement)) return;
            adopt(ed, ed.nextRead);
            repaint();
        }, 0);
    });
    ed.footer = host.appendChild(el("div", "strategy-editor-footer"));
    if (!pane) {
        showSheet(parts.close);
        sheet.classList.add("side-sheet");
    }
    readParams(ed, false);
}
