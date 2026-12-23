// Controls shared by notification settings and strategy parameters.
// Export splitColumns, searchBox and disable. Never own a draft or send a command.

import { el } from "../core/dom.js";
import { tr } from "../core/i18n.js";
import { onUiScale, tapMin, uiPx } from "../core/scale.js";
import { prefRead, prefReadDevice, prefWriteDevice } from "../core/storage.js";
import { button } from "../ui/button.js";
import { landscape } from "../ui/header.js";

/** Keep native, visual and assistive disabled states together. */
export function disable(node, reason) {
    node.disabled = !!reason;
    node.setAttribute("aria-disabled", String(!!reason));
    if (reason) node.title = reason;
    else node.removeAttribute("title");
    return node;
}

/** Give clearing the filter its own full target, independent of the platform search icon. */
export function searchBox(input, run) {
    var box = el("div", "settings-search");
    var reset = button("", "×", function () {
        input.value = "";
        input.dispatchEvent(new Event("input"));
        input.focus();
    });
    reset.setAttribute("aria-label", tr("mini_search_clear"));
    reset.hidden = !input.value || input.disabled;
    input.addEventListener("input", function () {
        reset.hidden = !input.value;
        run(input.value);
    });
    box.append(input, reset);
    return box;
}

/** Size the left column within the available space. A temporary resize never rewrites the preference.
 * The divider owns its whole column so neither a swipe nor a neighbouring button takes the drag. */
export function splitColumns(host, key, label, min, max, initial, right, threshold, changed) {
    var grip = el("div", "settings-divider");
    grip.dataset.noGestures = "";
    grip.tabIndex = 0;
    grip.setAttribute("role", "separator");
    grip.setAttribute("aria-orientation", "vertical");
    grip.setAttribute("aria-label", label);
    var preferred = Number(prefRead(key)) || initial;
    var limit, width, split;
    /** Clamp against the space remaining after the navigation rail and safe insets. */
    function resize() {
        if (!host.clientWidth) return;
        var available = host.clientWidth - tapMin();
        limit = Math.min(max, available - right);
        width = Math.max(min, Math.min(preferred || Math.round(available / 2), limit));
        host.style.setProperty("--split-width", width + "px");
        grip.setAttribute("aria-valuemin", min);
        grip.setAttribute("aria-valuemax", Math.max(min, limit));
        grip.setAttribute("aria-valuenow", width);
        var breakpoint = landscape.matches ? threshold : Math.min(threshold, 720);
        var next = limit >= min && window.innerWidth >= Math.max(breakpoint, uiPx(breakpoint));
        if (next === split) return;
        split = next;
        host.classList.toggle("two-columns", split);
        changed(split);
    }
    /** A pointer drag and keyboard steps share the same bounds. */
    function move(next) {
        preferred = Math.max(min, Math.min(limit, Math.round(next)));
        resize();
    }
    grip.addEventListener("pointerdown", function (event) {
        if (event.button !== 0 || !event.isPrimary) return;
        var offset = event.clientX - width;
        grip.setPointerCapture(event.pointerId);
        grip.onpointermove = e => move(e.clientX - offset);
        grip.onlostpointercapture = function () {
            grip.onpointermove = null;
            prefWriteDevice(key, String(width));
        };
    });
    grip.addEventListener("keydown", function (event) {
        if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
        event.preventDefault();
        move(event.key === "Home" ? min : event.key === "End" ? limit : width + (event.key === "ArrowRight" ? 8 : -8));
        prefWriteDevice(key, String(width));
    });
    new ResizeObserver(resize).observe(host);
    onUiScale(resize);
    prefReadDevice(key, value => {
        preferred = Number(value) || initial;
        resize();
    });
    return grip;
}
