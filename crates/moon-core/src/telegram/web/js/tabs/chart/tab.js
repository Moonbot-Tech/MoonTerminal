// The Chart tab: market tabs, the market read, the mounted view and the layout of its rows.
//
// Owns: the mounted view's key, the market read's generation and retry, the position that read
//   answers for, and the tab's nodes.
// Exports: CHART_TAB, paintChart, initChartTab (installs the opener, the order view and the bar
//   host).
// Must not: trade by itself: the stage and trade/ do.

import { mountCoinView, syncCoinView, unmountCoinView, viewChart, viewLive } from "../../chart/coin-view.js";
import { api } from "../../core/api.js";
import { clear, el } from "../../core/dom.js";
import { finiteNumber } from "../../core/format.js";
import { haptic, hapticSelection } from "../../core/haptics.js";
import { tr, trf } from "../../core/i18n.js";
import { current } from "../../core/nav.js";
import { afterPress } from "../../core/press.js";
import { payloads } from "../../core/store.js";
import { uiPx } from "../../core/scale.js";
import { pageVisible } from "../../core/telegram.js";
import { paintScaleButton, paintTradePanel, setTradeBarHost, setTradePanelBox, tradePanelBox, watchTradeBar } from "../../trade/bar.js";
import { chartMarket, chartUnavailable, chartViewOnly, displayCoreName, setChartMarket, setChartUnavailable } from "../../trade/market.js";
import { priceText, setOrderView, tradeReady, writeLocked } from "../../trade/order.js";
import { activeTab, chartActive, chartLayers, chartTabs, chartView, closeChartTab, openChartTab, saveTabs, scaleOf, sessionFromMs, setChartActive, setChartScale, setTabFutures, tabKey } from "../../trade/prefs.js";
import { button, chartIcon } from "../../ui/button.js";
import { landscape } from "../../ui/header.js";
import { closeSheet } from "../../ui/sheet.js";
import { emptyState } from "../../ui/state.js";
import { tradeSay } from "../../ui/toast.js";
import { chartRead } from "../../ui/updated.js";
import { setMarketOpener } from "../market-link.js";
import { sections, selectTab, syncBackButton } from "../shell.js";
import { dropChartDetects, mountChartDetects, syncChartDetects } from "./detects.js";
import { closeChartDrawer, denyChartDrawer, mountChartDrawer, paintPositionsPanel, resetChartDrawer } from "./drawer.js";
import { openChartMore } from "./more.js";
import { openMarketPicker } from "./picker.js";
import { chartLiveButton, disarmTrade, mountTradeStage, onLineMove, onTradeTap, paintChartCore, paintChartNotes, paintPosition, paintSideButtons, paintTradeBusy, previewLabel, releaseArm, tradeArm } from "./stage.js";

// Retry temporarily unavailable market metadata while the same chart stays visible.
const MARKET_RETRY_MS = 5000;

let chartMarketGen = 0;

// The mounted view's tab key, so a repaint keeps the running chart.
let chartMounted = "";

let marketRetryTimer = null;

// What the chart's poll last said this core holds here (heldKey); null before its first reply,
// "" when the read asked for since was dropped.
let heldSeen = null;

let marketRow = null;

let marketTabsBox = null;

// Keep the horizontal viewport while the side panel lays the same list out vertically.
let marketStrip = null;
const feedback = document.querySelector(".cstack");
const marketCoreNames = new Map();
let revealSideMarket = false;

let chartBody = null;

let chartSideBox = null;
let chartScroll = null;
let chartRows = null;
let chartRoomWatch = null;
let openSettings = null;

/**
 * Open `ref` ({coin, market, core, futures?}) in the Chart tab: a new market tab, or the one
 * already open for that core and market, and show the Chart tab. Installed as the market
 * opener (setMarketOpener), so every coin button reaches it through openMarketTab.
 */
function openChartMarket(ref) {
    var core = ref ? Number(ref.core) : NaN;
    if (!ref || !ref.market || !Number.isSafeInteger(core) || core < 0) return;
    hapticSelection();
    openChartTab({ c: core, m: String(ref.market), n: String(ref.coin || ref.market), f: ref.futures === true || ref.futures === false ? ref.futures : null });
    closeSheet();
    if (current === "chart") paintChart();
    else selectTab("chart");
}

/** Close the market tab `key`; its neighbour becomes active when it was. */
function closeMarketTab(key) {
    if (!closeChartTab(key)) return;
    hapticSelection();
    saveTabs();
    paintChart();
}

/** Invalidate earlier metadata and close trading controls without dropping a viewer's tape. */
function denyTrading() {
    chartMarketGen += 1;
    clearTimeout(marketRetryTimer);
    marketRetryTimer = null;
    setChartMarket("forbidden");
    setChartUnavailable(false);
    disarmTrade();
    paintTradePanel();
    paintChartCore();
    paintPosition();
}

/** This core's filled orders on the chart, as the poll `d` reports them: side, size and entry. */
function heldKey(d, core) {
    var held = (Array.isArray(d.positions) ? d.positions : []).filter(function (p) { return Number(p.core) === core && p.qty > 0; });
    return JSON.stringify(held.map(function (p) { return [p.is_short, p.qty, p.entry].join(); }).sort());
}

/** Read the market again, once, when the poll shows a position its last read did not know. */
function followPosition(d) {
    var t = activeTab();
    if (!t) return;
    var key = heldKey(d, t.c);
    var known = chartMarket && typeof chartMarket === "object";
    // The first reply has nothing to differ from but the read made on mount.
    var changed = heldSeen === null ? known && !!chartMarket.position !== (key !== "[]") : key !== heldSeen;
    heldSeen = key;
    if (changed && !chartViewOnly() && chartMarket !== "missing") refreshChartMarket();
}

/** Read the active tab's market: futures or spot, leverage, the position, the minimum. */
function refreshChartMarket() {
    var t = activeTab();
    if (!t || (viewLive && viewLive.stopped)) return;
    if (marketRetryTimer) clearTimeout(marketRetryTimer);
    marketRetryTimer = null;
    chartMarketGen += 1;
    var gen = chartMarketGen;
    api("/api/chart/market", { core: t.c, market: t.m }).then(function (res) {
        if (gen !== chartMarketGen || chartMounted !== tabKey(t)) return;
        // A live price stream cannot fill in missing market metadata. Only repeat this read.
        function retry() {
            if (current !== "chart") return;
            marketRetryTimer = setTimeout(function () {
                if (gen === chartMarketGen && current === "chart" && pageVisible() && chartMounted === tabKey(t)) {
                    refreshChartMarket();
                }
            }, MARKET_RETRY_MS);
        }
        if (res.cancelled) {
            heldSeen = "";
            if (chartUnavailable) retry();
            return;
        }
        if (res.status === 401 || res.status === 403) chartRead("market", res.status);
        if (res.ok && res.data && typeof res.data.futures === "boolean") {
            setChartMarket(res.data);
            if (viewLive) viewLive.refreshCards();
            setChartUnavailable(false);
            chartRead("market", 200);
            if (t.f !== res.data.futures) {
                setTabFutures(t, res.data.futures);
                saveTabs();
                paintMarketTabs();
            }
        } else if (res.status === 404 && res.data && res.data.error === "market_unavailable") {
            // Not available now: the last good data stays, and the read comes again soon.
            setChartUnavailable(true);
            retry();
        } else if (res.status === 404) {
            // A host without the route (404 "not_found" or no body) is older than trading.
            setChartMarket("missing");
            setChartUnavailable(false);
        } else if (res.status === 403) {
            denyTrading();
            if (revealSideMarket) placeChartRows();
            return;
        } else {
            // Preserve a known market and its permissions through a temporary failure.
            if (chartMarket !== "forbidden" && (!chartMarket || typeof chartMarket !== "object")) {
                setChartMarket(res.status >= 400 && res.status < 500 ? "rejected" : "error");
            }
            // A broken success body, a network failure or a server error can pass. A rejected
            // request needs new input or a new session, except for market_unavailable above.
            if (res.status < 400 || res.status >= 500) retry();
        }
        // The read can come from a poll, so the bar's chips wait for the press on them.
        afterPress(tradePanelBox, paintTradePanel);
        paintChartCore();
        if (revealSideMarket) placeChartRows();
    });
}

/** Mount the market strip, presets and flexible chart body. Keep the view when its market stays. */
export function paintChart() {
    var host = sections.chart;
    if (!host) return;
    if (!host.querySelector(".market-tabs")) {
        clear(host);
        host.classList.add("chart-screen");
        marketRow = host.appendChild(el("div", "market-row"));
        marketTabsBox = marketRow.appendChild(el("div", "market-tabs"));
        var more = button("chart-more", tr("mini_chart_more"), function () { openChartMore(openSettings); });
        more.setAttribute("aria-haspopup", "dialog");
        host.appendChild(more);
        setTradePanelBox(host.appendChild(el("div", "trade-panel")));
        chartBody = host.appendChild(el("div", "chart-tab-body"));
        chartSideBox = host.appendChild(el("aside", "chart-side"));
        chartSideBox.setAttribute("data-no-gestures", "");
        chartScroll = chartSideBox.appendChild(el("div", "chart-scroll"));
        chartSideBox.hidden = true;
        chartRows = null;
        watchChartRoom(host);
        chartMounted = "";
    }
    var t = activeTab();
    if (!t && chartTabs.length) {
        t = chartTabs[0];
        setChartActive(tabKey(t));
    }
    host.classList.toggle("no-market", !t);
    paintMarketTabs();
    if (!t) {
        feedback.style.removeProperty("--chart-plot-width");
        releaseArm();
        unmountCoinView();
        chartMounted = "";
        // The last tab can go away while the chat is still read-only.
        if (chartMarket !== "forbidden") setChartMarket(null);
        closeChartDrawer();
        clear(chartBody);
        chartBody.classList.remove("with-detects");
        dropChartDetects();
        clearSideRows();
        placeChartRows();
        syncChartDetects();
        var empty = chartBody.appendChild(emptyState(tr("mini_chart_tab_empty"), chartViewOnly() ? null : { label: tr("mini_chart_market_pick"), run: openMarketPicker }));
        var pick = empty.querySelector("button");
        if (pick) {
            pick.setAttribute("data-market-pick", "");
            pick.prepend(chartIcon("plus"));
        }
        paintTradePanel();
        return;
    }
    if (chartMounted !== tabKey(t) || !viewLive) {
        chartMounted = tabKey(t);
        revealSideMarket = true;
        feedback.style.removeProperty("--chart-plot-width");
        setChartMarket(null);
        heldSeen = null;
        setChartUnavailable(false);
        releaseArm();
        resetChartDrawer();
        syncBackButton();
        clearSideRows();
        var mounted = tabKey(t);
        var view = mountCoinView(chartBody, { coin: t.n, market: t.m, core: t.c }, {
            // The held side button, read when the finger comes down on the chart.
            armed: function () { return tradeArm && tradeReady() ? tradeArm : null; },
            canMove: function (level) {
                var t = activeTab();
                return tradeReady() && !!t && !writeLocked(Number(level.core), t.m);
            },
            onTradeTap: onTradeTap,
            onLineMove: onLineMove,
            /** A missed book and an unpainted quote need different retry instructions. */
            onTradeMiss: function (reason) {
                if (reason === "moved") disarmTrade();
                haptic("error");
                tradeSay(reason === "moved" ? tr("mini_trade_price_moved") : tr("mini_trade_tap_book"), "warn");
            },
            // Spot: the book itself buys (sensor mode, a market ready to trade).
            bookTap: function () {
                var m = chartMarket && typeof chartMarket === "object" ? chartMarket : null;
                return m && !m.futures && tradeReady() && !chartView.cursor ? "buy" : null;
            },
            spotSingle: function () { return chartView.spotSingle; },
            cursorMode: function () { return chartView.cursor; },
            // Cursor mode: Long or Short at the cursor; a spot market's Long is its Buy and it
            // has no Short.
            cursorSide: function (kind) {
                var m = chartMarket && typeof chartMarket === "object" ? chartMarket : null;
                if (!m || !tradeReady()) return null;
                if (!m.futures) {
                    if (kind === "long") return "buy";
                    tradeSay(tr("mini_trade_no_short_spot"), "warn");
                    return null;
                }
                if (kind === "short" && m.short_allowed === false) return null;
                return kind;
            },
            previewLabel: previewLabel,
            priceText: priceText,
            isSpot: function (core) {
                return Number(core) === t.c && chartMarket && chartMarket.futures === false;
            },
            scale: function () { return scaleOf(mounted); },
            // Pinch changes the chart immediately. Fit the toolbar only when fingers lift.
            onScale: function (pct, pinching) {
                setChartScale(mounted, pct);
                if (!pinching) paintScaleButton();
            },
            onScaleEnd: paintScaleButton,
            grid: function () { return { fixed: chartLayers.gridStatic, level: chartLayers.gridLevel }; },
            layers: function () { return chartLayers; },
            background: function () { return chartLayers.background; },
            tickSpan: function () { return chartLayers.span; },
            sessionFrom: function () { return sessionFromMs(Date.now()); },
            ping: function () {
                var list = payloads.cores && Array.isArray(payloads.cores.cores) ? payloads.cores.cores : [];
                var i;
                for (i = 0; i < list.length; i++) if (list[i].id === t.c && finiteNumber(list[i].ping_ms)) return list[i].ping_ms;
                return null;
            },
            feedback,
            onPlotWidth: function (width) {
                if (width == null) feedback.style.removeProperty("--chart-plot-width");
                else feedback.style.setProperty("--chart-plot-width", width + "px");
            },
            /** Revoke the current market before a pending read can rearm its controls. */
            onDenied: function () {
                denyTrading();
                denyChartDrawer();
                if (document.querySelector(".chart-more-grid")) closeSheet();
            },
            onData: function (d) {
                var name = displayCoreName(d.chart_core && d.chart_core.name, t.c);
                if (d.chart_core && marketCoreNames.get(t.c) !== name) {
                    marketCoreNames.set(t.c, name);
                    marketTabsBox.querySelectorAll(".market-tab-core").forEach(function (label) {
                        if (label.dataset.coreId === String(t.c)) label.textContent = name ? " · " + name : "";
                    });
                }
                paintPosition();
                paintChartCore();
                followPosition(d);
            },
            onFollow: function (on) {
                // LIVE only for a chart that exists and has left the live edge.
                if (chartLiveButton) chartLiveButton.hidden = on || !viewChart;
            }
        });
        mountTradeStage(view);
        watchTradeBar(tradePanelBox);
        chartRows = {
            hero: view.root.querySelector(".coin-hero"), modes: view.root.querySelector(".coin-modes"),
            status: view.root.querySelector(".chart-status"), details: view.root.querySelector(".trade-details"),
            min: view.root.querySelector(".trade-min"), ping: view.root.querySelector(".coin-ping"),
            core: view.root.querySelector(".chart-core"), stage: view.root.querySelector(".trade-stage")
        };
        mountChartDrawer(view);
        mountChartDetects(chartBody);
        placeChartRows();
        refreshChartMarket();
    } else {
        syncCoinView();
    }
    paintTradePanel();
    paintPositionsPanel();
    paintChartCore();
    placeChartRows();
    syncChartDetects();
}

// The Chart tab: it polls its own view and market (showChartTab), and leaving it lets go of an
// armed side button.
export const CHART_TAB = { paint: paintChart, load: showChartTab, left: disarmTrade };

/**
 * Install the Chart tab's side of the shared pieces: how a coin opens a market, the painters
 * the write flow calls, and the bar's view of the panel and the trade buttons.
 */
export function initChartTab(settings) {
    openSettings = settings;
    // The window outlives each individual mounting of the chart section.
    window.addEventListener("resize", function () { placeChartRows(); });
    setMarketOpener(openChartMarket);
    setOrderView({
        closeDrawer: closeChartDrawer,
        denyTrading,
        paintBusy: paintTradeBusy,
        disarm: disarmTrade,
        paintPanel: paintTradePanel,
        checkingShown: () => !!sections.chart.querySelector("[data-trade-checking]")?.getClientRects().length,
        reread: refreshChartMarket
    });
    setTradeBarHost({
        paintNotes: paintChartNotes,
        /** The picker follows access even when a retry leaves the market and its kind unchanged. */
        paintStage: function () {
            var watch = chartViewOnly();
            if (watch && document.querySelector(".chart-more-grid [data-mode], .lev-grid")) closeSheet();
            if (sections.chart.classList.contains("watch-only") !== watch) {
                sections.chart.classList.toggle("watch-only", watch);
                paintMarketTabs();
            }
            paintSideButtons();
            paintTradeBusy();
        }
    });
}

/**
 * Show the Chart tab (its `load`): it polls its own view and market, so showing it is a paint.
 * Showing, refreshing or resuming the tab reads the market again, so a failed or cancelled
 * read never leaves trading off for good. A new market mounts in paintChart and reads its
 * own; only the mounted one reads here.
 */
function showChartTab() {
    var shown = activeTab();
    if (chartMounted && viewLive && shown && tabKey(shown) === chartMounted) refreshChartMarket();
    paintChart();
}

/** A new market owns fresh captions. The scroll area and market tabs survive it. */
function clearSideRows() {
    if (!chartRows) return;
    Object.values(chartRows).forEach(function (node) { node.remove(); });
    chartRows = null;
}

/** Rebind only the element observer when the chart section is rebuilt. */
function watchChartRoom(host) {
    if (typeof ResizeObserver === "function") {
        if (chartRoomWatch) chartRoomWatch.disconnect();
        chartRoomWatch = new ResizeObserver(function () { placeChartRows(); });
        chartRoomWatch.observe(host);
    }
}

/** Move the same controls on rotation. Never remount the canvas or restart its feed. */
function placeChartRows(rebuilt) {
    var host = sections.chart;
    if (!host || !chartSideBox || !host.clientHeight) return;
    var aside = landscape.matches;
    if (!rebuilt && marketStrip) rememberMarketScroll(marketTabsBox.querySelector(".market-list"));
    host.classList.toggle("rows-aside", aside);
    host.setAttribute("data-rows", aside ? "aside" : "top");
    chartSideBox.hidden = !aside;
    var target = aside ? chartScroll : marketRow;
    var moved = marketTabsBox.parentNode !== target;
    if (moved) target.appendChild(marketTabsBox);
    var r = chartRows;
    if (r && (moved || r.modes.parentNode !== (aside ? chartScroll : r.hero))) {
        if (aside) {
            chartScroll.before(r.hero, r.status);
            r.status.prepend(r.core);
            marketTabsBox.before(r.modes, r.details);
            marketTabsBox.after(r.min, r.ping);
        } else {
            r.stage.before(r.hero, r.status);
            r.hero.querySelector(".chart-quote").appendChild(r.core);
            r.hero.append(r.ping, r.modes);
            r.status.append(r.details, r.min);
        }
    }
    if (!aside) {
        revealSideMarket = false;
        placeMarketStrip(rebuilt || moved);
    } else if (moved || (revealSideMarket && chartMarket)) {
        revealSideMarket = false;
        // Position and Join/Split arrive after the initial paint. Reveal once after layout.
        requestAnimationFrame(function () {
            var tab = chartScroll.querySelector(".market-tab.on");
            if (!tab || !tab.offsetHeight) return;
            var area = chartScroll.getBoundingClientRect();
            var row = tab.getBoundingClientRect();
            if (row.top < area.top) chartScroll.scrollTop -= Math.ceil(area.top - row.top);
            else if (row.bottom > area.bottom) chartScroll.scrollTop += Math.ceil(row.bottom - area.bottom);
        });
    }
    if (moved) syncChartDetects();
}

/** Save a manual scroll even if the new width is already visible to the scroll handler. */
function rememberMarketScroll(list) {
    if (!marketStrip || !list || !list.isConnected || marketTabsBox.parentNode !== marketRow) return;
    var width = list.clientWidth;
    if (!width) return;
    var offset = list.scrollLeft;
    if ((width !== marketStrip.width || uiPx(1) !== marketStrip.scale) && offset < marketStrip.offset) {
        // Auto can shrink the chips before the row follows the window. Ignore a
        // clamp at either right edge, but keep a scroll into the middle of the list.
        var limit = list.scrollWidth - width;
        if (offset >= limit - 1) return;
        if (uiPx(1) < marketStrip.scale) {
            // More lives outside the strip and also scales, so compare the entire host.
            var priorLimit = Math.max(0, limit + sections.chart.clientWidth - marketStrip.hostWidth);
            if (Math.abs(offset - priorLimit) <= 1) return;
        }
    }
    marketStrip.offset = offset;
}

/** Restore a browsed strip, scrolling only enough to reveal a new or newly clipped selection. */
function placeMarketStrip(restore) {
    var active = marketTabsBox.querySelector(".market-tab.on");
    if (!active) return;
    var list = active.parentNode;
    var width = list.clientWidth;
    if (!width) return;
    // A surviving strip already has the latest offset, even before its scroll event arrives.
    if (restore && marketStrip) list.scrollLeft = marketStrip.offset;
    // Auto can grow the tabs faster than the strip widens. Keep a visible selection
    // in view but leave a user who scrolled to other markets at their chosen offset.
    var bounds = active.getBoundingClientRect();
    var origin = list.getBoundingClientRect().left - list.scrollLeft;
    var left = Math.floor(bounds.left - origin);
    var right = Math.ceil(bounds.right - origin);
    if (!marketStrip || (marketStrip.left >= marketStrip.offset - 1 &&
        marketStrip.right <= marketStrip.offset + marketStrip.width + 1)) {
        if (left < list.scrollLeft) list.scrollLeft = left;
        else if (right > list.scrollLeft + width) list.scrollLeft = right - width;
    }
    marketStrip = {
        width: width, hostWidth: sections.chart.clientWidth, scale: uiPx(1),
        offset: list.scrollLeft, left: left, right: right
    };
}

/** The strip of open markets before the timeframes: one tab per market, each with its ×. */
function paintMarketTabs() {
    if (!marketTabsBox) return;
    // A refresh rebuilds the strip even when the user is browsing other markets.
    var previous = marketTabsBox.querySelector(".market-tab.on");
    if (!previous || previous.getAttribute("data-market-tab") !== chartActive) {
        marketStrip = null;
        revealSideMarket = true;
    } else rememberMarketScroll(previous.parentNode);
    clear(marketTabsBox);
    var watch = chartViewOnly();
    marketTabsBox.hidden = !chartTabs.length;
    var list = marketTabsBox.appendChild(el("div", "market-list"));
    list.addEventListener("scroll", function () {
        rememberMarketScroll(list);
    });
    chartTabs.forEach(function (t) {
        var key = tabKey(t);
        var on = key === chartActive;
        var tab = el("div", "market-tab" + (on ? " on" : ""));
        tab.setAttribute("data-market-tab", key);
        var open = button("market-tab-open", "", function () {
            if (chartActive === key) return;
            setChartActive(key);
            saveTabs();
            hapticSelection();
            paintChart();
        });
        open.setAttribute("aria-pressed", on ? "true" : "false");
        open.appendChild(el("span", "market-tab-coin", t.n));
        var kind = open.appendChild(el("span", "market-tab-kind", t.f === null ? "" : t.f ? "F" : "S"));
        var listCores = payloads.cores && payloads.cores.cores;
        var core = Array.isArray(listCores) && listCores.find(function (item) { return item.id === t.c; });
        var name = marketCoreNames.has(t.c) ? marketCoreNames.get(t.c) : displayCoreName(core && core.name, t.c);
        var label = kind.appendChild(el("span", "market-tab-core", name ? " · " + name : ""));
        label.dataset.coreId = String(t.c);
        tab.appendChild(open);
        var x = button("market-tab-close", "", function () { closeMarketTab(key); });
        x.appendChild(chartIcon("close"));
        x.setAttribute("aria-label", trf("mini_chart_tab_close", { coin: t.n }));
        tab.appendChild(x);
        list.appendChild(tab);
    });
    if (!watch && chartTabs.length) {
        var pick = button("market-tab-tool market-pick", "", openMarketPicker);
        pick.append(chartIcon("plus"), el("span", "", tr("mini_chart_market_short")));
        pick.setAttribute("data-market-pick", "");
        pick.setAttribute("aria-label", tr("mini_picker_title"));
        marketTabsBox.appendChild(pick);
    }
    // A refresh can run before ResizeObserver. Choose top or side before replacing
    // the horizontal snapshot with the new list's clamped scroll position.
    if (marketTabsBox.parentNode === marketRow) placeChartRows(true);
}
