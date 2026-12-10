// DOM building and touch-ownership helpers.
//
// Owns: nothing.
// Exports: el, clear, svgEl, and the tests ownsHorizontalTouch and innerScrolled.
// Must not: hold state or reach for page nodes by id.

const SVG = "http://www.w3.org/2000/svg";

export function el(tag, className, text) {
    var node = document.createElement(tag);
    if (className) node.className = className;
    if (text != null && text !== "") node.textContent = String(text);
    return node;
}

export function clear(node) {
    while (node.firstChild) node.removeChild(node.firstChild);
}

export function svgEl(name) {
    return document.createElementNS(SVG, name);
}

/** True when `node` sits in something that owns horizontal touch itself: a field, a canvas, or a strip that scrolls sideways. */
export function ownsHorizontalTouch(node, stop) {
    var n = node;
    while (n && n !== stop && n.nodeType === 1) {
        var tag = n.tagName;
        if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || tag === "CANVAS") return true;
        if (n.scrollWidth > n.clientWidth + 1) {
            var overflow = getComputedStyle(n).overflowX;
            if (overflow === "auto" || overflow === "scroll") return true;
        }
        n = n.parentNode;
    }
    return false;
}

/** True when `node` sits in an inner list scrolled down: a pull there scrolls it back up. */
export function innerScrolled(node, stop) {
    var n = node;
    while (n && n !== stop && n.nodeType === 1) {
        if (n.scrollTop > 0) return true;
        n = n.parentNode;
    }
    return false;
}
