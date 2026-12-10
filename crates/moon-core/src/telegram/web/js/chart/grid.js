// The chart's price grid: nice steps and their rows.
//
// Owns: nothing.
// Exports: gridRows.
// Must not: draw.

import { GRID_ROWS, GRID_ROW_PX } from "./constants.js";

// A round step about `range / lines` apart: 1, 2 or 5 times a power of ten.
function niceInterval(range, lines) {
    var rough = range / Math.max(1, lines);
    if (!(rough > 0) || !isFinite(rough)) return 1;
    var magnitude = Math.pow(10, Math.floor(Math.log(rough) / Math.LN10));
    var n = rough / magnitude;
    return (n < 1.5 ? 1 : n < 3 ? 2 : n < 7 ? 5 : 10) * magnitude;
}

// Decimals that print `step` exactly (a round step from niceInterval).
function stepDecimals(step) {
    if (!(step > 0) || !isFinite(step)) return 0;
    return Math.max(0, Math.min(12, -Math.floor(Math.log(step) / Math.LN10 + 1e-9)));
}

// The price grid's rows: {price, text}. `look` null is the sheets' five even rows; dynamic
// puts lines on round prices that move with the chart (moon-mobile's); static is the
// terminal's: ten even bands fixed on the screen, each inner line naming the price at it.
export function gridRows(look, lo, hi, plotH, dp) {
    var out = [];
    var i;
    if (!(hi > lo)) return out;
    if (!look) {
        for (i = 0; i <= 5; i++) {
            var p = lo + (hi - lo) * i / 5;
            out.push({ price: p, text: p.toFixed(dp) });
        }
        return out;
    }
    if (look.fixed) {
        var digits = Math.min(dp, stepDecimals(niceInterval(hi - lo, GRID_ROWS)) + 1);
        for (i = 1; i < GRID_ROWS; i++) {
            var at = hi - (hi - lo) * i / GRID_ROWS;
            out.push({ price: at, text: at.toFixed(digits) });
        }
        return out;
    }
    var step = niceInterval(hi - lo, Math.max(3, Math.min(10, plotH / GRID_ROW_PX)));
    var shown = Math.min(Math.max(dp, 0), stepDecimals(step));
    var level = Math.ceil(lo / step) * step;
    while (level < hi && out.length < 40) {
        out.push({ price: level, text: level.toFixed(shown) });
        level += step;
    }
    return out;
}
