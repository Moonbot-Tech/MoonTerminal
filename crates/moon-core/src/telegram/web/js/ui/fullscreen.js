// Native fullscreen for the entire Mini App, including charts and open settings.
//
// Owns: the header action and the outstanding request to Telegram.
// Exports: bindFullscreen.
// Must not: guess the window state from its size or resize the page itself.

import { tr } from "../core/i18n.js";
import { webapp } from "../core/telegram.js";
import { showScreenStatus } from "./cmd-line.js";

// A client that drops the request must not leave the control locked indefinitely.
const REQUEST_TIMEOUT_MS = 4000;

/** Bind once after the session opens. Older clients may expose the methods as throwing stubs. */
export function bindFullscreen() {
    var button = document.getElementById("app-fullscreen");
    if (!button || !webapp || typeof webapp.isVersionAtLeast !== "function" ||
        !webapp.isVersionAtLeast("8.0") || typeof webapp.requestFullscreen !== "function" ||
        typeof webapp.exitFullscreen !== "function" || typeof webapp.onEvent !== "function") return;

    var target = null;
    var timer = null;

    /** A native exit, including one initiated outside this page, updates the action too. */
    function sync() {
        clearTimeout(timer);
        target = null;
        var active = webapp.isFullscreen === true;
        var label = active ? tr("mini_fullscreen_exit") : tr("mini_fullscreen_enter");
        button.toggleAttribute("data-fullscreen", active);
        button.removeAttribute("aria-disabled");
        button.setAttribute("aria-label", label);
        button.title = label;
    }

    /** Trust the reported state even if the reply was lost. Keep a working exit available. */
    function failed(event) {
        if (target === null) return;
        var changed = webapp.isFullscreen === target;
        sync();
        if (changed) return;
        if (event && event.error === "UNSUPPORTED" && !webapp.isFullscreen) {
            var settings = document.querySelector('[data-shortcut="settings"]') || document.querySelector('.app-header [data-tab="settings"]');
            if (document.activeElement === button && settings) settings.focus();
            button.hidden = true;
        }
        showScreenStatus(tr("mini_fullscreen_failed"));
    }

    webapp.onEvent("fullscreenChanged", function () {
        // A duplicate notification about the old state cannot acknowledge a new request.
        if (target !== null && webapp.isFullscreen !== target) return;
        sync();
        if (webapp.isFullscreen) button.hidden = false;
        showScreenStatus("");
    });
    webapp.onEvent("fullscreenFailed", failed);
    button.addEventListener("click", function () {
        if (target !== null) return;
        showScreenStatus("");
        target = !webapp.isFullscreen;
        // Keep keyboard focus while waiting. A second press cannot reverse a pending switch.
        button.setAttribute("aria-disabled", "true");
        timer = setTimeout(failed, REQUEST_TIMEOUT_MS);
        try {
            if (target) webapp.requestFullscreen();
            else webapp.exitFullscreen();
        } catch {
            failed();
        }
    });
    sync();
    button.hidden = false;
}
