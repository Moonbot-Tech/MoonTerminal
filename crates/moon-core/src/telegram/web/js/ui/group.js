// Grouped lists with collapsible heads (Cores, Orders, Strategies).
//
// Owns: which groups are folded, and which of those the user folded or opened.
// Exports: groupBy, ensureCollapse, appendGroups, coreProblem, anyGroupOpen, collapseOpenGroups.
// Must not: know a tab's rows: the caller passes the row builder and the summary.

import { el } from "../core/dom.js";
import { hapticSelection } from "../core/haptics.js";
import { fullName } from "./name.js";

const collapse = { cores: {}, orders: {}, strategies: {} };

const collapseUser = { cores: {}, orders: {}, strategies: {} };

export function groupBy(items, keyFn) {
    var order = [];
    var map = {};
    var i;
    for (i = 0; i < items.length; i++) {
        var key = keyFn(items[i]);
        var slot = "k:" + key;
        if (!Object.prototype.hasOwnProperty.call(map, slot)) {
            map[slot] = [];
            order.push(key);
        }
        map[slot].push(items[i]);
    }
    var groups = [];
    for (i = 0; i < order.length; i++) {
        groups.push({ key: order[i], items: map["k:" + order[i]] });
    }
    return groups;
}

export function coreProblem(core) {
    return !core || core.conn !== "ready" || !!core.fault;
}

function groupKeyOf(item, keyFn) {
    if (typeof keyFn === "function") return String(keyFn(item) || "");
    return item && item.exchange ? String(item.exchange) : "";
}

// Every pane's groups start collapsed, including on a later refresh. A group the
// user has toggled keeps that choice while the popup stays open.
export function ensureCollapse(pane, items, keyFn) {
    var groups = groupBy(items, function (item) { return groupKeyOf(item, keyFn); });
    var i;
    for (i = 0; i < groups.length; i++) {
        var slot = "k:" + groups[i].key;
        if (collapseUser[pane][slot]) continue;
        collapse[pane][slot] = true;
    }
}

export function appendGroups(parent, pane, items, isProblem, renderRow, repaint, keyFn, labelFn, nameClass, summaryFn) {
    var groups = groupBy(items, function (item) { return groupKeyOf(item, keyFn); });
    var g;
    for (g = 0; g < groups.length; g++) {
        var group = groups[g];
        // The server already sends rows by exchange section, then by name.
        var ordered = group.items;
        var problems = 0;
        var j;
        for (j = 0; j < ordered.length; j++) {
            if (isProblem(ordered[j])) problems += 1;
        }
        var slot = "k:" + group.key;
        var collapsed = !!collapse[pane][slot];
        var card = el("div", "card");
        var head = document.createElement("button");
        head.type = "button";
        // A core-name header wraps its title, so its chevron and figures sit on the first line.
        head.className = (" " + (nameClass || "") + " ").indexOf(" core-name ") !== -1 ? "row group-head core-head" : "row group-head";
        head.setAttribute("aria-expanded", collapsed ? "false" : "true");
        var title = group.key;
        if (typeof labelFn === "function" && group.items.length) title = labelFn(group.items[0]);
        head.appendChild(el("span", "chev", collapsed ? "\u25B8" : "\u25BE"));
        if ((" " + (nameClass || "") + " ").indexOf(" core-full ") !== -1) {
            head.appendChild(fullName(el("span", nameClass, ""), title));
        } else {
            head.appendChild(el("span", nameClass || "name grow", title || ""));
        }
        var summary = typeof summaryFn === "function" ? summaryFn(ordered) : null;
        if (summary) head.appendChild(summary);
        else {
            head.appendChild(el("span", "count num", String(ordered.length)));
            if (problems > 0) head.appendChild(el("span", "num neg", String(problems)));
        }
        (function (key) {
            head.addEventListener("click", function () {
                hapticSelection();
                collapse[pane][key] = !collapse[pane][key];
                collapseUser[pane][key] = true;
                repaint();
            });
        })(slot);
        card.appendChild(head);
        if (!collapsed) {
            for (j = 0; j < ordered.length; j++) card.appendChild(renderRow(ordered[j]));
        }
        parent.appendChild(card);
    }
}

/** Return whether a Cores, Orders, or Strategies exchange/core group is expanded. */
export function anyGroupOpen() {
    var panes = ["cores", "orders", "strategies"];
    var p;
    var slot;
    for (p = 0; p < panes.length; p++) {
        var map = collapse[panes[p]];
        for (slot in map) {
            if (Object.prototype.hasOwnProperty.call(map, slot) && !map[slot]) return true;
        }
    }
    return false;
}

/** Collapse open Cores, Orders, and Strategies groups and retain that popup-local choice. */
export function collapseOpenGroups() {
    var panes = ["cores", "orders", "strategies"];
    var p;
    var slot;
    for (p = 0; p < panes.length; p++) {
        var pane = panes[p];
        var map = collapse[pane];
        for (slot in map) {
            if (!Object.prototype.hasOwnProperty.call(map, slot) || map[slot]) continue;
            map[slot] = true;
            collapseUser[pane][slot] = true;
        }
    }
}
