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
        inbox: "M3 13l3-8h12l3 8v6H3zM3 13h5l1 2h6l1-2h5",
        plug: "M9 3v5M15 3v5M6 8h12v3a6 6 0 0 1-12 0zM12 17v4",
        warn: "M12 3l10 18H2zM12 10v5M12 18h.1",
        detects: "M11 12a1 1 0 1 0 2 0a1 1 0 1 0-2 0M8.3 8.3a5.2 5.2 0 0 0 0 7.4M15.7 8.3a5.2 5.2 0 0 1 0 7.4M5.3 5.3a9.5 9.5 0 0 0 0 13.4M18.7 5.3a9.5 9.5 0 0 1 0 13.4",
        clock: "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M12 6v6l4 2",
        lock: "M5 10h14v11H5zM8 10V7a4 4 0 0 1 8 0v3M12 14v3",
        gauge: "M3 18a10 10 0 1 1 18 0H3zM12 15l6-6",
        hourglass: "M5 3h14M5 21h14M7 3v4l10 10v4M17 3v4L7 17v4",
        noLink: "M10 14.5l-1.8 1.8a3.2 3.2 0 0 1-4.5-4.5L5.5 10M14 9.5l1.8-1.8a3.2 3.2 0 0 1 4.5 4.5L18.5 14M9.5 4.5l.7 2.4M4.5 9.5l2.4.7M14.5 19.5l-.7-2.4M19.5 14.5l-2.4-.7",
        readError: "M6.5 3h7.5l4.5 4.5V20a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1zM12 9.5v5M12 17.3h.1",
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
