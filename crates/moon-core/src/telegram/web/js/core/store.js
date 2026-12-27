// The last good read of every tab.
//
// Owns: the payloads, whether a tab holds data, and the raw bytes of its last read.
// Exports: payloads / hasData / lastRaw (read-only bindings) and storeRead, setPayload, forgetData,
//   forgetRead, coreById.
// Must not: read or paint: the shell reads, the tabs paint.

export const payloads = {};

export const hasData = {};

export const lastRaw = {};

/** Look up a numeric core id in the latest Cores response. */
export function coreById(id) {
    var cores = payloads.cores?.cores;
    return Array.isArray(cores) ? cores.find(core => core && core.id === id) || null : null;
}

/** Keep `name`'s good read: its payload, and its raw bytes to tell an unchanged one apart. */
export function storeRead(name, data, raw) {
    hasData[name] = true;
    payloads[name] = data;
    lastRaw[name] = raw;
}

/** Replace `name`'s payload with `data` read elsewhere, keeping what the tab knows of it. */
export function setPayload(name, data) {
    payloads[name] = data;
}

/** Forget that `name` holds data, so its next read shows loading and paints what comes. */
export function forgetData(name) {
    hasData[name] = false;
}

/** Forget `name`'s data and its bytes, so even an identical next read paints. */
export function forgetRead(name) {
    hasData[name] = false;
    lastRaw[name] = null;
}
