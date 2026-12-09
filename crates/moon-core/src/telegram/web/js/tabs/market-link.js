// Opening a market in the Chart tab from anywhere: the coin button and the opener.
//
// Owns: the opener the Chart tab installs.
// Exports: openMarketTab, coinTarget, setMarketOpener.
// Must not: import the Chart tab: it installs itself (setMarketOpener).

import { el } from "../core/dom.js";
import { trf } from "../core/i18n.js";

// How a market opens in the Chart tab; that tab installs it at startup (setMarketOpener).
let marketOpener = function () {};

/** Install `open(ref)` as the way every coin button opens a market. */
export function setMarketOpener(open) {
    marketOpener = open;
}

/** Open `ref` ({coin, market, core, futures?}) in the Chart tab and show that tab. */
export function openMarketTab(ref) {
    marketOpener(ref);
}

// The small neutral mark beside a row's coin saying the row opens a chart; not a control.
function chartGlyph() {
    var ns = "http://www.w3.org/2000/svg";
    var svg = document.createElementNS(ns, "svg");
    svg.setAttribute("class", "chart-glyph");
    svg.setAttribute("viewBox", "0 0 12 12");
    svg.setAttribute("width", "12");
    svg.setAttribute("height", "12");
    svg.setAttribute("aria-hidden", "true");
    svg.setAttribute("focusable", "false");
    var line = document.createElementNS(ns, "polyline");
    line.setAttribute("points", "1,9 4,5 7,7 11,2");
    svg.appendChild(line);
    return svg;
}

// A coin name that opens the live chart of its market (every core's orders on it): accent text
// with the chart glyph, its own target inside a row, so neither its click nor its Enter/Space
// reaches the row's handler. Without a market (an older station) the name stays plain text
// beside the neutral glyph and the row keeps the tap. `label` defaults to the coin.
export function coinTarget(host, coin, market, core, label) {
    var text = label || coin || "";
    if (!coin || !market || core == null) {
        var plain = el("span", "name order-coin", text);
        plain.title = coin || "";
        host.appendChild(plain);
        host.appendChild(chartGlyph());
        return null;
    }
    var btn = el("button", "name order-coin coin-btn", text);
    btn.type = "button";
    btn.title = coin;
    btn.setAttribute("aria-label", trf("mini_coin_open", { coin: coin }));
    btn.appendChild(chartGlyph());
    btn.addEventListener("click", function (event) {
        event.stopPropagation();
        openMarketTab({ coin: coin, market: market, core: core });
    });
    btn.addEventListener("keydown", function (event) {
        if (event.key === "Enter" || event.key === " ") event.stopPropagation();
    });
    host.appendChild(btn);
    return btn;
}
