// A press in progress: a list rebuilt under the finger loses the click, so its repaint waits.
//
// Owns: the pointer held down and the repaints waiting for it.
// Exports: afterPress.
// Must not: know what is repainted.

// A touch's click follows its release as a separate event. Past this wait there was none: a swipe,
// or a release off the button.
const CLICK_WAIT_MS = 80;

// Where the pointer went down; null when none is down and no click is awaited.
let pressed = null;

let clickWait = null;

// Repaints held back, by the node they rebuild: only the newest counts.
const waiting = new Map();

/** The press is over: run what waited for it. */
function settle() {
    clearTimeout(clickWait);
    pressed = null;
    var due = Array.from(waiting.values());
    waiting.clear();
    due.forEach(function (paint) { paint(); });
}

/** Give the click of a release its turn first. */
function settleIn(ms) {
    clearTimeout(clickWait);
    if (pressed) clickWait = setTimeout(settle, ms);
}

/** Run `paint`, which rebuilds `node`: now, or right after the press held inside `node` ends. */
export function afterPress(node, paint) {
    if (pressed && node.contains(pressed)) waiting.set(node, paint);
    else {
        waiting.delete(node);
        paint();
    }
}

// Capture: a control may stop its own pointer events.
window.addEventListener("pointerdown", function (event) {
    if (!event.isPrimary) return;
    // A second tap before the first one settled keeps its target: what waits goes on waiting.
    clearTimeout(clickWait);
    pressed = event.target;
}, true);
window.addEventListener("pointerup", function (event) { if (event.isPrimary) settleIn(CLICK_WAIT_MS); }, true);
window.addEventListener("click", function () { settleIn(0); }, true);
window.addEventListener("pointercancel", function (event) { if (event.isPrimary) settle(); }, true);
// A dialog or another window can swallow the release.
window.addEventListener("blur", settle);
window.addEventListener("pointermove", function (event) { if (event.isPrimary && !event.buttons) settleIn(0); }, true);
