// The closed trade sheet: the trade's tape chart and its details.
//
// Owns: one tape read per portrait sheet or selected landscape row.
// Exports: openTradeSheet, tradeDetails.
// Must not: outlive its sheet: the sheet token and the teardown stop it.

import { CHART_CATCHUP_MS, CHART_LOAD_TRIES, CHART_LOAD_WAIT_MS, CHART_TRANSIENT_TRIES, TRADE_RANGES } from "../../chart/constants.js";
import { tickList } from "../../chart/data.js";
import { chartArea, chartLegend, chartSkeleton, chartState, chartTransient } from "../../chart/frame.js";
import { dealMarks } from "../../chart/marks.js";
import { TickChart } from "../../chart/tick-chart.js";
import { api } from "../../core/api.js";
import { clear, el, svgEl } from "../../core/dom.js";
import { finiteNumber, fmtDuration, priceDecimals, sideClass, sideLabel, whenText } from "../../core/format.js";
import { hapticSelection } from "../../core/haptics.js";
import { pluralForm, tr, trf } from "../../core/i18n.js";
import { coinTarget } from "../market-link.js";
import { chartChips, pressChip } from "../../ui/chip.js";
import { detailLine } from "../../ui/detail-line.js";
import { applyMoney, tradePct } from "../../ui/money.js";
import { chartCloseButton, resetSheet, sheet, sheetHead, sheetToken, showSheet, whereOf } from "../../ui/sheet.js";
import { setSheetChart, setSheetTimer } from "./chart-slot.js";

/** The host's own clocks, so the sheet and the list agree. A close it could not time keeps its own
 * row: beside the exit for a closing order, last for a trade. */
export function tradeDetails(host, trade, data, closeByExit = false) {
    clear(host);
    var timed = !!trade.closed_clock_text;
    var entry = trade.entry_text || "—";
    var exit = trade.exit_text || "—";
    if (trade.opened_clock_text) entry += " · " + trade.opened_clock_text;
    if (timed) exit += " · " + trade.closed_clock_text;
    detailLine(host, tr("mini_trade_entry"), entry);
    detailLine(host, tr("mini_trade_exit"), exit);
    if (!timed && closeByExit) detailLine(host, tr("mini_trade_closed"), trade.closed_text);
    detailLine(host, tr("mini_trade_duration"), fmtDuration(trade.duration_secs));
    if (trade.volume_text) detailLine(host, tr("mini_trade_volume"), trade.volume_text);
    detailLine(host, tr("mini_trade_qty"), trade.qty_text);
    detailLine(host, tr("mini_trade_strategy"), trade.strategy || (trade.manual ? tr("mini_trade_manual") : "—"));
    if (data && data.exit_reason) detailLine(host, tr("mini_chart_exit_reason"), data.exit_reason);
    if (!timed && !closeByExit) detailLine(host, tr("mini_trade_closed"), trade.closed_text);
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

function sourceText(data, trade) {
    var bits = [];
    var name = tr("mini_chart_source_" + String(data.source || ""));
    if (name) bits.push(name);
    if (data.exchange && data.exchange !== trade.exchange) bits.push(data.exchange);
    return bits;
}

/** Only the modal and the one-pane fallback need an explicit close target. */
export function openTradeSheet(trade, inline, deselect) {
    hapticSelection();
    const token = inline ? null : resetSheet();
    const host = inline || sheet;
    let closeBtn;
    if (inline) {
        const head = host.appendChild(el("div", "sheet-head"));
        const top = head.appendChild(el("div", "order-top grow"));
        top.appendChild(el("span", "order-coin", trade.coin));
        top.appendChild(el("span", "badge order-side " + sideClass(trade.side), sideLabel(trade.side)));
        closeBtn = head.appendChild(chartCloseButton(deselect));
    } else {
        sheet.classList.add("chart-sheet");
        closeBtn = sheetHead(trade.coin, trade.side, whereOf(trade));
    }
    const head = host.querySelector(".sheet-head");
    head.classList.add("closed-detail");
    const body = host.appendChild(el("div", "closed-detail sheet-scroll"));
    const meta = inline ? el("div", "trade-meta") : head.querySelector(".trade-meta");
    const result = el("div", "sheet-result");
    const state = { range: "deal", data: null, tries: 0, transient: 0 };

    /** A refreshed row may now have a market or a valuation that was previously missing. */
    function renderSummary() {
        head.querySelector(".coin-btn")?.remove();
        if (trade.coin && trade.market && trade.core != null) {
            const link = coinTarget(head, trade.coin, trade.market, trade.core, tr("mini_tab_chart"));
            head.insertBefore(link, closeBtn);
        }
        if (inline) meta.textContent = whereOf(trade).join(" · ");
        const profit = el("span");
        applyMoney(profit, "hero-value num", trade.profit_text, trade.profit);
        result.replaceChildren(profit, tradePct(trade, "num"));
    }
    renderSummary();
    if (!inline) body.appendChild(result);
    // Fit the landscape plot and chips together before the scrollable details.
    const plot = inline ? body.appendChild(el("div", "tape-plot")) : body;
    var chips = chartChips(plot, TRADE_RANGES, "deal", function (key) {
        state.range = key;
        pressChip(chips, key);
        if (state.chart && state.data) {
            var span = tradeView(key, state.data);
            state.chart.setView(span[0], span[1]);
            provenance();
        }
    });
    var area = chartArea(plot);
    var legend = el("div", "chart-legend");
    legend.hidden = true;
    body.appendChild(legend);
    var source = el("div", "chart-provenance");
    body.appendChild(source);
    if (inline) body.append(result, meta);
    var details = el("div", "chart-details");
    body.appendChild(details);
    tradeDetails(details, trade, null);

    function provenance() {
        var data = state.data;
        if (!data || !state.chart) return;
        var bits = sourceText(data, trade);
        bits.push(trf("mini_chart_in_frame_" + pluralForm(state.chart.shown), { n: state.chart.shown }));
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
        chartState(area, tr("mini_chart_pending"), tr("mini_chart_pending_note"), null);
    }
    /** A detached selection and an old modal token both retire their pending reads. */
    function active() {
        return inline ? !state.stopped : token === sheetToken;
    }

    /** At most one timer belongs to each visible trade. */
    function later(ms) {
        state.timer = setTimeout(() => {
            if (!active()) return;
            if (!inline) setSheetTimer(null);
            fetchTicks();
        }, ms);
        if (!inline) setSheetTimer(state.timer);
    }

    /** Share the existing TickChart and its views without reloading on a range change. */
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
        state.chart = new TickChart(wrap, {
            ticks: function () { return ticks; },
            dp: priceDecimals(data.price_decimals),
            maxSpan: Math.max(600000, (data.to_ms - data.from_ms) || 0),
            hold: [data.open_ms, Math.max(data.open_ms, data.close_ms)],
            volume: volume,
            // Thinned prints would undercount the histogram, so without buckets it stays empty.
            noVolume: !volume && finiteNumber(data.thinned_ms) && data.thinned_ms > 0,
            live: false,
            tickTip: values => trf("mini_chart_tip", values),
            onView: provenance
        });
        if (inline) {
            // More can open over this canvas, so it cannot use the modal chart slot.
            state.theme = new MutationObserver(() => state.chart.draw());
            state.theme.observe(document.documentElement, { attributeFilter: ["data-scheme", "data-ui-scale"] });
        } else setSheetChart(state.chart);
        if (state.chart.opts.noVolume) wrap.appendChild(el("div", "no-buckets", tr("mini_chart_no_buckets")));
        // No order levels across a closed deal: only its two arrows and their connector, as
        // in the terminal; the prices stay in the details under the chart.
        state.chart.marks = dealMarks(long,
            finiteNumber(data.entry_price) ? { t: data.open_ms, price: data.entry_price } : null,
            finiteNumber(data.exit_price) ? { t: data.close_ms, price: data.exit_price } : null,
            { deal: "trade" });
        var span = tradeView(state.range, data);
        state.chart.setView(span[0], span[1]);
        chartLegend(legend, [
            { dot: true, color: "--tick-buy", key: "mini_chart_tick_buy" },
            { dot: true, color: "--tick-sell", key: "mini_chart_tick_sell" },
            { key: "mini_chart_deal_marks" }
        ]);
        const mark = svgEl("svg");
        mark.setAttribute("class", "deal-mark " + sideClass(trade.side));
        mark.setAttribute("viewBox", "0 0 28 12");
        mark.setAttribute("aria-hidden", "true");
        mark.appendChild(svgEl("path")).setAttribute("d", long
            ? "M0 10L4 2L8 10ZM20 2L24 10L28 2Z" : "M0 2L4 10L8 2ZM20 10L24 2L28 10Z");
        mark.appendChild(svgEl("path")).setAttribute("d", "M9 6H19");
        legend.lastChild.prepend(mark);
        provenance();
    }
    /** Access loss retires this view synchronously through the shell's revocation hook. */
    function fetchTicks() {
        api("/api/trade/ticks", { core: trade.core, rec_id: trade.rec_id || 0, new_rec_id: trade.new_rec_id || 0, range: state.range }).then(function (res) {
            if (!active()) return;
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
                state.times = data;
                tradeDetails(details, trade, data);
                catchingUp();
                later(Math.max(wait, CHART_CATCHUP_MS));
                return;
            }
            state.times = data;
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
    /** Keep the tape frame mounted while the read is pending. */
    function load() {
        chartSkeleton(area, ["80%", "60%", "70%"]);
        legend.hidden = true;
        source.textContent = tr("mini_chart_loading");
        fetchTicks();
    }
    if (!inline) showSheet(closeBtn);
    load();
    return {
        stop() {
            state.stopped = true;
            clearTimeout(state.timer);
            state.theme?.disconnect();
            state.chart?.destroy();
        },
        update(next) {
            trade = next;
            renderSummary();
            tradeDetails(details, trade, state.times);
            provenance();
        }
    };
}
