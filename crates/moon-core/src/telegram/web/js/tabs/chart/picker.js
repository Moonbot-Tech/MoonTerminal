// The market picker: a core, then a search through its markets.
//
// Owns: the chosen core, the filters and the search's sequence.
// Exports: openMarketPicker.
// Must not: open a market itself: market-link.js does.

import { api } from "../../core/api.js";
import { clear, el } from "../../core/dom.js";
import { tr } from "../../core/i18n.js";
import { payloads } from "../../core/store.js";
import { activeTab } from "../../trade/prefs.js";
import { button } from "../../ui/button.js";
import { chartSheet, sheetOpen } from "../../ui/sheet.js";
import { emptyState, skeleton } from "../../ui/state.js";
import { openMarketTab } from "../market-link.js";

const SEARCH_WAIT_MS = 300;

let pickerCore = null;

let pickerSeq = 0;

let pickerTimer = null;

// The picker's filters, as moon-mobile's: an exchange ("" all) and the Spot / Futures boxes.
let pickerExchange = "";

const pickerKinds = { spot: true, futures: true };

/** The market picker: a core, then a search through that core's markets. */
export function openMarketPicker() {
    var t = activeTab();
    chartSheet(tr("mini_picker_title"), function (body) {
        var exchanges = body.appendChild(el("div", "picker-cores picker-exchanges"));
        exchanges.setAttribute("role", "group");
        exchanges.setAttribute("aria-label", tr("mini_picker_exchange"));
        var kinds = body.appendChild(el("div", "picker-cores picker-kinds"));
        kinds.setAttribute("role", "group");
        ["spot", "futures"].forEach(function (k) {
            var b = button("preset-chip" + (pickerKinds[k] ? " on" : ""), k === "spot" ? "Spot" : "Futures", function () {
                pickerKinds[k] = !pickerKinds[k];
                // Both off would show nothing: the other one comes back.
                if (!pickerKinds.spot && !pickerKinds.futures) pickerKinds[k === "spot" ? "futures" : "spot"] = true;
                Array.prototype.forEach.call(kinds.children, function (c) {
                    var on = pickerKinds[c.getAttribute("data-picker-kind")];
                    c.classList.toggle("on", on);
                    c.setAttribute("aria-pressed", on ? "true" : "false");
                });
                search();
            });
            b.setAttribute("aria-pressed", pickerKinds[k] ? "true" : "false");
            b.setAttribute("data-picker-kind", k);
            kinds.appendChild(b);
        });
        var chips = body.appendChild(el("div", "picker-cores"));
        chips.setAttribute("role", "group");
        chips.setAttribute("aria-label", tr("mini_picker_core"));
        var input = document.createElement("input");
        input.type = "search";
        input.setAttribute("autocomplete", "off");
        input.className = "settings-input picker-search";
        input.placeholder = tr("mini_picker_search");
        input.setAttribute("aria-label", tr("mini_picker_search"));
        input.setAttribute("data-picker-search", "");
        body.appendChild(input);
        var list = body.appendChild(el("div", "picker-list"));
        var cores = [];
        function hint(text, retry) {
            clear(list);
            list.appendChild(emptyState(text, retry ? { label: tr("mini_retry"), run: retry } : null));
        }
        function paintExchanges() {
            clear(exchanges);
            var names = [];
            cores.forEach(function (c) {
                var x = String(c.exchange || "");
                if (x && names.indexOf(x) < 0) names.push(x);
            });
            exchanges.hidden = names.length < 2;
            if (names.indexOf(pickerExchange) < 0) pickerExchange = "";
            [""].concat(names).forEach(function (x) {
                var on = x === pickerExchange;
                var b = button("preset-chip" + (on ? " on" : ""), x || tr("mini_picker_exchange_all"), function () {
                    pickerExchange = x;
                    var shown = cores.filter(function (c) { return !x || String(c.exchange || "") === x; });
                    if (!shown.some(function (c) { return c.id === pickerCore; })) pickerCore = shown.length ? shown[0].id : null;
                    paintExchanges();
                    paintCoreChips();
                    search();
                });
                b.setAttribute("aria-pressed", on ? "true" : "false");
                b.setAttribute("data-picker-exchange", x);
                exchanges.appendChild(b);
            });
        }
        function paintCoreChips() {
            clear(chips);
            cores.filter(function (c) { return !pickerExchange || String(c.exchange || "") === pickerExchange; }).forEach(function (c) {
                var on = c.id === pickerCore;
                var b = button("preset-chip picker-core" + (on ? " on" : ""), c.name || String(c.id), function () {
                    pickerCore = c.id;
                    paintCoreChips();
                    search();
                });
                b.setAttribute("aria-pressed", on ? "true" : "false");
                b.setAttribute("data-picker-core", String(c.id));
                chips.appendChild(b);
            });
        }
        function search() {
            if (pickerTimer) clearTimeout(pickerTimer);
            pickerTimer = null;
            var query = input.value.trim();
            pickerSeq += 1;
            var seq = pickerSeq;
            if (pickerCore == null) {
                hint(tr("mini_picker_no_cores"));
                return;
            }
            if (!query) {
                hint(tr("mini_picker_hint"));
                return;
            }
            clear(list);
            skeleton(list);
            var core = pickerCore;
            api("/api/markets/search", { core: core, query: query }).then(function (res) {
                if (seq !== pickerSeq || res.cancelled || !sheetOpen) return;
                if (!res.ok || !res.data || !Array.isArray(res.data.markets)) {
                    if (res.status === 404 && res.data && res.data.error === "market_unavailable") hint(tr("mini_trade_market_unavailable"), search);
                    else if (res.status === 404) hint(tr("mini_trade_missing"));
                    else hint(res.error || tr("mini_error_read"), search);
                    return;
                }
                var rows = res.data.markets.filter(function (x) {
                    return x && typeof x.market === "string" && x.market && pickerKinds[x.futures ? "futures" : "spot"];
                });
                if (!rows.length) {
                    hint(tr("mini_picker_empty"));
                    return;
                }
                clear(list);
                var card = list.appendChild(el("div", "card picker-card"));
                rows.forEach(function (x) {
                    var row = button("picker-row", "", function () {
                        openMarketTab({ coin: x.coin || x.market, market: x.market, core: core, futures: x.futures });
                    });
                    row.setAttribute("data-picker-market", x.market);
                    row.appendChild(el("span", "picker-coin", x.coin || x.market));
                    row.appendChild(el("span", "picker-market", x.market));
                    // The core each row trades on, as the reference's list names it.
                    var coreName = "";
                    cores.forEach(function (c) { if (c.id === core) coreName = c.name || String(c.id); });
                    row.appendChild(el("span", "picker-core-name", coreName));
                    row.appendChild(el("span", "market-tab-kind", x.futures ? "F" : "S"));
                    card.appendChild(row);
                });
            });
        }
        input.addEventListener("input", function () {
            if (pickerTimer) clearTimeout(pickerTimer);
            pickerTimer = setTimeout(search, SEARCH_WAIT_MS);
        });
        function withCores(list0) {
            cores = list0.filter(function (c) { return c && Number.isSafeInteger(c.id); });
            if (pickerCore == null || !cores.some(function (c) { return c.id === pickerCore; })) {
                pickerCore = t && cores.some(function (c) { return c.id === t.c; }) ? t.c : (cores.length ? cores[0].id : null);
            }
            paintExchanges();
            paintCoreChips();
            search();
        }
        var known = payloads.cores && Array.isArray(payloads.cores.cores) ? payloads.cores.cores : null;
        if (known) {
            withCores(known);
        } else {
            skeleton(list);
            api("/api/cores", {}).then(function (res) {
                if (res.cancelled || !sheetOpen) return;
                if (!res.ok || !res.data || !Array.isArray(res.data.cores)) {
                    hint(res.error || tr("mini_error_read"), openMarketPicker);
                    return;
                }
                withCores(res.data.cores);
            });
        }
    });
}
