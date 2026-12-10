// The closed trade sheet: the trade's tape chart and its details.
//
// Owns: nothing beyond the sheet's own read, held in chart-slot.js.
// Exports: openTradeSheet, tradeDetails.
// Must not: outlive its sheet: the sheet token and the teardown stop it.

import { CHART_CATCHUP_MS, CHART_LOAD_TRIES, CHART_LOAD_WAIT_MS, CHART_TRANSIENT_TRIES, TRADE_RANGES } from "../../chart/constants.js";
import { tickList } from "../../chart/data.js";
import { chartArea, chartLegend, chartSkeleton, chartState, chartTransient } from "../../chart/frame.js";
import { dealMarks } from "../../chart/marks.js";
import { TickChart } from "../../chart/tick-chart.js";
import { api } from "../../core/api.js";
import { clear, el } from "../../core/dom.js";
import { clockAt, finiteNumber, fmtDuration, priceDecimals, whenText } from "../../core/format.js";
import { hapticSelection } from "../../core/haptics.js";
import { pluralForm, tr, trf } from "../../core/i18n.js";
import { chartChips, pressChip } from "../../ui/chip.js";
import { detailLine } from "../../ui/detail-line.js";
import { applyMoney, tradePct } from "../../ui/money.js";
import { resetSheet, sheet, sheetHead, sheetToken, showSheet, whereOf } from "../../ui/sheet.js";
import { setSheetChart, setSheetTimer, sheetChart, sheetTimer } from "./chart-slot.js";

// Closed-trade rows: entry and exit with their times once the tape answered, the hold, entry
// volume when the DTO has it, quantity, strategy, and the exit reason when the report has one.
export function tradeDetails(host, trade, data) {
    clear(host);
    var timed = !!(data && finiteNumber(data.open_ms) && finiteNumber(data.close_ms) && data.close_ms > 0);
    var entry = trade.entry_text || "—";
    var exit = trade.exit_text || "—";
    if (timed) {
        entry += " · " + clockAt(data.open_ms);
        exit += " · " + clockAt(data.close_ms);
    }
    detailLine(host, tr("mini_trade_entry"), entry);
    detailLine(host, tr("mini_trade_exit"), exit);
    detailLine(host, tr("mini_trade_duration"), fmtDuration(trade.duration_secs));
    if (trade.volume_text) detailLine(host, tr("mini_trade_volume"), trade.volume_text);
    detailLine(host, tr("mini_trade_qty"), trade.qty_text);
    detailLine(host, tr("mini_trade_strategy"), trade.strategy || (trade.manual ? tr("mini_trade_manual") : "—"));
    if (data && data.exit_reason) detailLine(host, tr("mini_chart_exit_reason"), data.exit_reason);
    if (!timed) detailLine(host, tr("mini_trade_closed"), trade.closed_text);
}

// The initial window of a closed trade for a range chip.
function tradeView(range, data) {
    var open = data.open_ms;
    var close = Math.max(data.close_ms, open);
    if (range === "30") return [open - 30000, open + 30000];
    if (range === "300") {
        var mid = (open + close) / 2;
        return [mid - 300000, mid + 300000];
    }
    var pad = Math.max(10000, (close - open) * 0.2);
    return [open - pad, close + pad];
}

function sourceText(data) {
    var bits = [];
    var name = tr("mini_chart_source_" + String(data.source || ""));
    if (name) bits.push(name);
    if (data.exchange) bits.push(data.exchange);
    return bits;
}

// Closed trade: the result, the tick chart of the deal and the trade's details. The range
// chips only move the view: the tape is fetched once for open-5 min .. close+5 min.
export function openTradeSheet(trade) {
    if (!sheet) return;
    hapticSelection();
    var token = resetSheet();
    sheet.classList.add("chart-sheet");
    var closeBtn = sheetHead(trade.coin, trade.side, whereOf(trade));
    var result = el("div", "row spread sheet-result");
    var profit = el("span", "");
    applyMoney(profit, "hero-value num", trade.profit_text, trade.profit);
    result.appendChild(profit);
    result.appendChild(tradePct(trade, "num"));
    sheet.appendChild(result);
    var state = { range: "deal", data: null, tries: 0, transient: 0 };
    var chips = chartChips(sheet, TRADE_RANGES, "deal", function (key) {
        state.range = key;
        pressChip(chips, key);
        if (sheetChart && state.data) {
            var span = tradeView(key, state.data);
            sheetChart.setView(span[0], span[1]);
            provenance();
        }
    });
    var area = chartArea(sheet);
    var legend = el("div", "chart-legend");
    legend.hidden = true;
    sheet.appendChild(legend);
    var source = el("div", "chart-provenance");
    sheet.appendChild(source);
    var details = el("div", "chart-details");
    sheet.appendChild(details);
    tradeDetails(details, trade, null);

    function provenance() {
        var data = state.data;
        if (!data || !sheetChart) return;
        var bits = sourceText(data);
        bits.push(trf("mini_chart_in_frame_" + pluralForm(sheetChart.shown), { n: sheetChart.shown }));
        bits.push(tr("mini_chart_dot_size"));
        if (finiteNumber(data.thinned_ms) && data.thinned_ms > 0) bits.push(tr("mini_chart_thinned"));
        source.textContent = bits.join(" · ");
    }
    function failed() {
        legend.hidden = true;
        source.textContent = "";
        chartState(area, tr("mini_chart_error"), tr("mini_chart_error_note"), function () {
            state.tries = 0;
            state.transient = 0;
            load();
        });
    }
    // The source is behind (recorder catch-up, a refused host, a core reconnecting).
    function catchingUp() {
        legend.hidden = true;
        source.textContent = "";
        chartState(area, tr("mini_chart_catchup"), tr("mini_chart_catchup_note"), null);
    }
    // One pending read per sheet; a newer sheet's token cancels it.
    function later(ms) {
        if (sheetTimer) clearTimeout(sheetTimer);
        setSheetTimer(setTimeout(function () {
            setSheetTimer(null);
            if (token === sheetToken) fetchTicks();
        }, ms));
    }
    function draw(data) {
        state.data = data;
        clear(area);
        var wrap = el("div", "chart-wrap");
        area.appendChild(wrap);
        var ticks = tickList(data.ticks);
        var long = trade.side !== "sell";
        var volume = Array.isArray(data.volume) && finiteNumber(data.volume_bucket_ms) && data.volume_bucket_ms > 0
            ? { width: data.volume_bucket_ms, rows: data.volume }
            : null;
        setSheetChart(new TickChart(wrap, {
            ticks: function () { return ticks; },
            dp: priceDecimals(data.price_decimals),
            maxSpan: Math.max(600000, (data.to_ms - data.from_ms) || 0),
            hold: [data.open_ms, Math.max(data.open_ms, data.close_ms)],
            volume: volume,
            // Thinned prints would undercount the histogram, so without buckets it stays empty.
            noVolume: !volume && finiteNumber(data.thinned_ms) && data.thinned_ms > 0,
            live: false,
            onView: provenance
        }));
        // No order levels across a closed deal: only its two arrows and their connector, as
        // in the terminal; the prices stay in the details under the chart.
        sheetChart.marks = dealMarks(long,
            finiteNumber(data.entry_price) ? { t: data.open_ms, price: data.entry_price } : null,
            finiteNumber(data.exit_price) ? { t: data.close_ms, price: data.exit_price } : null,
            { deal: "trade" });
        var span = tradeView(state.range, data);
        sheetChart.setView(span[0], span[1]);
        chartLegend(legend, [
            { dot: true, color: "--tick-buy", key: "mini_chart_tick_buy" },
            { dot: true, color: "--tick-sell", key: "mini_chart_tick_sell" },
            { key: "mini_chart_deal_marks" }
        ]);
        provenance();
    }
    function fetchTicks() {
        api("/api/trade/ticks", { core: trade.core, rec_id: trade.rec_id || 0, new_rec_id: trade.new_rec_id || 0, range: state.range }).then(function (res) {
            if (token !== sheetToken) return;
            // A command or tab reload dropped the queued read; the sheet still wants it.
            // Nothing reached the server, so it is never counted as a failure.
            if (res.cancelled) {
                later(CHART_LOAD_WAIT_MS);
                return;
            }
            if (!res.ok || !res.data) {
                // Busy, a late reply or a dropped connection: try a few more times on the
                // sheet's own cadence before calling it a failure.
                if (chartTransient(res) && state.transient < CHART_TRANSIENT_TRIES) {
                    state.transient += 1;
                    later(CHART_LOAD_WAIT_MS * 2);
                    return;
                }
                failed();
                return;
            }
            state.transient = 0;
            var data = res.data;
            var wait = finiteNumber(data.retry_in_ms) && data.retry_in_ms > 0 ? data.retry_in_ms : CHART_LOAD_WAIT_MS;
            if (data.state === "loading") {
                state.tries += 1;
                if (state.tries >= CHART_LOAD_TRIES) {
                    // Still queued: say so and keep asking slowly, never a hard error.
                    catchingUp();
                    later(CHART_CATCHUP_MS);
                    return;
                }
                later(wait);
                return;
            }
            if (data.state === "catching_up") {
                tradeDetails(details, trade, data);
                catchingUp();
                later(Math.max(wait, CHART_CATCHUP_MS));
                return;
            }
            tradeDetails(details, trade, data);
            if (data.state === "ok") {
                draw(data);
                return;
            }
            source.textContent = "";
            if (data.state === "no_tape") {
                chartState(area, tr("mini_chart_no_tape"), tr("mini_chart_no_tape_note"), null);
            } else if (data.state === "archive_pending") {
                chartState(area, tr("mini_chart_archive"), finiteNumber(data.retry_at_ms)
                    ? trf("mini_chart_archive_note", { time: whenText(data.retry_at_ms) }) : null, null);
            } else {
                failed();
            }
        });
    }
    function load() {
        chartSkeleton(area);
        legend.hidden = true;
        source.textContent = tr("mini_chart_loading");
        fetchTicks();
    }
    showSheet(closeBtn);
    load();
}
