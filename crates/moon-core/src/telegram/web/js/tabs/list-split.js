// Orders and Cores landscape layouts. Keep the two panes and divider mounted across polls.
// Exports listSplit. The caller owns selection and what goes into each pane.

import { el } from "../core/dom.js";
import { tr } from "../core/i18n.js";
import { prefRead, prefReadDevice, prefWriteDevice } from "../core/storage.js";
import { landscape } from "../ui/header.js";

const MIN_LIST = 200;
const GUTTER = 22;
const MIN_DETAIL = 300;

/** Keep a phone's preferred width even when a short rotation temporarily cannot fit both panes. */
export function listSplit(host, limit, changed) {
    var existing = host.querySelector(".list-split");
    if (existing) return existing;
    var name = host.dataset.tab;
    var key = "mt_list_width_" + name;
    var wanted = Number(prefRead(key)) || 230;
    var root = host.appendChild(el("div", "list-split"));
    var list = root.appendChild(el("div", "split-list"));
    var grip = root.appendChild(el("div", "list-grip"));
    root.appendChild(el("div", "split-detail"));
    var start;
    grip.tabIndex = 0;
    grip.setAttribute("role", "separator");
    grip.setAttribute("aria-orientation", "vertical");
    grip.setAttribute("aria-label", tr("mini_list_width"));
    grip.setAttribute("aria-valuemin", MIN_LIST);
    grip.dataset.noGestures = "";
    /** Use the available content box, after Telegram's insets and the navigation rail. */
    function size() {
        var max = Math.min(limit, root.clientWidth - GUTTER - MIN_DETAIL);
        var split = landscape.matches && max >= MIN_LIST;
        var width = Math.min(max, Math.max(MIN_LIST, Math.round(wanted)));
        if (split) {
            root.style.setProperty("--list-width", width + "px");
            if (name === "orders") document.body.style.setProperty("--order-list-edge", (root.getBoundingClientRect().left + width + GUTTER) + "px");
            grip.setAttribute("aria-valuemax", max);
            grip.setAttribute("aria-valuenow", width);
        }
        if (split !== root.classList.contains("split")) {
            root.classList.toggle("split", split);
            changed();
        }
    }
    /** Save only a user move, never a layout constraint. */
    function resize(value) {
        wanted = Math.round(Math.max(MIN_LIST, Math.min(Number(grip.getAttribute("aria-valuemax")), value)));
        size();
    }
    grip.addEventListener("pointerdown", function (event) {
        start = event.clientX - list.offsetWidth;
        grip.setPointerCapture(event.pointerId);
    });
    grip.addEventListener("pointermove", function (event) {
        if (grip.hasPointerCapture(event.pointerId)) resize(event.clientX - start);
    });
    grip.addEventListener("lostpointercapture", function () {
        start = undefined;
        prefWriteDevice(key, String(wanted));
    });
    grip.addEventListener("keydown", function (event) {
        if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
        event.preventDefault();
        resize(list.offsetWidth + (event.key === "ArrowRight" ? 10 : -10));
        prefWriteDevice(key, String(wanted));
    });
    var observer = new ResizeObserver(function () {
        if (!root.isConnected) return observer.disconnect();
        if (root.clientWidth) size();
    });
    observer.observe(root);
    // The initial paint already owns the first selection, no recursive repaint needed.
    root.classList.toggle("split", landscape.matches && root.clientWidth >= MIN_LIST + GUTTER + MIN_DETAIL);
    size();
    prefReadDevice(key, value => {
        if (start !== undefined || !root.isConnected) return;
        wanted = Number(value) || wanted;
        size();
    });
    return root;
}
