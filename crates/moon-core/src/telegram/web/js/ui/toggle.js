// The ON / OFF pill.
//
// Owns: nothing.
// Exports: onOffPill.
// Must not: send a command: the caller wires the click.

// The app's one on/off look: an ON / OFF pill (labels stay untranslated). `state` null is
// unknown; a pending pill waits for its core and is never tappable.
// `busy`: a command is in flight, so an interactive pill stays off.
export function onOffPill(state, interactive, pending, busy) {
    var known = state === true || state === false;
    var cls = "pill " + (known ? (state ? "on" : "off") : "unknown") + (pending ? " pending" : "");
    var pill = document.createElement(interactive ? "button" : "span");
    pill.className = interactive ? "cmd " + cls : cls;
    pill.textContent = known ? (state ? "ON" : "OFF") : "?";
    if (!interactive) return pill;
    pill.type = "button";
    pill.setAttribute("aria-pressed", known ? String(state) : "mixed");
    pill.disabled = !!busy || !known || !!pending;
    return pill;
}
