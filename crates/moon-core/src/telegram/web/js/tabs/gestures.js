// Touch gestures of the list panes: a sideways swipe changes the tab, a pull from the top
// refreshes.
//
// Owns: the direction and travel of the current list gesture.
// Exports: bindPaneGestures.
// Must not: act on the chart: the chart owns its own touches (data-no-gestures).

import { innerScrolled, ownsHorizontalTouch } from "../core/dom.js";
import { current } from "../core/nav.js";
import { PULL_TRIGGER_PX, paintPull } from "../ui/pull.js";
import { sheetOpen } from "../ui/sheet.js";
import { coreDetailId } from "./cores.js";
import { NAV_ORDER, dealsSegment, main, navTabOf, refreshCurrent, selectTab, sessionOk } from "./shell.js";

// A horizontal swipe must travel this far, mostly sideways, within this time to change tabs.
const SWIPE_MIN_PX = 64;

const SWIPE_MAX_MS = 700;

/** Move one tab left (-1) or right (+1) along the bottom bar. */
function stepTab(dir) {
    if (!current) return;
    var at = NAV_ORDER.indexOf(navTabOf(current));
    var next = NAV_ORDER[at + dir];
    if (at < 0 || !next) return;
    selectTab(next === "deals" ? dealsSegment : next);
}

/**
 * Touch gestures of the list panes: a sideways swipe changes the tab, a pull down from the
 * top refreshes. The first 10 px of travel pick the axis, so a vertical scroll never turns
 * into a tab change and a sideways swipe never refreshes.
 */
export function bindPaneGestures() {
    var g = null;
    main.addEventListener("touchstart", function (e) {
        // A second finger cancels the gesture before touchend can retract its disc.
        if (g && g.pull) paintPull(null);
        g = null;
        if (e.touches.length !== 1 || sheetOpen || !sessionOk) return;
        // The chart's trade stage owns every touch on it: holds, taps and drags.
        if (e.target.closest && e.target.closest("[data-no-gestures]")) return;
        var t = e.touches[0];
        g = {
            x: t.clientX,
            y: t.clientY,
            at: Date.now(),
            axis: null,
            sideways: !ownsHorizontalTouch(e.target, main) && coreDetailId == null,
            top: (window.pageYOffset || document.documentElement.scrollTop || 0) <= 0
                && !innerScrolled(e.target, main),
            pull: 0
        };
    }, { passive: true });
    main.addEventListener("touchmove", function (e) {
        if (!g || e.touches.length !== 1) return;
        var t = e.touches[0];
        var dx = t.clientX - g.x;
        var dy = t.clientY - g.y;
        if (!g.axis && (Math.abs(dx) > 10 || Math.abs(dy) > 10)) {
            g.axis = Math.abs(dx) > Math.abs(dy) * 1.5 ? "x" : "y";
        }
        if (g.axis === "y" && g.top) {
            // Resistance: the disc follows at half the finger's travel; back above the start
            // there is no pull left to release.
            g.pull = Math.max(0, dy * 0.5);
            paintPull(g.pull || null);
        }
    }, { passive: true });
    function end(e, ok) {
        var s = g;
        g = null;
        if (!s) return;
        if (s.pull) paintPull(null);
        if (!ok) return;
        if (s.pull >= PULL_TRIGGER_PX) {
            refreshCurrent();
            return;
        }
        if (s.axis !== "x" || !s.sideways) return;
        var t = e.changedTouches[0];
        var dx = t.clientX - s.x;
        var dy = t.clientY - s.y;
        if (Math.abs(dx) < SWIPE_MIN_PX || Math.abs(dx) < Math.abs(dy) * 1.5) return;
        if (Date.now() - s.at > SWIPE_MAX_MS) return;
        stepTab(dx < 0 ? 1 : -1);
    }
    main.addEventListener("touchend", function (e) { end(e, true); });
    main.addEventListener("touchcancel", function (e) { end(e, false); });
}
