// Command feedback shared by list tabs, sheets and the chart. No requests or retries here.
//
// showCmdLine(text, tone, context) returns a dismiss function. Use pos/warn/neg or pending.
// For sheet actions use commandTarget(path, body, order) from tabs/outcomes before confirmation.
// Pass its context to commandResult or orderNotice(partial/gone/denied/changed/old, context, age).
// For custom lines pass {detail, action, target, token, identity, kind}, and optionally
// {until(pane, data)} to keep a line until a matching fresh read. A true result removes it.
// syncReadFeedback(pane) applies optional {refreshing: {pane, text}} only during that read.
// An inline() predicate parks the same pending line while its original notice is visible.
// reportRead is for successful snapshots only. showScreenStatus has its own four-second timer.
// showOrderCheck follows Panic and cancellations from either the chart or a list.

import { el } from "../core/dom.js";
import { tr, trf } from "../core/i18n.js";
import { onSheetToggle, sheet, sheetOpen, sheetToken } from "./sheet.js";

const stack = document.getElementById("cmd-status");
const screen = document.getElementById("fullscreen-status");
const host = stack.parentNode;
const lines = new Set();
const followed = new WeakMap();
let stopScreenExpiry;

/** In landscape the rail can scroll instead of the stack inside it. */
function scrollPort(list) {
    return list === stack && getComputedStyle(host).overflowY === "auto" ? host : list;
}

/** Before a trade receipt's first frame, a later arrival may have scrolled it away. */
export function revealReceipt(node) {
    var list = scrollPort(stack);
    var box = list.getBoundingClientRect();
    var row = node.getBoundingClientRect();
    if (!box.height || !row.height) return false;
    // For a line taller than the port, show its beginning and let the reader scroll.
    var offset = row.top - box.top;
    var bottom = offset + Math.min(row.height, box.height) - box.height;
    if (offset >= -1 && bottom <= 1) return true;
    list.scrollTop += offset < 0 ? offset : bottom;
    return false;
}

/** Follow new results and resize with them until the user scrolls to an older line. */
function reveal(list, arrived = false) {
    list = scrollPort(list);
    var last = list === host ? (screen.textContent ? screen : stack.lastElementChild) : list.lastElementChild;
    var overflow = list.scrollHeight > list.clientHeight + 1;
    list.classList.toggle("more-lines", overflow);
    if (overflow && last) {
        list.tabIndex = 0;
        if (!arrived && followed.get(list) !== list.scrollTop) return;
        list.scrollTop = list.scrollHeight - Math.max(list.clientHeight, last.offsetHeight);
    } else list.removeAttribute("tabindex");
    followed.set(list, list.scrollTop);
}

/** Rotation, text size and native failure rows can all change the available space. */
function sizeFeedback() {
    host.style.setProperty("--sheet-h", sheet.offsetHeight + "px");
    document.documentElement.style.setProperty("--feedback-h", host.offsetHeight + "px");
    // Rotation or a sheet can move scrolling between the rail and its command list.
    var inactive = getComputedStyle(host).overflowY === "auto" ? stack : host;
    inactive.classList.remove("more-lines");
    inactive.removeAttribute("tabindex");
    reveal(stack);
    var slot = sheet.querySelector(".sheet-outcomes");
    if (slot) reveal(slot);
}

if (typeof ResizeObserver === "function") {
    var sizes = new ResizeObserver(sizeFeedback);
    sizes.observe(sheet);
    sizes.observe(host);
    sizes.observe(stack);
}

/** Only a late receipt with a still-visible destination offers navigation. */
function syncReturn(line) {
    var { context, node } = line;
    if (!context.returnToTarget) return;
    var active = !sheetOpen && node.parentNode === stack && context.canReturn();
    if (active === !!node.onclick) return;
    if (active) {
        node.setAttribute("role", "button");
        node.tabIndex = 0;
        node.onclick = context.returnToTarget;
        node.onkeydown = function (event) {
            if (event.key !== "Enter" && event.key !== " ") return;
            event.preventDefault();
            node.click();
        };
    } else {
        node.removeAttribute("role");
        node.removeAttribute("tabindex");
        node.onclick = node.onkeydown = null;
    }
}

/** Keep the same labelled receipt through navigation, failed reads and missing targets. */
export function syncReadFeedback(pane) {
    for (var line of lines) {
        var refresh = line.context.refreshing;
        if (!refresh) continue;
        var text = refresh.pane === pane ? refresh.text : line.text;
        if (line.message === text) continue;
        line.message = text;
        renderMessage(line, null);
    }
}

/** Never put a delayed answer into a replacement sheet, even for the same market. */
function place(line) {
    var { node, context } = line;
    if (!sheetOpen && context.inline?.()) {
        node.remove();
        return;
    }
    var slot = sheetOpen && context.token === sheetToken && sheet.querySelector(".sheet-outcomes");
    if (slot && slot.dataset[context.kind] !== context.identity) slot = null;
    if (!sheetOpen && context.slot) slot = context.slot();
    renderMessage(line, slot);
    (slot || stack).appendChild(node);
    syncReturn(line);
    reveal(slot || stack, true);
}

/** Keep inline order receipts compact without reordering or scrolling other results. */
function renderMessage({ node, message: text, context }, slot) {
    var late = !slot && context.action && context.target && (sheetOpen || context.token != null || context.inline || context.slot || context.kind === "trade");
    node.textContent = late || context.alwaysLabel ? trf("mini_cmd_late", { action: context.action, target: context.target, result: text }) : text;
    if (context.detail) node.appendChild(el("small", "", context.detail));
    else if (slot && context.receipt) node.textContent += " · " + context.receipt;
}

/** Only reparent on a visibility change, preserving scroll when a panel repaints. */
export function syncInlineFeedback() {
    for (var line of lines) {
        if (line.context.slot && !sheetOpen && line.node.parentNode !== (line.context.slot() || stack)) place(line);
        else syncReturn(line);
        if (!line.context.inline || sheetOpen) continue;
        var needsStack = !line.context.inline();
        if (line.node.isConnected !== needsStack) place(line);
    }
}

onSheetToggle(function () {
    lines.forEach(place);
    sizeFeedback();
});

/** Reveal a new result once, whether it expires on a timer or on the next matching read. */
export function showCmdLine(text, tone, context) {
    context = context || {};
    // Starting another action supersedes ordinary feedback, never a pending read or a native reply.
    if (tone === "pending") {
        for (var old of lines) {
            if (!old.context.until) old.dismiss();
        }
    }
    var node = el("div", "cmd-status " + (tone || "pos"));
    var line = { node, text, message: text, context, dismiss };
    place(line);
    lines.add(line);
    context.reveal?.(node);
    /** A timer and a matching read may race each other. */
    function dismiss() {
        if (stopExpiry) stopExpiry();
        lines.delete(line);
        var list = node.parentNode;
        node.remove();
        if (list) reveal(list);
    }
    var stopExpiry = context.until ? null : visibleExpiry(node, dismiss);
    return dismiss;
}

/** A matching read can retire a receipt without claiming that the command caused the change. */
export function showOrderCheck(path, body, context, timeout) {
    var all = path === "/api/core/cancel_all";
    // Give cancellations the same observation window as the bot's Control menu. A failed
    // or unrelated read cannot settle the line, even after the window has elapsed.
    var deadline = Date.now() + 10000;
    /** A closed position can disappear before an armed Panic flag is ever seen. */
    function until(pane, data) {
        if (all) {
            // A remaining row can be a position. Only Cores can tell whether buys remain.
            if (pane === "orders" && Array.isArray(data.orders)) return !data.orders.some(o => o.core === body.core);
            if (pane !== "cores" || !Array.isArray(data.cores)) return false;
            if (data.cores.some(c => c.id === body.core && c.pending_buys === 0)) return true;
        } else if (pane === "orders" && Array.isArray(data.orders)) {
            if (path === "/api/panic") {
                var row = data.orders.find(o => o.core === body.core && o.market === body.market);
                if (!row || row.panic_armed === body.on) return true;
            } else if (!data.orders.some(o => o.core === body.core && o.uid === body.uid)) return true;
        } else return false;
        if (Date.now() < deadline) return false;
        showCmdLine(tr("mini_cmd_unknown"), "warn", { ...context, alwaysLabel: all });
        return true;
    }
    var detail = tr(all ? "mini_cmd_wait_cores" : "mini_cmd_wait_orders");
    if (context.kind === "market" || context.kind === "order") detail = context.action + " · " + detail;
    showCmdLine(tr(timeout ? "mini_cmd_sent" : "mini_cmd_unknown"), timeout ? "warn" : "neg",
        { ...context, alwaysLabel: all, detail, until });
}

/** The orders endpoint is a complete snapshot, including the absence of a cancelled order. */
export function reportRead(pane, data) {
    for (var line of Array.from(lines)) {
        if (line.context.until && line.context.until(pane, data)) {
            line.dismiss();
        }
    }
}

/** A window reply can arrive after More was dismissed or after a trading result. */
export function showScreenStatus(text) {
    if (stopScreenExpiry) stopScreenExpiry();
    screen.textContent = text;
    if (screen.parentNode === host) reveal(stack, true);
    stopScreenExpiry = text ? visibleExpiry(screen, () => showScreenStatus(""), 10000) : null;
}

/** Trade receipts and price picks temporarily hide window feedback. Give each reply
 * its full four seconds once visible, including browsers without ResizeObserver. */
function visibleExpiry(node, expire, maxAge) {
    var revealBy = maxAge ? Date.now() + maxAge : null;
    var timer = null;
    var visibility = typeof ResizeObserver === "function" ? new ResizeObserver(syncExpiry) : null;
    /** A resize that leaves the reply visible must not restart its timer. */
    function syncExpiry() {
        if (!node.getClientRects().length) {
            clearTimeout(timer);
            timer = visibility ? null : setTimeout(syncExpiry, 500);
        } else if (timer === null || !visibility) {
            // Only expire stale window replies on admission, never during their visible interval.
            if (revealBy !== null && Date.now() >= revealBy) return expire();
            timer = setTimeout(function () {
                if (node.getClientRects().length) expire();
                else syncExpiry();
            }, 4000);
        }
    }
    if (visibility) visibility.observe(node);
    syncExpiry();
    return function () {
        clearTimeout(timer);
        if (visibility) visibility.disconnect();
    };
}
