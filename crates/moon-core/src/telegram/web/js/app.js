// Entry of the Telegram Mini App: wires the modules together and starts the page.
//
// Owns: the startup order: the theme and Telegram chrome first (with the page-wide theme and
//   Escape handlers), then every tab and seam, then the session.
// Exports: nothing; index.html loads it as the one module script.
// Must not: hold state, or logic beyond those two handlers. A new tab is a module under tabs/, its
//   section in index.html, its name in the shell's TAB_NAMES (and TAB_KEYS when it has a button)
//   and one defineTab line here; a new seam is one registration here or in the tab's init.

import { syncCoinView, viewChart } from "./chart/coin-view.js";
import { labels } from "./core/i18n.js";
import { applyUiScale, loadUiScaleFromDevice, onUiScale } from "./core/scale.js";
import { applyChromeColors, applyScheme, webapp } from "./core/telegram.js";
import { syncChartDetects } from "./tabs/chart/detects.js";
import { chartDrawerShown, closeChartDrawer } from "./tabs/chart/drawer.js";
import { CHART_TAB, initChartTab } from "./tabs/chart/tab.js";
import { CORES_TAB, closeCoreDetail, coreDetailOpen, dropCoreDetail } from "./tabs/cores.js";
import { mountDealsSwitch, syncDealsSwitch } from "./tabs/deals.js";
import { DETECTS_TAB, syncDetectsTicker } from "./tabs/detects.js";
import { bindPaneGestures } from "./tabs/gestures.js";
import { ORDERS_TAB } from "./tabs/orders.js";
import { REPORT_TAB, mountReportChrome } from "./tabs/report.js";
import { SETTINGS_TAB, leaveSettingsCategory, loadChartPrefs, loadDetectsPrefFromCloud, settingsCategoryOpen, settingsNavigate, syncScaleChoices } from "./tabs/settings.js";
import { sheetChart, stopSheetChart, syncLiveSheet } from "./tabs/sheets/chart-slot.js";
import { addBackStop, bindChrome, defineTab, onPageVisibility, onTabChange, onVisible, refreshCurrent, startSession, syncBackButton } from "./tabs/shell.js";
import { STRATEGIES_TAB } from "./tabs/strategies.js";
import { TRADES_TAB } from "./tabs/trades.js";
import { stampLegacyLayers } from "./trade/prefs.js";
import { syncInlineFeedback } from "./ui/cmd-line.js";
import { syncHeaderHeight } from "./ui/header.js";
import { bindSheetDrag, closeSheet, onSheetReset, onSheetToggle, sheetOpen } from "./ui/sheet.js";
import { setRetry } from "./ui/state.js";
import { syncReceipts } from "./ui/toast.js";

if (labels.locale) {
    document.documentElement.lang = labels.locale;
}

applyScheme();
applyUiScale();
// Remeasure the header and redraw the canvases when the UI scale changes.
onUiScale(function (scale) {
    syncScaleChoices(scale);
    syncHeaderHeight();
    if (sheetChart) sheetChart.draw();
    if (viewChart) viewChart.draw();
});
if (webapp) {
    if (webapp.onEvent) {
        webapp.onEvent("themeChanged", function () {
            applyScheme();
            applyChromeColors();
            syncHeaderHeight();
            // The canvas reads its colours from the scheme's tokens at draw time.
            if (sheetChart) sheetChart.draw();
            if (viewChart) viewChart.draw();
        });
    }
    webapp.ready();
    webapp.expand();
    applyChromeColors();
}

document.addEventListener("keydown", function (event) {
    if (sheetOpen && event.key === "Escape") closeSheet();
    else if (chartDrawerShown() && event.key === "Escape") closeChartDrawer();
});
stampLegacyLayers();

// The tabs and the seams between the modules, wired before the page starts.
defineTab("report", REPORT_TAB);
defineTab("cores", CORES_TAB);
defineTab("detects", DETECTS_TAB);
defineTab("orders", ORDERS_TAB);
defineTab("trades", TRADES_TAB);
defineTab("strategies", STRATEGIES_TAB);
defineTab("chart", CHART_TAB);
defineTab("settings", SETTINGS_TAB);
initChartTab(settingsNavigate);
// A tab change: the core detail closes, and the detects ticker, the market view's poll and the
// deals switch follow the shown tab.
onTabChange(dropCoreDetail);
onTabChange(syncDetectsTicker);
onTabChange(syncCoinView);
onTabChange(syncDealsSwitch);
onTabChange(syncInlineFeedback);
onTabChange(syncReceipts);
// The page shown or hidden: every poll of a hidden page stops, and resumes when it shows.
onPageVisibility(syncLiveSheet);
onPageVisibility(syncCoinView);
onPageVisibility(syncChartDetects);
onPageVisibility(syncDetectsTicker);
onPageVisibility(syncReceipts);
// Back closes the first of these that is open, else it folds the open groups.
addBackStop({ open: function () { return sheetOpen; }, close: closeSheet });
addBackStop({ open: chartDrawerShown, close: closeChartDrawer });
addBackStop({ open: coreDetailOpen, close: closeCoreDetail });
addBackStop({ open: settingsCategoryOpen, close: leaveSettingsCategory });
onSheetReset(stopSheetChart);
onSheetToggle(syncBackButton);
setRetry(refreshCurrent);

bindChrome(settingsNavigate);
mountReportChrome();
mountDealsSwitch();
bindPaneGestures();
bindSheetDrag();
document.addEventListener("visibilitychange", onVisible);
if (webapp && typeof webapp.onEvent === "function") {
    // Bot API 8.0: a minimised Mini App stays "visible" to the document but is not seen.
    webapp.onEvent("activated", onVisible);
    webapp.onEvent("deactivated", onVisible);
}
// Bot API 7.7: the pull-to-refresh and sheet drags own vertical swipes, so Telegram must not also
// read them as "close the app". The header's close button still closes it.
if (webapp && typeof webapp.disableVerticalSwipes === "function") webapp.disableVerticalSwipes();
loadDetectsPrefFromCloud();
loadChartPrefs();
loadUiScaleFromDevice();
startSession();
