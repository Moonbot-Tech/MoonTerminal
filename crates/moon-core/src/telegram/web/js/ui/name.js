// A core or exchange name that wraps by its separators, never cut.
//
// Owns: nothing.
// Exports: fullName.
// Must not: shorten a name.

import { el } from "../core/dom.js";

// A core or server name in full, from its start: never cut, wrapped onto more lines when it
// does not fit. Each part between the name's own separators (" / ", " ~ ", " | ") is one unit
// while it fits a line, so a line breaks at a separator before it breaks inside a part; the
// separator stays at the end of the line it closes.
export function fullName(host, name) {
    var parts = String(name || "").split(/(\s+[\/~|]\s+)/);
    var i;
    for (i = 0; i < parts.length; i += 2) {
        var text = parts[i] + (i + 1 < parts.length ? parts[i + 1].replace(/\s+$/, "") : "");
        if (!text) continue;
        if (host.childNodes.length) host.appendChild(document.createTextNode(" "));
        host.appendChild(el("span", "name-part", text));
    }
    return host;
}
