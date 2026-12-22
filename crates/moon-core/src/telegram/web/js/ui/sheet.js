// The bottom sheet: open, close, drag to close, and its generation token.
//
// Owns: the sheet node, its backdrop, whether it is open, and the token a newer sheet bumps.
// Exports: sheet, sheetOpen, sheetToken, resetSheet, showSheet, closeSheet, sheetHead, whereOf,
//   chartSheet, bindSheetDrag, and the hooks onSheetReset and onSheetToggle.
// Must not: know what fills it: whoever fills it stops its own timers through onSheetReset.

import { clear, el, ownsHorizontalTouch } from "../core/dom.js";
import { sideClass, sideLabel } from "../core/format.js";
import { hapticImpact } from "../core/haptics.js";
import { tr } from "../core/i18n.js";
import { button, chartIcon } from "./button.js";
import { landscape } from "./header.js";
import { fullName } from "./name.js";

export const sheet = document.getElementById("sheet");

let sheetBackdrop = null;
let opener = null;
let beside = null;
let resumeDetail = null;
const background = document.querySelectorAll(".app-header, #startup, #app-main, #app-nav");

export let sheetOpen = false;

// Every sheet open and close bumps it; a reply or timer of an older sheet sees the change and stops.
export let sheetToken = 0;

// Whoever fills the sheet stops its own timers and charts here (onSheetReset), in order.
const sheetTeardowns = [];

// Run after the sheet opens or closes (onSheetToggle): the Back button follows it.
const sheetListeners = [];

/** Run `teardown()` whenever the sheet's content is torn down. */
export function onSheetReset(teardown) {
    sheetTeardowns.push(teardown);
}

/** Run `listener()` after the sheet opens or closes. */
export function onSheetToggle(listener) {
    sheetListeners.push(listener);
}

function sheetToggled() {
    var i;
    for (i = 0; i < sheetListeners.length; i++) sheetListeners[i]();
}

// Stop the previous sheet's chart and timers, empty the sheet and start a new generation.
export function resetSheet() {
    sheetToken += 1;
    beside = null;
    var i;
    for (i = 0; i < sheetTeardowns.length; i++) sheetTeardowns[i]();
    if (sheet) clear(sheet);
    return sheetToken;
}

/** Shared deal title, full core name and labelled close control. */
export function sheetHead(coin, side, where) {
    var head = el("div", "sheet-head");
    var titleBox = el("div", "grow");
    var top = el("div", "order-top");
    var title = el("span", "name order-coin", coin || "");
    title.id = "sheet-title";
    top.appendChild(title);
    top.appendChild(el("span", "badge order-side " + sideClass(side), sideLabel(side)));
    titleBox.appendChild(top);
    // The core name in full, then the exchange; wraps, never cut.
    var meta = el("div", "sub trade-meta");
    if (where.length) fullName(meta, where[0]);
    if (where.length > 1) {
        meta.appendChild(document.createTextNode(" "));
        meta.appendChild(el("span", "trade-when", "· " + where.slice(1).join(" · ")));
    }
    titleBox.appendChild(meta);
    head.appendChild(titleBox);
    var closeBtn = chartCloseButton(closeSheet);
    head.appendChild(closeBtn);
    sheet.appendChild(head);
    return closeBtn;
}

export function whereOf(item) {
    var where = [];
    if (item.core_name) where.push(item.core_name);
    if (item.exchange) where.push(item.exchange);
    return where;
}

/** Keep the title pinned and the full account name reachable on short screens. */
function placeMetadata() {
    var scroll = sheet.querySelector(".sheet-scroll");
    var meta = sheet.querySelector(".trade-meta");
    if (!scroll || !meta) return;
    if (landscape.matches) scroll.prepend(meta);
    else sheet.querySelector(".sheet-head .grow").appendChild(meta);
}

landscape.addEventListener("change", placeMetadata);

/** Recompute the ends on each Tab since a live read can remove or disable an action. */
document.addEventListener("keydown", function (event) {
    if (!sheetOpen || beside?.active() || event.key !== "Tab" || event.defaultPrevented) return;
    var items = Array.from(sheet.querySelectorAll("button, input, select, textarea, a[href], [tabindex]"))
        .filter(item => item.tabIndex >= 0 && !item.disabled && item.getClientRects().length);
    var active = document.activeElement;
    if (!items.includes(active) || active === (event.shiftKey ? items[0] : items[items.length - 1])) {
        event.preventDefault();
        var target = event.shiftKey ? items[items.length - 1] : items[0];
        if (target) target.focus();
    }
});

/** A docked detail leaves navigation and the adjoining list available. */
export function syncSheetDock() {
    if (!sheetOpen) return;
    var docked = !!beside?.active();
    sheetBackdrop.hidden = docked;
    sheet.setAttribute("aria-modal", String(!docked));
    background.forEach(node => { node.inert = !docked; });
}

/** Keep the title and trading controls outside the scrolling detail body. */
export function showSheet(focus, dock) {
    beside = dock;
    if (!sheetBackdrop) {
        sheetBackdrop = el("div", "sheet-backdrop");
        sheetBackdrop.addEventListener("click", closeSheet);
        document.body.appendChild(sheetBackdrop);
    }
    var detail = !!sheet.querySelector(".sheet-result");
    sheet.classList.toggle("side-sheet", detail);
    if (detail && !sheet.querySelector(".sheet-scroll")) {
        var scroll = el("div", "sheet-scroll");
        var head = sheet.querySelector(".sheet-head");
        while (head.nextElementSibling && !head.nextElementSibling.matches(".chart-actions")) {
            scroll.appendChild(head.nextElementSibling);
        }
        head.after(scroll);
        placeMetadata();
    }
    sheetBackdrop.hidden = false;
    sheet.setAttribute("aria-labelledby", "sheet-title");
    sheet.hidden = false;
    if (!sheetOpen) opener = document.activeElement;
    sheetOpen = true;
    syncSheetDock();
    focus.focus();
    sheetToggled();
}

/** Stop sheet-owned work before returning control to the visible pane. */
export function closeSheet() {
    if (!sheetOpen) return;
    sheetOpen = false;
    resetSheet();
    if (sheet) {
        sheet.hidden = true;
        sheet.classList.remove("chart-sheet", "dragging", "side-sheet");
        sheet.style.transform = "";
    }
    if (sheetBackdrop) sheetBackdrop.hidden = true;
    background.forEach(node => { node.inert = false; });
    sheetToggled();
    var previous = opener;
    opener = null;
    var resume = resumeDetail;
    resumeDetail = null;
    if (resume) queueMicrotask(resume);
    // Let a shortcut finish navigation or another sheet take focus first.
    requestAnimationFrame(function () {
        if (sheetOpen || document.activeElement !== document.body) return;
        var target = previous && previous !== document.body && !previous.disabled && previous.getClientRects().length
            ? previous : document.querySelector(".chart-screen:not([hidden]) .chart-more, #app-nav .active") || document.getElementById("app-more");
        if (target) target.focus({ preventScroll: true });
    });
}

/** The chart's panels and sheets share a full-size, labelled close target. */
export function chartCloseButton(close) {
    var b = button("sheet-close chart-close", "", close);
    b.setAttribute("aria-label", tr("mini_close"));
    b.appendChild(chartIcon("close"));
    return b;
}

/** Open the sheet with `build(body)` under a title, for the pickers and editors. */
export function chartSheet(titleText, build) {
    if (beside?.active()) resumeDetail = beside.resume;
    resetSheet();
    var head = el("div", "sheet-head");
    var title = el("div", "name grow", titleText);
    title.id = "sheet-title";
    head.appendChild(title);
    var closeBtn = chartCloseButton(closeSheet);
    head.appendChild(closeBtn);
    sheet.appendChild(head);
    var body = sheet.appendChild(el("div", "chart-sheet-body"));
    build(body);
    showSheet(closeBtn);
    return body;
}

// A sheet dragged down this far, or flicked, closes.
const SHEET_CLOSE_PX = 96;

const SHEET_FLICK = 0.6;

const SHEET_FLICK_MIN_PX = 24;

/**
 * Drag the open sheet down (right in the landscape side panel) by its head or any spot outside the chart; far enough or a flick
 * closes it, anything less springs back. Only from the sheet's own top, so scrolling the
 * sheet's content up is never a close.
 */
export function bindSheetDrag() {
    if (!sheet) return;
    var d = null;
    sheet.addEventListener("touchstart", function (e) {
        d = null;
        var right = landscape.matches && sheet.classList.contains("side-sheet");
        if (e.touches.length !== 1 || (!right && sheet.scrollTop > 0)) return;
        if (e.target.closest && e.target.closest(".chart-wrap, .sheet-outcomes")) return;
        var scroll = e.target.closest(".sheet-scroll");
        if (!right && (scroll || (beside && sheet.querySelector(".sheet-scroll")))?.scrollTop > 0) return;
        if (ownsHorizontalTouch(e.target, sheet)) return;
        d = { y: e.touches[0].clientY, x: e.touches[0].clientX, at: Date.now(), right, dy: 0, axis: null };
    }, { passive: true });
    sheet.addEventListener("touchmove", function (e) {
        if (!d) return;
        var dy = e.touches[0].clientY - d.y;
        var dx = e.touches[0].clientX - d.x;
        if (d.right) [dx, dy] = [dy, dx];
        if (!d.axis && (Math.abs(dx) > 8 || Math.abs(dy) > 8)) d.axis = dy > 0 && Math.abs(dy) > Math.abs(dx) ? "down" : "other";
        if (d.axis !== "down" || (!d.right && sheet.scrollTop > 0)) return;
        d.dy = Math.max(0, dy);
        sheet.classList.add("dragging");
        sheet.style.transform = (d.right ? "translateX(" : "translateY(") + d.dy.toFixed(1) + "px)";
        if (e.cancelable) e.preventDefault();
    }, { passive: false });
    function end(ok) {
        var s = d;
        d = null;
        if (!s || s.axis !== "down") return;
        sheet.classList.remove("dragging");
        sheet.style.transform = "";
        var speed = s.dy / Math.max(1, Date.now() - s.at);
        if (ok && (s.dy >= SHEET_CLOSE_PX || (s.dy >= SHEET_FLICK_MIN_PX && speed >= SHEET_FLICK))) {
            hapticImpact("light");
            closeSheet();
        }
    }
    sheet.addEventListener("touchend", function () { end(true); });
    sheet.addEventListener("touchcancel", function () { end(false); });
}
