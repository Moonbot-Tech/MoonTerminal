// The open order sheet: its live chart, its levels and its actions.
//
// Owns the selected identity and its poll. Export openOrderSheet, selectedOrder and the list hooks.
// Must not: outlive its sheet: the sheet token and the teardown stop it.

import { CHART_CLOSING_TRIES, CHART_LOAD_WAIT_MS, CHART_POLL_MS, CHART_SLOW_POLL_MS, CHART_TRANSIENT_TRIES, LIVE_MAX_SPAN_MS, LIVE_SPANS } from "../../chart/constants.js";
import { mergeRing } from "../../chart/data.js";
import { chartArea, chartLegend, chartLevels, chartSkeleton, chartState, chartTransient, hasLevel, levelColor, setLiveTag } from "../../chart/frame.js";
import { dealMarks } from "../../chart/marks.js";
import { TickChart } from "../../chart/tick-chart.js";
import { api } from "../../core/api.js";
import { clear, el } from "../../core/dom.js";
import { clockAt, finiteNumber, priceDecimals, signClass } from "../../core/format.js";
import { hapticSelection } from "../../core/haptics.js";
import { tr, trf } from "../../core/i18n.js";
import { current } from "../../core/nav.js";
import { hasData, payloads } from "../../core/store.js";
import { pageVisible } from "../../core/telegram.js";
import { button, chartIcon } from "../../ui/button.js";
import { chartChips, pressChip } from "../../ui/chip.js";
import { applyMoney, tradePct } from "../../ui/money.js";
import { onSheetReset, resetSheet, sheet, sheetHead, sheetToken, showSheet, whereOf } from "../../ui/sheet.js";
import { openMarketTab } from "../market-link.js";
import { orderActions, syncPanicRows } from "../order-actions.js";
import { selectTab } from "../shell.js";
import { setLiveSheet, setSheetChart, sheetChart } from "./chart-slot.js";
import { tradeDetails } from "./trade-sheet.js";

let selection = null;
let listTime = null;

/** Keep the highlight tied to the exact order, including a wide uid sent as text. */
export function selectedOrder() {
    return selection?.key;
}

/** Forget the list's price timestamp along with the shell's revoked snapshot. */
export function revokeOrderList() {
    listTime = null;
}

/** Refresh authority even on byte-identical reads. No new read is made before a command. */
export function syncOrderSheet() {
    listTime = clockAt(Date.now());
    var data = payloads.orders;
    syncPanicRows(data.orders || []);
    selection?.read(data);
}

onSheetReset(function () {
    if (!selection) return;
    selection = null;
    document.querySelector(".order-row.selected-row")?.classList.remove("selected-row");
});

/** One signed value and its label, with no synthetic price when the snapshot has none. */
function liveDetail(host, label, value, tone) {
    var line = el("div", "row spread");
    line.appendChild(el("span", "k", label));
    line.appendChild(el("span", "num" + (tone ? " " + tone : ""), value == null || value === "" ? "—" : value));
    host.appendChild(line);
}

/** Live PnL, a tick chart and the order's own actions or the read-only chat notice. */
export function openOrderSheet(order, data, frozen) {
    if (!sheet) return;
    hapticSelection();
    var token = resetSheet();
    sheet.classList.add("chart-sheet");
    var live = {
        timer: null,
        inflight: false,
        stopped: false,
        frozen: false,
        ring: frozen?.ring || [],
        last: frozen?.last ?? null,
        lastPriceTime: frozen?.lastPriceTime,
        hold: frozen?.hold || null,
        estimate: frozen?.estimate || order,
        transient: 0,
        offset: 0,
        okAt: 0,
        closingTries: frozen?.closingTries || 0,
        span: frozen?.span || 300000,
        data: null,
        poll: poll
    };
    setLiveSheet(live);
    var closeBtn = sheetHead((order.coin || "") + (order.emulator ? " (E)" : ""), order.side, whereOf(order));
    var toolbar = el("div", "order-toolbar");
    var compactCore = el("div", "compact-core", order.core_name);
    compactCore.title = order.core_name || "";
    sheet.querySelector(".sheet-head .grow").appendChild(compactCore);
    closeBtn.before(toolbar);
    var toggle = toolbar.appendChild(button("order-details-toggle", tr("mini_details"), function () {
        var visible = sheet.querySelector(".sheet-scroll").classList.toggle("show-details");
        toggle.textContent = tr(visible ? "mini_tab_chart" : "mini_details");
        if (visible) toggle.prepend(chartIcon("next"));
        toggle.setAttribute("aria-expanded", String(visible));
        sheet.querySelector(".sheet-scroll").scrollTop = 0;
    }));
    toggle.setAttribute("aria-expanded", "false");
    if (order.market && order.coin) {
        toolbar.appendChild(button("order-chart", tr("mini_tab_chart"), function () {
            openMarketTab({ coin: order.coin, market: order.market, core: order.core });
        }));
    }
    var banner = el("div", "chart-banner");
    banner.hidden = true;
    sheet.appendChild(banner);
    var hero = el("div", "row spread sheet-result chart-hero");
    var pnl = el("span", "");
    hero.appendChild(pnl);
    var change = hero.appendChild(el("span", "num"));
    var compact = sheet.querySelector(".order-top").appendChild(el("span", "compact-result"));
    /** Keep the last actual estimate when closing replies omit the live fields. */
    function paintEstimate(d) {
        var estimate = live.estimate;
        if (d.pnl_text || d.change_text) {
            estimate = live.estimate = {
                pnl_text: d.pnl_text || estimate.pnl_text,
                pnl_sign: d.pnl_text ? d.pnl_sign : estimate.pnl_sign,
                change_text: d.change_text || estimate.change_text,
                change_pct: d.change_text ? d.change_pct ?? d.pnl_sign : estimate.change_pct
            };
        }
        applyMoney(pnl, "hero-value num", estimate.pnl_text || "—", estimate.pnl_sign);
        change.textContent = estimate.change_text || (order.to_entry_text ? tr("mini_orders_to_entry") + " " + order.to_entry_text : "");
        change.className = "num " + (estimate.change_text ? signClass(estimate.change_pct) : "hint");
        compact.textContent = pnl.textContent;
        compact.className = "compact-result " + signClass(estimate.pnl_sign);
    }
    paintEstimate(live.estimate);
    var tag = el("span", "live-tag");
    hero.appendChild(tag);
    sheet.appendChild(hero);
    var follow = button("chart-chip chart-follow on", tr("mini_chart_follow"), function () {
        if (!sheetChart) return;
        sheetChart.follow = true;
        sheetChart.anchor(sheetChart.view.to - sheetChart.view.from);
        sheetChart.fitY();
        sheetChart.draw();
        syncFollow();
    });
    follow.setAttribute("aria-pressed", "true");
    var chips = chartChips(sheet, LIVE_SPANS, "300", function (key) {
        live.span = +key * 1000;
        pressChip(chips, key);
        if (!sheetChart) return;
        if (live.frozen) {
            var end = sheetChart.view.to;
            sheetChart.setView(end - live.span, end);
            return;
        }
        sheetChart.follow = true;
        sheetChart.anchor(live.span);
        sheetChart.fitY();
        sheetChart.draw();
        syncFollow();
    }, follow);
    var area = chartArea(sheet);
    var legend = el("div", "chart-legend");
    legend.hidden = true;
    sheet.appendChild(legend);
    var source = el("div", "chart-provenance");
    sheet.appendChild(source);
    var details = el("div", "chart-details");
    sheet.appendChild(details);
    var actions = el("div", "chart-actions");
    sheet.appendChild(actions);
    var updateActions = orderActions(actions, order, data?.can_control, function (res) {
        if (token === sheetToken) failed(res);
    });
    var key = JSON.stringify([order.core, order.uid]);
    var selected = {
        key,
        read(snapshot) {
            var row = snapshot.orders?.find(o => o.core === order.core && o.uid === order.uid);
            if (live.frozen || live.denied) return;
            if (row) order = row;
            updateActions(row, snapshot.can_control);
            if (row && !live.okAt) {
                paintEstimate(row);
                openDetails({});
            }
        }
    };
    selection = selected;
    for (var row of document.querySelectorAll(".order-row")) row.classList.toggle("selected-row", row.dataset.order === key);

    /** Preserve the chosen order across More. A rotation may have removed the split. */
    function resume() {
        if (current !== "orders" || !hasData.orders || selection || !sheet.hidden) return;
        var snapshot = payloads.orders;
        var row = snapshot.orders?.find(o => o.core === order.core && o.uid === order.uid);
        if (live.denied) return;
        // A closed order usually has no list row. Restore its last answer, never a new live subscription.
        if (live.frozen) {
            var { ring, last, lastPriceTime, closingTries, span, data, estimate, hold } = live;
            openOrderSheet(order, snapshot, { ring, last, lastPriceTime, closingTries, span, data, estimate, hold });
        } else if (row) openOrderSheet(row, snapshot);
    }

    function now() {
        return Date.now() + live.offset;
    }
    function syncFollow() {
        var on = !!(sheetChart && sheetChart.follow);
        follow.classList.toggle("on", on);
        follow.setAttribute("aria-pressed", on ? "true" : "false");
    }
    function setTag(text, stale) {
        setLiveTag(tag, text, stale);
    }

    function next(ms) {
        if (token !== sheetToken || live.stopped) return;
        if (live.timer) clearTimeout(live.timer);
        live.timer = setTimeout(poll, ms);
    }
    function poll() {
        live.timer = null;
        if (token !== sheetToken || live.stopped || live.inflight) return;
        // A hidden pane stops polling; the visibility handler resumes it.
        if (!pageVisible()) return;
        var body = { core: order.core, uid: order.uid };
        if (live.last != null) body.since_ms = live.last;
        live.inflight = true;
        api("/api/order/ticks", body).then(function (res) {
            if (token !== sheetToken || live.denied) return;
            live.inflight = false;
            if (res.cancelled) {
                next(CHART_POLL_MS);
                return;
            }
            if (!res.ok || !res.data) {
                failed(res);
                return;
            }
            received(res.data);
        });
    }
    /** A failed tape read preserves the previous plot except when access is denied. */
    function failed(res) {
        // Before the first answer a busy or late read is retried a few times, not an error.
        if (!live.okAt && chartTransient(res) && live.transient < CHART_TRANSIENT_TRIES) {
            live.transient += 1;
            next(CHART_LOAD_WAIT_MS * 2);
            return;
        }
        if (res.status === 401 || res.status === 403 || !live.okAt) {
            live.stopped = res.status === 401 || res.status === 403;
            if (sheetChart) {
                sheetChart.destroy();
                setSheetChart(null);
            }
            legend.hidden = true;
            source.textContent = "";
            chips.hidden = true;
            if (live.stopped) {
                live.denied = true;
                updateActions(null, false, true);
                clear(details);
                clear(hero);
                clear(compact);
                clear(legend);
                sheet.querySelector(".trade-meta")?.remove();
                var title = el("span", "", tr("mini_deals_open"));
                title.id = "sheet-title";
                sheet.querySelector(".sheet-head .grow").replaceChildren(title);
                banner.hidden = true;
                toolbar.hidden = true;
                sheet.querySelector(".sheet-scroll").classList.remove("show-details");
                chartState(area, tr(res.status === 401 ? "mini_error_expired" : "mini_error_denied"),
                    tr(res.status === 401 ? "mini_error_reopen" : "mini_error_pair"), null);
                return;
            }
            setTag(tr("mini_age_failed"), true);
            chartState(area, tr("mini_chart_error"), res.error || tr("mini_chart_error_note"), function () {
                chartSkeleton(area);
                poll();
            });
            return;
        }
        // Data on screen stays; the tag counts the time since the last good reply.
        if (!live.frozen) {
            setTag(trf("mini_no_response", { n: Math.floor((Date.now() - live.okAt) / 1000) }), true);
            source.textContent = tr("mini_old_chart") + " · " + res.error;
            source.classList.add("failed");
        }
        next(CHART_SLOW_POLL_MS);
    }
    function merge(ticks, truncated) {
        mergeRing(live, ticks, truncated, now());
    }
    /** Keep host-signed distances on their own exit lines, never on a trailing trigger. */
    function orderLevels(d) {
        var levels = chartLevels(d.levels, true, order.side === "sell");
        for (var level of levels) {
            if (level.kind === "take") level.distance = d.take_dist_text;
            if (level.kind === "stop") level.distance = d.stop_dist_text;
            if (level.kind === "trail_take") level.dash = [1, 3];
            else if (level.kind === "take" || level.kind === "stop") level.dash = [5, 4];
            level.captionInk = level.kind === "stop" ? "--shell-danger"
                : level.kind === "trail_take" ? "--pill-on"
                : level.kind === "take" ? (order.side === "sell" ? "--shell-selected" : "--pill-on")
                : order.side === "sell" ? "--shell-danger" : "--shell-selected";
        }
        return levels;
    }
    /** Attach a single live plot to the active sheet generation. */
    function ensureChart(d) {
        if (sheetChart) return;
        clear(area);
        var wrap = el("div", "chart-wrap");
        area.appendChild(wrap);
        setSheetChart(new TickChart(wrap, {
            ticks: function () { return live.ring; },
            dp: priceDecimals(d.price_decimals),
            maxSpan: LIVE_MAX_SPAN_MS,
            hold: live.hold,
            volume: null,
            orderSheet: true,
            live: true,
            now: now,
            homeSpan: function () { return live.span; },
            band: function () { return refPrice(live.data); },
            onView: syncFollow
        }));
        sheetChart.follow = true;
        sheetChart.anchor(live.span);
    }
    // The price the live window is centred on: the mark, else the newest print, else the
    // order's own entry; `null` when none is known yet.
    function refPrice(d) {
        if (d && finiteNumber(d.mark_price) && d.mark_price > 0) return d.mark_price;
        if (live.ring.length) return live.ring[live.ring.length - 1][1];
        if (d && finiteNumber(d.entry_price) && d.entry_price > 0) return d.entry_price;
        if (d && Array.isArray(d.levels)) {
            var i;
            for (i = 0; i < d.levels.length; i++) {
                if (d.levels[i] && finiteNumber(d.levels[i].price) && d.levels[i].price > 0) return d.levels[i].price;
            }
        }
        return null;
    }
    /** The waiting note owns its own row so it cannot hide prices or level names. */
    function waitNote(on) {
        var wrap = area.querySelector(".chart-wrap");
        var note = area.querySelector(".chart-waiting");
        if (!on) {
            if (note) note.parentNode.removeChild(note);
            return;
        }
        if (note || !wrap) return;
        note = el("div", "chart-waiting");
        note.appendChild(el("div", "chart-state-title", tr("mini_chart_live_no_tape")));
        note.appendChild(el("div", "", tr("mini_chart_live_no_tape_note")));
        wrap.after(note);
    }
    /** Read the wire kind before chartLevels normalizes the two unfilled orders. */
    function pendingLevel(d) {
        return Array.isArray(d.levels) && d.levels.find(l => l?.kind === "buy" || l?.kind === "buy_placed");
    }
    /** A resting order can have a limit price without a fill. */
    function entryMark(d) {
        var long = order.side !== "sell";
        if (pendingLevel(d)) return [];
        if (!finiteNumber(d.entry_ms) || d.entry_ms <= 0 || !finiteNumber(d.entry_price)) return [];
        return dealMarks(long, { t: d.entry_ms, price: d.entry_price }, null, { deal: "position" });
    }
    /** Distinguish a resting limit, a conditional buy and a timed fill. */
    function openDetails(d) {
        clear(details);
        var dp = priceDecimals(d.price_decimals);
        var pending = pendingLevel(d);
        var price = finiteNumber(pending?.price) ? pending.price : d.entry_price;
        var entry = finiteNumber(price) ? price.toFixed(dp) : order.entry_text || "—";
        // The list can prove an unfilled order before the first tape, but never a posted limit.
        var unfilled = pending || (!live.okAt && order.to_entry_text);
        if (!live.frozen && pending?.kind === "buy_placed") entry += " · " + tr("mini_limit_placed");
        if (!unfilled && finiteNumber(d.entry_ms) && d.entry_ms > 0) entry += " · " + clockAt(d.entry_ms);
        liveDetail(details, tr(unfilled ? "mini_chart_buy_order" : "mini_trade_entry"), entry);
        var mark = finiteNumber(d.mark_price) ? d.mark_price.toFixed(dp) : order.mark_text;
        var label = live.frozen ? tr("mini_last_price") : tr("mini_chart_now");
        if (!finiteNumber(d.mark_price) && !live.frozen) label += " · " + tr("mini_from_list");
        if ((live.frozen || !finiteNumber(d.mark_price)) && listTime) label += " · " + (live.lastPriceTime || listTime);
        liveDetail(details, label, mark, signClass(d.pnl_sign));
        if (!live.frozen && d.take_dist_text) liveDetail(details, tr("mini_chart_to_take"), d.take_dist_text);
        if (!live.frozen && d.stop_dist_text) liveDetail(details, tr("mini_chart_to_stop"), d.stop_dist_text);
        var trail = Array.isArray(d.levels) && d.levels.find(level => level?.kind === "trail_take" && finiteNumber(level.price));
        if (!live.frozen && trail) liveDetail(details, tr("mini_chart_trail_take"), trail.price.toFixed(dp));
        if (order.volume_text) liveDetail(details, tr("mini_trade_volume"), order.volume_text);
    }
    /** Match each price pen and distinguish actual fills from the horizontal entry level. */
    function openLegend(levels) {
        var items = live.ring.length ? [
            { dot: true, color: "--tick-buy", key: "mini_chart_buy" },
            { dot: true, color: "--tick-sell", key: "mini_chart_sell" }
        ] : [];
        // An order still waiting for its fill draws its entry as the pending buy line.
        if (hasLevel(levels, "buy")) items.push({ color: levelColor(levels, "buy"), key: "mini_chart_buy_order" });
        if (hasLevel(levels, "entry")) items.push({ color: levelColor(levels, "entry"), key: "mini_chart_entry" });
        if (hasLevel(levels, "take")) items.push({ color: levelColor(levels, "take"), key: "mini_chart_sell_order" });
        if (hasLevel(levels, "trail_take")) items.push({ color: "--trail-take", key: "mini_chart_trail_take" });
        if (hasLevel(levels, "stop")) items.push({ color: "--stop", key: "mini_chart_stop" });
        if (live.ring.length && !live.frozen) items.push({ dot: true, color: "--ink", key: "mini_chart_price_now" });
        chartLegend(legend, items);
        for (var swatch of legend.querySelectorAll("i")) {
            var level = levels.find(l => swatch.style.borderColor === "var(" + l.color + ")");
            if (level?.dash) swatch.style.borderTopStyle = level.kind === "trail_take" ? "dotted" : "dashed";
        }
        for (var mark of sheetChart.marks) {
            var item = legend.appendChild(el("span", ""));
            var arrow = item.appendChild(el("span", mark.up ? "fill-mark" : "fill-mark down"));
            arrow.style.background = "var(" + mark.color + ")";
            item.appendChild(document.createTextNode(tr(mark.up === (order.side !== "sell") ? "mini_trade_entry" : "mini_trade_exit")));
            legend.hidden = false;
        }
    }
    /** Advance a live order or settle its frozen result without reactivating the controls. */
    function received(d) {
        source.classList.remove("failed");
        live.okAt = Date.now();
        if (finiteNumber(d.now_ms)) live.offset = d.now_ms - Date.now();
        if (live.frozen && d.state !== "closed") {
            if (d.state === "closing") closing();
            else next(CHART_SLOW_POLL_MS);
            return;
        }
        live.data = d;
        // A repeated closing reply must not advance the last observed holding period.
        var entry = entryMark(d);
        if (!live.frozen && !frozen) {
            if (entry.length) live.hold = [d.entry_ms, now()];
            else if (d.state !== "closing" && d.state !== "closed") live.hold = null;
            if (sheetChart) sheetChart.opts.hold = live.hold;
        }
        if (d.state !== "closing" && d.state !== "closed") live.lastPriceTime = finiteNumber(d.mark_price) ? clockAt(live.okAt) : listTime;
        if (d.state === "closed") {
            if (!live.frozen && !live.ring.length && Array.isArray(d.ticks)) merge(d.ticks, d.truncated);
            closed(d, entry);
            return;
        }
        // A closing position's chart is frozen: later prints are not its own.
        if (!live.frozen) merge(d.ticks, d.truncated);
        paintEstimate(d);
        openDetails(d);
        // Without any known price, show just the note instead of an empty frame.
        chips.hidden = !live.ring.length;
        if (!live.ring.length) {
            setTag(tr("mini_no_ticks"), true);
            source.textContent = "";
            if (refPrice(d) == null) {
                legend.hidden = true;
                if (sheetChart) {
                    sheetChart.destroy();
                    setSheetChart(null);
                }
                chartState(area, tr("mini_chart_live_no_tape"), tr("mini_chart_live_no_tape_note"), null);
            } else if (!live.frozen) {
                ensureChart(d);
                sheetChart.levels = orderLevels(d);
                sheetChart.marks = entry;
                sheetChart.mark = null;
                if (sheetChart.follow) sheetChart.anchor(sheetChart.view.to - sheetChart.view.from);
                sheetChart.fitY();
                sheetChart.draw();
                openLegend(sheetChart.levels);
                waitNote(true);
            }
            if (d.state === "closing") closing();
            else next(CHART_SLOW_POLL_MS);
            return;
        }
        ensureChart(d);
        waitNote(false);
        if (!live.frozen) {
            sheetChart.levels = orderLevels(d);
            sheetChart.marks = entry;
            sheetChart.mark = finiteNumber(d.mark_price) ? d.mark_price : null;
            if (sheetChart.follow) sheetChart.anchor(sheetChart.view.to - sheetChart.view.from);
            sheetChart.fitY();
            sheetChart.draw();
            openLegend(sheetChart.levels);
        }
        if (d.state === "closing") {
            closing();
            return;
        }
        source.textContent = "";
        var stale = d.state !== "live";
        if (stale) {
            setTag(finiteNumber(d.last_tick_ms) && d.last_tick_ms > 0
                ? trf("mini_last_tick", { time: clockAt(d.last_tick_ms) }) : tr("mini_no_tick_time"), true);
        } else {
            setTag(tr("mini_chart_live"), false);
        }
        next(CHART_POLL_MS);
    }
    /** Stop live controls and time-following together, keeping the chart available for inspection. */
    function freeze() {
        live.frozen = true;
        follow.hidden = true;
        updateActions(null, false, true);
        setTag(tr("mini_last_estimate"), true);
        source.textContent = "";
        if (live.data) openDetails(live.data);
        if (sheetChart) {
            sheetChart.follow = false;
            // Later prints are not this position's: no pan, zoom or timer brings it back live.
            sheetChart.frozen = true;
            sheetChart.opts.live = false;
            sheetChart.draw();
            openLegend(sheetChart.levels);
        }
    }
    /** A terminal reply offers navigation only. Never promise that a matching trade is present. */
    function offerClosed() {
        actions.appendChild(button("cmd text-btn order-closed", tr("mini_open_closed"), () => selectTab("trades")));
    }
    /** A missing result might be a cancellation, so the trade history is only a possibility. */
    function unknownResult() {
        banner.textContent = tr("mini_chart_closing_late") + " " + tr("mini_trade_if_closed");
    }
    /** Stop polling after the closing window and leave the history shortcut available. */
    function closing() {
        freeze();
        live.closingTries += 1;
        banner.hidden = false;
        if (live.closingTries > CHART_CLOSING_TRIES) {
            unknownResult();
            live.stopped = true;
            offerClosed();
            return;
        }
        banner.textContent = tr("mini_chart_closing");
        next(CHART_SLOW_POLL_MS);
    }
    /** Offer conditional guidance only when there is no final trade. */
    function closed(d, entry) {
        var trade = d.trade;
        // More can restore a terminal reply after the original canvas has been destroyed.
        if (!sheetChart && live.ring.length) {
            ensureChart(d);
            sheetChart.marks = entry;
            sheetChart.levels = orderLevels(d);
            sheetChart.fitY();
        }
        chips.hidden = !sheetChart;
        freeze();
        offerClosed();
        live.stopped = true;
        banner.hidden = false;
        if (!trade || typeof trade !== "object") {
            unknownResult();
            if (!sheetChart) chartState(area, tr("mini_chart_no_tape"), tr("mini_chart_no_tape_note"), null);
            return;
        }
        var closeMs = finiteNumber(trade.close_ms) ? trade.close_ms : finiteNumber(trade.closed_at) ? trade.closed_at * 1000 : null;
        banner.textContent = closeMs != null ? trf("mini_chart_closed", { time: clockAt(closeMs) }) : tr("mini_chart_closing_late");
        applyMoney(pnl, "hero-value num", trade.profit_text, trade.profit);
        change.replaceWith(tradePct(trade, "num"));
        tag.hidden = true;
        compact.textContent = pnl.textContent;
        compact.className = "compact-result " + signClass(trade.profit);
        // The live reply knows when the position opened; the trade knows when it closed.
        var times = finiteNumber(d.entry_ms) && d.entry_ms > 0 && closeMs != null ? { open_ms: d.entry_ms, close_ms: closeMs } : null;
        tradeDetails(details, trade, times, true);
        if (closeMs != null && live.ring.length) {
            // Prints after the close are not this position's; the closing second stays.
            while (live.ring.length && live.ring[live.ring.length - 1][0] > closeMs + 1000) live.ring.pop();
        }
        if (sheetChart && !live.ring.length) {
            // The frame drawn before the first print: a closed position without prints has no chart.
            sheetChart.destroy();
            setSheetChart(null);
        }
        chips.hidden = !sheetChart;
        if (!sheetChart) {
            legend.hidden = true;
            chartState(area, tr("mini_chart_no_tape"), tr("mini_chart_no_tape_note"), null);
        }
        if (sheetChart) {
            var long = order.side !== "sell";
            var exitPrice = finiteNumber(trade.exit_price) ? trade.exit_price : parseFloat(String(trade.exit_text || "").replace(/[\s ]/g, ""));
            var keep = [];
            var i;
            for (i = 0; i < sheetChart.levels.length; i++) if (sheetChart.levels[i].kind !== "stop") keep.push(sheetChart.levels[i]);
            sheetChart.levels = keep;
            if (closeMs != null && finiteNumber(exitPrice)) {
                sheetChart.marks = sheetChart.marks.concat(dealMarks(long, null, { t: closeMs, price: exitPrice }, { deal: "position" }));
            }
            var start = live.hold?.[0];
            if (closeMs != null && start) sheetChart.opts.hold = [start, closeMs];
            sheetChart.follow = false;
            sheetChart.opts.live = false;
            sheetChart.opts.now = null;
            if (closeMs != null) sheetChart.setView(closeMs - live.span * 0.85, closeMs + live.span * 0.15);
            else sheetChart.draw();
            openLegend(keep);
            source.textContent = tr("mini_chart_frozen");
        }
    }
    openDetails({});
    chartSkeleton(area);
    source.textContent = tr("mini_chart_loading");
    showSheet(closeBtn, { active: () => !!document.querySelector('section[data-tab="orders"]:not([hidden]) .list-split.split'), resume });
    if (frozen) {
        pressChip(chips, String(live.span / 1000));
        // Repainting a closing reply must not spend an extra retry or merge its ticks twice.
        if (frozen.data.state === "closing") live.closingTries -= 1;
        received({ ...frozen.data, ticks: [], truncated: false });
    } else poll();
}
