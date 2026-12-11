// The app header and bottom bar: their heights, published as CSS variables.
//
// Owns: the header and nav nodes.
// Exports: header, nav, headerIsNarrow, syncHeaderHeight, observesHeader, bindHeaderHeight.
// Must not: paint the header's content: the shell and the updated line do.

import { uiPx } from "../core/scale.js";
import { webapp } from "../core/telegram.js";

export const nav = document.getElementById("app-nav");

export const header = document.querySelector(".app-header");

export function headerIsNarrow() {
    // 300 px of the Medium page: the header's content follows Settings → Scale, so the width it
    // needs does too.
    return !!(header && header.clientWidth > 0 && header.clientWidth <= uiPx(300));
}

// Sticky group heads sit under the header, so its height is published as --header-h.
export function syncHeaderHeight() {
    if (!header || !header.offsetHeight) return;
    document.documentElement.style.setProperty("--header-h", header.offsetHeight + "px");
    // The Chart tab fills the screen between the header and the bottom bar.
    if (nav && nav.offsetHeight) document.documentElement.style.setProperty("--nav-h", nav.offsetHeight + "px");
}

// Without ResizeObserver, window resize and command-line changes resync the height by hand.
export const observesHeader = !!(header && typeof ResizeObserver === "function");

export function bindHeaderHeight() {
    if (observesHeader) {
        var sizes = new ResizeObserver(syncHeaderHeight);
        sizes.observe(header);
        if (nav) sizes.observe(nav);
    }
    else window.addEventListener("resize", syncHeaderHeight);
    if (webapp && typeof webapp.onEvent === "function") {
        webapp.onEvent("viewportChanged", syncHeaderHeight);
        webapp.onEvent("safeAreaChanged", syncHeaderHeight);
        webapp.onEvent("contentSafeAreaChanged", syncHeaderHeight);
        webapp.onEvent("fullscreenChanged", syncHeaderHeight);
    }
    syncHeaderHeight();
}
