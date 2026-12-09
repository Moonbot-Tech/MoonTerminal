// The user's preferences: localStorage first, Telegram CloudStorage behind it.
//
// Owns: the keys the user changed in this popup (prefTouched).
// Exports: prefRead, prefWrite, prefJson, cloudStorage, prefTouched (read-only).
// Must not: know what a preference means: its owner parses it.

import { webapp } from "./telegram.js";

/**
 * Telegram's per-user store (Bot API 6.9), or null on an older client. The choice lives there
 * because the page's own origin is the tunnel's address, which changes when the tunnel restarts
 * and takes localStorage with it; localStorage is only the copy read before the cloud answers.
 */
export function cloudStorage() {
    var store = webapp && webapp.CloudStorage;
    if (!store || typeof store.getItem !== "function" || typeof store.setItem !== "function") return null;
    if (typeof webapp.isVersionAtLeast === "function" && !webapp.isVersionAtLeast("6.9")) return null;
    return store;
}

/** The stored text for `key`, or null. */
export function prefRead(key) {
    try {
        return window.localStorage.getItem(key);
    } catch (err) {
        return null;
    }
}

// Keys the user changed in this popup: a late cloud answer must not overwrite them.
export const prefTouched = {};

/** Store `value` for `key` locally and, unless it came from there, in Telegram's cloud. */
export function prefWrite(key, value, fromCloud) {
    if (!fromCloud) prefTouched[key] = true;
    try {
        window.localStorage.setItem(key, value);
    } catch (err) {
        /* private mode or storage disabled: the cloud copy, if any, still holds it */
    }
    var store = fromCloud ? null : cloudStorage();
    if (!store) return;
    try {
        store.setItem(key, value);
    } catch (err) {
        /* a client that refuses the call keeps the local copy */
    }
}

/** Parse stored JSON, or null when absent or broken. */
export function prefJson(text) {
    if (typeof text !== "string" || !text) return null;
    try {
        return JSON.parse(text);
    } catch (err) {
        return null;
    }
}
