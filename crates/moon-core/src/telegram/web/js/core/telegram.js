// The Telegram WebApp session: initData, the colour scheme, the chrome colours, visibility and
// confirms.
//
// Owns: nothing beyond the WebApp object Telegram gave the page.
// Exports: webapp, initData, applyScheme, applyChromeColors, pageVisible, askConfirm,
//   headerBackAvailable.
// Must not: assume a Bot API version: every newer call is feature-detected.

export const webapp = window.Telegram && window.Telegram.WebApp;

export function applyScheme() {
    var scheme = webapp && webapp.colorScheme;
    if (scheme === "dark" || scheme === "light") {
        document.documentElement.style.colorScheme = scheme;
        document.documentElement.dataset.scheme = scheme;
    }
}

// Telegram 6.9+ takes a hex, so the chrome matches the terminal page colour.
export function applyChromeColors() {
    if (!webapp) return;
    var color = "secondary_bg_color";
    if (typeof webapp.isVersionAtLeast === "function" && webapp.isVersionAtLeast("6.9")) {
        var page = getComputedStyle(document.documentElement).getPropertyValue("--page").trim();
        if (/^#[0-9a-fA-F]{6}$/.test(page)) color = page;
    }
    if (webapp.setHeaderColor) webapp.setHeaderColor(color);
    if (webapp.setBackgroundColor) webapp.setBackgroundColor(color);
    if (color.charAt(0) === "#" && typeof webapp.setBottomBarColor === "function") {
        webapp.setBottomBarColor(color);
    }
}

export function initData() {
    return (webapp && webapp.initData) || "";
}

/**
 * True while the user can see the page: the document is visible and Telegram has not
 * minimised the Mini App (Bot API 8.0 `isActive`; older clients do not carry the field).
 */
export function pageVisible() {
    if (document.visibilityState !== "visible") return false;
    return !(webapp && webapp.isActive === false);
}

export function askConfirm(text, done) {
    if (webapp && typeof webapp.showConfirm === "function") {
        webapp.showConfirm(text, function (ok) {
            done(ok === true);
        });
        return;
    }
    done(window.confirm(text) === true);
}

export function headerBackAvailable() {
    var button = webapp && webapp.BackButton;
    if (!button || typeof button.show !== "function") return false;
    // Clients before Bot API 6.1 carry the object but never draw the arrow.
    return typeof webapp.isVersionAtLeast !== "function" || webapp.isVersionAtLeast("6.1");
}
