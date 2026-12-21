// The app header and bottom bar: their heights, published as CSS variables.
//
// Owns: the header and nav nodes.
// Exports: header, nav, landscape, syncHeaderHeight, bindHeaderHeight.
// Must not: paint the header's content: the shell and the updated line do.

import { webapp } from "../core/telegram.js";

export const nav = document.getElementById("app-nav");

export const header = document.querySelector(".app-header");
const headerRow = header.querySelector(".app-header-row");

// Chart and the list tabs share the same short-window breakpoint.
export const landscape = window.matchMedia("(orientation: landscape) and (min-width: 500px) and (max-height: 540px)");

/** Publish the safe top for sticky group heads, accounting for the side rail on rotation. */
export function syncHeaderHeight() {
    var aside = landscape.matches;
    document.body.classList.toggle("side-nav", aside);
    if (!header || !header.offsetHeight) return;
    if (aside) document.documentElement.style.setProperty("--rail-head-h", Math.ceil(headerRow.getBoundingClientRect().height) + "px");
    document.documentElement.style.setProperty("--header-h", (aside ? 0 : header.offsetHeight) + "px");
    // The Chart tab fills the screen between the header and the bottom bar.
    if (nav && nav.offsetHeight) document.documentElement.style.setProperty("--nav-h", nav.offsetHeight + "px");
}

/** Rotation can change the dock even when the header height stays the same. */
export function bindHeaderHeight() {
    if (typeof ResizeObserver === "function") {
        var sizes = new ResizeObserver(syncHeaderHeight);
        sizes.observe(header);
        sizes.observe(headerRow);
        if (nav) sizes.observe(nav);
    }
    window.addEventListener("resize", syncHeaderHeight);
    if (webapp && typeof webapp.onEvent === "function") {
        webapp.onEvent("viewportChanged", syncHeaderHeight);
        webapp.onEvent("safeAreaChanged", syncHeaderHeight);
        webapp.onEvent("contentSafeAreaChanged", syncHeaderHeight);
        webapp.onEvent("fullscreenChanged", syncHeaderHeight);
    }
    syncHeaderHeight();
}
