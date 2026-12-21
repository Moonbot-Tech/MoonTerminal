// The plain button component.
//
// Owns: nothing.
// Exports: button and the chart controls' icons.
// Must not: style itself: the class names come from the caller and the stylesheets.

import { svgEl } from "../core/dom.js";

/** Small line icons share the control's colour and accessible label. */
export function chartIcon(kind) {
    var svg = svgEl("svg");
    svg.setAttribute("viewBox", "0 0 24 24");
    svg.setAttribute("aria-hidden", "true");
    svg.appendChild(svgEl("path")).setAttribute("d", {
        plus: "M12 4v16M4 12h16", close: "M6 6l12 12M6 18L18 6", next: "M9 5l7 7-7 7",
        cursor: "M12 2v20M2 12h20M19 12a7 7 0 1 1-14 0 7 7 0 1 1 14 0",
        sensor: "M8 13V4a2 2 0 0 1 4 0v7-3a2 2 0 0 1 4 0v3-1a2 2 0 0 1 4 0v6a6 6 0 0 1-6 6h-2c-2 0-3-1-5-3l-4-6a2 2 0 0 1 3-2l2 2"
    }[kind]);
    return svg;
}

export function button(className, label, onClick) {
    var node = document.createElement("button");
    node.type = "button";
    node.className = className;
    node.textContent = label;
    node.addEventListener("click", onClick);
    return node;
}
