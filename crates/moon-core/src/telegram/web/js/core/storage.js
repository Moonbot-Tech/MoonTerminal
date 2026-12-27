// The user's preferences: localStorage first, Telegram CloudStorage behind it; a choice that
// belongs to one device goes to Telegram's DeviceStorage instead of the cloud.
//
// Owns: the keys the user changed in this popup (prefTouched).
// Exports: prefRead, prefWrite, prefJson, cloudStorage, deviceStorage, prefWriteDevice,
//   prefReadDevice, storedSet, prefTouched (read-only).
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

/**
 * Telegram's store on this device for this bot (Bot API 9.0), or null on an older client. A
 * choice that belongs to one device (the page's scale) lives there instead of the cloud: the
 * page's own localStorage goes with the tunnel's address, this one does not.
 */
export function deviceStorage() {
    var store = webapp && webapp.DeviceStorage;
    if (!store || typeof store.getItem !== "function" || typeof store.setItem !== "function") return null;
    if (typeof webapp.isVersionAtLeast === "function" && !webapp.isVersionAtLeast("9.0")) return null;
    return store;
}

/** Store `value` for `key` locally and in this device's Telegram store, never in the cloud. */
export function prefWriteDevice(key, value) {
    prefTouched[key] = true;
    try {
        window.localStorage.setItem(key, value);
    } catch (err) {
        /* private mode or storage disabled: the device store, if any, still holds it */
    }
    var store = deviceStorage();
    if (!store) return;
    try {
        store.setItem(key, value);
    } catch (err) {
        /* a client that refuses the call keeps the local copy */
    }
}

/**
 * Ask this device's Telegram store for `key`; `done(text)` runs with its text when it holds one
 * and the user has not changed the key in this popup meanwhile. The local copy is refreshed.
 */
export function prefReadDevice(key, done) {
    var store = deviceStorage();
    if (!store) return;
    try {
        store.getItem(key, function (err, value) {
            if (err || typeof value !== "string" || value === "" || prefTouched[key]) return;
            try {
                window.localStorage.setItem(key, value);
            } catch (e) {
                /* the device store keeps it */
            }
            done(value);
        });
    } catch (err) {
        /* a client that refuses the call: the local copy stands */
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

/** A device-local set. Restore the whole saved selection unless the user changed it first. */
export function storedSet(key, restored) {
    let items = new Set();
    function read(text) {
        const list = prefJson(text);
        if (!Array.isArray(list)) return;
        items = new Set(list.filter(value => typeof value === "string"));
    }
    read(prefRead(key));
    prefReadDevice(key, text => {
        read(text);
        restored();
    });
    return {
        has: value => items.has(value),
        toggle(value) {
            if (!items.delete(value)) items.add(value);
            prefWriteDevice(key, JSON.stringify([...items]));
        },
    };
}
