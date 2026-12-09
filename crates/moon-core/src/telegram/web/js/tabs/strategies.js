// The Strategies tab: strategies by core and folder, with their switches.
//
// Owns: nothing.
// Exports: STRATEGIES_TAB.
// Must not: send a command directly: commands.js does.

import { clear, el } from "../core/dom.js";
import { tr, trf } from "../core/i18n.js";
import { payloads } from "../core/store.js";
import { appendGroups, ensureCollapse, groupBy } from "../ui/group.js";
import { emptyState } from "../ui/state.js";
import { onOffPill } from "../ui/toggle.js";
import { commandBusy, runCommand } from "./commands.js";
import { coinTarget } from "./market-link.js";
import { refreshAction, restoreScroll, sections } from "./shell.js";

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

// Core header: "on N of M" checked strategies, muted at the right, and how many the core
// actually runs once it reports that (MoonBot 7.73 N12: checked is not running). A core
// that has not reported, or an older station without the field, adds nothing.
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
    var text = trf("mini_on_of", { on: on, total: total });
    if (reported) text += " · " + trf("mini_strategies_running", { n: running });
    return el("span", "count num hint", text);
}

// The pill is the core's confirmed checkbox; the sub lines say when the core reports the
// strategy running and when a change is unconfirmed. Unknown activity draws no marker.
function strategyRow(core, strategy, canControl) {
    var row = el("div", "row spread strategy-row");
    var body = el("div", "grow");
    var name = el("div", "name core-name", strategy.name || "");
    name.title = strategy.name || "";
    body.appendChild(name);
    if (strategy.active === true) {
        body.appendChild(el("div", "sub pos", "● " + tr("mini_strategy_running")));
    }
    if (strategy.pending === "pending") {
        body.appendChild(el("div", "sub", tr("mini_strategy_pending")));
    } else if (strategy.pending === "timed_out") {
        body.appendChild(el("div", "sub neg", tr("mini_strategy_timed_out")));
    }
    // The coins this strategy holds orders or positions on, each opening its market's chart.
    // An older station sends no list, and the line is left out.
    if (Array.isArray(strategy.coins)) {
        var coins = el("div", "coin-line");
        var coinCount = 0;
        var c;
        for (c = 0; c < strategy.coins.length; c++) {
            var ref = strategy.coins[c];
            if (!ref || !ref.coin || !ref.market) continue;
            if (!coinCount) coins.appendChild(el("span", "", tr("mini_coin_in_work")));
            coinTarget(coins, ref.coin, ref.market, core.core);
            coinCount += 1;
        }
        if (!coinCount) coins.appendChild(el("span", "", tr("mini_coin_none_in_work")));
        body.appendChild(coins);
    }
    row.appendChild(body);
    var on = strategy.checked === true;
    var waiting = strategy.pending === "pending";
    if (!canControl) {
        var shown = onOffPill(on, false, waiting);
        shown.setAttribute("aria-label", strategy.name || "");
        row.appendChild(shown);
        return row;
    }
    var chip = onOffPill(on, true, waiting, commandBusy);
    chip.setAttribute("aria-label", strategy.name || "");
    chip.addEventListener("click", function () {
        if (commandBusy || waiting) return;
        runCommand(null, "/api/strategy/toggle", { core: core.core, id: strategy.id, on: !on });
    });
    row.appendChild(chip);
    return row;
}

function strategyCoreBody(core, canControl) {
    var box = el("div", "strategy-core");
    var folders = Array.isArray(core.folders) ? core.folders : [];
    var i;
    var j;
    for (i = 0; i < folders.length; i++) {
        var folder = folders[i];
        var list = Array.isArray(folder.strategies) ? folder.strategies : [];
        if (!list.length) continue;
        var folderRow = el("div", "row section-row folder-row", folder.path ? folder.path : tr("mini_strategy_root"));
        if (folder.path) folderRow.title = folder.path;
        box.appendChild(folderRow);
        for (j = 0; j < list.length; j++) box.appendChild(strategyRow(core, list[j], canControl));
    }
    return box;
}

function paintStrategies() {
    var host = sections.strategies;
    var y = window.pageYOffset || 0;
    clear(host);
    var data = payloads.strategies || {};
    var cores = Array.isArray(data.cores) ? data.cores : [];
    var withRows = [];
    var i;
    for (i = 0; i < cores.length; i++) {
        if (strategiesOf(cores[i]).length) withRows.push(cores[i]);
    }
    if (!withRows.length) {
        host.appendChild(emptyState(tr("mini_empty_strategies"), refreshAction()));
        restoreScroll(y);
        return;
    }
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
            "name grow core-name",
            strategyGroupSummary
        );
    }
    restoreScroll(y);
}

// The Strategies tab.
export const STRATEGIES_TAB = { paint: paintStrategies, path: "/api/strategies" };
