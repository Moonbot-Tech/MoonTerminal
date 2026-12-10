// The ON / OFF pill and its read-only tag.
//
// Owns: nothing.
// Exports: onOffPill, stateTag.
// Must not: send a command: the caller wires the click.

import { el } from "../core/dom.js";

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

// Small read-only ON / OFF tag in the pill's look; an unknown state is a muted dash.
export function stateTag(state) {
    var known = state === true || state === false;
    return el("span", "tag " + (known ? (state ? "on" : "off") : "unknown"), known ? (state ? "ON" : "OFF") : "—");
}
