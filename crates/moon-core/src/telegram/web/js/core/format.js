// Text formatting of numbers, money, prices, times and sides, as the host and the terminal print
// them.
//
// Owns: nothing: pure functions.
// Exports: the formatters (signedDollars, pctText, clockAt, whenText, fmtDuration, …),
//   finiteNumber, inputNumber and the side label and class.
// Must not: touch the DOM or read page state.

import { tr, trf } from "./i18n.js";

export function signClass(value) {
    if (typeof value !== "number" || value !== value) return "hint";
    if (value > 0) return "pos";
    if (value < 0) return "neg";
    return "";
}

// Group PnL is a client sum of order.pnl_usd. Match signed_fixed's visible
// contract: half away from zero, two decimals, a sign only when non-zero.
function signedFixed(value) {
    if (typeof value !== "number" || value !== value || value === Infinity || value === -Infinity) {
        return null;
    }
    var scaled = value * 100;
    if (scaled !== scaled || scaled === Infinity || scaled === -Infinity) return null;
    var away = (scaled < 0 ? -1 : 1) * Math.round(Math.abs(scaled));
    var rounded = away / 100;
    if (rounded === 0) return "0.00";
    return (rounded > 0 ? "+" : "-") + Math.abs(rounded).toFixed(2);
}

// Signed dollars for a client PnL sum, the balance figures' "$" suffix; null when not finite.
export function signedDollars(value) {
    var text = signedFixed(value);
    return text == null ? null : text + "$";
}

export function finiteNumber(value) {
    return typeof value === "number" && value === value && value !== Infinity && value !== -Infinity;
}

// The wire keeps buy/sell; the page names the position side. LONG / SHORT stay untranslated.
export function sideLabel(side) {
    if (side === "buy") return "LONG";
    if (side === "sell") return "SHORT";
    return side || "";
}

export function sideClass(side) {
    if (side === "buy") return "pos";
    if (side === "sell") return "neg";
    return "hint";
}

// "2026-09-27" -> "27.09", plus ".26" when withYear; anything else is shown as sent.
export function shortDate(text, withYear) {
    var m = /^(\d{4})-(\d{2})-(\d{2})/.exec(text || "");
    if (!m) return text || "";
    return m[3] + "." + m[2] + (withYear ? "." + m[1].slice(2) : "");
}

export function yearOf(text) {
    var m = /^(\d{4})-/.exec(text || "");
    return m ? m[1] : "";
}

// Days and hours, hours and minutes, or minutes and seconds; every unit comes from the label map.
export function fmtDuration(secs) {
    if (typeof secs !== "number" || secs !== secs || secs < 0) return null;
    var s = Math.floor(secs);
    var d = Math.floor(s / 86400);
    var h = Math.floor((s % 86400) / 3600);
    var m = Math.floor((s % 3600) / 60);
    if (d > 0) return trf("mini_duration_dh", { d: d, h: h });
    if (h > 0) return trf("mini_duration_hm", { h: h, m: m });
    return trf("mini_duration_ms", { m: m, s: s % 60 });
}

export function clamp01(value) {
    return Math.min(1, Math.max(0, value));
}

// Local wall-clock HH:MM:SS of an epoch millisecond.
export function clockAt(ms) {
    var d = new Date(ms);
    return twoDigits(d.getHours()) + ":" + twoDigits(d.getMinutes()) + ":" + twoDigits(d.getSeconds());
}

export function millisTail(ms) {
    var rest = ((Math.floor(ms) % 1000) + 1000) % 1000;
    return (rest < 10 ? "00" : rest < 100 ? "0" : "") + rest;
}

// HH:MM today, HH:MM DD.MM on another day.
export function whenText(ms) {
    var d = new Date(ms);
    var hm = twoDigits(d.getHours()) + ":" + twoDigits(d.getMinutes());
    if (d.toDateString() === new Date().toDateString()) return hm;
    return hm + " " + twoDigits(d.getDate()) + "." + twoDigits(d.getMonth() + 1);
}

export function qtyText(qty) {
    if (!finiteNumber(qty)) return "?";
    return qty >= 100 ? String(Math.round(qty)) : String(+qty.toPrecision(4));
}

export function priceDecimals(value) {
    return finiteNumber(value) && value >= 0 && value <= 18 ? Math.floor(value) : 6;
}

// A quantity in K, M or B with at most two decimals.
export function compactQty(value) {
    if (!finiteNumber(value)) return "—";
    var unit = "";
    var scaled = value;
    if (value >= 1e9) { scaled = value / 1e9; unit = "B"; }
    else if (value >= 1e6) { scaled = value / 1e6; unit = "M"; }
    else if (value >= 1e3) { scaled = value / 1e3; unit = "K"; }
    return String(+scaled.toFixed(2)) + unit;
}

export function signedPct(value) {
    return (value >= 0 ? "+" : "−") + Math.abs(value).toFixed(2) + " %";
}

/** Parse unsigned decimal `text`, accepting a comma separator; return null on invalid input. */
export function inputNumber(text) {
    var raw = String(text == null ? "" : text).trim().replace(/,/g, ".");
    if (!/^\d+(\.\d+)?$/.test(raw)) return null;
    var n = Number(raw);
    if (n !== n || n === Infinity || n === -Infinity) return null;
    return n;
}

/** A percent preset or stop as text, the sign from the label map. */
export function pctText(n) {
    return shortNumber(n) + tr("mini_unit_pct");
}

/** Short number text: no trailing zeros, at most three decimals. */
export function shortNumber(n) {
    return String(Math.round(n * 1000) / 1000);
}

export function twoDigits(value) {
    return (value < 10 ? "0" : "") + value;
}

export function withCoin(text, coin) {
    var name = coin == null ? "" : String(coin);
    return String(text || "").split("{coin}").join(name);
}
