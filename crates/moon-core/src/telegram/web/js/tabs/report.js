// The Report tab: the period bar, the day table and the money lists.
//
// Owns: the period and whether a money list is expanded.
// Exports: REPORT_TAB and mountReportChrome.
// Must not: read by itself: the shell reads through REPORT_TAB.

import { REPORT_POLL_MS } from "../core/api.js";
import { clear, el } from "../core/dom.js";
import { shortDate, yearOf } from "../core/format.js";
import { hapticSelection } from "../core/haptics.js";
import { tr } from "../core/i18n.js";
import { payloads } from "../core/store.js";
import { button } from "../ui/button.js";
import { applyMoney } from "../ui/money.js";
import { emptyState } from "../ui/state.js";
import { paneBody, reloadPane, restoreScroll } from "./shell.js";

const PERIODS = [
    ["today", "mini_period_today"],
    ["yesterday", "mini_period_yesterday"],
    ["month", "mini_period_month"],
    ["last_month", "mini_period_lastmonth"]
];

let period = "today";

let reportPeriod = null;

let reportBody = null;

let reportExpanded = false;

const MONEY_LIST_LIMIT = 8;

// One row per day, oldest first, the same figures the chat report's day table shows.
function dayTable(data, days) {
    var card = el("div", "card day-card");
    card.appendChild(el("h2", "card-title", tr("report_days")));
    if (data.from_text && data.to_text) {
        card.appendChild(el("p", "day-window num", data.from_text + " — " + data.to_text));
    }
    var table = el("table", "day-table");
    var head = el("tr", "");
    head.appendChild(el("th", "", tr("report_date")));
    head.appendChild(el("th", "right", "USDT"));
    head.appendChild(el("th", "right", tr("report_trades")));
    var thead = el("thead", "");
    thead.appendChild(head);
    table.appendChild(thead);
    var body = el("tbody", "");
    var i;
    for (i = 0; i < days.length; i++) {
        var day = days[i] || {};
        var row = el("tr", "");
        row.appendChild(el("td", "num", day.start || ""));
        var money = el("td", "");
        applyMoney(money, "right num", day.text, day.usdt);
        row.appendChild(money);
        row.appendChild(el("td", "right num", String(typeof day.trades === "number" ? day.trades : 0)));
        body.appendChild(row);
    }
    table.appendChild(body);
    card.appendChild(table);
    return card;
}

function periodBar() {
    var bar = el("div", "segments");
    var i;
    for (i = 0; i < PERIODS.length; i++) {
        (function (value, key) {
            var button = document.createElement("button");
            button.type = "button";
            button.className = value === period ? "active" : "";
            button.textContent = tr(key);
            button.setAttribute("data-period", value);
            button.setAttribute("aria-pressed", value === period ? "true" : "false");
            button.addEventListener("click", function () {
                if (value === period) return;
                period = value;
                reportExpanded = false;
                hapticSelection();
                paintPeriodPressed();
                reloadPane("report", false);
            });
            bar.appendChild(button);
        })(PERIODS[i][0], PERIODS[i][1]);
    }
    return bar;
}

function paintPeriodPressed() {
    if (!reportPeriod) return;
    var nodes = reportPeriod.querySelectorAll("button");
    var i;
    for (i = 0; i < nodes.length; i++) {
        var on = nodes[i].getAttribute("data-period") === period;
        nodes[i].className = on ? "active" : "";
        nodes[i].setAttribute("aria-pressed", on ? "true" : "false");
    }
}

function moneySize(row) {
    var usdt = row && row.money && row.money.usdt;
    return typeof usdt === "number" && usdt === usdt ? Math.abs(usdt) : -1;
}

// Largest amount first, unvalued rows last. The source order breaks ties.
function sortedByMoney(rows) {
    var copy = rows.map(function (row, index) { return { row: row, index: index }; });
    copy.sort(function (a, b) {
        return moneySize(b.row) - moneySize(a.row) || a.index - b.index;
    });
    return copy.map(function (item) { return item.row; });
}

// opts: nameClass, sort (by |usdt|), limit (rows before "show all"), meta (row -> text).
function appendMoneyList(host, label, rows, opts) {
    if (!Array.isArray(rows) || !rows.length) return;
    opts = opts || {};
    var list = opts.sort ? sortedByMoney(rows) : rows;
    var cut = opts.limit && !reportExpanded && list.length > opts.limit ? opts.limit : list.length;
    var card = el("div", "card");
    card.appendChild(el("h2", "card-title", label));
    var i;
    var lastSection = null;
    for (i = 0; i < cut; i++) {
        var row = list[i];
        // Per-core rows carry their exchange section and arrive grouped by it.
        if (typeof row.section === "string" && row.section !== lastSection) {
            lastSection = row.section;
            card.appendChild(el("div", "row section-row", row.section));
        }
        var line = el("div", "row spread");
        var left = el("div", "grow");
        var name = el("div", opts.nameClass || "name", row.name || row.key || "");
        name.title = row.name || row.key || "";
        left.appendChild(name);
        var metaText = typeof opts.meta === "function" ? opts.meta(row) : "";
        if (metaText) left.appendChild(el("div", "row-meta", metaText));
        line.appendChild(left);
        var money = row.money || {};
        var val = el("span", "");
        applyMoney(val, "num money-col", money.text, money.usdt);
        line.appendChild(val);
        card.appendChild(line);
    }
    if (cut < list.length) {
        card.appendChild(button("show-more", tr("mini_show_all").replace("{n}", String(list.length)), function () {
            reportExpanded = true;
            hapticSelection();
            paintReport();
        }));
    }
    host.appendChild(card);
}

// The year is shown when the range spans two years or is not the current one.
function reportRange(data) {
    var fromYear = yearOf(data.from);
    var toYear = yearOf(data.to);
    var thisYear = String(new Date().getFullYear());
    var withYear = !!((fromYear && toYear && fromYear !== toYear)
        || (fromYear && fromYear !== thisYear) || (toYear && toYear !== thisYear));
    var from = shortDate(data.from, withYear);
    var to = shortDate(data.to, withYear);
    return !to || from === to ? from : from + "\u2013" + to;
}

function coreOrdersMeta(row) {
    var n = row.money && row.money.orders;
    return typeof n === "number" ? tr("mini_report_core_orders").replace("{n}", String(n)) : "";
}

function paintReport() {
    var host = paneBody("report");
    var y = window.pageYOffset || 0;
    clear(host);
    var data = payloads.report || {};
    var total = data.total || {};
    var orders = typeof total.orders === "number" ? total.orders : 0;
    if (!orders) {
        host.appendChild(emptyState(tr("mini_empty_report")));
        restoreScroll(y);
        return;
    }
    var hero = el("div", "card hero pane-summary");
    hero.appendChild(el("p", "label", tr("mini_report_total")));
    var big = el("p", "");
    applyMoney(big, "hero-value num", total.text, total.usdt);
    hero.appendChild(big);
    var bits = [];
    var range = reportRange(data);
    if (range) bits.push(range);
    bits.push(tr("mini_report_orders") + ": " + orders);
    if (total.unknown_orders > 0) {
        bits.push(tr("mini_report_unvalued_n").replace("{n}", String(total.unknown_orders)));
    }
    hero.appendChild(el("p", "hero-sub num", bits.join(" \u00B7 ")));
    host.appendChild(hero);
    var days = Array.isArray(data.days) ? data.days : [];
    // A one-day window (today, yesterday) has one row that only repeats the total above.
    if (days.length > 1) host.appendChild(dayTable(data, days));
    appendMoneyList(host, tr("mini_report_by_exchange"), data.by_exchange, { sort: true });
    appendMoneyList(host, tr("mini_report_by_core"), data.by_core, {
        nameClass: "name core-name",
        limit: MONEY_LIST_LIMIT,
        meta: coreOrdersMeta
    });
    restoreScroll(y);
}

// The Report tab: a period's report, read every REPORT_POLL_MS; loading and errors replace only
// its body, under the period bar.
export const REPORT_TAB = {
    paint: paintReport,
    path: "/api/report",
    body: function () { return { period: period }; },
    clock: function () { return [period, tr(PERIODS.find(function (p) { return p[0] === period; })[1])]; },
    pollMs: REPORT_POLL_MS,
    pane: function () { return reportBody; }
};

/** Put the period bar over the report; the shell's loading and errors replace only its body. */
export function mountReportChrome() {
    reportPeriod = document.getElementById("report-period");
    reportBody = document.getElementById("report-body");
    if (reportPeriod) reportPeriod.appendChild(periodBar());
}
