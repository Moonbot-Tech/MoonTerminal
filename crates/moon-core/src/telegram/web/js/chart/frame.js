// The chart's frame around the canvas: loading, state boxes, the legend, the level list and the
// live tag.
//
// Owns: nothing.
// Exports: chartSkeleton, chartState, chartLegend, chartLevels, levelTone, hasLevel, levelColor, chartArea,
//   setLiveTag, staleSeconds, chartTransient.
// Must not: draw on the canvas.

import { clear, el } from "../core/dom.js";
import { finiteNumber } from "../core/format.js";
import { pluralForm, tr, trf } from "../core/i18n.js";
import { button } from "../ui/button.js";
import { cssVar, lineStyle } from "./style.js";

// A tick read that may succeed if asked again: busy (503), late (504) or no connection (0).
export function chartTransient(res) {
    return res.status === 503 || res.status === 504 || res.status === 0;
}

/** A tape can request short bars within the same busy frame as a live plot. */
export function chartSkeleton(host, bars) {
    clear(host);
    var box = el("div", "chart-state chart-loading");
    box.setAttribute("aria-busy", "true");
    if (bars) {
        for (const width of bars) box.appendChild(el("div", "skel")).style.width = width;
    } else box.appendChild(el("div", "chart-skeleton"));
    box.appendChild(el("p", "sr-only", tr("mini_chart_loading")));
    host.appendChild(box);
}

// A dashed box in place of the chart: a title, a note, and «Retry» when `onRetry` is given.
export function chartState(host, title, note, onRetry) {
    clear(host);
    var box = el("div", "chart-state");
    box.appendChild(el("div", "chart-state-title", title));
    if (note) box.appendChild(el("div", "", note));
    if (onRetry) box.appendChild(button("chart-retry", tr("mini_retry"), onRetry));
    host.appendChild(box);
}

export function chartLegend(host, items) {
    clear(host);
    var i;
    for (i = 0; i < items.length; i++) {
        var item = el("span", "");
        if (items[i].color) {
            var mark = el("i", items[i].dot ? "dot" + (items[i].square ? " square" : "") : "");
            if (items[i].dot) mark.style.background = "var(" + items[i].color + ")";
            else {
                // The swatch wears its line's pen, so the legend reads like the plot.
                var pen = lineStyle(cssVar, items[i].color);
                mark.style.borderTopWidth = pen.width + "px";
                mark.style.borderTopStyle = pen.dashed ? "dashed" : "solid";
                mark.style.borderColor = "var(" + items[i].color + ")";
            }
            item.appendChild(mark);
        }
        item.appendChild(document.createTextNode(tr(items[i].key)));
        host.appendChild(item);
    }
    host.hidden = !items.length;
}

// Pick the pen before mapping a placed buy to the editable buy line.
export function levelTone(kind, short) {
    switch (kind) {
        case "trail_take": return "--trail-take";
        case "stop": return "--stop";
        case "take": return short ? "--take-short" : "--take";
        case "buy": return short ? "--short-pending" : "--entry-pending";
        case "buy_placed": return short ? "--short-placed" : "--entry-placed";
        default: return short ? "--short" : "--entry";
    }
}

// Levels on the wire by kind, in the terminal's colour for that line and the order's side
// (`short`); a closed trade's stop is drawn but never stretches the scale. An unfilled entry
// comes as `buy` (held by a buy condition: the pending dash) or `buy_placed` (a plain limit:
// solid); both are the page's one `buy` line, told apart by their colour token, which also
// names the pen (`lineStyle`).
export function chartLevels(levels, fitStop, short) {
    var names = {
        buy: "mini_chart_level_buy",
        buy_placed: "mini_chart_level_buy",
        entry: "mini_chart_level_entry",
        take: "mini_chart_level_take",
        trail_take: "mini_chart_trail_take",
        stop: "mini_chart_level_stop"
    };
    var out = [];
    var i;
    if (!Array.isArray(levels)) return out;
    for (i = 0; i < levels.length; i++) {
        var level = levels[i];
        var name = level && names[level.kind];
        if (!name || !finiteNumber(level.price)) continue;
        out.push({
            kind: level.kind === "buy_placed" ? "buy" : level.kind,
            label: tr(name), price: level.price, color: levelTone(level.kind, short),
            fit: level.kind !== "stop" || fitStop
        });
    }
    return out;
}

export function hasLevel(levels, kind) {
    return levelColor(levels, kind) != null;
}

// The colour token the first level of `kind` is drawn in, or null when none is drawn: a
// legend swatch then matches its line whatever side the order is on.
export function levelColor(levels, kind) {
    var i;
    for (i = 0; i < levels.length; i++) if (levels[i].kind === kind) return levels[i].color;
    return null;
}

export function chartArea(host) {
    var area = el("div", "chart-area");
    host.appendChild(area);
    return area;
}

// The live tag: a pulsing dot and `text`; amber with a still dot when `stale`.
export function setLiveTag(tag, text, stale) {
    clear(tag);
    tag.className = "live-tag" + (stale ? " stale" : "");
    tag.appendChild(el("span", "live-dot"));
    tag.appendChild(document.createTextNode(text));
}

// «no connection N s», or plain «no connection» when the gap is unknown.
export function staleSeconds(seconds) {
    if (!finiteNumber(seconds)) return tr("mini_chart_offline");
    var n = Math.max(1, Math.round(seconds));
    return trf("mini_chart_stale_" + pluralForm(n), { n: n });
}
