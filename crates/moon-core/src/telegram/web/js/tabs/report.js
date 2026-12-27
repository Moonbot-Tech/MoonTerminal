// The Report tab owns the selected period, its in-memory copies and the two
// lists. Exports REPORT_TAB and mountReportChrome. Only the shell reads.

import { REPORT_POLL_MS } from "../core/api.js";
import { clear, el } from "../core/dom.js";
import { shortDate, yearOf } from "../core/format.js";
import { hapticSelection } from "../core/haptics.js";
import { tr, trf } from "../core/i18n.js";
import { current } from "../core/nav.js";
import { forgetRead, hasData, lastRaw, payloads, storeRead } from "../core/store.js";
import { pageVisible } from "../core/telegram.js";
import { button } from "../ui/button.js";
import { landscape, nav } from "../ui/header.js";
import { applyMoney } from "../ui/money.js";
import { setSpinning } from "../ui/pull.js";
import { emptyState } from "../ui/state.js";
import { selectClock } from "../ui/updated.js";
import { splitPane } from "./report-split.js";
import { onPageVisibility, onTabChange, reloadPane, restoreScroll, syncStale } from "./shell.js";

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
const copies = new Map();
let scope;
let split;
let expiry;

/** Discard every period alongside the shell's retained snapshot on access loss. */
function clearReports() {
    clearTimeout(expiry);
    copies.clear();
    scope = null;
    split?.stop();
    split = null;
    reportExpanded = false;
}

/** Never carry a scope or a period across a host that cannot attest it. */
function remember() {
    const data = payloads.report;
    const reusable = typeof data.scope === "string" && data.scope.length > 0
        && Number.isSafeInteger(data.valid_until_ms) && data.valid_until_ms > Date.now();
    if (scope !== data.scope || !reusable) copies.clear();
    scope = data.scope;
    clearTimeout(expiry);
    // A skewed device clock must not launch a tight loop of immediately expired reads.
    if (!reusable) return;
    copies.set(period, { data, raw: lastRaw.report });
    expire();
}

/** Recheck civil deadlines after a suspended WebView and before the shell selects a clock. */
function expire(reload = true) {
    clearTimeout(expiry);
    const copy = copies.get(period);
    if (!copy || !hasData.report) return;
    const remaining = copy.data.valid_until_ms - Date.now();
    if (remaining > 0) {
        expiry = setTimeout(expire, Math.min(remaining, 2147483647));
        return;
    }
    copies.delete(period);
    forgetRead("report");
    if (reload && current === "report" && pageVisible()) reloadPane("report", false);
}

/** Switch immediately to this period's own data and age, then refresh it silently. */
function choosePeriod(value, label) {
    if (value === period) return;
    hapticSelection();
    period = value;
    reportExpanded = false;
    paintPeriodPressed();
    clearTimeout(expiry);
    split?.stop();
    restoreScroll(0);
    reportBody.scrollTop = 0;
    const copy = copies.get(value);
    if (!copy || copy.data.scope !== scope || copy.data.valid_until_ms <= Date.now()) {
        copies.delete(value);
        reloadPane("report", false);
        return;
    }
    storeRead("report", copy.data, copy.raw);
    selectClock("report:" + value, tr("mini_tab_report") + " · " + tr(label));
    syncStale("report", null);
    paintReport(true);
    expire();
    reloadPane("report", true);
}

/** Keep all four choices mounted through loading and recoverable errors. */
function periodBar() {
    const bar = el("div", "segments");
    for (const [value, key] of PERIODS) {
        const option = button("", tr(key), () => choosePeriod(value, key));
        option.dataset.period = value;
        bar.appendChild(option);
    }
    return bar;
}

/** Reflect the current window without replacing the focused button. */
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

/** The host stamps the window in its own timezone. Keep its hours, even on a different device. */
function reportHero(data, withYear) {
    const total = data.total;
    const hero = el("div", "hero pane-summary");
    hero.appendChild(el("div", "report-label", tr("mini_report_total")));
    applyMoney(hero.appendChild(el("div")), "hero-value num", total.text, total.usdt);
    const edges = ["from", "to"].map(key => {
        const time = (data[key + "_text"] || "").match(/ \d\d:\d\d$/);
        return shortDate(data[key], withYear) + (time ? time[0] : "");
    });
    const facts = hero.appendChild(el("div", "report-facts"));
    facts.append(el("span", "", edges.filter(Boolean).join(" – ")), " · " + tr("mini_report_col_trades") + " ",
        el("b", "num", total.trades ?? total.orders));
    if (total.unknown_orders > 0) facts.append(" · " + trf("mini_report_unvalued_n", { n: total.unknown_orders }));
    return hero;
}

/** Share column widths across each list, leaving long names the remaining space. */
function reportTable(host, title, first, count, days = false) {
    const section = host.appendChild(el("div", "report-section"));
    section.appendChild(el("h2", "", tr(title)));
    const table = section.appendChild(el("table", days ? "day-table" : ""));
    const row = table.createTHead().insertRow();
    row.appendChild(el("th", "", tr(first)));
    if (count) row.appendChild(el("th", "", tr("mini_report_col_trades")));
    row.appendChild(el("th", "", "USDT"));
    return table.createTBody();
}

/** Preserve host rounding and distinguish zero from an unvalued amount. */
function reportRow(body, name, count, money) {
    const row = body.insertRow();
    row.appendChild(el("td", "report-name", name));
    if (count !== null) row.appendChild(el("td", "num", count ?? "—"));
    applyMoney(row.insertCell(), "num", money.text, money.usdt);
}

/** Exchanges follow absolute profit. Cores keep the host's section and natural order. */
function breakdown(host, data) {
    if (data.by_exchange?.length) {
        const body = reportTable(host, "mini_report_by_exchange", "mini_report_col_exchange", false);
        for (const row of sortedByMoney(data.by_exchange)) reportRow(body, row.name || row.key, null, row.money);
    }
    const cores = data.by_core || [];
    if (!cores.length) return;
    let body = reportTable(host, "mini_report_by_core", "mini_report_col_core", true);
    let lastSection;
    for (const [index, row] of cores.entries()) {
        if (!reportExpanded && index === MONEY_LIST_LIMIT) {
            body = body.parentElement.createTBody();
            body.className = "report-rest";
        }
        if (row.section && row.section !== lastSection) {
            lastSection = row.section;
            const section = body.insertRow().insertCell();
            section.colSpan = 3;
            section.className = "report-exchange";
            section.textContent = row.section;
        }
        reportRow(body, row.name || row.key, row.money.trades ?? row.money.orders, row.money);
    }
    if (!reportExpanded && cores.length > MONEY_LIST_LIMIT) {
        const more = button("show-more", trf("mini_show_all", { n: cores.length }), () => {
            reportExpanded = true;
            hapticSelection();
            body.classList.remove("report-rest");
            more.remove();
        });
        host.appendChild(more);
    }
}

/** Measure intrinsic figure widths, reserving a readable name column for the breakdown. */
function minimum(pane, days) {
    return Math.max(...Array.from(pane.querySelectorAll("table"), table => {
        const cells = table.tHead.rows[0].cells;
        return Array.from(cells).slice(1).reduce((sum, cell) => sum + cell.offsetWidth,
            (days ? table.querySelector(".report-name").firstElementChild.offsetWidth : 96)
                + 2 * parseFloat(getComputedStyle(table.parentElement).paddingLeft));
    }), 0);
}

/** Preserve both independent scroll offsets on polls, never on a period switch. */
function paintReport(reset = false) {
    const data = payloads.report;
    const scroll = reset ? [] : Array.from(reportBody.querySelectorAll(".report-list, .hero"), node => node.scrollTop);
    const top = reset ? 0 : reportBody.scrollTop;
    if (!data.total?.orders) {
        split?.stop();
        reportBody.replaceChildren(emptyState(tr("mini_empty_report")));
        return;
    }
    const withYear = [data.from, data.to].some(date => yearOf(date) && yearOf(date) !== String(new Date().getFullYear()));
    // Keep the separator mounted during a poll so focus and pointer capture survive.
    const reuse = !reset && data.days?.length > 1 && reportBody.querySelector(".report-split");
    const hero = reportHero(data, withYear);
    const lists = reuse || el("div", "report-lists");
    if (reuse) reportBody.firstChild.replaceWith(hero);
    else {
        split?.stop();
        reportBody.replaceChildren(hero, lists);
    }
    const groups = reuse ? lists.lastChild : el("div", "report-list");
    clear(groups);
    breakdown(groups, data);
    if (data.days?.length > 1) {
        const days = reuse ? lists.firstChild : el("div", "report-list");
        clear(days);
        const body = reportTable(days, "report_days", "report_date", true, true);
        for (const day of data.days) {
            reportRow(body, "", day.trades, day);
            body.lastChild.cells[0].appendChild(el("span", "num", shortDate(day.start, withYear)));
        }
        if (reuse) split.fit();
        else split = splitPane(lists, days, groups, "report", tr("report_days"), () => ({
            left: minimum(days, true), right: minimum(groups, false), start: 240
        }));
    } else lists.appendChild(groups);
    reportBody.scrollTop = top;
    reportBody.querySelectorAll(".report-list, .hero").forEach((node, i) => { node.scrollTop = scroll[i] || 0; });
}

// The Report tab: a period's report, read every REPORT_POLL_MS; loading and errors replace only
// its body, under the period bar.
export const REPORT_TAB = {
    paint: paintReport,
    /** The shell checks window scroll. Here the report or either split list can own it. */
    refresh() {
        if (reportBody.scrollTop || Array.from(reportBody.querySelectorAll(".report-list")).some(node => node.scrollTop))
            setSpinning(false);
    },
    afterRead: remember,
    revoke: clearReports,
    dropped: () => split?.stop(),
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
    reportPeriod.appendChild(periodBar());
    paintPeriodPressed();
    onPageVisibility(expire);
    onTabChange(name => { if (name === "report") expire(false); });
    // Choose the feedback column independently of its wrapping there, then fit the total.
    const feedback = document.querySelector(".cstack");
    const rail = new ResizeObserver(() => {
        if (!reportPeriod.offsetHeight) return;
        const room = nav.getBoundingClientRect().top - reportPeriod.getBoundingClientRect().bottom;
        const target = reportPeriod.querySelector("button").offsetHeight;
        const short = landscape.matches && room < 2 * target;
        reportBody.classList.toggle("short-rail", short);
        document.body.style.setProperty("--period-h", reportPeriod.offsetHeight + "px");
        const reserved = short || !document.getElementById("sheet").hidden ? 0 : feedback.offsetHeight;
        reportBody.classList.toggle("inline-total", landscape.matches && room - reserved < target);
    });
    rail.observe(feedback);
    rail.observe(reportPeriod);
    rail.observe(reportBody);
    rail.observe(nav);
    rail.observe(document.querySelector(".app-header-row"));
}
