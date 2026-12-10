// Which tab is shown.
//
// Owns: the current tab's name.
// Exports: current (read-only binding) and setCurrent, which only the shell's selectTab calls.
// Must not: decide navigation: the shell does; this only records it for lower modules.

export let current = null;

/** Record the shown tab; only the shell's selectTab calls this. */
export function setCurrent(name) {
    current = name;
}
