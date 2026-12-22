// The Strategies tab: strategies by core and folder, with their switches, the core's start and
// stop of all its strategies, and the selection a group edit opens on. On a wide screen the tab
// is two columns, as the terminal's Strategies window: the tree, and beside it a pane the editor
// draws into; a narrow screen opens the editor as a sheet.
//
// Owns: the selection (one core at a time: the strategies ticked for a group edit), the list and
//   pane nodes of the tab.
// Exports: STRATEGIES_TAB.
// Must not: send a command directly: commands.js does, and the editor saves its own edits
//   (strategy-editor.js).

import { clear, el } from "../core/dom.js";
import { hapticSelection } from "../core/haptics.js";
import { pluralForm, tr, trf } from "../core/i18n.js";
import { prefJson, prefRead, prefWrite } from "../core/storage.js";
import { payloads } from "../core/store.js";
import { button } from "../ui/button.js";
import { showCmdLine } from "../ui/cmd-line.js";
import { appendGroups, ensureCollapse, groupBy } from "../ui/group.js";
import { emptyState } from "../ui/state.js";
import { commandBusy, runCommand } from "./commands.js";
import { coinTarget } from "./market-link.js";
import { reloadPane, restoreScroll, sections, syncStale } from "./shell.js";
import { disable, splitColumns } from "./settings-controls.js";
import { lockStrategyEditor, closeStrategyEditor, openStrategyEditor, refreshStrategyEditor, strategyEditorShown } from "./strategy-editor.js";

// Most strategies one group edit may name; the host refuses more (dto::MAX_STRATEGY_TARGETS).
const MAX_EDIT_TARGETS = 100;

// The selection, or null: `core` is the core id, `ids` the ticked strategy ids in list order.
let picking = null;

let split = false;
let listStatus;
let divider;

// The tab's two columns: the list the poll repaints, and the pane column (its label and the pane
// the editor owns). The pane is never cleared by a repaint, so a setting being typed keeps its
// focus while the list refreshes.
let listBox = null;
let paneCol = null;
let pane = null;

/** The pane with nothing open: where the editor will appear. */
function paintPaneEmpty() {
    if (!pane) return;
    clear(pane);
    pane.appendChild(el("div", "sub strategy-pane-empty", tr("mini_editor_pick")));
}

/**
 * The list column, under `host` with the pane beside it: made once, and put back if something
 * else (the loading or error state) replaced the tab's content.
 */
function listColumn(host) {
    if (!listBox) {
        listStatus = el("div", "strategy-list-status");
        listStatus.setAttribute("role", "status");
        listBox = el("div", "strategy-list");
        paneCol = el("aside", "strategy-pane-col");
        paneCol.setAttribute("aria-label", tr("mini_editor_params"));
        paneCol.appendChild(el("h2", "section-label", tr("mini_editor_params")));
        pane = paneCol.appendChild(el("div", "strategy-pane"));
        paintPaneEmpty();
        // Landscape also reserves Telegram's side insets. Large text needs a wider window.
        divider = splitColumns(host, "mt_strategy_width", tr("mini_editor_params"), 240, Infinity, 0, 280, 835, function (wide) {
            split = wide;
            syncStale("strategies");
            if (!split && strategyEditorShown()?.pane) closeStrategyEditor();
        });
    }
    if (listBox.parentNode !== host) host.replaceChildren(listStatus, listBox, divider, paneCol);
    return listBox;
}

/** Match the tree's switch, strategy name and count without replacing the open editor. */
function loadingStrategies() {
    var list = listColumn(sections.strategies);
    list.replaceChildren(el("p", "sr-only", tr("mini_loading")));
    for (var i = 0; i < 8; i++) {
        var row = list.appendChild(el("div", "skel-row"));
        row.setAttribute("aria-hidden", "true");
        row.append(el("span", "skel"), el("span", "skel"), el("span", "skel"));
    }
}

/** Whether this row is in the editor open beside the tree. */
function inPane(core, id) {
    var shown = strategyEditorShown();
    return !!(shown?.pane && shown.core === core.core && shown.ids.includes(id));
}

/** The shared command queue owns native availability between list reads. */
function commandControl(node, reason) {
    /** Mirror native changes without enabling a viewer or a pending strategy. */
    function sync() {
        node.setAttribute("aria-disabled", String(node.disabled));
        node.title = node.disabled ? tr(reason || "mini_cmd_sending") : "";
    }
    sync();
    new MutationObserver(sync).observe(node, { attributes: true, attributeFilter: ["disabled"] });
}

/** A stable key even when the owner renames a core. */

function strategyCoreKey(core) {
    return "id:" + String(core.core);
}

function strategyCoreLabel(core) {
    return core.core_name || "";
}

function strategiesOf(core) {
    var out = [];
    var folders = Array.isArray(core.folders) ? core.folders : [];
    var i;
    var j;
    for (i = 0; i < folders.length; i++) {
        var list = Array.isArray(folders[i].strategies) ? folders[i].strategies : [];
        for (j = 0; j < list.length; j++) out.push(list[j]);
    }
    return out;
}

function strategyCoreProblem(core) {
    var list = strategiesOf(core);
    var i;
    for (i = 0; i < list.length; i++) {
        if (list[i].pending === "timed_out") return true;
    }
    return false;
}

/** Show checked and running counts together. Older stations omit the running state. */
function strategyGroupSummary(items) {
    var on = 0;
    var total = 0;
    var running = 0;
    var reported = false;
    var i;
    var j;
    for (i = 0; i < items.length; i++) {
        var list = strategiesOf(items[i]);
        for (j = 0; j < list.length; j++) {
            total += 1;
            if (list[j].checked) on += 1;
            if (list[j].active === true || list[j].active === false) reported = true;
            if (list[j].active === true) running += 1;
        }
    }
    var summary = el("span", "strategy-sum num");
    summary.appendChild(el("span", "", trf("mini_on_of", { on, total })));
    if (reported) summary.appendChild(el("span", "", trf("mini_strategies_running", { n: running })));
    return summary;
}

/** A narrow editor stays a sheet even after rotation. */

function openEditor(core, ids) {
    var opts = { onSaved: function () { reloadPane("strategies", true); } };
    if (split && pane) {
        opts.pane = pane;
        // Closed in the pane: show where the next one will open, and drop the row's mark.
        opts.onClose = function () {
            paintPaneEmpty();
            if (!listBox.querySelector(".error")) paintStrategies();
        };
    }
    openStrategyEditor(core.core, core.core_name, ids, opts);
    // The open strategy is marked in the tree.
    if (opts.pane) paintStrategies();
}

function pickingCore(core) {
    return !!picking && picking.core === core.core;
}

function picked(id) {
    return !!picking && picking.ids.indexOf(id) >= 0;
}

// Tick or untick `ids`, keeping the list order of `all` (the core's strategies).
function setPicked(all, ids, on) {
    var keep = {};
    var i;
    for (i = 0; i < picking.ids.length; i++) keep[picking.ids[i]] = true;
    for (i = 0; i < ids.length; i++) {
        if (on) keep[ids[i]] = true;
        else delete keep[ids[i]];
    }
    var next = [];
    for (i = 0; i < all.length; i++) if (keep[all[i].id]) next.push(all[i].id);
    picking.ids = next;
}

// The selection keeps only strategies its core still lists; a core gone drops it.
function prunePicking(cores) {
    if (!picking) return;
    var i;
    for (i = 0; i < cores.length; i++) {
        if (cores[i].core !== picking.core) continue;
        var all = strategiesOf(cores[i]);
        setPicked(all, [], false);
        return;
    }
    picking = null;
}

// One strategy as a tree row, like the terminal's Strategies tree: the checkbox (the core's
// confirmed "on"; while a change waits for the core it shows the state asked for, dashed), the
// name, and the kind at the right. A tap on the name opens its settings; while its core is
// selecting, the checkbox and the name tick it for a group edit instead. A strategy the core
// reports running carries a dot; the coins it holds orders on follow on a line of their own.
function strategyRow(core, strategy, canControl, depth) {
    var row = el("div", "strategy-row");
    row.style.setProperty("--depth", String(depth));
    if (inPane(core, strategy.id)) row.classList.add("current");
    var selecting = pickingCore(core);
    var waiting = strategy.pending === "pending";
    var on = waiting && typeof strategy.wanted === "boolean" ? strategy.wanted : strategy.checked === true;
    var line = el("div", "strategy-line");
    if (selecting) {
        row.classList.toggle("picked", picked(strategy.id));
        line.appendChild(pickBox(picked(strategy.id), false, strategy.name || "", function (ticked) {
            setPicked(strategiesOf(core), [strategy.id], ticked);
            paintStrategies();
        }));
    } else {
        var box = document.createElement("input");
        box.type = "checkbox";
        // Only the owner's box is a command: the busy toggle (commands.js) must never enable a
        // viewer's.
        box.className = (canControl ? "cmd " : "") + "strategy-check" + (waiting ? " pending" : "");
        box.checked = on;
        box.disabled = !canControl || waiting || commandBusy;
        box.setAttribute("aria-label", strategy.name || "");
        commandControl(box, !canControl ? "mini_editor_read_only" : waiting ? "mini_strategy_pending" : "");
        box.addEventListener("change", function () {
            // The box shows what the core confirms: it flips back until the core says so.
            box.checked = on;
            if (commandBusy || waiting) return;
            runCommand(null, "/api/strategy/toggle", { core: core.core, id: strategy.id, on: !on });
        });
        line.appendChild(box);
    }
    var name = button("strategy-open", "", function () {
        if (selecting) {
            hapticSelection();
            setPicked(strategiesOf(core), [strategy.id], !picked(strategy.id));
            paintStrategies();
            return;
        }
        openEditor(core, [strategy.id]);
    });
    if (strategy.active === true) {
        var dot = el("span", "strategy-dot pos", "\u25CF");
        dot.title = tr("mini_strategy_running");
        name.appendChild(dot);
    }
    name.appendChild(document.createTextNode(strategy.name || ""));
    name.title = strategy.name || "";
    if (strategy.pending === "timed_out") {
        name.classList.add("neg");
        name.title = tr("mini_strategy_timed_out");
    }
    var details = line.appendChild(el("div", "strategy-details"));
    details.appendChild(name);
    if (waiting || strategy.pending === "timed_out") {
        details.appendChild(el("div", waiting ? "strategy-wait" : "strategy-timeout", tr(waiting ? "mini_strategy_pending" : "mini_strategy_timed_out")));
    }
    if (strategy.kind) line.appendChild(el("span", "strategy-kind", strategy.kind));
    row.appendChild(line);
    // The coins this strategy holds orders or positions on, each opening its market's chart.
    // Only when there are any: an empty line would double every row's height.
    if (Array.isArray(strategy.coins)) {
        var coins = el("div", "coin-line strategy-coins");
        var coinCount = 0;
        var c;
        for (c = 0; c < strategy.coins.length; c++) {
            var ref = strategy.coins[c];
            if (!ref || !ref.coin || !ref.market) continue;
            if (!coinCount) coins.appendChild(el("span", "", tr("mini_coin_in_work")));
            coinTarget(coins, ref.coin, ref.market, core.core);
            coinCount += 1;
        }
        if (coinCount) details.appendChild(coins);
    }
    return row;
}

// A selection tick: a labelled native checkbox, `mixed` for a folder partly ticked.
function pickBox(on, mixed, label, change) {
    var box = document.createElement("input");
    box.type = "checkbox";
    box.className = "strategy-pick";
    box.checked = on;
    box.indeterminate = mixed;
    box.setAttribute("aria-label", label);
    box.addEventListener("change", function () {
        hapticSelection();
        change(box.checked);
    });
    return box;
}

function idsOf(list) {
    var out = [];
    var i;
    for (i = 0; i < list.length; i++) out.push(list[i].id);
    return out;
}

/** Switch the core's trading state or select strategies for a group edit. */
function strategyCoreTools(core) {
    var line = el("div", "strategy-tools");
    if (pickingCore(core)) {
        var all = strategiesOf(core);
        var n = picking.ids.length;
        var everything = n === all.length && n > 0;
        line.appendChild(button("cmd chip", tr(everything ? "mini_select_none" : "mini_select_all"), function () {
            setPicked(all, idsOf(all), !everything);
            paintStrategies();
        }));
        var edit = button("cmd chip strategy-edit-picked", trf("mini_edit_selected", { n: n }), function () {
            if (picking.ids.length > MAX_EDIT_TARGETS) {
                showCmdLine(trf("mini_editor_too_many", { n: MAX_EDIT_TARGETS }));
                return;
            }
            openEditor(core, picking.ids);
        });
        disable(edit, n ? "" : tr("mini_select"));
        line.appendChild(edit);
        line.appendChild(button("cmd text-btn", tr("mini_select_done"), function () {
            picking = null;
            paintStrategies();
        }));
        return line;
    }
    line.appendChild(el("span", "strategy-trading", tr("mini_strategy_trading")));
    [true, false].forEach(function (turnOn) {
        var btn = button("cmd group-action strategy-run" + (turnOn ? "" : " cmd-danger"), tr(turnOn ? "mini_strategy_start" : "mini_strategy_stop"), function () {
            if (commandBusy) return;
            var ask = trf(turnOn ? "mini_strategies_start_confirm" : "mini_strategies_stop_confirm", { core: core.core_name || "" });
            runCommand(ask, "/api/core/switch", { core: core.core, switch: "trading", on: turnOn });
        });
        btn.disabled = commandBusy;
        commandControl(btn);
        line.appendChild(btn);
    });
    line.appendChild(button("cmd text-btn group-action", tr("mini_select"), function () {
        picking = { core: core.core, ids: [] };
        paintStrategies();
    }));
    return line;
}

// Folders the user folded, by core and the folder's encoded path (the host's key), kept for the
// next open.
const FOLDED_DIRS_KEY = "mt_strategies_folded_dirs";

let foldedDirs = readFoldedDirs();

function readFoldedDirs() {
    // Before the key took Telegram's characters it was "mini.strategies.folded_dirs", kept only
    // locally (the cloud refused the dot).
    var list = prefJson(prefRead(FOLDED_DIRS_KEY) || prefRead("mini.strategies.folded_dirs"));
    var out = {};
    var i;
    if (Array.isArray(list)) {
        for (i = 0; i < list.length; i++) if (typeof list[i] === "string") out[list[i]] = true;
    }
    return out;
}

function dirKey(core, path) {
    return String(core.core) + "|" + path;
}

function toggleDir(core, path) {
    var key = dirKey(core, path);
    if (foldedDirs[key]) delete foldedDirs[key];
    else foldedDirs[key] = true;
    prefWrite(FOLDED_DIRS_KEY, JSON.stringify(Object.keys(foldedDirs)));
}

// The host decodes every folder path with MoonProto and sends, beside the encoded `path`, the
// folder's `names` and the encoded `keys` of each folder it passes through (the last is `path`).
// The page never parses a path: a folder named EMA/USDT arrives as one name.
function keysOf(folder) {
    return Array.isArray(folder.keys) ? folder.keys : [];
}

// Every strategy in the folder keyed `path` and the folders below it, in list order.
function folderStrategies(core, path) {
    var out = [];
    var folders = Array.isArray(core.folders) ? core.folders : [];
    var i;
    for (i = 0; i < folders.length; i++) {
        if (keysOf(folders[i]).indexOf(path) >= 0) {
            out = out.concat(Array.isArray(folders[i].strategies) ? folders[i].strategies : []);
        }
    }
    return out;
}

// A folder's row: caret, its name and how many strategies it holds; a tap folds it.
// While the core is selecting, a tick at the right selects everything in it.
function folderRow(core, node, depth, all) {
    var path = node.path;
    var shut = !!foldedDirs[dirKey(core, path)];
    var row = el("div", "strategy-folder");
    row.style.setProperty("--depth", String(depth - 1));
    var head = button("strategy-folder-head", "", function () {
        hapticSelection();
        toggleDir(core, path);
        paintStrategies();
    });
    head.setAttribute("aria-expanded", shut ? "false" : "true");
    head.title = path;
    head.appendChild(el("span", "strategy-caret", shut ? "\u25B8" : "\u25BE"));
    head.appendChild(el("span", "strategy-folder-name", node.name));
    var inside = folderStrategies(core, path);
    head.appendChild(el("span", "strategy-folder-count", String(inside.length)));
    row.appendChild(head);
    if (pickingCore(core)) {
        var ids = idsOf(inside);
        var ticked = 0;
        var j;
        for (j = 0; j < ids.length; j++) if (picked(ids[j])) ticked += 1;
        row.appendChild(pickBox(ticked === ids.length, ticked > 0 && ticked < ids.length, path, function (on) {
            setPicked(all, ids, on);
            paintStrategies();
        }));
    }
    return row;
}

// The core's folders as a tree: a node per folder, its children in the order the core's list
// first reaches them, and its own strategies. Nested by each folder's `keys` from the host rather
// than drawn in list order, so a folder the list returns to later still sits under its parent.
function folderTree(core) {
    var root = { path: "", name: "", children: [], byName: {}, strategies: [] };
    var folders = Array.isArray(core.folders) ? core.folders : [];
    var i;
    var j;
    for (i = 0; i < folders.length; i++) {
        var list = Array.isArray(folders[i].strategies) ? folders[i].strategies : [];
        if (!list.length) continue;
        var keys = keysOf(folders[i]);
        var names = Array.isArray(folders[i].names) ? folders[i].names : [];
        var node = root;
        for (j = 0; j < keys.length; j++) {
            var slot = "k:" + keys[j];
            if (!Object.prototype.hasOwnProperty.call(node.byName, slot)) {
                var child = { path: keys[j], name: String(names[j] || ""), children: [], byName: {}, strategies: [] };
                node.byName[slot] = child;
                node.children.push(child);
            }
            node = node.byName[slot];
        }
        node.strategies = node.strategies.concat(list);
    }
    return root;
}

// A folder's own strategies, then its folders, each folded one drawn without what is inside.
function appendFolder(box, core, node, depth, canControl, all) {
    var i;
    for (i = 0; i < node.strategies.length; i++) box.appendChild(strategyRow(core, node.strategies[i], canControl, depth));
    for (i = 0; i < node.children.length; i++) {
        var child = node.children[i];
        box.appendChild(folderRow(core, child, depth + 1, all));
        if (!foldedDirs[dirKey(core, child.path)]) appendFolder(box, core, child, depth + 1, canControl, all);
    }
}

// The core's strategies as the terminal's tree: root strategies first, then each folder nested
// under its parent by the host's `keys` and labelled by its `names` (a folder holding only folders
// still gets its row).
function strategyCoreBody(core, canControl) {
    var box = el("div", "strategy-core");
    if (canControl) box.appendChild(strategyCoreTools(core));
    appendFolder(box, core, folderTree(core), 0, canControl, strategiesOf(core));
    return box;
}

/** Rebuild the grouped list, keeping the open editor and scroll position. */
function paintStrategies() {
    var y = window.pageYOffset || 0;
    var top = listBox?.scrollTop || 0;
    // The list column only: the editor's pane beside it is left as it is.
    var host = listColumn(sections.strategies);
    clear(host);
    var data = payloads.strategies || {};
    var cores = Array.isArray(data.cores) ? data.cores : [];
    var withRows = [];
    var i;
    for (i = 0; i < cores.length; i++) {
        if (strategiesOf(cores[i]).length) withRows.push(cores[i]);
    }
    if (data.can_control) prunePicking(withRows);
    else picking = null;
    if (!withRows.length) {
        host.appendChild(emptyState(tr("mini_empty_strategies"), {
            label: tr("mini_refresh"), run: () => reloadPane("strategies", false)
        }));
        restoreScroll(y);
        return;
    }
    var rows = withRows.flatMap(strategiesOf);
    var summary = el("div", "pane-summary strategy-summary", trf("mini_coin_cores_n", { n: withRows.length })
        + " · " + trf("mini_editor_group_" + pluralForm(rows.length), { n: rows.length }));
    if (rows.some(s => typeof s.active === "boolean")) {
        summary.appendChild(el("div", "", trf("mini_strategies_running", { n: rows.filter(s => s.active).length })));
    }
    host.appendChild(summary);
    // A core carries dozens of strategies, so its group starts folded.
    ensureCollapse("strategies", withRows, strategyCoreKey);
    var sectionsOf = groupBy(withRows, function (core) { return String(core.exchange || ""); });
    var s;
    for (s = 0; s < sectionsOf.length; s++) {
        if (sectionsOf[s].key) host.appendChild(el("h2", "section-label", sectionsOf[s].key));
        appendGroups(
            host,
            "strategies",
            sectionsOf[s].items,
            strategyCoreProblem,
            function (core) { return strategyCoreBody(core, !!data.can_control); },
            paintStrategies,
            strategyCoreKey,
            strategyCoreLabel,
            "name grow core-name core-full",
            strategyGroupSummary
        );
    }
    // A sticky heading cannot outlive its own core. Selection controls remain local to it.
    for (var head of host.querySelectorAll(".group-head")) {
        var card = head.parentElement;
        var sticky = el("div", "strategy-sticky");
        card.prepend(sticky);
        sticky.appendChild(head);
        if (card.querySelector(".strategy-edit-picked")) {
            var banner = sticky.appendChild(el("div", "strategy-banner",
                trf("mini_strategy_select", { core: head.querySelector(".name").textContent })));
            banner.appendChild(el("span", "", tr("mini_strategy_local")));
        }
    }
    host.scrollTop = top;
    restoreScroll(y);
}

// The list read the pane last followed: a paint on the same read (a Back press) asks nothing.
let paneFollowed = null;

// The Strategies tab. A new list read repaints the tree and refreshes the editor open beside it;
// loading and errors go into the list column (`pane`), never over the editor's pane.
export const STRATEGIES_TAB = {
    loading: loadingStrategies,
    staleHost: () => split ? listStatus : undefined,
    paint: function () {
        paintStrategies();
        if (payloads.strategies !== paneFollowed) {
            paneFollowed = payloads.strategies;
            refreshStrategyEditor();
        }
    },
    pane: function () {
        return sections.strategies ? listColumn(sections.strategies) : null;
    },
    denied: lockStrategyEditor,
    path: "/api/strategies"
};
