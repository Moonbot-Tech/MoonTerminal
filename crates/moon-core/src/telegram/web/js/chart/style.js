// The chart's read of the stylesheet: colour tokens and line pens.
//
// Owns: nothing.
// Exports: cssVar, lineStyle.
// Must not: hold a colour: every colour comes from the CSS tokens.

export function cssVar(name) {
    return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
}

// The terminal's pen for the order line drawn in colour `token` (`--entry`, `--stop`, …): its
// width in CSS px and whether it is dashed, from `--term-line-<line>` in /theme.css. `read` looks
// a custom property up. A token with no pen there gets `LineStyle`'s own default, 1 px solid.
export function lineStyle(read, token) {
    var m = /^([0-9.]+)px (solid|dashed)$/.exec(read("--term-line-" + String(token).replace(/^--/, "")));
    return m ? { width: parseFloat(m[1]), dashed: m[2] === "dashed" } : { width: 1, dashed: false };
}
