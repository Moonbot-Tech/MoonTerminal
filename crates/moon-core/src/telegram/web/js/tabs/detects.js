// The Detects tab: live detect cards counting down their lifetime, and the AddToChart filter.
//
// Owns: the cards on screen, the keys already seen, the server clock offset, the ticker and the
//   filter.
// Exports: DETECTS_TAB, syncDetectsTicker, setDetectsAddToChart, detectsAddToChart (read-only),
//   detectCoreId, DETECTS_PREF_KEY, syncDetectsClock, detectsNow.
// Must not: open a market itself: market-link.js does.

import { clear, el, svgEl } from "../core/dom.js";
import { finiteNumber } from "../core/format.js";
import { hapticImpact } from "../core/haptics.js";
import { pluralForm, tr, trf } from "../core/i18n.js";
import { current } from "../core/nav.js";
import { prefRead, prefWrite } from "../core/storage.js";
import { forgetRead, payloads } from "../core/store.js";
import { pageVisible } from "../core/telegram.js";
import { button } from "../ui/button.js";
import { emptyList } from "../ui/state.js";
import { openMarketTab } from "./market-link.js";
import { sections } from "./shell.js";

// Detects tab. The station sends only the cards alive at its `now_ms`; the page counts each
// card's remaining lifetime against that clock between polls and drops it when it runs out.
// One key for both stores; Telegram's CloudStorage allows only letters, digits, "_" and "-".
export const DETECTS_PREF_KEY = "mt_detects_add_to_chart";

// AddToChart detects only mark a chart; they stay hidden until the user asks for them.
export let detectsAddToChart = readDetectsPref();

// Server clock minus the local one, from the last good reply.
let detectsOffset = 0;

/** Take the host's clock from a detects reply just received, whichever view asked for it. */
export function syncDetectsClock(data) {
    if (finiteNumber(data.now_ms)) detectsOffset = data.now_ms - Date.now();
}

/** The host's clock now: every detect's age and lifetime counts against it. */
export function detectsNow() {
    return Date.now() + detectsOffset;
}

// Cards painted now by key, and every key already shown, with the server-clock moment its
// lifetime ends. A key is kept until then, not only while it is sent: the station keeps the
// newest FEED_SEATS cards, so an older one pushed out and later sent again is not news.
let detectsCards = {};

const detectsSeen = {};
const expanded = new Set();

/** Measure the rendered text, including font and scale changes, independently of chart eligibility. */
function measureText(text) {
    var control = text.closest(".detect-card").querySelector(".detect-more");
    if (control) control.hidden = text.scrollHeight <= 2 * parseFloat(getComputedStyle(text).lineHeight) + 1;
}

const textSizes = new ResizeObserver(entries => entries.forEach(entry => measureText(entry.target)));
document.fonts?.addEventListener("loadingdone", function () {
    sections.detects?.querySelectorAll(".detect-text").forEach(measureText);
});

// Bound on remembered keys; past it the ones ending soonest are forgotten first.
const DETECTS_SEEN_MAX = 512;

// False until the first list of this popup (or after a filter change) is painted: what was
// already alive then is not news, so it neither flashes nor buzzes. Cards that arrive while
// another tab is shown are news when the user comes back.
let detectsPrimed = false;

let detectsTicker = null;

const DETECTS_TICK_MS = 1000;

/** Read the local copy of the AddToChart choice; absent storage reads as the default off. */
function readDetectsPref() {
    return prefRead(DETECTS_PREF_KEY) === "1";
}

/** Store the AddToChart choice locally and, unless it came from there, in Telegram's cloud. */
function writeDetectsPref(on, fromCloud) {
    prefWrite(DETECTS_PREF_KEY, on ? "1" : "0", fromCloud);
}

/** One card's identity across polls: the station run, the core and the core's sequence. */
function detectKey(run, d) {
    return String(run) + "|" + String(d.core) + "|" + String(d.seq);
}

/** The core id a chart request takes, or null when the decimal text is not a safe integer. */
export function detectCoreId(text) {
    var n = Number(text);
    if (!Number.isSafeInteger(n) || n < 0 || String(n) !== String(text)) return null;
    return n;
}

/** "now", "N s ago" or "N min ago" from the header's own age words. */
function detectAge(ms) {
    var secs = Math.max(0, Math.floor(ms / 1000));
    if (secs < 5) return tr("mini_updated_now");
    if (secs < 60) return tr("mini_updated_secs").replace("{n}", String(secs));
    return tr("mini_updated_mins").replace("{n}", String(Math.floor(secs / 60)));
}

/** Small up or down arrow for a long or short badge, or a bell for an alert. */
function detectGlyph(d) {
    var icon = svgEl("svg");
    icon.setAttribute("viewBox", "0 0 12 12");
    icon.setAttribute("aria-hidden", "true");
    icon.setAttribute("class", "detect-glyph");
    var path = svgEl("path");
    if (d.is_alert) path.setAttribute("d", "M6 1.5a3 3 0 0 0-3 3v2.2L2 8.5h8L9 6.7V4.5a3 3 0 0 0-3-3zM4.8 9.6a1.2 1.2 0 0 0 2.4 0");
    else if (d.is_short) path.setAttribute("d", "M2.5 4l3.5 4.5L9.5 4z");
    else path.setAttribute("d", "M2.5 8l3.5-4.5L9.5 8z");
    icon.appendChild(path);
    return icon;
}

/** Build one detect card; a tap opens that market's coin chart for the core that saw it. */
function detectCard(d, key) {
    var tone = d.is_alert ? "alert" : d.is_short ? "short" : "long";
    var card = el("div", "detect-card detect-" + tone);
    var core = detectCoreId(d.core);
    var linked = core != null && !!d.coin && !!d.market;
    var main = card.appendChild(el(linked ? "button" : "div", "detect-main"));
    if (linked) {
        main.type = "button";
        main.setAttribute("aria-label", [trf("mini_coin_open", { coin: d.coin }), d.kind_label, d.core_name].filter(Boolean).join(" · "));
        main.addEventListener("click", () => openMarketTab({ coin: d.coin, market: d.market, core }));
    }
    card.setAttribute("data-key", key);
    // The arrival flash plays once; a later move in the list must not replay it.
    card.addEventListener("animationend", function () { card.classList.remove("fresh"); });
    var top = el("span", "detect-top");
    top.appendChild(detectGlyph(d));
    top.appendChild(el("span", "detect-coin", d.coin || d.market || ""));
    if (d.kind_label) top.appendChild(el("span", "detect-kind", d.kind_label));
    var age = el("span", "detect-age");
    top.appendChild(age);
    top.appendChild(el("span", "detect-go", linked ? "›" : ""));
    main.appendChild(top);
    var src = el("span", "detect-src");
    var strat = d.strat_name ? d.strat_name : (d.is_alert ? tr("mini_detects_alert") : "");
    if (strat) src.appendChild(el("span", "detect-strat", strat));
    if (strat && d.core_name) src.appendChild(document.createTextNode(" · "));
    if (d.core_name) src.appendChild(el("span", "detect-core", d.core_name));
    main.appendChild(src);
    if (d.text) {
        var text = main.appendChild(el("span", "detect-text", d.text));
        var more = card.appendChild(button("detect-more", "", function () {
            if (expanded.has(key)) expanded.delete(key);
            else expanded.add(key);
            disclose();
        }));
        /** A successful poll may evict and then reintroduce the same live card. */
        function disclose() {
            var open = expanded.has(key);
            text.classList.toggle("expanded", open);
            more.setAttribute("aria-expanded", String(open));
            more.textContent = tr(open ? "mini_detect_less" : "mini_detect_more");
        }
        disclose();
        more.hidden = true;
        textSizes.observe(text);
    }
    var life = el("span", "detect-life");
    life.setAttribute("aria-hidden", "true");
    var bar = el("span", "detect-life-bar");
    life.appendChild(bar);
    card.appendChild(life);
    return { node: card, bar: bar, age: age, start: d.time_ms, end: d.time_ms + d.ttl_ms, ttl: d.ttl_ms };
}

/** Advance one card's age and lifetime bar; false once its lifetime has run out. */
function detectTickCard(entry, now) {
    var left = entry.end - now;
    if (left <= 0) return false;
    var share = entry.ttl > 0 ? Math.max(0, Math.min(1, left / entry.ttl)) : 0;
    entry.bar.style.transform = "scaleX(" + share.toFixed(4) + ")";
    entry.age.textContent = detectAge(now - entry.start);
    return true;
}

/** True when the reply's row carries every field a card needs. */
function detectUsable(d) {
    return !!d && typeof d.core === "string" && finiteNumber(d.seq)
        && finiteNumber(d.time_ms) && finiteNumber(d.ttl_ms) && d.ttl_ms > 0;
}

/** Paint the Detects list newest first, patching cards in place so a poll keeps a tap. */
function paintDetects() {
    var host = sections.detects;
    if (!host) return;
    var data = payloads.detects || {};
    syncDetectsClock(data);
    var now = detectsNow();
    var rows = Array.isArray(data.detects) ? data.detects : [];
    var list = host.querySelector(".detect-list");
    if (!list) {
        textSizes.disconnect();
        clear(host);
        host.appendChild(el("div", "pane-summary detect-summary"));
        list = host.appendChild(el("div", "detect-list"));
        detectsCards = {};
    }
    var keep = {};
    var fresh = 0;
    var i;
    for (i = 0; i < rows.length; i++) {
        var d = rows[i];
        if (!detectUsable(d)) continue;
        var key = detectKey(data.run, d);
        if (keep[key]) continue;
        var entry = detectsCards[key];
        if (!entry) {
            entry = detectCard(d, key);
            if (!detectTickCard(entry, now)) {
                removeCard(entry);
                continue;
            }
            if (detectsPrimed && !detectsSeen[key]) {
                entry.node.classList.add("fresh");
                fresh += 1;
            }
            detectsCards[key] = entry;
        } else if (!detectTickCard(entry, now)) {
            continue;
        }
        keep[key] = true;
        detectsSeen[key] = entry.end;
        if (list.children[Object.keys(keep).length - 1] !== entry.node) {
            list.insertBefore(entry.node, list.children[Object.keys(keep).length - 1] || null);
        }
    }
    Object.keys(detectsCards).forEach(function (key) {
        if (keep[key]) return;
        removeCard(detectsCards[key]);
        delete detectsCards[key];
    });
    forgetSeenDetects(now);
    detectsPrimed = true;
    if (fresh) hapticImpact("light");
    paintDetectsEmpty();
    syncDetectsTicker();
}

// The Detects tab: a live feed that keeps asking through a busy or dropped channel, with one
// calm note on a host older than its route.
export const DETECTS_TAB = {
    paint: paintDetects,
    path: "/api/detects",
    valid: data => Array.isArray(data?.detects),
    // The last card may have stopped the ticker before a delayed failure arrived.
    afterStale: paintDetectsEmpty,
    afterRead: paintDetectsEmpty,
    body: function () { return { show_add_to_chart: detectsAddToChart }; },
    liveFeed: true,
    patches: true,
    missing: paintDetectsMissing,
    dropped: dropDetectCards
};

/** A detached card must no longer receive resize callbacks. */
function removeCard(entry) {
    var text = entry.node.querySelector(".detect-text");
    if (text) textSizes.unobserve(text);
    entry.node.remove();
}

/** The cards went with the pane; their ticker stops until a list is painted. */
function dropDetectCards() {
    textSizes.disconnect();
    detectsCards = {};
    syncDetectsTicker();
}

/** Forget seen keys whose lifetime has ended by `now`, then the soonest-ending past the bound. */
function forgetSeenDetects(now) {
    var keys = Object.keys(detectsSeen).filter(function (key) {
        if (detectsSeen[key] > now) return true;
        expanded.delete(key);
        delete detectsSeen[key];
        return false;
    });
    if (keys.length <= DETECTS_SEEN_MAX) return;
    keys.sort(function (a, b) { return detectsSeen[a] - detectsSeen[b]; });
    keys.slice(0, keys.length - DETECTS_SEEN_MAX).forEach(function (key) { delete detectsSeen[key]; expanded.delete(key); });
}

/** Show the empty note when no card is left, and remove it once one arrives. */
function paintDetectsEmpty() {
    var host = sections.detects;
    var list = host && host.querySelector(".detect-list");
    if (!list) return;
    var note = host.querySelector(".detect-empty");
    var count = list.children.length;
    var summary = host.querySelector(".detect-summary");
    summary.hidden = !count;
    summary.textContent = count ? trf("mini_detect_count_" + pluralForm(count), { n: count }) : "";
    if (count) {
        if (note) host.removeChild(note);
        return;
    }
    var failed = document.querySelector("#pane-status .stale-bar");
    var expired = failed && payloads.detects?.detects?.length;
    var title = expired ? "mini_detect_expired" : "mini_empty_detects";
    if (note?.dataset.title === title) return;
    note?.remove();
    note = emptyList(expired ? "noLink" : "detects", title, title + "_note");
    note.dataset.title = title;
    note.classList.add("detect-empty");
    host.appendChild(note);
}

/** An older station or terminal without the route: a calm note instead of an error. */
function paintDetectsMissing() {
    var host = sections.detects;
    if (!host) return;
    detectsCards = {};
    syncDetectsTicker();
    clear(host);
    host.appendChild(emptyList("warn", "mini_detects_unavailable", "mini_detects_missing"));
}

/** One second of lifetime: age labels and bars move, and run-out cards leave. */
function detectsTick() {
    var host = sections.detects;
    if (!host) return;
    var now = detectsNow();
    Object.keys(detectsCards).forEach(function (key) {
        var entry = detectsCards[key];
        if (detectTickCard(entry, now)) return;
        removeCard(entry);
        delete detectsCards[key];
    });
    forgetSeenDetects(now);
    paintDetectsEmpty();
    if (!Object.keys(detectsCards).length && detectsTicker) {
        clearInterval(detectsTicker);
        detectsTicker = null;
    }
}

/** Run the lifetime ticker only while the Detects tab is shown on a visible page. */
export function syncDetectsTicker() {
    var want = current === "detects" && pageVisible() && Object.keys(detectsCards).length > 0;
    if (want && !detectsTicker) {
        detectsTicker = setInterval(detectsTick, DETECTS_TICK_MS);
    } else if (!want && detectsTicker) {
        clearInterval(detectsTicker);
        detectsTicker = null;
    }
    if (want) detectsTick();
}

/** Flip the AddToChart filter; the next Detects read asks with it, and nothing old flashes. */
export function setDetectsAddToChart(on, fromCloud) {
    detectsAddToChart = !!on;
    writeDetectsPref(detectsAddToChart, !!fromCloud);
    detectsPrimed = false;
    forgetRead("detects");
}
