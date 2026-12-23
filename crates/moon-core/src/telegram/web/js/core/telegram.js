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

// Telegram refuses to open a dialog whose message is longer.
const CONFIRM_MAX = 256;

/**
 * Ask one question and call `done(yes)` exactly once. `question` is its text, or its wordings from
 * the fullest to the shortest: Telegram's dialog gets the first one that fits. When none fits or
 * the dialog does not open, the browser asks the fullest one; if it cannot ask, the answer is no.
 */
export function askConfirm(question, done) {
    var wordings = [].concat(question);
    var fitting = wordings.find(text => text.length <= CONFIRM_MAX);
    var answered = false;
    function answer(ok) {
        if (answered) return;
        answered = true;
        done(ok === true);
    }
    if (fitting != null && webapp && typeof webapp.showConfirm === "function") {
        try {
            webapp.showConfirm(fitting, answer);
            return;
        } catch (err) { /* an old client, or another dialog already open: the browser asks */ }
    }
    var ok = false;
    try {
        ok = window.confirm(wordings[0]);
    } catch (err) { /* no dialogs here at all: the answer stays no */ }
    answer(ok);
}

export function headerBackAvailable() {
    var button = webapp && webapp.BackButton;
    if (!button || typeof button.show !== "function") return false;
    // Clients before Bot API 6.1 carry the object but never draw the arrow.
    return typeof webapp.isVersionAtLeast !== "function" || webapp.isVersionAtLeast("6.1");
}
