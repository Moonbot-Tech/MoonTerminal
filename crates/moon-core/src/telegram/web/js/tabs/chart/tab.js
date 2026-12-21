// The Chart tab: market tabs, the market read, the mounted view and the layout of its rows.
//
// Owns: the mounted view's key, the market read's generation and retry, and the tab's nodes.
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
import { payloads } from "../../core/store.js";
import { uiPx } from "../../core/scale.js";
import { pageVisible } from "../../core/telegram.js";
import { paintScaleButton, paintTradePanel, setTradeBarHost, setTradePanelBox, tradePanelBox, watchTradeBar } from "../../trade/bar.js";
import { chartMarket, chartUnavailable, chartViewOnly, setChartMarket, setChartUnavailable } from "../../trade/market.js";
import { setOrderView, tradeReady, writeLocked } from "../../trade/order.js";
import { activeTab, chartActive, chartLayers, chartTabs, chartView, closeChartTab, openChartTab, saveTabs, scaleOf, sessionFromMs, setChartActive, setChartScale, setTabFutures, tabKey } from "../../trade/prefs.js";
import { button } from "../../ui/button.js";
import { closeSheet } from "../../ui/sheet.js";
import { emptyState } from "../../ui/state.js";
import { tradeSay } from "../../ui/toast.js";
import { markUpdated } from "../../ui/updated.js";
import { setMarketOpener } from "../market-link.js";
import { sections, selectTab, syncBackButton } from "../shell.js";
import { dropChartDetects, mountChartDetects, syncChartDetects } from "./detects.js";
import { chartDrawerKind, chartDrawerOpen, closeChartDrawer, mountChartDrawer, paintPositionsPanel, resetChartDrawer, toggleChartDrawer } from "./drawer.js";
import { openMarketPicker } from "./picker.js";
import { chartLiveButton, disarmTrade, mountTradeStage, onLineMove, onTradeTap, paintChartCore, paintChartNotes, paintPosition, paintSideButtons, paintTradeBusy, previewLabel, releaseArm, tradeArm } from "./stage.js";

// Retry temporarily unavailable market metadata while the same chart stays visible.
const MARKET_RETRY_MS = 5000;

let chartMarketGen = 0;

// The mounted view's tab key, so a repaint keeps the running chart.
let chartMounted = "";

let marketRetryTimer = null;

let marketRow = null;

let marketTabsBox = null;

// Keep the horizontal viewport while the side panel lays the same list out vertically.
let marketStrip = null;

let chartBody = null;

// The panel right of the detects column that takes the market row and the price row while the
// Chart tab is short (placeChartRows), and the mounted view's price row: its caption
// (`hero`, which holds the core chip) and its timeframe switch (`modes`).
let chartSideBox = null;

let chartRows = null;

let chartRoomWatch = null;

// On a short screen the market and price rows move aside to preserve plot height.
// Use height below the presets so stretching a desktop window alone never moves them.
const CHART_ROWS_ASIDE_BELOW_PX = 320;

// Allow for the panel, the chart with its book and the trade row below it.
const CHART_ROWS_ASIDE_MIN_W = 628;

// Once moved, the rows hold their place until the tab is this much past either edge, so a
// window dragged across one does not flicker between the two layouts.
const CHART_ROWS_ASIDE_HYSTERESIS_PX = 12;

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

/** Read the active tab's market: futures or spot, leverage, the position, the minimum. */
function refreshChartMarket() {
    var t = activeTab();
    if (!t) return;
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
            if (chartUnavailable) retry();
            return;
        }
        if (res.ok && res.data && typeof res.data.futures === "boolean") {
            setChartMarket(res.data);
            setChartUnavailable(false);
            if (current === "chart") markUpdated("chart");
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
            setChartMarket("forbidden");
            setChartUnavailable(false);
            paintMarketTabs();
        } else {
            // Preserve a known market and its permissions through a temporary failure.
            if (chartMarket !== "forbidden" && (!chartMarket || typeof chartMarket !== "object")) setChartMarket("error");
            // A broken success body, a network failure or a server error can pass. A rejected
            // request needs new input or a new session, except for market_unavailable above.
            if (res.status < 400 || res.status >= 500) retry();
        }
        paintTradePanel();
        paintChartCore();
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
        setTradePanelBox(host.appendChild(el("div", "trade-panel")));
        watchTradeBar(tradePanelBox);
        chartBody = host.appendChild(el("div", "chart-tab-body"));
        chartSideBox = host.appendChild(el("aside", "chart-side"));
        chartSideBox.setAttribute("data-no-gestures", "");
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
    paintMarketTabs();
    if (!t) {
        releaseArm();
        unmountCoinView();
        chartMounted = "";
        setChartMarket(null);
        closeChartDrawer();
        clear(chartBody);
        chartBody.classList.remove("with-detects");
        dropChartDetects();
        chartRows = null;
        placeChartRows();
        syncChartDetects();
        chartBody.appendChild(emptyState(tr("mini_chart_tab_empty"), chartViewOnly() ? null : { label: tr("mini_chart_market_pick"), run: openMarketPicker }));
        paintTradePanel();
        return;
    }
    if (chartMounted !== tabKey(t) || !viewLive) {
        chartMounted = tabKey(t);
        setChartMarket(null);
        setChartUnavailable(false);
        releaseArm();
        resetChartDrawer();
        syncBackButton();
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
            onTradeMiss: function () {
                haptic("error");
                tradeSay(tr("mini_trade_tap_book"), "warn");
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
            onData: function () {
                paintPosition();
                paintChartCore();
            },
            onFollow: function (on) {
                // LIVE only for a chart that exists and has left the live edge.
                if (chartLiveButton) chartLiveButton.hidden = on || !viewChart;
            }
        });
        chartRows = { hero: view.root.querySelector(".coin-hero"), modes: view.root.querySelector(".coin-modes") };
        mountTradeStage(view);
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
export function initChartTab() {
    setMarketOpener(openChartMarket);
    setOrderView({
        paintBusy: paintTradeBusy,
        disarm: disarmTrade,
        paintPanel: paintTradePanel,
        reread: refreshChartMarket
    });
    setTradeBarHost({
        drawer: function () { return chartDrawerOpen ? chartDrawerKind : null; },
        toggleDrawer: toggleChartDrawer,
        paintNotes: paintChartNotes,
        paintStage: function () {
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

/** Re-place the rows whenever the Chart tab's room changes (a turn, a resized sheet, the bar). */
function watchChartRoom(host) {
    if (typeof ResizeObserver === "function") {
        if (chartRoomWatch) chartRoomWatch.disconnect();
        chartRoomWatch = new ResizeObserver(function () { placeChartRows(); });
        chartRoomWatch.observe(host);
        // The room is what the bar leaves: a bar growing or shrinking moves it too.
        if (tradePanelBox) chartRoomWatch.observe(tradePanelBox);
    } else {
        window.addEventListener("resize", function () { placeChartRows(); });
    }
}

/**
 * The market row and the price row on top of the chart, or in the side panel when the tab is
 * cramped in height (CHART_ROWS_ASIDE_BELOW_PX) and wide enough to spare the panel
 * (CHART_ROWS_ASIDE_MIN_W): the trade bar stays on top either way, and the chart
 * then takes the whole height under it. Decided on the room under the trade bar, which moving
 * the rows does not change, with CHART_ROWS_ASIDE_HYSTERESIS_PX of slack on both edges, so a
 * size near the edge never flips back and forth.
 *
 * A rebuilt list starts at zero. Restore it only after deciding whether it stays horizontal.
 */
function placeChartRows(rebuilt) {
    var host = sections.chart;
    if (!host || !chartSideBox || !marketTabsBox || !chartBody) return;
    // Hidden (another tab): nothing to measure; showing it again resizes and re-places.
    if (!host.clientHeight) return;
    var room = host.clientHeight - (tradePanelBox ? tradePanelBox.offsetHeight : 0);
    var slack = host.classList.contains("rows-aside") ? CHART_ROWS_ASIDE_HYSTERESIS_PX : 0;
    // Both edges are Medium-page sizes (the rows and the panel width follow
    // Settings → Scale), so they move with the scale too.
    var aside = room < uiPx(CHART_ROWS_ASIDE_BELOW_PX) + slack && host.clientWidth >= uiPx(CHART_ROWS_ASIDE_MIN_W) - slack;
    // A scroll and a resize may share a frame. Read the horizontal list before moving it aside.
    if (!rebuilt && marketStrip) rememberMarketScroll(marketTabsBox.querySelector(".market-list"));
    host.classList.toggle("rows-aside", aside);
    host.setAttribute("data-rows", aside ? "aside" : "top");
    chartSideBox.hidden = !aside;
    var hero = chartRows && chartRows.hero;
    var modes = chartRows && chartRows.modes;
    // The timeframe controls survive rotation, but never a change of market.
    [marketRow, chartSideBox].forEach(function (box) {
        Array.prototype.slice.call(box.children).forEach(function (node) {
            if (node !== marketTabsBox && node !== hero && node !== modes) box.removeChild(node);
        });
    });
    var target = aside ? chartSideBox : marketRow;
    var moved = marketTabsBox.parentNode !== target;
    if (moved) target.appendChild(marketTabsBox);
    if (!hero) return;
    if (aside && hero.parentNode !== target) target.appendChild(hero);
    if (!aside && hero.parentNode === chartSideBox) {
        var root = chartBody.querySelector(".coin-view");
        root.insertBefore(hero, root.querySelector(".chart-notes"));
    }
    if (modes.parentNode !== target) target.appendChild(modes);
    if (!aside) placeMarketStrip(rebuilt || moved);
}

/** Save a manual scroll even if the new width is already visible to the scroll handler. */
function rememberMarketScroll(list) {
    if (!marketStrip || !list || !list.isConnected || marketTabsBox.parentNode !== marketRow) return;
    var width = list.clientWidth;
    if (!width) return;
    var offset = list.scrollLeft;
    if (width !== marketStrip.width && offset < marketStrip.offset) {
        // Auto can shrink the chips before the row follows the window. Ignore a
        // clamp at either right edge, but keep a scroll into the middle of the list.
        var limit = list.scrollWidth - width;
        if (offset >= limit - 1) return;
        if (uiPx(1) < marketStrip.scale) {
            var priorLimit = Math.max(0, limit + marketRow.clientWidth - marketStrip.rowWidth);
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
    var left = active.offsetLeft;
    var right = left + active.offsetWidth;
    if (!marketStrip || (marketStrip.left >= marketStrip.offset - 1 &&
        marketStrip.right <= marketStrip.offset + marketStrip.width + 1)) {
        if (left < list.scrollLeft) list.scrollLeft = left;
        else if (right > list.scrollLeft + width) list.scrollLeft = right - width;
    }
    marketStrip = {
        width: width, rowWidth: marketRow.clientWidth, scale: uiPx(1),
        offset: list.scrollLeft, left: left, right: right
    };
}

/** The strip of open markets before the timeframes: one tab per market, each with its ×. */
function paintMarketTabs() {
    if (!marketTabsBox) return;
    // A refresh rebuilds the strip even when the user is browsing other markets.
    var previous = marketTabsBox.querySelector(".market-tab.on");
    if (!previous || previous.getAttribute("data-market-tab") !== chartActive) marketStrip = null;
    else rememberMarketScroll(previous.parentNode);
    clear(marketTabsBox);
    var watch = chartViewOnly();
    marketTabsBox.hidden = !chartTabs.length && watch;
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
        if (t.f !== null) open.appendChild(el("span", "market-tab-kind", t.f ? "F" : "S"));
        tab.appendChild(open);
        var x = button("market-tab-close", "×", function () { closeMarketTab(key); });
        x.setAttribute("aria-label", trf("mini_chart_tab_close", { coin: t.n }));
        tab.appendChild(x);
        list.appendChild(tab);
    });
    if (!watch) {
        var pick = button("market-tab-tool market-pick", tr("mini_chart_market_short") + " ▾", openMarketPicker);
        pick.setAttribute("data-market-pick", "");
        pick.setAttribute("aria-label", tr("mini_picker_title"));
        marketTabsBox.appendChild(pick);
    }
    var held = button("market-tab-tool" + (chartDrawerOpen && chartDrawerKind === "positions" ? " on" : ""), tr("mini_chart_positions_short"), function () {
        toggleChartDrawer("positions");
    });
    held.setAttribute("data-trade", "positions");
    held.setAttribute("aria-label", tr("mini_chart_positions"));
    marketTabsBox.appendChild(held);
    // A refresh can run before ResizeObserver. Choose top or side before replacing
    // the horizontal snapshot with the new list's clamped scroll position.
    if (marketTabsBox.parentNode === marketRow) placeChartRows(true);
}
