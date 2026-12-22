// The report and closed-trade split panes. Owns each saved grip position and
// exports splitPane. The caller supplies both panes and their measured minima.

import { el } from "../core/dom.js";
import { prefRead, prefReadDevice, prefWriteDevice } from "../core/storage.js";
import { landscape } from "../ui/header.js";

/** Clamp both keyboard and pointer input to the content, including after a scale change. */
export function splitPane(host, left, right, name, label, measure) {
    const key = "split_" + name;
    let preferred = Number(prefRead(key));
    let min, max, width, drag;
    const grip = el("div", "report-grip");
    grip.tabIndex = 0;
    grip.dataset.noGestures = "";
    grip.setAttribute("role", "separator");
    grip.setAttribute("aria-label", label);
    grip.setAttribute("aria-orientation", "vertical");
    host.classList.add("report-split");
    host.append(left, grip, right);

    /** Keep the stored width across temporary squeezes and rotation. */
    function place(value) {
        width = Math.min(max, Math.max(min, Math.round(value)));
        host.style.setProperty("--split-width", width + "px");
        grip.setAttribute("aria-valuenow", width);
    }

    /** Fold to one pane if even the two minima cannot fit side by side. */
    function fit() {
        if (!landscape.matches || !host.clientWidth) return;
        const bounds = measure();
        min = Math.ceil(bounds.left);
        const limit = Math.max(min, bounds.limit || Infinity);
        max = Math.floor(Math.min(limit, host.clientWidth - 1 - bounds.right));
        host.classList.toggle("folded", max < min);
        grip.hidden = max <= min;
        if (max < min) return;
        grip.setAttribute("aria-valuemin", min);
        grip.setAttribute("aria-valuemax", max);
        place(drag ? width : preferred || bounds.start || host.clientWidth / 2);
    }

    /** Save once at the end of a drag, avoiding device writes on each move. */
    function save() {
        preferred = width;
        prefWriteDevice(key, String(width));
    }

    grip.addEventListener("pointerdown", event => {
        if (!event.isPrimary || event.button !== 0) return;
        drag = { id: event.pointerId, start: event.clientX, width };
        grip.setPointerCapture(event.pointerId);
    });
    grip.addEventListener("pointermove", event => {
        if (drag?.id === event.pointerId) place(drag.width + event.clientX - drag.start);
    });
    grip.addEventListener("lostpointercapture", event => {
        if (drag?.id !== event.pointerId) return;
        drag = null;
        save();
    });
    grip.addEventListener("keydown", event => {
        const value = { ArrowLeft: width - 8, ArrowRight: width + 8, Home: min, End: max }[event.key];
        if (typeof value !== "number") return;
        event.preventDefault();
        place(value);
        save();
    });

    const observer = new ResizeObserver(fit);
    observer.observe(host);
    prefReadDevice(key, value => {
        preferred = Number(value);
        fit();
    });
    fit();
    return { fit, stop: () => observer.disconnect() };
}
