// Headless preview of the Telegram Mini App: renders every screen from fixture payloads and
// checks entry-volume rendering and the owner commands the page sends. No core, no bot, no network.
//
//   node tools/miniapp_preview/preview.mjs [--out <dir>] [--locale ru|en|es|uk|tr|pt|vi|zh] [--only <screen>,<screen>]
//       [--scale auto|small|medium|large] [--touch] [--no-suites]
//       [--viewports 360x780,820x1180]
//
// Exits non-zero when an interaction check fails or the page throws.

import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath, pathToFileURL } from "node:url";
import { denseScreens } from "./row_checks.mjs";
import { stateScreens } from "./state_checks.mjs";
import { CHART_ORDER, CHART_TRADE, COIN, COIN_HELD, COIN_PRICE, HISTORY_FAR_PRICE, TRADE_TICK_COUNT, coinBook, coinCoreLevelPrices, coinFeed, coinHistory, liveFeed, tradeTicks } from "./tick_fixtures.mjs";

const require = createRequire(import.meta.url);
const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(HERE, "..", "..");
const WEB = path.join(ROOT, "crates", "moon-core", "src", "telegram", "web");
const LOCALES = path.join(ROOT, "locales");
const FIXTURES = path.join(HERE, "fixtures");
// The host's own table of the page's files (`js!("…")` / `css!("…")` in assets.rs): the preview
// serves exactly these, so a module the host would not serve fails here too.
const SERVED = (() => {
    const table = fs.readFileSync(path.join(WEB, "assets.rs"), "utf8");
    const out = new Map();
    for (const m of table.matchAll(/\b(js|css)!\("([^"]+)"\)/g)) out.set("/" + m[2], m[1] === "js" ? "text/javascript" : "text/css");
    if (!out.has("/js/app.js")) throw new Error("assets.rs lists no /js/app.js");
    return out;
})();
// /theme.css is rendered by moon-core (telegram/web/theme.rs); a Rust test pins this copy to it.
const THEME_SNAPSHOT = path.join(HERE, "theme.snapshot.css");
// What index.html's __ASSET_BASE__ becomes: the host serves every page file under one
// content-hashed `/v/<hash>` prefix (assets.rs base); a fixed stand-in here, stripped by the route,
// so a page file asked for without the prefix fails like it would on the host.
const ASSET_BASE = "/v/preview";
// What index.html's __MODULE_PRELOADS__ becomes on the host (assets.rs module_preloads).
const MODULE_PRELOADS = [...SERVED].filter(([, type]) => type === "text/javascript")
    .map(([p]) => `    <link rel="modulepreload" href="${ASSET_BASE}${p}">\n`).join("");

// Settings → Scale for every page of the run (--scale), as the device would have stored it.
let PREVIEW_SCALE = null;
// A finger instead of a mouse for every page of the run (--touch). A check that swipes asks for
// a finger by itself, whatever the run uses.
let PREVIEW_TOUCH = false;
const touchPages = new WeakSet();

/** The smallest target for the page's pointer, stated here and not read from the page's CSS.
 * Code inside the page reads the same number as `previewTap`. */
function tapOf(page) {
    return touchPages.has(page) ? 44 : 34;
}

/** Expected size from the fixture window and preference, independent of the page's CSS. */
function scaleFor(page, mode = PREVIEW_SCALE) {
    if (mode && mode !== "auto") return { small: 0.875, medium: 1, large: 1.15 }[mode];
    const { width, height } = page.viewportSize();
    if (width >= 1680 && height >= 800) return 1.3;
    if (width >= 1400 && height >= 700) return 1.2;
    if (width >= 1100 && height >= 600) return 1.1;
    if (width >= 1100 || (width >= 800 && height >= 480)) return 1;
    return 0.92;
}

/** A scaled CSS length with room for subpixel rounding. */
function sz(page, n) {
    return n * scaleFor(page) - 0.01;
}

/**
 * Read output folder, label locale, and optional screen name from the process arguments.
 * Locale codes are passed through to the label loader without validation.
 * Help prints usage and exits successfully.
 * @returns {object} Options defaulting to the tool's out folder, Russian labels, and all screens.
 * @throws {Error} If an argument is unrecognized or output path resolution fails.
 */
function args() {
    const out = { out: path.join(HERE, "out"), locale: "ru", only: null, suites: true, viewports: null };
    const argv = process.argv.slice(2);
    for (let i = 0; i < argv.length; i++) {
        const key = argv[i];
        const value = argv[i + 1];
        if (key === "--out") out.out = path.resolve(value);
        else if (key === "--locale") out.locale = value;
        else if (key === "--only") out.only = String(value || "").split(",");
        else if (key === "--viewports") out.viewports = parseViewports(value);
        else if (key === "--scale") {
            if (!["auto", "small", "medium", "large"].includes(value)) throw new Error(`unknown scale ${value}`);
            PREVIEW_SCALE = value;
        }
        else if (key === "--touch") {
            PREVIEW_TOUCH = true;
            continue;
        }
        else if (key === "--no-suites") {
            out.suites = false;
            continue;
        }
        else if (key === "--help" || key === "-h") {
            console.log("usage: node tools/miniapp_preview/preview.mjs [--out <dir>] [--locale ru|en|es|uk|tr|pt|vi|zh] [--only <screen>,<screen>] [--viewports WxH,WxH] [--scale auto|small|medium|large] [--touch] [--no-suites]");
            process.exit(0);
        } else throw new Error(`unknown argument ${key}`);
        i++;
    }
    return out;
}

/**
 * Parse `360x780,820x1180` into viewports that replace the default set for screens without
 * their own. A malformed entry is an error, so a typo never silently shoots the defaults.
 */
function parseViewports(text) {
    return String(text || "").split(",").map((part) => {
        const m = /^(\d+)x(\d+)$/.exec(part.trim());
        if (!m) throw new Error(`bad viewport ${part}; expected WIDTHxHEIGHT`);
        return { width: +m[1], height: +m[2] };
    });
}

// playwright-core and js-yaml from the tool's own node_modules.
function loadDeps() {
    try {
        return { chromium: require("playwright-core").chromium, yaml: require("js-yaml") };
    } catch {
        console.error("[FAIL] dependencies missing: run `npm install` once inside tools/miniapp_preview");
        process.exit(2);
    }
}

// System Chrome; CHROME_PATH wins when set.
function chromePath() {
    const env = process.env.CHROME_PATH;
    if (env) return env;
    const candidates = {
        win32: [
            path.join(process.env["PROGRAMFILES"] || "C:/Program Files", "Google/Chrome/Application/chrome.exe"),
            path.join(process.env["PROGRAMFILES(X86)"] || "C:/Program Files (x86)", "Google/Chrome/Application/chrome.exe"),
            path.join(process.env.LOCALAPPDATA || "", "Google/Chrome/Application/chrome.exe"),
        ],
        darwin: ["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"],
        linux: ["/usr/bin/google-chrome", "/usr/bin/google-chrome-stable", "/usr/bin/chromium", "/usr/bin/chromium-browser"],
    }[process.platform] || [];
    const found = candidates.find((p) => p && fs.existsSync(p));
    if (!found) {
        console.error("[FAIL] Chrome not found; set CHROME_PATH to a Chrome or Chromium binary");
        process.exit(2);
    }
    return found;
}

/**
 * Load preview labels from English `telegram*` areas, stripping the `telegram.` key prefix.
 * Read overrides from locales/<locale>/<area>.<locale>.yml, falling back per key to English
 * when the locale file is missing or its value is not a string. Locale-only keys are ignored.
 * @param {object} yaml YAML parser used to load each dictionary.
 * @param {string} locale Requested language code, also returned as the `locale` label.
 * @returns {object} Label map for the preview page.
 * @throws {Error} If the English directory or a dictionary cannot be read or parsed.
 */
function labels(yaml, locale) {
    const out = { locale };
    const enDir = path.join(LOCALES, "en");
    const files = fs.readdirSync(enDir).filter((f) => /^telegram.*\.en\.yml$/.test(f)).sort();
    for (const file of files) {
        const area = file.slice(0, -".en.yml".length);
        const enDoc = yaml.load(fs.readFileSync(path.join(enDir, file), "utf8")) || {};
        const localeFile = path.join(LOCALES, locale, `${area}.${locale}.yml`);
        const localeDoc = locale === "en" || !fs.existsSync(localeFile)
            ? {}
            : (yaml.load(fs.readFileSync(localeFile, "utf8")) || {});
        for (const [key, fallback] of Object.entries(enDoc)) {
            if (!key.startsWith("telegram.") || typeof fallback !== "string") continue;
            const local = localeDoc[key];
            const text = typeof local === "string" ? local : fallback;
            out[key.slice("telegram.".length)] = text;
        }
    }
    return out;
}

const fixture = (name) => JSON.parse(fs.readFileSync(path.join(FIXTURES, `${name}.json`), "utf8"));

const VIEWPORTS = [
    { width: 421, height: 900 },
    { width: 390, height: 844 },
    { width: 320, height: 740 },
    { width: 1024, height: 768 },
];
const THEMES = ["light", "dark"];
const OK = { ok: true, armed: null, error: null };
const EDIT_OK = { ok: true, error: null, stale: [], invalid: [] };

/**
 * The strategy editor's read for the asked ids: one strategy is the fixture as it stands; a
 * selection names every strategy (from the Strategies fixture), drops the setting a group does
 * not share and leaves text, number and checkbox values mixed, as a group read can.
 */
function strategyParamsReply(raw) {
    let asked = {};
    try { asked = JSON.parse(raw || "{}"); } catch { asked = {}; }
    const ids = Array.isArray(asked.ids) ? asked.ids : [];
    const base = fixture("strategy_params");
    const rows = fixture("strategies").cores.flatMap((core) => core.folders.flatMap((folder) =>
        folder.strategies.map((s) => ({ ...s, path: folder.path }))));
    const targets = ids.map((id) => {
        const row = rows.find((r) => r.id === id) || {};
        return { ...base.targets[0], id, name: row.name || id, path: row.path || "", checked: !!row.checked };
    });
    if (ids.length <= 1) return { ...base, targets };
    const sections = base.sections.map((section) => ({
        ...section,
        fields: section.fields
            .filter((f) => f.name !== "SignalType" && f.name !== "StrategyName")
            .map((f) => (["OrderSize", "CoinsWhiteList", "AutoBuy"].includes(f.name) ? { ...f, value: null } : f)),
    }));
    return { ...base, targets, sections };
}

/** Open a fixture-backed page with the run's scale or a per-check device preference. */
async function openPage(browser, html, viewport, theme, api, log, contextOpts = {}) {
    const { clock, beforeGoto, scale = PREVIEW_SCALE, fullscreen = "window", deviceScale = false,
        hasTouch = PREVIEW_TOUCH, ...newContextOpts } = contextOpts;
    const context = await browser.newContext({ viewport, deviceScaleFactor: 2, hasTouch, ...newContextOpts });
    const page = await context.newPage();
    if (hasTouch) touchPages.add(page);
    await page.addInitScript((tap) => {
        window.previewTap = tap;
        // A ticker's button is as low as its line, and its ::after carries the rest of the target.
        window.previewTarget = (node) => {
            const box = node.getBoundingClientRect();
            const more = getComputedStyle(node, "::after");
            if (!node.matches(".coin-btn") || more.content === "none" || more.position !== "absolute") return box;
            return new DOMRect(box.left + parseFloat(more.left), box.top + parseFloat(more.top), parseFloat(more.width), parseFloat(more.height));
        };
    }, tapOf(page));
    // A fake clock that still runs at real speed until a check fast-forwards it.
    if (clock) await page.clock.install();
    // The run's scale as the device's stored choice, unless a check already changed it (a reload
    // runs this again and must not undo the user's tap).
    if (scale) await page.addInitScript((value) => { if (!localStorage.getItem("mt_ui_scale")) localStorage.setItem("mt_ui_scale", value); }, scale);
    page.on("pageerror", (error) => log.errors.push(String(error)));
    page.on("console", (msg) => {
        if (msg.type() === "error") log.errors.push(msg.text());
    });
    await page.addInitScript(({ scheme, fullscreen, deviceScale }) => {
        // Retain the latest canvas frame for label-bound and axis-tag overlap assertions.
        const proto = CanvasRenderingContext2D.prototype;
        const clear = proto.clearRect;
        const text = proto.fillText;
        proto.clearRect = function (...args) {
            this.canvas.previewFrame = { texts: [] };
            return clear.apply(this, args);
        };
        proto.fillText = function (label, x, y, ...args) {
            const frame = this.canvas.previewFrame;
            if (frame) frame.texts.push({ label: String(label), x, y, width: this.measureText(label).width, align: this.textAlign, font: this.font, ink: this.fillStyle });
            return text.call(this, label, x, y, ...args);
        };
        const noop = () => {};
        // Telegram owns the window. A request does not change it until the host replies.
        const listeners = new Map();
        const emit = (event, data) => (listeners.get(event) || []).forEach((fn) => fn(data));
        window.previewScreen = {
            calls: [],
            change(active) {
                window.Telegram.WebApp.isFullscreen = active;
                emit("fullscreenChanged");
            },
            fail(error) { emit("fullscreenFailed", { error }); },
            active(value) {
                window.Telegram.WebApp.isActive = value;
                emit(value ? "activated" : "deactivated");
            },
            theme(value) {
                window.Telegram.WebApp.colorScheme = value;
                emit("themeChanged");
            },
        };
        window.previewConfirm = { asked: [], reply: true, broken: false };
        window.Telegram = {
            WebApp: {
                colorScheme: scheme,
                initData: "preview",
                ready: noop,
                expand: noop,
                isVersionAtLeast: (version) => Number(version) <= (fullscreen === "legacy" ? 7.7 : 8),
                isFullscreen: fullscreen === "active",
                requestFullscreen: () => window.previewScreen.calls.push("enter"),
                exitFullscreen: () => window.previewScreen.calls.push("exit"),
                onEvent(event, fn) {
                    if (!listeners.has(event)) listeners.set(event, []);
                    listeners.get(event).push(fn);
                },
                BackButton: {
                    isVisible: false,
                    show() { this.isVisible = true; },
                    hide() { this.isVisible = false; },
                    onClick(callback) { window.previewBack = callback; },
                    offClick: noop,
                },
                // Telegram throws instead of opening a dialog it does not accept.
                showConfirm(text, done) {
                    if (window.previewConfirm.broken || text.trim().length > 256) throw new Error("WebAppPopupParamInvalid");
                    window.previewConfirm.asked.push(text);
                    done(window.previewConfirm.reply);
                },
            },
        };
        if (fullscreen === "missing") delete window.Telegram.WebApp.exitFullscreen;
        if (deviceScale) {
            const app = window.Telegram.WebApp;
            app.isVersionAtLeast = (version) => Number(version) <= 9;
            window.scaleWrites = [];
            app.DeviceStorage = {
                getItem(key, done) {
                    if (key === "mt_ui_scale") window.scaleReply = (value) => done(null, value);
                },
                setItem(key, value) {
                    if (key === "mt_ui_scale") window.scaleWrites.push(value);
                },
            };
        }
    }, { scheme: theme, fullscreen, deviceScale });
    await page.route("**/*", async (route) => {
        const request = route.request();
        const url = new URL(request.url());
        if (url.hostname === "telegram.org") return route.fulfill({ body: "", contentType: "text/javascript" });
        if (url.pathname === "/") return route.fulfill({ body: html, contentType: "text/html" });
        const page = url.pathname.startsWith(ASSET_BASE + "/") ? url.pathname.slice(ASSET_BASE.length) : null;
        if (page === "/theme.css") {
            log.assets.add(page);
            return route.fulfill({ path: THEME_SNAPSHOT, contentType: "text/css" });
        }
        if (page && SERVED.has(page)) {
            log.assets.add(page);
            return route.fulfill({ path: path.join(WEB, page), contentType: SERVED.get(page) });
        }
        const raw = request.postData() || "";
        log.sent.push({ path: url.pathname, raw, at: Date.now() });
        const handler = api[url.pathname];
        if (!handler) return route.fulfill({ status: 404, body: "" });
        const reply = typeof handler === "function" ? handler(raw) : { body: handler };
        if (reply.delay) await new Promise((done) => setTimeout(done, reply.delay));
        return route.fulfill({
            status: reply.status || 200,
            body: JSON.stringify(reply.body ?? {}),
            contentType: "application/json",
        });
    });
    // A WebSocket route patches the page's WebSocket from an init script, so it goes in first.
    if (beforeGoto) await beforeGoto(page);
    await page.goto("http://miniapp.preview/");
    // Without this a machine whose main pointer is a finger would pass or fail the wrong sizes.
    if (await page.evaluate(() => matchMedia("(hover: hover) and (pointer: fine)").matches) === hasTouch)
        throw new Error("the browser does not emulate a " + (hasTouch ? "finger" : "mouse"));
    return { page, context };
}

// Every read route answered from the fixtures; commands succeed.
// A save on this page echoes into the next read so a later visit is not a stale draft.
function defaultApi() {
    let notifySaved = null;
    const detectsStart = Date.now();
    return {
        "/api/session": { ok: true },
        "/api/report": (raw) => {
            const period = (JSON.parse(raw || "{}").period) || "today";
            return { body: fixture(period === "month" || period === "last_month" ? "report_month" : "report_today") };
        },
        "/api/cores": fixture("cores"),
        "/api/orders": fixture("orders"),
        "/api/trades": fixture("trades"),
        "/api/strategies": fixture("strategies"),
        "/api/strategy/toggle": OK,
        "/api/strategy/params": (raw) => ({ body: strategyParamsReply(raw) }),
        "/api/strategy/edit": EDIT_OK,
        "/api/order/cancel": OK,
        "/api/panic": OK,
        "/api/trade/ticks": () => ({ body: tradeTicks("ok") }),
        "/api/order/ticks": liveFeed(),
        "/api/notify": () => ({ body: notifySaved || fixture("notify") }),
        "/api/detects": (raw) => ({ body: detectsReply(raw, detectsStart) }),
        "/api/chart/market": (raw) => ({ body: chartMarketReply(raw) }),
        "/api/markets/search": (raw) => ({ body: searchReply(raw) }),
        "/api/chart/order": (raw) => {
            let posted = {};
            try { posted = JSON.parse(raw || "{}"); } catch { posted = {}; }
            return { body: fixture(posted.side === "buy" ? "chart_buy_sent" : "chart_order_sent") };
        },
        "/api/chart/intent": { state: "absent", result: null },
        "/api/chart/move": OK,
        "/api/chart/take": OK,
        "/api/chart/cancel_buys": OK,
        "/api/chart/join": OK,
        "/api/chart/split": OK,
        "/api/chart/leverage": OK,
        "/api/notify/save": (raw) => {
            let posted = {};
            try { posted = JSON.parse(raw || "{}"); } catch { posted = {}; }
            const base = fixture("notify");
            const revision = typeof posted.revision === "number"
                ? posted.revision + 1
                : (typeof base.revision === "number" ? base.revision : 0);
            notifySaved = {
                settings: posted.settings || base.settings,
                cores: base.cores,
                zone: base.zone,
                revision,
                error: null,
            };
            return { body: notifySaved };
        },
    };
}

// One AddToChart detect, sent only to a page that asked for them.
const ATC_DETECT = {
    core: "1002", core_name: "BinF1", seq: 18, market: "XRPUSDT", coin: "XRP",
    time_ms: 1765199990000, ttl_ms: 90000, strat_name: "Chart marks", kind: 4, kind_label: "AddToChart",
    is_short: false, is_alert: false, add_to_chart: 1, text: "",
};

/**
 * The detects fixture as a station answers it: the fixture's `now_ms` is pinned to `start` (the
 * page's opening), `now_ms` is the real now, and a card whose lifetime has run out by then is
 * left out, so the fixture's cards age and expire as live ones do. `extra` rows join the list.
 */
function detectsReply(raw, start, extra = []) {
    let posted = {};
    try { posted = JSON.parse(raw || "{}"); } catch { posted = {}; }
    const base = fixture("detects");
    const shift = start - base.now_ms;
    const now = Date.now();
    const rows = [...extra, ...base.detects, ...(posted.show_add_to_chart === true ? [ATC_DETECT] : [])]
        .map((d) => ({ ...d, time_ms: d.time_ms + shift }))
        .filter((d) => d.time_ms + d.ttl_ms > now)
        .sort((a, b) => b.time_ms - a.time_ms);
    return { run: base.run, now_ms: now, detects: rows };
}

/** /api/chart/market: the coin feed's market is a futures one with a position, any other spot. */
function chartMarketReply(raw) {
    let posted = {};
    try { posted = JSON.parse(raw || "{}"); } catch { posted = {}; }
    const base = fixture(posted.core === COIN.core ? "chart_market_futures" : "chart_market_spot");
    return { ...base, core: String(posted.core), market: posted.market };
}

/** /api/markets/search: the fixture's markets whose coin starts with the query. */
function searchReply(raw) {
    let posted = {};
    try { posted = JSON.parse(raw || "{}"); } catch { posted = {}; }
    const query = String(posted.query || "").toUpperCase();
    const all = fixture("markets_search");
    const list = posted.core === all.futures_core.core ? all.futures_core.markets : all.spot_core.markets;
    return { markets: list.filter((m) => query && m.coin.startsWith(query)) };
}

const settle = (page) => page.waitForTimeout(350);
const nav = async (page, tab) => {
    if (tab === "settings") {
        if (await page.isVisible(".chart-more")) await chartShortcut(page, "settings");
        else {
            if (!await page.isVisible('#sheet [data-shortcut="settings"]')) await page.click("#app-more");
            await page.click('#sheet [data-shortcut="settings"]');
        }
        await settle(page);
        return;
    }
    await page.click(`#app-nav button[data-tab="${tab}"]`);
    await settle(page);
};
/** Enter the notification category so legacy form checks still test the same controls. */
const openNotifications = async (page) => {
    await nav(page, "settings");
    await page.click('[data-settings-category="notifications"]');
    await settle(page);
};
const openFirstGroup = async (page, tab) => {
    if (tab === "orders") {
        await page.waitForSelector('section[data-tab="orders"] .order-row');
        return;
    }
    await page.waitForSelector(`section[data-tab="${tab}"] .group-head`);
    await page.click(`section[data-tab="${tab}"] .group-head`);
    await settle(page);
};

/** Catch a missing way home, a duplicate header entry or a revived Balances tab before any tap. */
async function assertNav(page) {
    const state = await page.evaluate(() => {
        const buttons = [...document.querySelectorAll("#app-nav button")];
        const header = [...document.querySelectorAll(".app-header button")];
        const keys = ["report", "trades", "cores", "detects", "strategies", "chart"];
        return {
            tabs: buttons.map((node) => node.getAttribute("data-tab")),
            header: header.map((node) => node.id),
            labels: buttons.every((node, i) => {
                const text = window.telegramLabels["mini_tab_" + keys[i]];
                return text && node.querySelector(".nav-label").textContent === text && node.getAttribute("aria-label") === text;
            }),
            stray: !!document.querySelector('[data-tab="balances"]'),
            startup: !document.getElementById("startup").hidden,
            hidden: document.getElementById("app-nav").hidden,
            home: !!document.querySelector('#app-nav button.active[data-tab="report"][aria-current="page"]'),
        };
    });
    const wanted = "report,deals,cores,detects,strategies,chart";
    if (state.tabs.join(",") !== wanted || state.header.join(",") !== "app-more" || !state.labels || state.stray
        || state.startup !== state.hidden || (!state.hidden && !state.home)) {
        throw new Error(`expected labelled ${wanted} after startup, More in header, no balances: ${JSON.stringify(state)}`);
    }
}

/** Scaling the text or the pill would crowd the six cells, especially with long translations. */
async function assertNavFits(page) {
    const cells = await page.evaluate(() => [...document.querySelectorAll("#app-nav button")].map((button) => {
        const label = button.querySelector(".nav-label");
        return {
            text: label.textContent,
            font: getComputedStyle(label).fontSize,
            needed: label.scrollWidth,
            available: label.clientWidth,
            width: button.clientWidth,
            pill: button.querySelector(".nav-icon").clientWidth,
        };
    }));
    for (const cell of cells) {
        if (!cell.text || !cell.available || cell.needed > cell.available || cell.available > cell.width
            || !["10px", "11px"].includes(cell.font) || cell.pill > cell.width
            || (cell.width >= 54 && cell.pill !== 52)) {
            throw new Error(`bottom tab does not fit: ${JSON.stringify(cell)}`);
        }
    }
}

const openTrade = async (page, nth) => {
    await nav(page, "deals"); await page.click('[data-seg="trades"]');
    const head = await page.$('section[data-tab="trades"] .group-head');
    if (head) { await head.click(); await settle(page); }
    await page.locator('section[data-tab="trades"] .trade-row').nth(nth).click(); await settle(page);
};

// Reversing the segment order, resetting an explicit choice, or changing only the pressed button
// must fail: the rendered order, selected button and visible pane form one navigation contract.
async function checkDealsSelection(page, expected) {
    const state = await page.evaluate(() => {
        const nodes = [...document.querySelectorAll('[data-seg]')];
        const panes = [...document.querySelectorAll('section[data-tab="orders"], section[data-tab="trades"]')];
        return {
            order: nodes.map((n) => n.getAttribute("data-seg")),
            selected: nodes.filter((n) => n.getAttribute("aria-pressed") === "true").map((n) => n.getAttribute("data-seg")),
            visible: panes.filter((n) => !n.hidden).map((n) => n.getAttribute("data-tab")),
        };
    });
    if (state.order.join(",") !== "trades,orders" || state.selected.join(",") !== expected || state.visible.join(",") !== expected) {
        throw new Error(`Trades navigation must show Closed first and select ${expected}: ${JSON.stringify(state)}`);
    }
}

const SETTINGS_SAVE_ERROR = "Выберите хотя бы одно доступное ядро";

function notifyTradesOn() {
    const base = fixture("notify");
    const settings = JSON.parse(JSON.stringify(base.settings));
    settings.trades.on = true;
    settings.trades.cores = { kind: "only", ids: [1, 2] };
    settings.trades.min_volume_usd = 100;
    settings.trades.profit_at_least_usd = 5;
    settings.trades.loss_at_least_usd = null;
    return Object.assign({}, base, { settings });
}

/** Check the initial category and return whether the menu and form fit beside each other. */
async function assertSettingsRoot(page) {
    await page.waitForSelector('[data-settings-category="notifications"]:enabled');
    return page.evaluate(() => {
        const host = document.querySelector('section[data-tab="settings"]');
        // Minimum menu width, divider and minimum form width after the shell rail.
        const split = host.clientWidth >= 180 + previewTap + 300;
        const categories = [...host.querySelectorAll("[data-settings-category]")];
        const current = categories.filter(c => c.hasAttribute("aria-current"));
        const cards = [...host.querySelectorAll("[data-settings-card]")];
        const menu = host.querySelector(".settings-menu").getBoundingClientRect();
        const detail = host.querySelector(".settings-detail")?.getBoundingClientRect();
        if (categories.map(c => c.dataset.settingsCategory).join() !== "notifications,detects,chart"
            || categories.some(c => !c.offsetWidth)) throw new Error("Missing Settings categories");
        if (split) {
            if (current.length !== 1 || current[0].dataset.settingsCategory !== "notifications"
                || !detail || detail.left < menu.right || !detail.width
                || cards.map(c => c.dataset.settingsCard).join() !== "trades,down" || cards.some(c => !c.offsetWidth))
                throw new Error("Wide Settings must open Notifications beside the menu");
        } else if (current.length || detail || cards.length) {
            throw new Error("Narrow Settings must open the menu alone");
        }
        return split;
    });
}

// Horizontal overflow or a label that ellipsizes. Vertical scroll is allowed.
async function assertSettingsFit(page) {
    const clip = await page.evaluate(() => {
        const root = document.documentElement;
        if (root.scrollWidth > window.innerWidth + 1) return "page";
        const nodes = document.querySelectorAll(
            'section[data-tab="settings"] .name, section[data-tab="settings"] .chip, section[data-tab="settings"] .settings-note, section[data-tab="settings"] .settings-label, section[data-tab="settings"] .settings-caption'
        );
        for (const node of nodes) {
            const rect = node.getBoundingClientRect();
            if (rect.width > 0 && (rect.left < -1 || rect.right > window.innerWidth + 1)) return "wide:" + node.textContent;
            if (node.scrollWidth > node.clientWidth + 1) return "clipped:" + node.textContent;
        }
        return "";
    });
    if (clip) throw new Error(`settings must not clip: ${clip}`);
}

/** Long quantities must remain complete below the coin name and clear of the value column. */
async function assertCoinQtyFits(page) {
    const fault = await page.evaluate(() => {
        const qty = [...document.querySelectorAll(".coin-qty")].find((node) =>
            node.textContent === "123456789.12345678"
        );
        if (!qty) return "missing TEST quantity";
        const row = qty.closest(".coin-row");
        if (!row) return "quantity has no row";
        const value = row.querySelector(".balance-figure");
        if (!value) return "row has no value";
        const rowBox = row.getBoundingClientRect();
        const valueBox = value.getBoundingClientRect();
        if (valueBox.right > rowBox.right + 1) return "value past the row";
        if (rowBox.right > window.innerWidth + 1) return "row past the viewport";
        // Inline quantities have no clientWidth. Measure the actual text, including any clipped tail.
        const range = document.createRange();
        range.selectNodeContents(qty);
        const text = range.getBoundingClientRect();
        const name = row.querySelector(".coin-id .name").getBoundingClientRect();
        if (!text.width || text.top < name.bottom - 1 || text.bottom > rowBox.bottom + 1
            || text.left < rowBox.left - 1 || text.right > valueBox.left + 1
            || qty.scrollWidth > qty.clientWidth + 1 || qty.scrollHeight > qty.clientHeight + 1)
            return "quantity clipped or outside its column";
        return "";
    });
    if (fault) throw new Error(`coin quantity must stay in the row: ${fault}`);
}

/** Disabled cards must retain their values and show no threshold switches. */
async function assertSettingsDefault(page) {
    const state = await page.evaluate(() => {
        const pressed = (sel) => {
            const node = document.querySelector(sel);
            return node ? node.getAttribute(node.matches('[role="switch"]') ? "aria-checked" : "aria-pressed") : null;
        };
        const field = (sel) => {
            const node = document.querySelector(sel);
            return node ? { value: node.value, disabled: node.disabled } : null;
        };
        const save = document.querySelector("[data-settings-save]");
        return {
            cards: document.querySelectorAll("[data-settings-card]").length,
            note: !!document.querySelector("[data-settings-note]"),
            hint: !!document.querySelector("[data-settings-hint]"),
            switches: document.querySelectorAll('[data-settings-card] [role="switch"][aria-label]').length,
            disabledFields: document.querySelectorAll('[data-settings-card="trades"] textarea:disabled[placeholder]').length,
            chips: document.querySelectorAll(".settings-chips .settings-choice").length,
            trades: pressed('[data-settings-card="trades"] [data-settings="card-on"]'),
            down: pressed('[data-settings-card="down"] [data-settings="card-on"]'),
            all: pressed('[data-settings="scope-all"]'),
            minutes: field('[data-settings="minutes"]'),
            saveDisabled: save ? save.disabled : null,
        };
    });
    if (state.cards !== 2 || state.switches !== 2 || state.disabledFields !== 3 || !state.note || !state.hint || state.chips !== 2
        || state.trades !== "false" || state.down !== "false"
        || state.all !== "true"
        || !state.minutes || state.minutes.value !== "5" || !state.minutes.disabled
        || state.saveDisabled !== true) {
        throw new Error(`settings default must be two off cards: ${JSON.stringify(state)}`);
    }
    await assertSettingsFit(page);
}

/** Enabled thresholds must be editable even when a value has never been saved. */
async function assertSettingsTradesOn(page) {
    const state = await page.evaluate(() => {
        const pressed = (sel) => {
            const node = document.querySelector(sel);
            return node ? node.getAttribute(node.matches('[role="switch"]') ? "aria-checked" : "aria-pressed") : null;
        };
        const field = (sel) => {
            const node = document.querySelector(sel);
            return node ? { value: node.value, disabled: node.disabled } : null;
        };
        return {
            trades: pressed('[data-settings-card="trades"] [data-settings="card-on"]'),
            all: pressed('[data-settings="scope-all"]'),
            c1: pressed('[data-settings-core="1"]'),
            c2: pressed('[data-settings-core="2"]'),
            c3: pressed('[data-settings-core="3"]'),
            volume: field('[data-settings="min-volume"]'),
            profit: field('[data-settings="profit"]'),
            loss: field('[data-settings="loss"]'),
            hint: !!document.querySelector("[data-settings-hint]"),
        };
    });
    if (state.trades !== "true" || state.all !== "false"
        || state.c1 !== "true" || state.c2 !== "true" || state.c3 !== "false"
        || !state.volume || state.volume.value !== "100" || state.volume.disabled
        || !state.profit || state.profit.value !== "5" || state.profit.disabled
        || !state.loss || state.loss.disabled || state.loss.value !== ""
        || !state.hint) {
        throw new Error(`settings trades-on must select two cores and two thresholds: ${JSON.stringify(state)}`);
    }
    await assertSettingsFit(page);
}

// Tick charts: one synthetic closed trade and one synthetic open position, phone width only.
const CHART_VIEWPORTS = [{ width: 390, height: 844 }];
const TRADE_GESTURE_VIEWPORTS = [...CHART_VIEWPORTS, { width: 844, height: 390 }, { width: 568, height: 320 }];
const CHART_TRADES = { "/api/trades": { trades: [CHART_TRADE], limit: 50 } };
const chartOrders = (feed) => ({
    "/api/orders": { orders: [CHART_ORDER], can_control: true },
    "/api/order/ticks": feed,
});
const openChartTrade = async (p) => {
    await openTrade(p, 0);
    await p.waitForSelector("#sheet .chart-area");
};
const openChartOrder = async (p) => {
    await nav(p, "deals"); await p.click('[data-seg="orders"]'); await openFirstGroup(p, "orders");
    await p.click('section[data-tab="orders"] .order-row .order-figures');
    await p.waitForSelector("#sheet .chart-area");
};
const chartDrawn = (p) => p.waitForSelector("#sheet .chart-wrap[data-ticks]");
const chartBox = async (p, title) => {
    // An open sheet's chart, else the Chart tab's.
    const root = (await p.$("#sheet:not([hidden]) .chart-area")) ? "#sheet" : "#coin-view";
    await p.waitForSelector(`${root} .chart-state-title`);
    const text = await p.locator(`${root} .chart-state-title`).innerText();
    if (text !== title) throw new Error(`chart state must read ${JSON.stringify(title)}, got ${JSON.stringify(text)}`);
};
// The chart's own drawn boxes: time labels and axis tags never intersect, nor leave the canvas.
// `minTags`: the level and price tags the chart must draw; a closed trade draws none.
const axisOverlaps = (p, minTags = 2) => p.evaluate((minTags) => {
    const cv = (document.querySelector("#sheet:not([hidden]) canvas") || document.querySelector("#coin-view canvas"));
    // The canvas draws in its own whole-pixel space, and the page may stretch it by a fraction.
    const box = { width: cv.width / devicePixelRatio, height: cv.height / devicePixelRatio };
    const drawn = cv.drawnBoxes;
    const errors = [];
    if (!drawn) return ["chart exposes no drawn boxes"];
    if (drawn.times.length < 2) errors.push(`expected >= 2 time labels, got ${drawn.times.length}`);
    if (drawn.tags.length < minTags) errors.push(`expected >= ${minTags} axis tags, got ${drawn.tags.length}`);
    const hit = (a, b) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
    for (const [kind, list] of [["time labels", drawn.times], ["axis tags", drawn.tags]]) {
        for (let i = 0; i < list.length; i++) {
            const a = list[i];
            if (a.x < -0.1 || a.y < -0.1 || a.x + a.w > box.width + 0.1 || a.y + a.h > box.height + 0.1) errors.push(`${kind} ${i} leaves the canvas`);
            for (let j = i + 1; j < list.length; j++) if (hit(a, list[j])) errors.push(`${kind} ${i} and ${j} overlap`);
        }
    }
    return errors;
}, minTags).then((errors) => { if (errors.length) throw new Error(errors.join(", ")); });
// The live chart's vertical window under the terminal's order-line cap (moon-chart view.rs
// `admit_order_band`, restated here from the source, not read from the page): the prints and
// fills in view first, the order lines admitted only up to half their span beyond them, never less
// than 0.5 % of their middle. Every admitted line is inside the window; a line past the cap is
// off the plot and drawn as an edge mark with its price. `off`: lines that must be past it. The
// sheets keep their 10 % of the price, widened only as far as the admitted span needs; the Chart
// tab's live "A" is that span around the last print, ×1.20, held until it moves 15 %.
const LIVE_SHARE = 0.10;
const liveScaleProblems = (p, ref, lines, off = []) => p.evaluate(async ({ ref, lines, off, share, base }) => {
    const slots = await import(base + "/js/tabs/sheets/chart-slot.js");
    const coin = await import(base + "/js/chart/coin-view.js");
    const wrap = (document.querySelector("#sheet:not([hidden]) .chart-wrap") || document.querySelector("#coin-view .chart-wrap"));
    const sheet = !!document.querySelector("#sheet:not([hidden]) .chart-wrap");
    const chart = sheet ? slots.sheetChart : coin.viewChart;
    if (!chart || chart.canvas !== wrap.querySelector("canvas")) return ["missing active chart"];
    // Read the displayed frame without asking the chart to repaint.
    const drawn = chart.canvas.drawnBoxes;
    const lo = +wrap.getAttribute("data-lo");
    const hi = +wrap.getAttribute("data-hi");
    if (!drawn || lo !== chart.view.lo || hi !== chart.view.hi) return ["stale chart frame"];
    const errors = [];
    if (!(hi > lo)) return [`no price window: ${lo}..${hi}`];
    const width = hi - lo;
    // The Chart tab's fit counts the fills in view as window data, the sheet's does not.
    const { from, to } = chart.view;
    let low = Infinity, high = -Infinity;
    for (const [time, price] of chart.opts.ticks()) {
        if (time < from || time > to) continue;
        low = Math.min(low, price);
        high = Math.max(high, price);
    }
    for (const bars of [chart.visibleCandles(), chart.shownHistory().bars]) {
        for (const bar of bars) {
            low = Math.min(low, bar[3]);
            high = Math.max(high, bar[2]);
        }
    }
    const prints = Number.isFinite(low) ? { lo: low, hi: high } : null;
    low = Infinity;
    high = -Infinity;
    if (!sheet) for (const mark of chart.marks) {
        if (mark.t < from || mark.t > to) continue;
        low = Math.min(low, mark.price);
        high = Math.max(high, mark.price);
    }
    const fills = Number.isFinite(low) ? { lo: low, hi: high } : null;
    const data = prints && fills ? { lo: Math.min(prints.lo, fills.lo), hi: Math.max(prints.hi, fills.hi) } : prints || fills;
    let band = data;
    if (lines.length) {
        const olo = Math.min(...lines);
        const ohi = Math.max(...lines);
        if (!data) band = { lo: olo, hi: ohi };
        else {
            const slack = Math.max((data.hi - data.lo) * 0.5, Math.abs((data.lo + data.hi) / 2) * 0.005);
            band = { lo: Math.min(data.lo, Math.max(olo, data.lo - slack)), hi: Math.max(data.hi, Math.min(ohi, data.hi + slack)) };
        }
    }
    const marks = drawn.edgeMarks || [];
    const marked = (price) => marks.some((m) => Math.abs(m.price - price) < 1e-9);
    // Inside, give or take the live centre's 10 % buffer.
    const slackIn = width * 0.05;
    for (const price of lines) {
        const admitted = !band || (price >= band.lo - 1e-9 && price <= band.hi + 1e-9);
        const inside = price >= lo && price <= hi;
        if (admitted && (price < lo - slackIn || price > hi + slackIn)) errors.push(`admitted line ${price} is outside ${lo}..${hi}`);
        if (!inside && !marked(price)) errors.push(`off-plot line ${price} has no edge mark`);
    }
    for (const price of off) {
        if (price >= lo && price <= hi) errors.push(`far line ${price} stretched the window ${lo}..${hi}`);
        if (!marked(price)) errors.push(`far line ${price} has no edge mark: ${JSON.stringify(marks)}`);
    }
    const span = band ? { lo: Math.min(band.lo, ref), hi: Math.max(band.hi, ref) } : { lo: ref, hi: ref };
    if (!sheet) {
        if (ref < lo || ref > hi) errors.push(`the price ${ref} is outside ${lo}..${hi}`);
        if (document.querySelector("#coin-view .coin-watch-note:not([hidden])")) {
            // v13 waiting-state contract: ±5% around the reference, widened for every order.
            const expected = [Math.min(ref * 0.95, ...lines), Math.max(ref * 1.05, ...lines)];
            if (Math.abs(lo - expected[0]) > 1e-9 || Math.abs(hi - expected[1]) > 1e-9)
                errors.push(`no-tape Auto needs ${expected.join("..")}, got ${lo}..${hi}`);
        } else if (wrap.getAttribute("data-follow") === "1" && band) {
            const cap = Math.max(ref - span.lo, span.hi - ref, ref * 0.0005) * 2 * 1.2 * 1.15;
            if (width > cap * 1.001) errors.push(`live "A" window ${width} is wider than the order-line cap ${cap}`);
        }
        if (width > ref * 0.5) errors.push(`an auto-fitted window ${width} is far wider than its data`);
        return errors;
    }
    const need = Math.max(share * ref, (span.hi - span.lo) * 1.12);
    if (width < share * ref * 0.999) errors.push(`window ${width} is narrower than ${share * 100}% of ${ref}`);
    if (width > need * 1.2) errors.push(`window ${width} is wider than the ${need} it needs`);
    if (ref < lo || ref > hi) errors.push(`the price ${ref} is outside ${lo}..${hi}`);
    return errors;
}, { ref, lines, off, share: LIVE_SHARE, base: ASSET_BASE }).then((errors) => { if (errors.length) throw new Error(errors.join(", ")); });
// A far take profit, 30 % above the price: past the order-line cap once prints are in view, so
// it is drawn off the plot as an edge mark; before the first print it is all there is to fit.
const FAR_TAKE = 3.15;
const farTakeFeed = (opts) => {
    const feed = liveFeed(opts);
    return (raw) => {
        const reply = feed(raw);
        reply.body.levels = reply.body.levels.map((level) => level.kind === "take" ? { ...level, price: FAR_TAKE } : level);
        return reply;
    };
};
// A very long synthetic core name: shown whole from its start, on as many lines as it needs.
const LONG_CORE = "FUND_ALPHA ~ EX-XX / SUBACCOUNT UNIT_01 LONG NAME";
const LONG_TRADES = { "/api/trades": { trades: [{ ...CHART_TRADE, market: "XALPHAUSD", core_name: LONG_CORE },
    { ...CHART_TRADE, rec_id: 990002, market: "XALPHAUSD" }], limit: 50 } };
const longOrders = (feed) => ({
    "/api/orders": { orders: [{ ...CHART_ORDER, core_name: LONG_CORE }], can_control: true },
    "/api/order/ticks": feed,
});
// Every node naming the long core shows all of it inside the viewport, never an ellipsis.
const fullNameProblems = (p, selector) => p.evaluate(({ selector, name }) => {
    const errors = [];
    const nodes = [...document.querySelectorAll(selector)].filter((node) => node.textContent.includes("FUND_ALPHA"));
    if (!nodes.length) return [`no ${selector} carries the long core name`];
    for (const node of nodes) {
        const text = node.textContent.replace(/\s+/g, " ");
        if (!text.includes(name)) errors.push(`${selector} cut the name: ${JSON.stringify(text)}`);
        if (text.includes("…")) errors.push(`${selector} ellipsizes: ${JSON.stringify(text)}`);
        const box = node.getBoundingClientRect();
        if (box.right > window.innerWidth + 0.5 || node.scrollWidth > node.clientWidth + 1) errors.push(`${selector} overflows`);
        if (node.scrollHeight > node.clientHeight + 1) errors.push(`${selector} clips its lines`);
        for (const part of node.querySelectorAll(".name-part")) {
            if (part.getBoundingClientRect().right > box.right + 0.5) errors.push(`${selector} part leaves its line`);
        }
    }
    return errors;
}, { selector, name: LONG_CORE }).then((errors) => { if (errors.length) throw new Error(errors.join(", ")); });
// The first line keeps coin, chart glyph and side badge together, the glyph right after the coin.
const glyphProblems = (p, rowSel) => p.evaluate(({ rowSel, near }) => {
    const errors = [];
    for (const row of document.querySelectorAll(rowSel)) {
        const coin = row.querySelector(".order-top .order-coin").getBoundingClientRect();
        const glyph = row.querySelector(".order-top .chart-glyph").getBoundingClientRect();
        const badge = row.querySelector(".order-top .order-side").getBoundingClientRect();
        if (glyph.left - coin.right > near) errors.push(`glyph floats ${Math.round(glyph.left - coin.right)}px from the coin`);
        if (badge.left - glyph.right > near) errors.push(`badge floats ${Math.round(badge.left - glyph.right)}px from the glyph`);
    }
    return errors;
}, { rowSel, near: 10 * Math.max(1, scaleFor(p)) }).then((errors) => { if (errors.length) throw new Error(errors.join(", ")); });
const refOf = (p) => p.evaluate(() => +(document.querySelector("#sheet:not([hidden]) .chart-wrap") || document.querySelector("#coin-view .chart-wrap")).getAttribute("data-ref"));
// Coin chart: the order row's coin opens every core's view of that market.
const COIN_ORDER = { ...CHART_ORDER, coin: COIN.coin, market: COIN.market, core: COIN.core };
/**
 * Wrap a coin feed so the tab's own core (`COIN.core`) holds nothing on the coin until
 * `handler.placed` is set; from then on it holds one plain limit buy with no strategy and no buy
 * condition, not filled, as an order placed from the chart arrives (`buy_placed`). The other cores
 * answer as `feed` does.
 */
function ownOrderLater(feed) {
    const own = String(COIN.core);
    const entry = +(COIN_PRICE * 0.994).toFixed(6);
    const handler = (raw) => {
        const reply = feed(raw);
        const body = reply.body;
        body.positions = (body.positions || []).filter((p) => p.core !== own);
        body.levels = (body.levels || []).filter((l) => l.core !== own);
        if (handler.placed) {
            body.positions = [{ core: own, core_name: "CORE_A", is_short: false, pending: false, entry, take: null, stop: null, strategy: "", volume_usd: 50, pnl_pct: null }, ...body.positions];
            body.levels.push({ core: own, core_name: "CORE_A", is_short: false, pending: false, uid: "70010", phase: "BuySet", kind: "buy_placed", price: entry, movable: true });
        }
        return reply;
    };
    handler.placed = false;
    return handler;
}
/**
 * Wrap a coin feed so the tab's own core (`COIN.core`, CORE_A) holds, beside its filled long,
 * the two unfilled entry states the terminal tells apart: a long buy held by a buy condition
 * (`buy`, dashed) and plain limit buys with no condition (`buy_placed`, solid), one long and one
 * short. All three entry states then stand side by side on one chart.
 */
function ownEntryStates(feed) {
    const own = String(COIN.core);
    const base = { core: own, core_name: "CORE_A" };
    const orders = [
        { uid: "70011", is_short: false, pending: true, kind: "buy", entry: +(COIN_PRICE * 0.9950).toFixed(6) },
        { uid: "70012", is_short: false, pending: false, kind: "buy_placed", entry: +(COIN_PRICE * 0.9930).toFixed(6) },
        { uid: "70013", is_short: true, pending: false, kind: "buy_placed", entry: +(COIN_PRICE * 1.0040).toFixed(6) },
    ];
    return (raw) => {
        const reply = feed(raw);
        const body = reply.body;
        body.positions = [...(body.positions || []), ...orders.map((o) => ({ ...base, is_short: o.is_short, pending: o.pending, entry: o.entry, take: null, stop: null, strategy: "", volume_usd: 50, pnl_pct: null }))];
        body.levels = [...(body.levels || []), ...orders.map((o) => ({ ...base, is_short: o.is_short, pending: o.pending, uid: o.uid, phase: o.pending ? "None" : "BuySet", kind: o.kind, price: o.entry, movable: true }))];
        return reply;
    };
}
const coinApi = (feed) => ({
    "/api/orders": { orders: [COIN_ORDER], can_control: true },
    "/api/order/ticks": liveFeed(),
    "/api/coin/ticks": feed,
});
const coinStrategies = () => {
    const base = fixture("strategies");
    const cores = base.cores.map((core, n) => ({
        ...core,
        folders: core.folders.map((folder) => ({
            ...folder,
            strategies: folder.strategies.map((s, i) => ({
                ...s,
                coins: n === 0 && i === 0 ? [{ coin: COIN.coin, market: COIN.market }, { coin: "XBETA", market: "XBETAUSDT" }] : [],
            })),
        })),
    }));
    return { "/api/strategies": { ...base, cores }, "/api/coin/ticks": coinFeed() };
};
const openCoinFromOrder = async (p) => {
    await nav(p, "deals"); await p.click('[data-seg="orders"]'); await openFirstGroup(p, "orders");
    await p.click('section[data-tab="orders"] .order-row .coin-btn');
    await p.waitForSelector("#coin-view");
};
const coinDrawn = (p) => p.waitForSelector("#coin-view .chart-wrap[data-ticks]");
// A coin button is a real button, at least a whole target tall, in the accent colour.
const coinButtonProblems = (p, selector) => p.evaluate(({ selector, min }) => {
    const nodes = [...document.querySelectorAll(selector)];
    if (!nodes.length) return [`no ${selector}`];
    const errors = [];
    for (const node of nodes) {
        if (node.tagName !== "BUTTON") errors.push(`${selector} is a ${node.tagName}`);
        if (previewTarget(node).height < min) errors.push(`${selector} is ${previewTarget(node).height}px tall`);
        if (!node.querySelector(".chart-glyph")) errors.push(`${selector} has no chart glyph`);
    }
    return errors;
}, { selector, min: tapOf(p) * Math.max(1, scaleFor(p)) - 0.5 }).then((errors) => { if (errors.length) throw new Error(errors.join(", ")); });
// Every level label and axis tag the coin chart draws stays on the canvas and apart.
const labelOverlaps = (p, lines) => p.evaluate((lines) => {
    const cv = (document.querySelector("#sheet:not([hidden]) canvas") || document.querySelector("#coin-view canvas"));
    // The canvas draws in its own whole-pixel space, and the page may stretch it by a fraction.
    const box = { width: cv.width / devicePixelRatio, height: cv.height / devicePixelRatio };
    const drawn = cv.drawnBoxes;
    if (!drawn || !drawn.labels) return ["coin chart exposes no label boxes"];
    const errors = [];
    if (drawn.labels.length !== lines) errors.push(`expected ${lines} level labels, got ${drawn.labels.length}`);
    if (drawn.tags.length < lines) errors.push(`expected >= ${lines} axis tags, got ${drawn.tags.length}`);
    const hit = (a, b) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h - 0.5 && b.y < a.y + a.h - 0.5;
    for (const [kind, list] of [["labels", drawn.labels], ["tags", drawn.tags]]) {
        for (let i = 0; i < list.length; i++) {
            const a = list[i];
            if (a.x < -0.1 || a.y < -0.1 || a.x + a.w > box.width + 0.1 || a.y + a.h > box.height + 0.1) errors.push(`${kind} ${i} leaves the canvas`);
            for (let j = i + 1; j < list.length; j++) if (hit(a, list[j])) errors.push(`${kind} ${i} and ${j} overlap`);
        }
    }
    return errors;
}, lines).then((errors) => { if (errors.length) throw new Error(errors.join(", ")); });
// Deal marks as the terminal draws them: one colour per deal (its side), a buy pointing up and a
// sell down with the apex on the price, the body 12 px long and 9 px wide, entry and exit joined
// by one dashed connector. `deals`: how many complete deals the frame must show.
const dealMarkProblems = (p, deals) => p.evaluate((deals) => {
    const drawn = (document.querySelector("#sheet:not([hidden]) canvas") || document.querySelector("#coin-view canvas")).drawnBoxes;
    const errors = [];
    if (!drawn || !drawn.arrows) return ["chart exposes no arrow boxes"];
    if (drawn.arrows.length !== deals * 2) errors.push(`expected ${deals * 2} arrows, got ${drawn.arrows.length}`);
    if (drawn.connectors.length !== deals) errors.push(`expected ${deals} connectors, got ${drawn.connectors.length}`);
    for (const a of drawn.arrows) {
        if (Math.abs(Math.abs(a.base - a.y) - 12) > 0.01 || Math.abs(a.halfW - 4.5) > 0.01) errors.push(`arrow at ${a.x} is not 12 x 9`);
        if ((a.base > a.y) !== a.up) errors.push(`arrow at ${a.x} hangs toward its price`);
    }
    for (const c of drawn.connectors) {
        const ends = drawn.arrows.filter((a) => (Math.abs(a.x - c.x0) < 0.01 && Math.abs(a.y - c.y0) < 0.01) || (Math.abs(a.x - c.x1) < 0.01 && Math.abs(a.y - c.y1) < 0.01));
        if (ends.length !== 2) errors.push(`connector does not join two apexes`);
        else if (ends[0].up === ends[1].up) errors.push("a deal's ends must be one buy and one sell");
        else if (ends.some((a) => a.color !== c.color)) errors.push("a deal's arrows and connector must share the side colour");
    }
    return errors;
}, deals).then((errors) => { if (errors.length) throw new Error(errors.join(", ")); });
// Only the picked core's order lines are drawn: `lines` labels and level tags, plus the price tag.
const pickedLines = (p, lines) => p.evaluate((lines) => {
    const drawn = (document.querySelector("#sheet:not([hidden]) canvas") || document.querySelector("#coin-view canvas")).drawnBoxes;
    const errors = [];
    if (drawn.labels.length !== lines) errors.push(`expected ${lines} level labels, got ${drawn.labels.length}`);
    if (drawn.tags.length !== lines + 1) errors.push(`expected ${lines} level tags and the price tag, got ${drawn.tags.length}`);
    return errors;
}, lines).then((errors) => { if (errors.length) throw new Error(errors.join(", ")); });
const CHART_SCREENS = [
    { name: "chart-trade-ok", api: CHART_TRADES, run: async (p, t) => {
        await openChartTrade(p); await chartDrawn(p); await settle(p);
        const held = await p.getAttribute("#sheet .chart-wrap", "data-ticks");
        if (+held !== TRADE_TICK_COUNT) throw new Error(`trade chart must hold all ${TRADE_TICK_COUNT} prints, holds ${held}`);
        const note = await p.locator("#sheet .chart-provenance").innerText();
        if (!note.includes(t.mini_chart_source_recorder) || !note.includes(t.mini_chart_dot_size)) {
            throw new Error(`trade chart provenance must name the source and dot size: ${note}`);
        }
        if (!(await p.locator("#sheet").innerText()).includes("Sell Price")) throw new Error("exit reason must be shown");
        // A closed deal draws no order levels: its two arrows and the connector only.
        const tags = await p.evaluate(() => document.querySelector("#sheet canvas").drawnBoxes.tags.length);
        if (tags) throw new Error(`a closed trade must draw no level tags, drew ${tags}`);
        if (!(await p.locator("#sheet .chart-legend").innerText()).includes(t.mini_chart_deal_marks)) throw new Error("legend must explain the deal marks");
        await dealMarkProblems(p, 1);
        await axisOverlaps(p, 0);
    } },
    // A station replica row has no displayed id: the route's own rule (one positive identity,
    // neither negative) must accept what the page sends for it, or the chart never loads.
    { name: "chart-trade-station-row", api: {
        "/api/trades": { trades: [{ ...CHART_TRADE, rec_id: 0 }], limit: 50 },
        "/api/trade/ticks": (raw) => {
            // The body shape web/tests.rs posts to the real route
            // (station_trade_row_without_display_id_reaches_the_owner), which answers 200.
            const STATION_BODY = `{"core":${CHART_TRADE.core},"rec_id":0,"new_rec_id":${CHART_TRADE.new_rec_id},"range":"deal"}`;
            const ok = raw === STATION_BODY;
            return ok ? { body: tradeTicks("ok") } : { status: 400, body: { error: "json" } };
        },
    }, run: async (p) => {
        await openChartTrade(p); await chartDrawn(p);
    } },
    { name: "chart-trade-loading", api: { ...CHART_TRADES, "/api/trade/ticks": () => ({ body: tradeTicks("loading") }) }, run: async (p) => {
        await openChartTrade(p); await settle(p);
        if (!await p.$("#sheet .chart-loading")) throw new Error("a loading tape must show the skeleton");
    } },
    { name: "chart-trade-no-tape", api: { ...CHART_TRADES, "/api/trade/ticks": () => ({ body: tradeTicks("no_tape") }) }, run: async (p, t) => {
        await openChartTrade(p); await chartBox(p, t.mini_chart_no_tape);
    } },
    { name: "chart-trade-archive", api: { ...CHART_TRADES, "/api/trade/ticks": () => ({ body: tradeTicks("archive_pending") }) }, run: async (p, t) => {
        await openChartTrade(p); await chartBox(p, t.mini_chart_archive);
    } },
    { name: "chart-trade-catchup", api: { ...CHART_TRADES, "/api/trade/ticks": () => ({ body: tradeTicks("catching_up") }) }, run: async (p, t) => {
        await openChartTrade(p); await chartBox(p, t.mini_chart_pending);
        if (await p.$("#sheet .chart-retry")) throw new Error("a catching-up tape retries on its own, without a retry button");
    } },
    { name: "chart-live-waiting", api: () => chartOrders(liveFeed({ mode: "quiet" })), run: async (p, t) => {
        await openChartOrder(p); await chartBox(p, t.mini_chart_live_no_tape);
        // Before the first print: the price axis at the default window and the order's lines,
        // the waiting note clear of them, never an empty box.
        if (!await p.$("#sheet .chart-wrap canvas")) throw new Error("a feed with no print yet must still draw the axis and the order's lines");
        if (!await p.$("#sheet .chart-wrap + .chart-waiting")) throw new Error("the waiting note must sit below the chart");
        if (await p.isVisible("#sheet .chart-tf")) throw new Error("No time controls before the first print");
        await liveScaleProblems(p, 2.4185, [2.439, 2.4185, 2.392]);
        await axisOverlaps(p);
    } },
    // An order still waiting for its fill: its entry is the pending buy line, dashed in the legend
    // as on the plot, never the solid filled entry.
    { name: "chart-live-pending", api: () => chartOrders(liveFeed({ pending: true })), run: async (p, t) => {
        await openChartOrder(p);
        await p.waitForSelector("#sheet .chart-wrap canvas");
        await p.waitForFunction(() => !document.querySelector("#sheet .chart-legend").hidden, null, { timeout: 5000 });
        const swatches = await p.evaluate(() => [...document.querySelectorAll("#sheet .chart-legend span")].map((s) => {
            const i = s.querySelector("i");
            return { text: s.textContent, style: i && !i.classList.contains("dot") ? getComputedStyle(i).borderTopStyle : "" };
        }));
        const buy = swatches.find((s) => s.text === t.mini_chart_buy_order);
        if (!buy || buy.style !== "dashed") throw new Error(`a pending entry shows as the dashed buy order: ${JSON.stringify(swatches)}`);
        if (swatches.some((s) => s.text === t.mini_chart_entry)) throw new Error(`a pending order draws no filled entry: ${JSON.stringify(swatches)}`);
    } },
    // A filled order whose own trailing is on: the host sends the trailing target, and the
    // sheet draws it in the legend beside the exit order, never drops it.
    { name: "chart-live-trail-take", api: () => chartOrders(liveFeed({ trail: 2.43 })), run: async (p, t) => {
        await openChartOrder(p);
        await p.waitForSelector("#sheet .chart-wrap canvas");
        await p.waitForFunction(() => !document.querySelector("#sheet .chart-legend").hidden, null, { timeout: 5000 });
        const legend = await p.locator("#sheet .chart-legend").innerText();
        if (!legend.includes(t.mini_chart_trail_take)) throw new Error(`the trailing target is missing from the order sheet: ${legend}`);
        if (!legend.includes(t.mini_chart_sell_order)) throw new Error(`the exit order must stay beside the trailing target: ${legend}`);
    } },
    { name: "chart-live-waiting-far-take", api: () => chartOrders(farTakeFeed({ mode: "quiet" })), run: async (p, t) => {
        await openChartOrder(p); await chartBox(p, t.mini_chart_live_no_tape);
        await liveScaleProblems(p, 2.4185, [FAR_TAKE, 2.4185, 2.392]);
    } },
    { name: "chart-live-scale", api: () => chartOrders(liveFeed()), run: async (p) => {
        await openChartOrder(p); await chartDrawn(p); await settle(p);
        if (await p.$("#sheet .chart-waiting")) throw new Error("the waiting note must go with the first print");
        await liveScaleProblems(p, await refOf(p), [2.439, 2.4185, 2.392]);
    } },
    // The top caption must stay above the next one even when it needs to move off the edge.
    { name: "chart-live-close-levels", api: () => {
        const feed = liveFeed({ seedCount: 1, perPoll: 0 });
        return chartOrders((raw) => {
            const { body } = feed(raw);
            return { body: { ...body, mark_price: 100, entry_price: 104.12, price_decimals: 2,
                ticks: [[body.now_ms - 999, 100, 2, 1]], take_dist_text: "+4.85%",
                levels: [{ kind: "take", price: 104.85 }, { kind: "entry", price: 104.12 }] } };
        });
    }, run: async (p, texts) => {
        await openChartOrder(p);
        await chartDrawn(p);
        const phone = p.viewportSize();
        for (const viewport of [phone, { width: 1736, height: 904 }, phone]) {
            await p.setViewportSize(viewport);
            await settle(p);
            await liveScaleProblems(p, 100, [104.12, 104.85]);
            await axisOverlaps(p, 3);
            await labelOverlaps(p, 2);
            const labels = await p.evaluate(() => document.querySelector("#sheet canvas").previewFrame.texts
                .filter((t) => t.align === "left" && t.x < 10).sort((a, b) => a.y - b.y));
            if (labels.length !== 2 || labels[0].label !== texts.mini_chart_level_take + " +4.85%" ||
                labels[1].label !== texts.mini_chart_level_entry ||
                labels[1].y - labels[0].y < parseFloat(labels[0].font.match(/[\d.]+px/)[0]) + 2)
                throw new Error("overlapping or reversed order captions " + JSON.stringify(labels));
        }
    } },
    { name: "chart-live-far-take", api: () => chartOrders(farTakeFeed()), run: async (p) => {
        await openChartOrder(p); await chartDrawn(p); await settle(p);
        // Past the cap: off the plot, an edge mark at the top with its price.
        await liveScaleProblems(p, await refOf(p), [FAR_TAKE, 2.4185, 2.392], [FAR_TAKE]);
    } },
    { name: "trades-long-core-name", api: LONG_TRADES, run: async (p) => {
        await nav(p, "deals"); await p.click('[data-seg="trades"]');
        const head = await p.$('section[data-tab="trades"] .group-head');
        if (head) { await head.click(); await settle(p); }
        await p.waitForSelector('section[data-tab="trades"] .trade-row');
        await fullNameProblems(p, ".trade-row-meta");
        await glyphProblems(p, ".trade-row");
    } },
    { name: "trade-sheet-long-core-name", api: LONG_TRADES, run: async (p) => {
        await openChartTrade(p); await settle(p);
        await fullNameProblems(p, "#sheet .trade-meta");
    } },
    { name: "orders-long-core-name", api: () => longOrders(liveFeed()), run: async (p) => {
        await nav(p, "deals"); await p.click('[data-seg="orders"]'); await openFirstGroup(p, "orders");
        await fullNameProblems(p, 'section[data-tab="orders"] .order-owner');
        if (await p.locator('section[data-tab="orders"] .group-head').count()) throw new Error("Repeated single-core total");
        await glyphProblems(p, 'section[data-tab="orders"] .order-row');
    } },
    { name: "order-sheet-long-core-name", api: () => longOrders(liveFeed()), run: async (p) => {
        await openChartOrder(p); await chartDrawn(p); await settle(p);
        if (await p.isVisible(".order-details-toggle")) await p.click(".order-details-toggle");
        await fullNameProblems(p, "#sheet .trade-meta");
    } },
    { name: "chart-trade-error", api: { ...CHART_TRADES, "/api/trade/ticks": () => ({ status: 500, body: {} }) }, run: async (p, t) => {
        await openChartTrade(p); await chartBox(p, t.mini_chart_error);
        if (!await p.$("#sheet .chart-retry")) throw new Error("a failed tape must offer retry");
    } },
    { name: "chart-live-live", api: () => chartOrders(liveFeed()), run: async (p, t) => {
        await openChartOrder(p); await chartDrawn(p); await p.waitForTimeout(1200);
        const tag = await p.locator("#sheet .live-tag").innerText();
        if (!tag.includes(t.mini_chart_live)) throw new Error(`live tag must read live, got ${tag}`);
        if (await p.locator("#sheet .chart-actions .cmd").count() !== 2) throw new Error("live sheet must carry the order's two actions");
        await axisOverlaps(p);
    } },
    { name: "chart-live-stale", api: () => chartOrders(liveFeed({ mode: "stale" })), run: async (p) => {
        await openChartOrder(p); await chartDrawn(p); await p.waitForTimeout(800);
        if (!await p.$("#sheet .live-tag.stale")) throw new Error("a stale feed must mark the live tag stale");
    } },
    { name: "chart-live-small-price", api: () => {
        const feed = liveFeed();
        return chartOrders((raw) => {
            const reply = feed(raw);
            const d = reply.body;
            d.ticks = d.ticks.map((t) => [t[0], t[1] * 0.000000003, t[2], t[3]]);
            d.entry_price *= 0.000000003;
            d.mark_price = d.entry_price;
            d.levels = d.levels.map((level) => ({ ...level, price: level.price * 0.000000003 }));
            d.price_decimals = 13;
            return reply;
        });
    }, run: async (p) => {
        await openChartOrder(p); await chartDrawn(p); await settle(p);
        const problems = await p.evaluate(() => {
            const cv = (document.querySelector("#sheet:not([hidden]) canvas") || document.querySelector("#coin-view canvas"));
            const W = cv.getBoundingClientRect().width;
            const frame = cv.previewFrame;
            const errors = [];
            for (const text of frame.texts) {
                const left = text.align === "center" ? text.x - text.width / 2 : text.x;
                if (left < -0.1 || left + text.width > W + 0.1) errors.push(`clipped ${text.label}`);
            }
            if (!frame.texts.some((t) => /^0\.00000000[1-9]/.test(t.label))) errors.push("small price precision lost");
            return errors;
        });
        if (problems.length) throw new Error(problems.join(", "));
        await axisOverlaps(p);
    } },
    { name: "chart-live-closing", api: () => chartOrders(liveFeed({ mode: "closing" })), run: async (p, t) => {
        await openChartOrder(p); await chartDrawn(p); await settle(p);
        const banner = await p.locator("#sheet .chart-banner").innerText();
        if (banner !== t.mini_chart_closing) throw new Error(`closing banner reads ${JSON.stringify(banner)}`);
    } },
    { name: "chart-live-closed", api: () => chartOrders(liveFeed({ closeAfter: 2 })), run: async (p, t) => {
        await openChartOrder(p); await chartDrawn(p);
        // Closed: the banner shows and the order's actions are gone.
        await p.waitForFunction(() => !!document.querySelector("#sheet .chart-banner:not([hidden])")
            && document.querySelector("#sheet .chart-provenance").textContent === window.telegramLabels.mini_chart_frozen
            && !document.querySelector("#sheet .chart-actions .order-actions")
            && document.querySelector("#sheet .order-closed"), null, { timeout: 8000 });
        if (await p.isVisible('section[data-tab="orders"] .list-grip')) {
            await p.click("#app-more");
            await p.keyboard.press("Escape");
            await p.waitForSelector("#sheet .order-closed");
        }
        if (await p.isVisible(".order-details-toggle")) await p.click(".order-details-toggle");
        const text = await p.locator("#sheet").innerText();
        if (!text.includes(t.mini_trade_exit) || !text.includes("2.4390")) throw new Error("closed sheet must show the trade's exit");
        if ((await p.locator("#sheet .chart-provenance").innerText()) !== t.mini_chart_frozen) throw new Error("closed chart must say frozen");
    } },
    { name: "coin-list-tappable", api: () => coinStrategies(), run: async (p, t) => {
        await nav(p, "strategies"); await openFirstGroup(p, "strategies");
        const line = await p.locator('section[data-tab="strategies"] .coin-line').first().innerText();
        if (!line.includes(t.mini_coin_in_work) || !line.includes(COIN.coin)) throw new Error(`strategy coin line reads ${JSON.stringify(line)}`);
        await coinButtonProblems(p, 'section[data-tab="strategies"] .coin-btn');
    } },
    { name: "coin-sheet-ticks", api: () => coinApi(coinFeed()), run: async (p, t) => {
        await openCoinFromOrder(p); await coinDrawn(p); await settle(p);
        if (!(await p.locator("#coin-view .live-tag").innerText()).includes(t.mini_chart_live)) throw new Error("coin sheet must show the live tag");
        if (await p.locator("#coin-view .coin-core-row").count() !== 6) throw new Error("coin sheet must list all six cores");
        // The tab's own core is picked from the start: its three lines, the scale holds them.
        await liveScaleProblems(p, await refOf(p), coinCoreLevelPrices(COIN.core));
        await pickedLines(p, 3);
        await dealMarkProblems(p, 2);
    } },
    { name: "coin-sheet-1m", api: () => coinApi(coinFeed()), run: async (p) => {
        await openCoinFromOrder(p); await coinDrawn(p);
        await p.click('.chart-screen .coin-modes [data-range="1m"]');
        await p.waitForFunction(() => document.querySelector('.chart-screen .coin-modes [data-range="1m"]').classList.contains("on")
            && +(document.querySelector("#coin-view .chart-wrap") || {}).getAttribute?.("data-span") > 3600000, null, { timeout: 5000 });
        await settle(p);
        await pickedLines(p, 3);
    } },
    { name: "coin-many-cores", api: () => coinApi(coinFeed()), run: async (p) => {
        await openCoinFromOrder(p); await coinDrawn(p); await settle(p);
        await pickedLines(p, 3);
        await openCores(p);
        // A tap on another core card highlights that core and draws its lines alone.
        await p.click('#coin-view .coin-core-row[data-core="2004"]'); await settle(p);
        await labelOverlaps(p, 3);
        await pickedLines(p, 3);
        await liveScaleProblems(p, await refOf(p), coinCoreLevelPrices(2004));
        const hl = await p.locator("#coin-view .coin-core-row.hl").count();
        if (hl !== 1 || !(await p.$('#coin-view .coin-core-row.hl[data-core="2004"]'))) throw new Error(`exactly CORE_D must be highlighted, got ${hl}`);
        // Polls patch the cards in place, so keyboard focus and the highlight survive them.
        await p.focus('#coin-view .coin-core-row[data-core="2004"]');
        await p.waitForTimeout(2500);
        const kept = await p.evaluate(() => {
            const a = document.activeElement;
            return !!a && a.getAttribute("data-core") === "2004" && a.classList.contains("hl") && a.isConnected;
        });
        if (!kept) throw new Error(`focus or highlight lost across polls`);
        await pickedLines(p, 3);
        // A second tap lets go of the core and its lines.
        await p.click('#coin-view .coin-core-row[data-core="2004"]'); await settle(p);
        await pickedLines(p, 0);
        await p.click('#coin-view .coin-core-row[data-core="2004"]'); await settle(p);
        await p.locator("#coin-view .coin-cards").scrollIntoViewIfNeeded();
    } },
    // One core picked: its lines, labels and tags alone, the frame kept on the chart.
    { name: "coin-picked-core", api: () => coinApi(coinFeed()), run: async (p) => {
        await openCoinFromOrder(p); await coinDrawn(p); await settle(p);
        await openCores(p);
        await p.click('#coin-view .coin-core-row[data-core="2004"]'); await settle(p);
        await labelOverlaps(p, 3);
        await pickedLines(p, 3);
        await dealMarkProblems(p, 2);
        await p.locator("#coin-view .chart-wrap").scrollIntoViewIfNeeded();
    } },
    // The three entry states on one chart, as the terminal draws them: the filled entry in the
    // entry colour, an unfilled entry in the unfilled colour — dashed while a buy condition holds
    // it, solid as a plain limit.
    { name: "coin-entry-states", api: () => coinApi(ownEntryStates(coinFeed())), run: async (p) => {
        await openCoinFromOrder(p); await coinDrawn(p); await settle(p);
        await pickedLines(p, 6);
        await labelOverlaps(p, 6);
        const tokens = await p.evaluate(() => {
            const at = getComputedStyle(document.querySelector("#coin-view"));
            const root = getComputedStyle(document.documentElement);
            const v = (s, n) => s.getPropertyValue(n).trim();
            return {
                entry: v(at, "--entry"), pending: v(at, "--entry-pending"), placed: v(at, "--entry-placed"),
                pendingPen: v(root, "--term-line-entry-pending"), placedPen: v(root, "--term-line-entry-placed"), shortPlacedPen: v(root, "--term-line-short-placed"),
            };
        });
        if (!tokens.placed || tokens.placed !== tokens.pending || tokens.placed === tokens.entry) throw new Error(`a placed entry wears the unfilled colour, not the filled one: ${JSON.stringify(tokens)}`);
        if (!/dashed$/.test(tokens.pendingPen) || !/solid$/.test(tokens.placedPen) || !/solid$/.test(tokens.shortPlacedPen)) throw new Error(`only a conditional entry is dashed: ${JSON.stringify(tokens)}`);
        await p.locator("#coin-view .chart-wrap").scrollIntoViewIfNeeded();
    } },
    { name: "coin-not-watching", api: () => coinApi(coinFeed({ mode: "no_tape" })), run: async (p, t) => {
        await openCoinFromOrder(p);
        await p.waitForSelector("#coin-view .coin-watch-note:not([hidden])");
        const text = await p.locator("#coin-view .coin-watch-note").innerText();
        if (!text.includes(t.mini_coin_watch_title.replace("{coin}", COIN_ORDER.coin))) throw new Error(`watch note reads ${JSON.stringify(text)}`);
        if (!await p.$("#coin-view .chart-wrap canvas")) throw new Error("an unwatched coin must still draw the chart");
        if (!text.includes(t.mini_coin_watch_note) || await p.innerText(".trade-stage .chart-provenance") !== t.mini_coin_watch_scale ||
            await p.evaluate(() => document.querySelector("#coin-view canvas").drawnBoxes.times.length || +document.querySelector("#coin-view .chart-wrap").dataset.vol))
            throw new Error("no tape has a watching note and price scale but no time or volume");
        await liveScaleProblems(p, await refOf(p), coinCoreLevelPrices(COIN.core));
        await settle(p);
        await assertNoOverlays(p);
    } },
    { name: "coin-empty", api: () => coinApi(coinFeed({ mode: "empty" })), run: async (p, t) => {
        await openCoinFromOrder(p); await coinDrawn(p);
        await openCores(p);
        await p.waitForSelector("#coin-view .coin-empty");
        if (!(await p.locator("#coin-view .coin-empty").innerText()).includes(t.mini_coin_empty)) throw new Error("empty coin must say no open orders");
    } },
    { name: "coin-error", api: () => coinApi(() => ({ status: 404, body: {} })), run: async (p, t) => {
        await openCoinFromOrder(p); await chartBox(p, t.mini_chart_error);
        if (!await p.$("#coin-view .chart-retry")) throw new Error("a failed coin chart must offer retry");
    } },
    { name: "phone-server", api: () => coinApi(() => ({ status: 500, body: {} })), run: async (p, t) => {
        await openCoinFromOrder(p);
        await chartBox(p, t.mini_chart_error);
        if (!await p.isVisible(".chart-retry") || !(await p.innerText(".chart-state")).includes(t.mini_chart_error_note))
            throw new Error("server error must explain the chart retry");
    } },
].map((screen) => ({ ...screen, viewports: CHART_VIEWPORTS }));

// Chart tab screens: the bottom bar, the market tabs, the presets panel, the trade buttons, the
// picker and the stop editor, at a phone and a tablet width.
const TRADE_VIEWPORTS = [{ width: 360, height: 780 }, { width: 390, height: 844 }, { width: 820, height: 1180 }];

/** Use the same entry point as the phone for actions that moved off the toolbar. */
async function chartShortcut(page, name) {
    await page.click(".chart-more");
    await page.click(`[data-shortcut="${name}"]`);
}

/** Read the scale without changing the selection. */
async function scaleLabel(page) {
    await page.click(".chart-more");
    const text = await page.innerText('[data-shortcut="scale"] .num');
    await page.keyboard.press("Escape");
    return text;
}

/** Folded presets are picked or edited through the complete list. */
async function choosePreset(page, kind, n, edit = false) {
    const sel = `[data-trade="${kind}"] .preset-chip:nth-child(${n})`;
    const folded = !await page.isVisible(".trade-panel " + sel);
    if (folded) await page.click('[data-trade="presets"]');
    const target = (folded ? "#sheet " : ".trade-panel ") + sel;
    if (edit) await page.dblclick(target);
    else {
        await page.click(target);
        if (folded) await page.keyboard.press("Escape");
    }
}

const openCores = async (p) => {
    await chartShortcut(p, "cores");
    await p.waitForSelector(".coin-drawer:not([hidden])");
};
const closeCores = async (p) => {
    await p.click('.coin-drawer[data-kind="cores"] > .coin-drawer-head .sheet-close');
    await p.waitForSelector(".coin-drawer[hidden]", { state: "attached" });
};

/**
 * The Chart tab is one phone screen: the page does not scroll, the chart takes at least 62 % of a
 * phone's height, the top bar and the market strip are two chip rows at most, the chart owns its
 * touches, and the action row fits between the canvas and navigation.
 */
async function assertChartFits(page) {
    const s = await page.evaluate(() => {
        const wrap = document.querySelector("#coin-view .chart-wrap");
        const cv = document.querySelector("#coin-view canvas");
        const bar = document.querySelector('section[data-tab="chart"] .trade-panel');
        const strip = document.querySelector('section[data-tab="chart"] .market-tabs');
        const chip = [...document.querySelectorAll(".trade-panel .preset-chip, .trade-panel .bar-chip")].find((c) => !c.hidden);
        const cvBox = cv.getBoundingClientRect();
        const hero = document.querySelector(".chart-screen .coin-hero").getBoundingClientRect();
        const modes = document.querySelector(".chart-screen .coin-modes").getBoundingClientRect();
        const market = strip.getBoundingClientRect();
        const panel = bar.getBoundingClientRect();
        return {
            vh: innerHeight,
            vw: innerWidth,
            scroll: document.scrollingElement.scrollHeight,
            canvasH: cvBox.height,
            barH: bar.getBoundingClientRect().height,
            stripH: strip.hidden ? 0 : strip.getBoundingClientRect().height,
            chipH: chip ? chip.getBoundingClientRect().height : 28,
            touch: getComputedStyle(wrap).touchAction,
            stacked: (panel.height ? market.bottom <= panel.top + 0.5 && hero.top >= panel.bottom - 0.5 : hero.top === market.bottom)
                && modes.top === hero.top && hero.bottom <= cvBox.top,
            aside: !!bar.closest(".rows-aside"),
        };
    });
    const bad = [];
    if (s.scroll > s.vh + 1) bad.push(`the page scrolls (${s.scroll} > ${s.vh})`);
    if (s.vw < 600 && s.canvasH < 0.62 * s.vh) bad.push(`the chart is ${Math.round(s.canvasH)} px of ${s.vh}`);
    if (!s.aside && s.barH + s.stripH > 2 * s.chipH + 24) bad.push(`top bar ${s.barH} + strip ${s.stripH} is more than two chip rows (${s.chipH})`);
    if (s.touch !== "none") bad.push(`the chart's touch-action is ${s.touch}`);
    if (!s.aside && !s.stacked) bad.push("markets above presets, with timeframes and price together below");
    if (bad.length) throw new Error(`the Chart tab must fit one screen: ${bad.join("; ")}`);
    await assertTradeRow(page);
}

/** Order and separation are safety properties. Join and Split belong with the position. */
async function assertTradeRow(page) {
    await page.evaluate(() => {
        const cv = document.querySelector("#coin-view canvas").getBoundingClientRect();
        const nav = document.getElementById("app-nav").getBoundingClientRect();
        const buttons = [...document.querySelectorAll(".trade-actions .trade-btn:not([hidden])")];
        const order = ["panic", "cancel", "take", "short", "long", "buy"];
        const aside = !!document.querySelector(".rows-aside");
        let last = -1;
        let edge = cv.left;
        for (const b of buttons) {
            const r = b.getBoundingClientRect();
            const kind = b.dataset.trade;
            if (r.height < previewTap || r.width < previewTap || b.scrollWidth > b.clientWidth || order.indexOf(kind) <= last)
                throw new Error(kind + " is clipped, small or out of order");
            if (aside ? r.left < cv.right || r.bottom > cv.bottom : r.left < edge || r.right > cv.right || r.top < cv.bottom || r.bottom > nav.top)
                throw new Error(kind + " leaves the action area");
            last = order.indexOf(kind);
            edge = r.right;
            if (kind === "cancel" || kind === "panic") {
                if (b.firstChild.textContent.toLowerCase() !== kind || !b.querySelector("small")?.innerText)
                    throw new Error(kind + " must explain the hold");
            }
        }
        for (const b of document.querySelectorAll('.trade-btn:is([data-trade="join"], [data-trade="split"]):not([hidden])')) {
            if (!b.closest(".trade-details") || b.getBoundingClientRect().height < previewTap)
                throw new Error("Join and Split need full targets beside the position");
        }
    });
}

/** Status overlays stay on the plot, away from the price scale and trading controls. */
async function assertNoOverlays(page) {
    const bad = await page.evaluate(() => {
        const cv = document.querySelector("#coin-view canvas");
        const c = cv.getBoundingClientRect();
        const d = cv.drawnBoxes || {};
        const onPage = (b) => ({ x: c.left + b.x, y: c.top + b.y, w: b.w, h: b.h });
        const drawn = [...(d.labels || []).map((b) => ["label", onPage(b)]), ...(d.tags || []).map((b) => ["axis tag", onPage(b)]),
            ...(d.times || []).map((b) => ["time", onPage(b)])];
        const rect = (n) => { const r = n.getBoundingClientRect(); return { x: r.left, y: r.top, w: r.width, h: r.height }; };
        const shown = (n) => !n.hidden && !!n.offsetParent && n.getBoundingClientRect().width > 0 && n.getBoundingClientRect().height > 0;
        const notes = [...document.querySelectorAll(".chart-notes > :not(.chart-notes-list), .chart-notes-list > *, .trade-stage .coin-watch-note, .trade-stage .chart-provenance, .cstack .cmd-status:not(:empty)")].filter(shown).map((n) => [`note .${n.className.split(" ").join(".")}`, rect(n)]);
        const buttons = [...document.querySelectorAll("#coin-view .trade-btn, #coin-view .plot-live")].filter(shown).map((n) => [`button ${n.getAttribute("data-trade") || n.className}`, rect(n)]);
        const hit = (a, b) => a.x < b.x + b.w - 0.5 && b.x < a.x + a.w - 0.5 && a.y < b.y + b.h - 0.5 && b.y < a.y + a.h - 0.5;
        const out = [];
        const plot = { x: c.left, y: c.top, w: c.width, h: c.height };
        for (const [na, a] of notes) {
            if (!hit(a, plot) || a.x + a.w > c.left + Number(cv.parentNode.dataset.plotW)) out.push(`${na} leaves the plot`);
            for (const [nb, b] of buttons) if (hit(a, b)) out.push(`${na} over ${nb}`);
            for (const [nb, b] of drawn) if (hit(a, b)) out.push(`${na} over ${nb}`);
            for (const [nb, b] of notes) if (a !== b && hit(a, b)) out.push(`${na} over ${nb}`);
        }
        for (const [na, a] of drawn) for (const [nb, b] of buttons) if (hit(a, b)) out.push(`${na} under ${nb}`);
        return out;
    });
    if (bad.length) throw new Error(`nothing may cover the chart's labels, axis tags or buttons: ${bad.join("; ")}`);
}

/** Check the actual clickable square, including any invisible extension around the LIVE pill. */
async function assertChartTargets(page, selector) {
    await page.evaluate((selector) => {
        const buttons = [...document.querySelectorAll(selector)];
        if (!buttons.length) throw new Error(`missing ${selector}`);
        for (const button of buttons) {
            const r = button.getBoundingClientRect();
            const live = button.classList.contains("plot-live");
            const x = r.left + r.width / 2;
            const y = live ? r.bottom - previewTap / 2 : r.top + r.height / 2;
            const reach = previewTap / 2 - 0.5;
            for (const dx of [-reach, 0, reach]) for (const dy of [-reach, 0, reach]) {
                if (!button.contains(document.elementFromPoint(x + dx, y + dy)))
                    throw new Error(`${button.id || button.className} misses part of its ${previewTap}px target at ${dx},${dy}`);
            }
        }
    }, selector);
}

/** A long picker translation or session total must never erase the symbol or entry price. */
async function assertChartCaptions(page) {
    await page.evaluate(() => {
        const coin = document.querySelector(".market-tab.on .market-tab-coin");
        const entry = document.querySelector(".trade-position");
        if (coin.clientWidth < Math.min(coin.scrollWidth, 2 * parseFloat(getComputedStyle(coin).fontSize)))
            throw new Error(`active symbol has only ${coin.clientWidth}px`);
        if (entry.scrollWidth > entry.clientWidth || entry.scrollHeight > entry.clientHeight)
            throw new Error(`clipped position: ${entry.textContent} in ${entry.clientWidth}px`);
    });
    await assertChartTargets(page, ".chart-more");
}

/** The top bar: one row, every control inside the screen, nothing over anything. */
async function assertTopBar(page) {
    const bar = await page.evaluate(() => {
        const scroll = document.querySelector(".trade-panel .bar-scroll");
        // Every control on the row: the chips, and each inline control (stop, fine take) as one box.
        const chips = [...document.querySelectorAll(".trade-panel button, .trade-panel span.bar-market, .trade-panel .bar-inline")]
            .filter((b) => !b.hidden && b.offsetParent && !(b.tagName === "BUTTON" && b.closest(".bar-inline")));
        const boxes = chips.map((b) => b.getBoundingClientRect());
        let overlap = 0;
        for (let i = 0; i < boxes.length; i++) for (let j = i + 1; j < boxes.length; j++) {
            const a = boxes[i];
            const c = boxes[j];
            if (a.left < c.right - 0.5 && c.left < a.right - 0.5 && a.top < c.bottom - 0.5 && c.top < a.bottom - 0.5) overlap += 1;
        }
        return {
            overlap,
            rows: new Set(boxes.map((b) => Math.round(b.top))).size,
            overflow: scroll ? scroll.scrollWidth - scroll.clientWidth : 0,
            left: Math.min(...boxes.map((b) => b.left)),
            right: Math.max(...boxes.map((b) => b.right)),
            width: document.documentElement.clientWidth,
            scrollX: window.scrollX,
            fit: scroll ? scroll.getAttribute("data-fit") : null,
            extras: scroll ? +scroll.getAttribute("data-extras") : 0,
            stopChip: (() => { const c = document.querySelector('.trade-panel [data-trade="stop"]'); return !!c && !c.hidden; })(),
            scaleChip: (() => { const c = document.querySelector('.trade-panel [data-trade="scale"]'); return !!c && !c.hidden; })(),
            panel: (() => { const r = document.querySelector(".trade-panel").getBoundingClientRect(); return [Math.round(r.left), Math.round(r.right)]; })(),
            section: (() => { const r = document.querySelector('section[data-tab="chart"]').getBoundingClientRect(); return [Math.round(r.left), Math.round(r.right)]; })(),
            first: chips.slice(0, 3).map((b) => `${b.className}:${Math.round(b.getBoundingClientRect().left)}`),
            // Each group's frame: shown with something in it, hidden whole when folded, holding its
            // controls inside its border, clear of every other frame and of the screen's edges.
            frames: (() => {
                const shown = (n) => !n.hidden && !!n.offsetParent && n.getBoundingClientRect().width > 0;
                const all = [...document.querySelectorAll(".trade-panel .bar-frame")];
                const visible = all.filter(shown);
                const bad = [];
                for (const f of all) {
                    const kids = [...f.children].filter(shown);
                    const name = f.getAttribute("data-frame");
                    if (shown(f) && !kids.length) bad.push(`${name}: an empty frame`);
                    const r = f.getBoundingClientRect();
                    for (const k of kids) {
                        const c = k.getBoundingClientRect();
                        if (c.left < r.left - 0.5 || c.right > r.right + 0.5 || c.top < r.top - 0.5 || c.bottom > r.bottom + 0.5) bad.push(`${name}: ${k.className} sticks out of its frame`);
                    }
                    if (shown(f) && (r.left < -0.5 || r.right > document.documentElement.clientWidth + 0.5)) bad.push(`${name}: off the screen`);
                }
                for (let i = 0; i < visible.length; i++) for (let j = i + 1; j < visible.length; j++) {
                    const a = visible[i].getBoundingClientRect();
                    const c = visible[j].getBoundingClientRect();
                    if (a.left < c.right - 0.5 && c.left < a.right - 0.5 && a.top < c.bottom - 0.5 && c.top < a.bottom - 0.5) bad.push(`${visible[i].getAttribute("data-frame")} over ${visible[j].getAttribute("data-frame")}`);
                }
                return { shown: visible.map((f) => f.getAttribute("data-frame")), bad };
            })(),
        };
    });
    if (bar.overlap || bar.rows !== 1 || bar.overflow > 1 || bar.left < 0 || bar.right > bar.width + 0.5 || bar.scrollX || bar.frames.bad.length) {
        throw new Error(`the top bar must be one row inside the screen with nothing over anything: ${JSON.stringify(bar)}`);
    }
    // The order presets remain grouped on both sides of leverage.
    if (bar.fit !== null && !["sizes", "takes"].every((f) => bar.frames.shown.includes(f))) {
        throw new Error(`every group of the bar sits in its frame: ${JSON.stringify(bar.frames)}`);
    }
    // Priority: no inline control while a preset is folded away; whatever is folded keeps its chip.
    if (bar.fit !== null && bar.extras > 0 && bar.fit !== "6,6") throw new Error(`inline controls before all twelve presets: ${JSON.stringify(bar)}`);
    if (bar.fit !== null && bar.stopChip !== (bar.extras < 2)) throw new Error(`the stop chip must stand in exactly while the stop or the fine take is folded: ${JSON.stringify(bar)}`);
    if (bar.fit !== null && bar.scaleChip) throw new Error(`the scale shortcut belongs in More: ${JSON.stringify(bar)}`);
    return bar;
}

/** A fast flick must leave the live edge and reveal LIVE on the time axis. Real touches
 * (no tab swipe or pull-to-refresh) are driven in tradeInteractions. */
async function assertChartPans(page) {
    await page.evaluate(() => {
        const canvas = document.querySelector("#coin-view canvas");
        const box = canvas.getBoundingClientRect();
        const now = Date.now;
        const start = now();
        // The live edge measures flick speed. Browser round trips must not turn it into a slow drag.
        try {
            for (const [type, dx, ms] of [["down", 0, 0], ["move", 20, 8], ["move", 60, 24], ["move", 120, 40], ["up", 120, 48]]) {
                Date.now = () => start + ms;
                canvas.dispatchEvent(new PointerEvent("pointer" + type, {
                    pointerId: 11, pointerType: "touch", bubbles: true, cancelable: true,
                    clientX: box.left + box.width / 2 + dx, clientY: box.top + box.height * 0.45 + (dx ? 8 : 0),
                }));
            }
        } finally {
            Date.now = now;
        }
    });
    await page.waitForSelector(".plot-live");
    const state = await page.evaluate(() => ({
        follow: document.querySelector("#coin-view .chart-wrap").getAttribute("data-follow"),
        live: (() => {
            const c = document.querySelector("#coin-view canvas").getBoundingClientRect();
            const r = document.querySelector(".plot-live").getBoundingClientRect();
            const wrap = document.querySelector("#coin-view .chart-wrap");
            const axis = c.left + Number(wrap.dataset.plotW);
            const end = wrap.dataset.bookX ? c.left + Number(wrap.dataset.bookX) : c.right;
            return r.width > 0 && r.height > 0 && r.top >= c.bottom - 18 && r.bottom <= c.bottom + 0.5
                && r.left >= axis - 1 && r.right <= end + 1 && Math.abs(r.left + r.right - axis - end) < 2;
        })(),
    }));
    if (state.follow !== "0" || !state.live) throw new Error(`a drag must pan the chart and bring up LIVE: ${JSON.stringify(state)}`);
    await assertChartTargets(page, ".plot-live");
}
// `ready`: wait until the market read armed the trade buttons (an older host never does).
const openChartTab = async (p, ready = true) => {
    await openCoinFromOrder(p);
    await coinDrawn(p);
    await p.waitForSelector(ready ? '#coin-view [data-trade="long"]:not([disabled])' : "#coin-view .chart-wrap[data-ticks]");
    if (!ready) await p.waitForTimeout(600);
};
/**
 * A scripted host behind the Chart tab's live push channel (`GET /api/live`), installed on `page`
 * before the chart opens. Each socket answers the page's first message with `ready` and then
 * pushes one print every 100 ms from the page's cursor on, like a busy market. `host.mode`
 * "refuse" closes every new socket with 1013 (busy) instead; `host.drop()` closes the open ones
 * as a tunnel reconnect would. Closing the page also stops all synthetic ticks.
 */
async function liveHost(page) {
    const host = { sockets: [], hellos: [], mode: "live" };
    let price = COIN_PRICE;
    /** A context can tear down a page without delivering the socket's close callback. */
    const stop = socket => {
        socket.open = false;
        clearInterval(socket.timer);
    };
    page.on("close", () => host.sockets.forEach(stop));
    host.drop = () => host.sockets.filter(s => s.open).forEach(s => {
        stop(s);
        s.ws.close({ code: 1001, reason: "away" });
    });
    host.open = () => host.sockets.filter((s) => s.open).length;
    await page.routeWebSocket(/\/api\/live$/, (ws) => {
        const socket = { ws, open: true, timer: null, sent: [] };
        host.sockets.push(socket);
        ws.onClose(() => stop(socket));
        ws.onMessage((message) => {
            if (!socket.open) return;
            let hello = {};
            try { hello = JSON.parse(String(message)); } catch { hello = {}; }
            host.hellos.push(hello);
            (host.helloAt = host.helloAt || []).push(Date.now());
            if (host.mode === "refuse") {
                socket.open = false;
                ws.close({ code: 1013, reason: "busy" });
                return;
            }
            ws.send(JSON.stringify({ t: "ready", now_ms: Date.now() }));
            if (socket.timer) return;
            socket.timer = setInterval(() => {
                if (!socket.open) return;
                const now = Date.now();
                price = +(price + (Math.sin(now / 700) * 0.000004)).toFixed(6);
                socket.sent.push(now);
                ws.send(JSON.stringify({ t: "ticks", state: "live", now_ms: now, last_tick_ms: now, truncated: false, ticks: [[now, price, 900, now % 2]] }));
            }, 100);
        });
    });
    return host;
}
const streamState = (p) => p.getAttribute("#coin-view", "data-stream");
// The tick chart's minute history: a fresh pair (two minutes of tape) and its history route.
const historyApi = (opts) => ({ ...coinApi(coinFeed({ seedMs: 120000 })), "/api/coin/history": coinHistory(opts) });
// The old-host screen's counting 404 handler, read back by its check.
let oldHostHistory = null;
const historyDrawn = (p) => p.waitForFunction(() => +(document.querySelector("#coin-view .chart-wrap") || {}).getAttribute?.("data-history") > 0, null, { timeout: 6000 });
/** Wheel the chart out until its span stops growing (the history's two hours at most). */
const zoomOutFully = async (p) => {
    const box = await p.locator("#coin-view .chart-wrap").boundingBox();
    await p.mouse.move(box.x + box.width * 0.4, box.y + box.height * 0.4);
    for (let i = 0; i < 30; i++) await p.mouse.wheel(0, 120);
    await settle(p);
};
/**
 * The candles stop at the tape: none reaches past the first print, and the last one drawn is
 * the minute holding that print, so neither an overlap nor a gap shows at the boundary.
 */
async function assertHistoryCut(page) {
    const s = await page.evaluate(() => {
        const cv = document.querySelector("#coin-view canvas");
        const d = cv.drawnBoxes || {};
        return { boxes: d.history || [], cut: d.historyCut };
    });
    if (!s.boxes.length) throw new Error("no history candle drawn");
    if (s.cut == null) throw new Error("a tape is held, so the history must have a cut");
    const past = s.boxes.filter((b) => b.x1 > s.cut + 0.5);
    if (past.length) throw new Error(`${past.length} history candles reach past the first print at x ${s.cut}`);
    const last = s.boxes[s.boxes.length - 1];
    // The first held print's time, as the chart drew its cut.
    const first = +(await page.getAttribute("#coin-view .chart-wrap", "data-first-tick"));
    if (!(last.t <= first && first < last.t + 60000)) throw new Error(`the last candle (${last.t}) must hold the first print (${first})`);
}
const TRADE_SCREENS = [
    { name: "chart-tab", viewports: [...TRADE_VIEWPORTS, { width: 568, height: 320 }, { width: 844, height: 390 }, { width: 1280, height: 800 }],
        api: () => coinApi(coinFeed({ book: true, marks: true, session: 3.27 })), run: async (p) => {
        await openChartTab(p);
        await choosePreset(p, "sizes", 1);
        await choosePreset(p, "takes", 2);
        await settle(p);
        const fit = await p.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1);
        if (!fit) throw new Error("the Chart tab must not scroll sideways");
        // Nothing stored: the terminal's static grid at normal brightness, its nine inner rows.
        const grid = await p.getAttribute("#coin-view .chart-wrap", "data-grid");
        if (grid !== "static:1:9") throw new Error(`the chart opens on the terminal's static grid: ${grid}`);
        await assertChartFits(p);
        await assertNoOverlays(p);
        await assertTopBar(p);
        await p.waitForSelector(".chart-status .trade-session.pos");
        await assertChartCaptions(p);
        // In landscape the position and its two controls move to the left rail.
        const actions = await p.evaluate(() => {
            const buttons = root => [...document.querySelectorAll(root + " .trade-btn:not([hidden])")].map(b => b.dataset.trade);
            const side = buttons(".chart-screen.rows-aside .chart-side .trade-details");
            if (document.querySelector(".chart-screen.rows-aside") && side.join() !== "join,split")
                throw new Error("Join and Split must follow the position into the side rail");
            return side.concat(buttons("#coin-view"));
        });
        if (actions.join() !== "join,split,panic,cancel,take,short,long") throw new Error(`wrong futures row: ${actions}`);
        if (await p.isVisible(".plot-live")) throw new Error("LIVE must stay hidden on the live edge");
    } },
    // The time-axis pill must not steal a price or a label after panning into history.
    { name: "chart-live-panned", api: () => coinApi(coinFeed({ book: true, session: 3.27 })), run: async (p) => {
        await openChartTab(p);
        await p.click('[data-trade="sizes"] .preset-chip:first-child');
        await assertChartPans(p);
        await assertNoOverlays(p);
        await assertTradeRow(p);
    } },
    { name: "chart-spot", api: () => ({ ...coinApi(coinFeed({ book: true })), "/api/chart/market": (raw) => ({ body: { ...fixture("chart_market_spot"), core: String(JSON.parse(raw).core), market: JSON.parse(raw).market } }) }), run: async (p) => {
        await p.waitForTimeout(10);
        await openCoinFromOrder(p);
        await coinDrawn(p);
        await p.waitForSelector('#coin-view [data-trade="buy"]:not([disabled])');
        await choosePreset(p, "sizes", 2);
        await settle(p);
        await assertChartFits(p);
        await assertNoOverlays(p);
        await assertTopBar(p);
        await p.click(".chart-more");
        await p.click('[data-mode="cursor"]');
        if (await p.innerText(".mode-chip") !== "1×") throw new Error("cursor mouse tap count missing");
        await p.click(".chart-more");
        await p.click('[data-mode="sensor"]');
        const sides = await p.evaluate(() => ["short", "split", "take", "join", "long", "buy"].map((k) => !document.querySelector(`[data-trade="${k}"]`).hidden));
        if (sides.join(",") !== "false,false,true,false,false,true") throw new Error(`spot without a position shows Buy and Take alone: ${sides}`);
        await assertChartPans(p);
    } },
    // More stays in place across reads, and Back returns to the exact Deals segment.
    { name: "header-icons", run: async (p) => {
        const theme = await p.evaluate(() => window.Telegram.WebApp.colorScheme);
        const w = p.viewportSize().width;
        const crop = async (name) => {
            const box = await p.locator(".app-header").boundingBox();
            await p.screenshot({ path: path.join(SHOTS_OUT, `header-${name}-${w}-${theme}.png`), clip: { x: box.x, y: box.y, width: box.width, height: box.height } });
        };
        const more = await p.evaluate(() => {
            const b = document.querySelector("#app-more");
            const r = b.getBoundingClientRect();
            if (r.right > innerWidth || !b.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)))
                throw new Error("More must be reachable");
            const age = document.getElementById("app-updated");
            age.hidden = true;
            const shift = b.getBoundingClientRect().right - r.right;
            age.hidden = false;
            return { label: b.textContent, shift, w: r.width, h: r.height };
        });
        if (!more.label || Math.abs(more.shift) > 0.5 || more.w < tapOf(p) || more.h < tapOf(p)) {
            throw new Error(`More must keep its label, position and hit area: ${JSON.stringify(more)}`);
        }
        await crop("plain");
        await nav(p, "deals");
        await p.click('[data-seg="orders"]');
        await nav(p, "settings");
        await p.waitForSelector(".settings-category");
        await crop("settings-on");
        if (await p.locator("#app-nav .active").count() || !await p.evaluate(() => window.Telegram.WebApp.BackButton.isVisible))
            throw new Error("Settings must offer Back and select no tab");
        await p.evaluate(() => window.previewBack());
        await checkDealsSelection(p, "orders");
    } },
    // The Chart tab on a host with the live channel: the tape streams over the socket.
    { name: "live-chart", api: () => coinApi(coinFeed({ book: true, marks: true, session: 3.27, stream: true })), before: async (p) => { p.liveHost = await liveHost(p); }, run: async (p) => {
        const host = p.liveHost;
        await openChartTab(p);
        await p.waitForFunction(() => document.querySelector("#coin-view").getAttribute("data-stream") === "live", null, { timeout: 5000 });
        await choosePreset(p, "sizes", 1);
        await p.waitForTimeout(1500);
        if (!host.hellos.length) throw new Error("the live chart must open the socket");
        await assertChartFits(p);
        await assertNoOverlays(p);
    } },
    // The tab's own core holds nothing on the coin when the chart opens, the socket is up, and
    // then an order is placed on it (a plain limit buy, no strategy): its line is drawn within
    // one poll, with nothing picked by hand.
    (() => {
        let feed = null;
        return { name: "chart-new-order", api: () => coinApi(feed = ownOrderLater(coinFeed({ book: true, stream: true }))), before: async (p) => { p.liveHost = await liveHost(p); }, run: async (p) => {
            await openChartTab(p);
            await p.waitForFunction(() => document.querySelector("#coin-view").getAttribute("data-stream") === "live", null, { timeout: 5000 });
            await settle(p);
            // Nothing of the own core yet, and no other core picked for it: no lines at all.
            await pickedLines(p, 0);
            feed.placed = true;
            // One poll while the socket is up is STREAM_POLL_MS (2 s); the reply then redraws.
            await p.waitForFunction(() => (document.querySelector("#coin-view canvas").drawnBoxes || { labels: [] }).labels.length > 0, null, { timeout: 2600 }).catch(() => {});
            await pickedLines(p, 1);
            await assertChartFits(p);
            // Cancelled: the line goes with the order, within one poll too.
            feed.placed = false;
            await p.waitForFunction(() => (document.querySelector("#coin-view canvas").drawnBoxes || { labels: [1] }).labels.length === 0, null, { timeout: 2600 }).catch(() => {});
            await pickedLines(p, 0);
            // Placed again: the line is back, the tab's own core still the one drawn.
            feed.placed = true;
            await p.waitForFunction(() => (document.querySelector("#coin-view canvas").drawnBoxes || { labels: [] }).labels.length > 0, null, { timeout: 2600 }).catch(() => {});
            await pickedLines(p, 1);
            // Its card tapped off: the line stays off across the next reply (one poll is 2 s).
            await openCores(p);
            await p.click(`#coin-view .coin-core-row[data-core="${COIN.core}"]`);
            await p.waitForTimeout(2600);
            await pickedLines(p, 0);
            // Cancelled and placed once more: the new order draws its line over that tap-off.
            feed.placed = false;
            await p.waitForTimeout(2600);
            feed.placed = true;
            await p.waitForFunction(() => (document.querySelector("#coin-view canvas").drawnBoxes || { labels: [] }).labels.length > 0, null, { timeout: 2600 }).catch(() => {});
            await pickedLines(p, 1);
            await closeCores(p);
        } };
    })(),
    { name: "chart-tab-armed", api: () => coinApi(coinFeed()), run: async (p) => {
        await openChartTab(p);
        await choosePreset(p, "sizes", 2);
        await pointerAt(p, '[data-trade="long"]', "pointerdown", 1);
        await settle(p);
        await assertChartFits(p);
    } },
    // Long held, the second finger on the book: the price line and its label before release.
    { name: "book-chart", api: () => coinApi(coinFeed({ book: true, marks: true, session: 3.27 })), run: async (p) => {
        await openChartTab(p);
        await p.waitForFunction(() => !!(document.querySelector("#coin-view .chart-wrap") || {}).getAttribute?.("data-book-x"));
        await choosePreset(p, "sizes", 1);
        await settle(p);
        const b = await p.locator("#coin-view .chart-wrap").boundingBox();
        const bx = b.x + +(await p.getAttribute("#coin-view .chart-wrap", "data-book-x")) + 12;
        await pointerAt(p, '[data-trade="long"]', "pointerdown", 1);
        await pointerAt(p, "#coin-view canvas", "pointerdown", 2, bx, b.y + b.height * 0.42);
        if (!(await p.getAttribute("#coin-view .chart-wrap", "data-preview"))) throw new Error("the price line must show while the finger is on the book");
        await assertChartFits(p);
        await assertNoOverlays(p);
        await assertTopBar(p);
    } },
    // Cursor mode, the cursor on the book: thin lines, the book's size and the distance.
    { name: "book-cursor", api: () => coinApi(coinFeed({ book: true })), run: async (p) => {
        await p.evaluate(() => localStorage.setItem("mt_chart_view", JSON.stringify({ scale: 0, cursor: true, spotSingle: true })));
        // The chart reads its preferences when the page loads.
        await p.reload();
        await p.waitForSelector("#app-nav:not([hidden])");
        await openChartTab(p);
        await p.waitForFunction(() => !!(document.querySelector("#coin-view .chart-wrap") || {}).getAttribute?.("data-book-x"));
        // The tab slides in after a reload: measure and shoot only once it stands still.
        await settle(p);
        const b = await p.locator("#coin-view .chart-wrap").boundingBox();
        await pointerAt(p, "#coin-view canvas", "pointerdown", 3, b.x + b.width * 0.4, b.y + b.height * 0.35);
        await pointerAt(p, "#coin-view canvas", "pointermove", 3, b.x + b.width * 0.5, b.y + b.height * 0.36);
        await pointerAt(p, "#coin-view canvas", "pointermove", 3, b.x + b.width * 0.55, b.y + b.height * 0.36);
        await pointerAt(p, "#coin-view canvas", "pointerup", 3, b.x + b.width * 0.55, b.y + b.height * 0.36);
        if (!(await p.getAttribute("#coin-view .chart-wrap", "data-cursor"))) throw new Error("cursor mode must draw the cursor");
        await p.evaluate(() => {
            const { times, cursorTime } = document.querySelector("#coin-view canvas").drawnBoxes;
            if (!cursorTime || times.some((t) => t.x < cursorTime.x + cursorTime.w && t.x + t.w > cursorTime.x))
                throw new Error("cursor timestamp collides with an axis label");
        });
        await assertChartFits(p);
        await assertNoOverlays(p);
        await assertTopBar(p);
    } },
    // Settings → Chart, and the chart with a static bright grid on the light grey.
    { name: "settings-chart", api: () => coinApi(coinFeed()), run: async (p) => {
        await nav(p, "settings");
        await p.click('[data-settings-category="chart"]');
        await p.waitForSelector("[data-settings-chart]");
    } },
    { name: "chart-grid-light", api: () => coinApi(coinFeed({ book: true, marks: true })), run: async (p) => {
        await p.evaluate(() => localStorage.setItem("mt_chart_layers", JSON.stringify({ gridStatic: true, gridLevel: 2, background: "light_gray" })));
        // The chart reads its preferences when the page loads.
        await p.reload();
        await p.waitForSelector("#app-nav:not([hidden])");
        await openChartTab(p);
        await settle(p);
        const grid = await p.getAttribute("#coin-view .chart-wrap", "data-grid");
        if (!grid || !grid.startsWith("static:2:")) throw new Error(`a stored static bright grid must be drawn: ${grid}`);
        await assertChartFits(p);
        await assertNoOverlays(p);
        await assertTopBar(p);
    } },
    // The one-time grid migration: layers stored without the version marker carry the old
    // default's gridStatic:false and open on the fixed grid, stamped; a marked false stays dynamic.
    { name: "chart-grid-dynamic", api: () => coinApi(coinFeed({ book: true })), run: async (p) => {
        const load = async (stored) => {
            await p.evaluate((v) => localStorage.setItem("mt_chart_layers", JSON.stringify(v)), stored);
            await p.reload();
            await p.waitForSelector("#app-nav:not([hidden])");
            await openChartTab(p);
            await settle(p);
            return {
                grid: await p.getAttribute("#coin-view .chart-wrap", "data-grid"),
                stored: await p.evaluate(() => JSON.parse(localStorage.getItem("mt_chart_layers") || "{}")),
            };
        };
        const legacy = await load({ gridStatic: false, gridLevel: 2, mark: false });
        if (!legacy.grid || !legacy.grid.startsWith("static:2:")) throw new Error(`unmarked layers open on the fixed grid: ${JSON.stringify(legacy)}`);
        if (legacy.stored.v !== 2 || legacy.stored.gridStatic !== true || legacy.stored.mark !== false) throw new Error(`the migration stamps the marker and keeps the rest: ${JSON.stringify(legacy.stored)}`);
        const seeded = { v: 2, gridStatic: false, gridLevel: 1 };
        const marked = await load(seeded);
        if (!marked.grid || !marked.grid.startsWith("dynamic:1:")) throw new Error(`a marked dynamic grid stays dynamic: ${JSON.stringify(marked)}`);
        if (JSON.stringify(marked.stored) !== JSON.stringify(seeded)) throw new Error(`a marked choice is never rewritten: ${JSON.stringify(marked.stored)}`);
    } },
    // The same migration through Telegram's CloudStorage: an unmarked cloud copy opens on the fixed
    // grid and is stamped in both stores; a marked local choice beats an unmarked cloud copy.
    { name: "chart-grid-cloud", api: () => coinApi(coinFeed({ book: true })), before: (p) => p.addInitScript(() => {
        const seed = JSON.parse(sessionStorage.getItem("previewCloudSeed") || "{}");
        window.previewCloud = seed;
        const web = window.Telegram.WebApp;
        web.isVersionAtLeast = () => true;
        web.CloudStorage = {
            getItem: (key, done) => setTimeout(() => done(null, window.previewCloud[key] || ""), 0),
            setItem: (key, value, done) => { window.previewCloud[key] = value; if (done) setTimeout(() => done(null, true), 0); },
            getItems: (keys, done) => setTimeout(() => done(null, Object.fromEntries(keys.map((k) => [k, window.previewCloud[k] || ""]))), 50),
        };
    }), run: async (p) => {
        const load = async (cloud, local) => {
            await p.evaluate(({ cloud, local }) => {
                sessionStorage.setItem("previewCloudSeed", JSON.stringify({ mt_chart_layers: JSON.stringify(cloud) }));
                if (local) localStorage.setItem("mt_chart_layers", JSON.stringify(local));
                else localStorage.removeItem("mt_chart_layers");
            }, { cloud, local });
            await p.reload();
            await p.waitForSelector("#app-nav:not([hidden])");
            await openChartTab(p);
            await p.waitForFunction(() => window.previewCloud && window.previewCloud.mt_chart_layers && JSON.parse(window.previewCloud.mt_chart_layers).v === 2, null, { timeout: 5000 });
            await settle(p);
            return {
                grid: await p.getAttribute("#coin-view .chart-wrap", "data-grid"),
                local: await p.evaluate(() => JSON.parse(localStorage.getItem("mt_chart_layers") || "{}")),
                cloud: await p.evaluate(() => JSON.parse(window.previewCloud.mt_chart_layers || "{}")),
            };
        };
        const legacy = await load({ gridStatic: false, gridLevel: 2 }, null);
        if (!legacy.grid.startsWith("static:2:") || legacy.local.v !== 2 || !legacy.local.gridStatic || legacy.cloud.v !== 2 || !legacy.cloud.gridStatic) {
            throw new Error(`an unmarked cloud copy opens on the fixed grid, stamped in both stores: ${JSON.stringify(legacy)}`);
        }
        const kept = await load({ gridStatic: false, gridLevel: 2 }, { v: 2, gridStatic: false, gridLevel: 3 });
        if (!kept.grid.startsWith("dynamic:3:") || kept.local.gridStatic !== false || kept.cloud.gridStatic !== false || kept.cloud.gridLevel !== 3) {
            throw new Error(`a marked local choice beats an unmarked cloud copy: ${JSON.stringify(kept)}`);
        }
    }, viewports: [{ width: 390, height: 844 }] },
    // The terminal's static grid stands still while the live chart runs: the same row and column
    // pixels 3 s apart, while the time captions moved with the tape. A frame at each end.
    { name: "chart-grid-still", api: () => coinApi(coinFeed({ book: true })), run: async (p) => {
        await openChartTab(p);
        await settle(p);
        const read = () => p.evaluate(() => {
            const wrap = document.querySelector("#coin-view .chart-wrap");
            const { times, gridXs, gridYs } = document.querySelector("#coin-view canvas").drawnBoxes;
            const grid = values => values.map(x => x.toFixed(2)).join(",");
            return {
                grid: wrap.getAttribute("data-grid"), ys: grid(gridYs), xs: grid(gridXs),
                follow: wrap.getAttribute("data-follow"), times: times.map((b) => +b.x.toFixed(2)).join(","),
                scheme: document.documentElement.getAttribute("data-scheme") || "auto",
            };
        });
        const vp = p.viewportSize();
        const first = await read();
        await p.screenshot({ path: path.join(SHOTS_OUT, `chart-grid-still-t0-${vp.width}x${vp.height}-${first.scheme}.png`) });
        await p.waitForTimeout(3000);
        const later = await read();
        await p.screenshot({ path: path.join(SHOTS_OUT, `chart-grid-still-t3-${vp.width}x${vp.height}-${later.scheme}.png`) });
        if (first.grid !== "static:1:9" || first.ys.split(",").length !== 9 || first.xs.split(",").length !== 59) throw new Error(`the terminal's static grid, 9 rows and 59 columns: ${JSON.stringify(first)}`);
        if (first.follow !== "1" || first.times === later.times) throw new Error(`the live chart must have run for 3 s: ${JSON.stringify({ first, later })}`);
        if (first.ys !== later.ys || first.xs !== later.xs) throw new Error(`the static grid's lines must not move: ${JSON.stringify({ first, later })}`);
    } },
    { name: "chart-tab-empty", run: async (p, t) => {
        await nav(p, "chart");
        const text = await p.locator('section[data-tab="chart"]').innerText();
        if (!text.includes(t.mini_chart_tab_empty)) throw new Error("an empty Chart tab must say how to open a market");
        if (await p.isVisible(".app-header-row") || await p.locator("[data-market-pick]").count() !== 1)
            throw new Error("an empty chart needs exactly one market action and no header");
        await p.click(".chart-more");
        if (await p.locator("[data-shortcut]").count() !== 1 || !await p.isVisible('[data-shortcut="settings"]') ||
            !await p.isVisible("#app-fullscreen") || await p.isVisible(".chart-updated"))
            throw new Error("empty More offers only Settings and fullscreen");
        await p.keyboard.press("Escape");
    } },
    { name: "chart-picker", api: () => coinApi(coinFeed()), run: async (p) => {
        await nav(p, "chart");
        await p.click("[data-market-pick]");
        await p.waitForSelector("[data-picker-search]");
        await p.fill("[data-picker-search]", "XB");
        await p.waitForSelector("[data-picker-market]");
        await settle(p);
        const scroll = await p.evaluate(() => document.scrollingElement.scrollHeight <= innerHeight + 1);
        if (!scroll) throw new Error("the Chart tab must not scroll behind the picker");
    } },
    { name: "chart-stop", api: () => coinApi(coinFeed()), run: async (p) => {
        await openChartTab(p);
        await p.click('[data-trade="stop"]');
        await p.click("[data-stop-on]");
        await p.click("[data-stop-off]");
        const fine = p.locator("[data-take-fine]");
        const before = +await fine.inputValue();
        await p.click(".stop-line .preset-chip:last-child");
        if (Math.abs(+await fine.inputValue() - before - 0.01) > 1e-8 ||
            await p.getAttribute("[data-stop-off]", "aria-pressed") !== "true" ||
            await p.getAttribute('[data-trade="stop"]', "data-take-fine-on") !== "1")
            throw new Error("a precise take must remain active with stop off");
        await settle(p);
    } },
    { name: "chart-checking", api: () => ({ ...coinApi(coinFeed()), "/api/chart/order": () => ({ status: 504, body: {} }) }), run: async (p) => {
        await openChartTab(p);
        await choosePreset(p, "sizes", 1);
        await pointerAt(p, '[data-trade="long"]', "pointerdown", 1);
        const box = await p.locator("#coin-view .chart-wrap").boundingBox();
        await pointerAt(p, "#coin-view canvas", "pointerdown", 2, box.x + box.width / 2, box.y + box.height * 0.3);
        await pointerAt(p, "#coin-view canvas", "pointerup", 2, box.x + box.width / 2, box.y + box.height * 0.3);
        await pointerAt(p, '[data-trade="long"]', "pointerup", 1);
        await p.waitForSelector("[data-trade-checking]");
        await settle(p);
        await assertNoOverlays(p);
        await assertChartFits(p);
    } },
    { name: "chart-viewer", api: () => ({ ...coinApi(coinFeed()), "/api/chart/market": () => ({ status: 403, body: {} }) }), run: async (p) => {
        await openChartTab(p, false);
        await settle(p);
        await assertChartFits(p);
    } },
    // A pair the host only just began to record: two minutes of tape, the minute history to its
    // left at the tape's own window, "A" fitted to what is in view only.
    { name: "chart-history", api: () => historyApi(), run: async (p) => {
        await openChartTab(p);
        await historyDrawn(p);
        await settle(p);
        await assertHistoryCut(p);
        await assertChartFits(p);
        await assertNoOverlays(p);
        const hi = +(await p.getAttribute("#coin-view .chart-wrap", "data-hi"));
        if (!(hi < HISTORY_FAR_PRICE * 0.97)) throw new Error(`"A" must fit what is in view, not the far history: hi ${hi}`);
    } },
    // Zoomed out over the history: two hours of candles, then the tape; the far minutes now in
    // view join the fit.
    { name: "chart-history-wide", api: () => historyApi(), run: async (p) => {
        await openChartTab(p);
        await historyDrawn(p);
        await zoomOutFully(p);
        const s = await p.evaluate(() => {
            const w = document.querySelector("#coin-view .chart-wrap");
            return { span: +w.getAttribute("data-span"), bars: +w.getAttribute("data-history"), hi: +w.getAttribute("data-hi") };
        });
        if (s.span < 3600000) throw new Error(`with history held the tape must zoom out past an hour, span ${s.span}`);
        if (s.bars < 60) throw new Error(`an hour and more of minute candles must show, ${s.bars}`);
        if (!(s.hi >= HISTORY_FAR_PRICE)) throw new Error(`history in view must join the fit: hi ${s.hi} < ${HISTORY_FAR_PRICE}`);
        await assertHistoryCut(p);
    } },
    // The view as the terminal's chart moves it: a wheel or a pinch on the live edge scales time
    // and leaves now, the newest print and its price where they stand; a slow drag stays live and
    // a flick leaves; dragging back toward now pulls the chart onto the live edge again.
    // A phone and a desktop window, where the wheel is the zoom.
    { name: "chart-zoom", viewports: [{ width: 390, height: 844 }, { width: 1150, height: 720 }], api: () => coinApi(coinFeed({ book: true, marks: true })), run: async (p) => {
        await openChartTab(p);
        await settle(p);
        // The own core's stop, 1.5 % under the price, is past the order-line cap of a 10-minute
        // tape: the live "A" stays within the cap and the stop shows as its edge mark.
        const own = coinCoreLevelPrices(COIN.core);
        await liveScaleProblems(p, await refOf(p), own, [Math.min(...own)]);
        await assertChartZoomKeepsLive(p);
        await assertChartDragLive(p);
    } },
].map((screen) => screen.name === "header-icons" ? screen : { ...screen, viewports: screen.viewports || TRADE_VIEWPORTS });

/**
 * Wheel and pinch on a live chart, each measured inside one task so no poll or glide moves the
 * edge in between: the live edge stays put to a pixel, the newest print keeps its place within
 * 2 px on one notch and its distance from the edge scales with the zoom, its price row within
 * 2 px; the chart stays live.
 */
async function assertChartZoomKeepsLive(page) {
    const r = await page.evaluate(() => {
        const wrap = document.querySelector("#coin-view .chart-wrap");
        const cv = wrap.querySelector("canvas");
        const box = cv.getBoundingClientRect();
        const plotW = +wrap.getAttribute("data-plot-w");
        const at = () => {
            const d = cv.drawnBoxes || {};
            return { n: d.newest, e: d.edge, follow: wrap.getAttribute("data-follow"), span: +wrap.getAttribute("data-span") };
        };
        const wheel = (notches, fx) => cv.dispatchEvent(new WheelEvent("wheel", {
            deltaY: -notches * 3, deltaMode: 1, clientX: box.left + plotW * fx, clientY: box.top + box.height * 0.4, bubbles: true, cancelable: true,
        }));
        const touch = (type, id, x) => cv.dispatchEvent(new PointerEvent(type, {
            pointerId: id, pointerType: "touch", clientX: box.left + x, clientY: box.top + box.height * 0.4, bubbles: true, cancelable: true, isPrimary: id === 31,
        }));
        const out = { steps: [] };
        out.steps.push({ name: "start", ...at() });
        wheel(1, 0.4);
        out.steps.push({ name: "wheel in", ...at() });
        wheel(-1, 0.4);
        out.steps.push({ name: "wheel out", ...at() });
        wheel(3, 0.2);
        out.steps.push({ name: "wheel in x8", ...at() });
        wheel(-3, 0.7);
        out.steps.push({ name: "wheel out x8", ...at() });
        touch("pointerdown", 31, plotW * 0.35);
        touch("pointerdown", 32, plotW * 0.35 + 60);
        out.steps.push({ name: "pinch start", ...at() });
        touch("pointermove", 32, plotW * 0.35 + 120);
        out.steps.push({ name: "pinch in", ...at() });
        touch("pointermove", 32, plotW * 0.35 + 60);
        out.steps.push({ name: "pinch back", ...at() });
        touch("pointerup", 32, plotW * 0.35 + 60);
        touch("pointerup", 31, plotW * 0.35);
        return out;
    });
    const s = r.steps;
    const fail = (why) => { throw new Error(`${why}: ${JSON.stringify(s)}`); };
    if (!s[0].n || s[0].e == null) fail("the live chart must draw its newest print and live edge");
    for (const step of s) {
        if (step.follow !== "1") fail(`${step.name} must keep the chart live`);
        if (Math.abs(step.e - s[0].e) > 1) fail(`${step.name} moved the live edge`);
        if (Math.abs(step.n.y - s[0].n.y) > 2) fail(`${step.name} moved the newest price's row`);
    }
    const ratio = (a, b) => a.span / b.span;
    const pairs = [[1, 0], [2, 1], [3, 2], [4, 3], [6, 5], [7, 6]];
    for (const [i, j] of pairs) {
        const want = (s[j].e - s[j].n.x) * ratio(s[j], s[i]);
        // Both ends snap to whole pixels of time, half a pixel each.
        if (Math.abs((s[i].e - s[i].n.x) - want) > 1.5) fail(`${s[i].name}: the newest print must keep its time's place against now`);
    }
    for (const i of [1, 2, 6, 7]) if (Math.abs(s[i].n.x - s[i - 1].n.x) > 2) fail(`${s[i].name} moved the newest print`);
    if (!(s[1].span < s[0].span && s[6].span < s[5].span)) fail("a wheel notch up and a spread pinch must zoom in");
}

/**
 * One finger on a live chart: a slow sideways drag leaves time on the live edge, a flick takes it
 * into the past, and dragging back toward now pulls it onto the live edge.
 */
async function assertChartDragLive(page) {
    const r = await page.evaluate(async () => {
        const wrap = document.querySelector("#coin-view .chart-wrap");
        const cv = wrap.querySelector("canvas");
        const box = cv.getBoundingClientRect();
        const plotW = +wrap.getAttribute("data-plot-w");
        const y = box.top + box.height * 0.45;
        const touch = (type, x) => cv.dispatchEvent(new PointerEvent(type, {
            pointerId: 41, pointerType: "touch", clientX: box.left + x, clientY: y, bubbles: true, cancelable: true, isPrimary: true,
        }));
        const wait = (ms) => new Promise((done) => setTimeout(done, ms));
        const follow = () => wrap.getAttribute("data-follow");
        const out = {};
        const x0 = plotW * 0.3;
        touch("pointerdown", x0);
        for (let i = 1; i <= 8; i++) { touch("pointermove", x0 + i * 10); await wait(30); }
        touch("pointerup", x0 + 80);
        out.slow = follow();
        await wait(400);
        touch("pointerdown", x0);
        for (const dx of [10, 70, 140]) touch("pointermove", x0 + dx);
        touch("pointerup", x0 + 140);
        out.flick = follow();
        await wait(400);
        touch("pointerdown", x0 + 140);
        for (let i = 1; i <= 14; i++) { touch("pointermove", x0 + 140 - i * 10); await wait(20); }
        touch("pointerup", x0);
        out.back = follow();
        return out;
    });
    if (r.slow !== "1") throw new Error(`a slow drag must leave time on the live edge: ${JSON.stringify(r)}`);
    if (r.flick !== "0") throw new Error(`a flick must take the chart off the live edge: ${JSON.stringify(r)}`);
    if (r.back !== "1") throw new Error(`dragging back to now must pull the chart onto the live edge: ${JSON.stringify(r)}`);
}

// The top bar at the widths a phone, a small tablet, a tablet and a stretched desktop window give
// it: one row, the presets first, then the stop, the fine take and the scale steps as room allows.
const TRADEBAR_VIEWPORTS = [{ width: 360, height: 780 }, { width: 390, height: 844 }, { width: 600, height: 900 }, { width: 820, height: 1180 }, { width: 1280, height: 800 }, { width: 1920, height: 1080 }];
const TRADEBAR_SCREENS = [
    { name: "tradebar", api: () => coinApi(coinFeed({ book: true })), run: async (p) => {
        await openChartTab(p);
        await choosePreset(p, "sizes", 2);
        await settle(p);
        const bar = await assertTopBar(p);
        await assertTradeRow(p);
        await assertNoOverlays(p);
        const w = p.viewportSize().width;
        if (w >= 1920 && bar.extras !== 3) throw new Error(`a 1920 px bar must show the scale steps inline too: ${JSON.stringify(bar)}`);
        if (w >= 1280 && bar.extras < 2) throw new Error(`a 1280 px bar must show the stop and the fine take inline: ${JSON.stringify(bar)}`);
        if (w >= 820 && bar.fit !== "6,6") throw new Error(`a ${w} px bar must hold all twelve presets: ${JSON.stringify(bar)}`);
    } },
    // Opened narrow, then stretched and narrowed again: the bar refits each time (it kept the narrow fit).
    { name: "tradebar-resize", api: () => coinApi(coinFeed({ book: true })), run: async (p) => {
        await openChartTab(p);
        await settle(p);
        const narrow = await assertTopBar(p);
        await p.setViewportSize({ width: 1280, height: 800 });
        await p.waitForFunction(() => +document.querySelector(".trade-panel .bar-scroll").getAttribute("data-extras") >= 2, null, { timeout: 3000 });
        const wide = await assertTopBar(p);
        if (wide.fit !== "6,6") throw new Error(`stretched, the bar must refit to all presets: ${JSON.stringify({ narrow, wide })}`);
        await p.setViewportSize({ width: 360, height: 780 });
        await p.waitForFunction(() => +document.querySelector(".trade-panel .bar-scroll").getAttribute("data-extras") === 0, null, { timeout: 3000 });
        await assertTopBar(p);
        await p.setViewportSize({ width: 1280, height: 800 });
        await p.waitForFunction(() => +document.querySelector(".trade-panel .bar-scroll").getAttribute("data-extras") >= 2, null, { timeout: 3000 });
    }, viewports: [{ width: 390, height: 844 }] },
    // Opened at "A", then stretched off a step by the right mouse button (the pinch's own path,
    // `onScale`) to 14.08 %: the chip shows it short and the bar refits, nothing clipped.
    { name: "tradebar-scale", api: () => coinApi(coinFeed({ book: true })), run: async (p) => {
        await openChartTab(p);
        await settle(p);
        await assertTopBar(p);
        const start = await scaleLabel(p);
        if (start !== "A") throw new Error(`the scale opens fitted: ${start}`);
        await chartShortcut(p, "scale");
        await p.click('[data-scale="10"]');
        await settle(p);
        await p.evaluate(() => {
            const cv = document.querySelector("#coin-view canvas");
            const b = cv.getBoundingClientRect();
            const x = b.left + b.width * 0.4;
            const y = b.top + b.height * 0.3;
            const fire = (type, cy) => cv.dispatchEvent(new PointerEvent(type, {
                pointerId: 21, pointerType: "mouse", button: 2, buttons: 2, clientX: x, clientY: cy, bubbles: true, cancelable: true, isPrimary: true,
            }));
            // 10 % doubled every 160 px: 79 px is 14.08 %.
            fire("pointerdown", y);
            fire("pointermove", y + 79);
            fire("pointerup", y + 79);
        });
        await settle(p);
        await assertTopBar(p);
        await assertNoOverlays(p);
        const text = await scaleLabel(p);
        if (text !== "14%") throw new Error(`a stretched scale reads short on its chip: ${text}`);
    }, viewports: [{ width: 360, height: 780 }] },
    // The fine take inline: moving it lets go of the preset, and the stop's switch turns it on.
    { name: "tradebar-fine", api: () => coinApi(coinFeed({ book: true })), run: async (p) => {
        await openChartTab(p);
        await choosePreset(p, "takes", 2);
        await settle(p);
        await p.evaluate(() => {
            const s = document.querySelector('[data-trade="tp-inline"] input');
            s.value = "0.37";
            s.dispatchEvent(new Event("input", { bubbles: true }));
            s.dispatchEvent(new Event("change", { bubbles: true }));
        });
        await settle(p);
        const state = await p.evaluate(() => ({
            picked: document.querySelectorAll('[data-trade="takes"] .preset-chip.on').length,
            tp: document.querySelector('[data-trade="tp-inline"] .bar-inline-value').textContent,
            on: document.querySelector('[data-trade="tp-inline"]').classList.contains("on"),
        }));
        if (state.picked !== 0 || !state.tp.startsWith("0.37") || !state.on) throw new Error(`the fine take must replace the preset: ${JSON.stringify(state)}`);
        await p.click('[data-trade="sl-inline"] .bar-inline-switch');
        await settle(p);
        if (!(await p.evaluate(() => document.querySelector('[data-trade="sl-inline"]').classList.contains("on")))) throw new Error("the inline stop switch must turn the stop on");
        await assertTopBar(p);
    }, viewports: [{ width: 1280, height: 800 }] },
].map((screen) => ({ ...screen, viewports: screen.viewports || TRADEBAR_VIEWPORTS }));

// The Chart tab by its height under the trade bar: a phone, two phones held sideways (the second
// also a 1600x720 screen at DPR 2), a narrow and a wide Telegram Desktop window 720 px tall, a
// tablet, and Telegram's half-height sheet.
const ROWS_VIEWPORTS = [{ width: 390, height: 844 }, { width: 844, height: 390 }, { width: 800, height: 360 }, { width: 400, height: 720 }, { width: 1150, height: 720 }, { width: 820, height: 1180 }, { width: 390, height: 560 }];
const VOL_MIN_CANVAS_H = 340;

/** The viewport selects the left rail without changing chart geometry or losing the balance. */
async function assertChartRows(page) {
    const s = await page.evaluate(() => {
        const section = document.querySelector('section[data-tab="chart"]');
        const sec = section.getBoundingClientRect();
        const bar = section.querySelector(".trade-panel").getBoundingClientRect();
        const side = section.querySelector(".chart-side");
        const tabs = section.querySelector(".market-tabs");
        const hero = section.querySelector(".coin-hero");
        const modes = section.querySelector(".coin-modes");
        const cv = document.querySelector("#coin-view canvas").getBoundingClientRect();

        const detects = section.querySelector(".chart-detects");
        const dBox = detects && detects.offsetParent ? detects.getBoundingClientRect() : null;
        const sBox = side.hidden ? null : side.getBoundingClientRect();
        const core = section.querySelector(".chart-core");
        const coreBox = core && !core.hidden ? core.getBoundingClientRect() : null;
        const heroBox = hero.getBoundingClientRect();
        return {
            rows: section.getAttribute("data-rows"),
            room: Math.round(sec.height - bar.height),
            width: Math.round(sec.width),
            aside: !!sBox,
            inSide: [side.contains(tabs), side.contains(hero), side.contains(modes)],
            firstTop: Math.round((sBox ? bar : tabs.getBoundingClientRect()).top - sec.top),
            sideLeft: sBox && sBox.left,
            sideRight: sBox && sBox.right,
            secLeft: sec.left,
            detectsRight: dBox && dBox.right,
            gap: Math.round(cv.top - bar.bottom),
            core: coreBox ? core.textContent : "",
            coreClipped: coreBox ? core.querySelector(".chart-core-balance").getBoundingClientRect().right > (sBox ? sBox.right : modes.getBoundingClientRect().left) + 0.5 : true,
            vol: +document.querySelector("#coin-view .chart-wrap").getAttribute("data-vol"),
            canvasH: Math.round(cv.height),
        };
    });
    const bad = [];
    const scale = scaleFor(page);
    const aside = page.viewportSize().height <= 540 && s.width >= 500 && s.width > page.viewportSize().height;
    if (s.aside !== aside || s.rows !== (aside ? "aside" : "top")) bad.push(`${s.room} px under the bar, ${s.width} px wide, must put the rows ${aside ? "aside" : "on top"}`);
    if (aside && s.inSide.some((x) => !x)) bad.push(`the market row, the price and the timeframes all go to the panel: ${s.inSide}`);
    if (!aside && s.inSide.some((x) => x)) bad.push(`with room the rows stay on top: ${s.inSide}`);
    if (s.firstTop > 1) bad.push(`the first row is ${s.firstTop} px down`);
    if (aside && s.detectsRight != null) bad.push("landscape must hide detects");
    if (aside && Math.abs(s.sideLeft - s.secLeft) > 1) bad.push("the panel starts at the left edge");
    if (aside && s.gap > 4) bad.push(`aside, the chart starts right under the bar and the notes (${s.gap} px more)`);
    if (!s.core.includes("BinF1") || !s.core.includes("1 234.50$")) bad.push(`the price row names the core and its balance: "${s.core}"`);
    if (s.coreClipped) bad.push("the core's name and balance are cut off");
    if ((s.canvasH < VOL_MIN_CANVAS_H * scale) !== (s.vol === 0)) bad.push(`a ${s.canvasH} px canvas ${s.canvasH < VOL_MIN_CANVAS_H * scale ? "draws no" : "keeps its"} volume band (${s.vol})`);
    await assertTradeRow(page);
    if (bad.length) throw new Error(`the Chart tab's rows: ${bad.join("; ")} ${JSON.stringify(s)}`);
    return s;
}

/** Put a pick and cursor directly over an order. Read the actual text drawn on the price axis. */
async function checkActivePrice(p) {
    await p.evaluate(async () => {
        const { viewChart: chart } = await import("/v/preview/js/chart/coin-view.js");
        const { canvas, view } = chart;
        const { x, h } = canvas.drawnBoxes.tags[0];
        const price = chart.levels.find(l => l.kind === "take").price;
        const y = 6 + (view.hi - price) / (view.hi - view.lo) * (canvas.clientHeight - chart.volH - 24);
        const cursorMode = chart.opts.cursorMode;
        for (const cursor of [false, true]) {
            chart.opts.cursorMode = () => cursor;
            chart.cursor = cursor ? { x: 30, y } : null;
            chart.preview = cursor ? null : { x: 30, y, price, side: "long" };
            chart.draw();
            const axis = canvas.previewFrame.texts.filter(t => t.x >= x && t.x < x + chart.axisWidth);
            if (!axis.some(t => Math.abs(t.y - y) < 1) || axis.filter(t => Math.abs(t.y - y) < h - 1).length !== 1)
                throw new Error("active price collides with axis text " + JSON.stringify({ cursor, y, axis }));
        }
        chart.opts.cursorMode = cursorMode;
        chart.cursor = null;
        chart.draw();
    });
}

/** Exercise the real pointer handlers and change the visible market during a pending write. */
async function chartGuards(p) {
    const errors = [];
    let release;
    const metadata = new Promise(resolve => { release = resolve; });
    await p.route("**/api/chart/market", async route => {
        await metadata;
        await route.fulfill({ json: chartMarketReply(route.request().postData()) });
    });
    await nav(p, "chart");
    await coinDrawn(p);
    for (const action of ["short", "long", "leverage"]) {
        const button = p.locator('[data-trade="' + action + '"]');
        if (!await button.isVisible() || !await button.isDisabled()) errors.push("missing disabled " + action);
    }
    release();
    await p.waitForSelector('[data-trade="long"]:enabled');
    await choosePreset(p, "sizes", 1);
    await choosePreset(p, "takes", 5);
    await p.click('[data-trade="stop"]');
    for (const step of await p.locator("#sheet .stop-line .mode-options button").all()) {
        if (!await step.isDisabled() || await step.getAttribute("aria-disabled") !== "true") errors.push("active step beyond fine range");
        await step.evaluate(b => b.click());
        if (await p.evaluate(async () => (await import("/v/preview/js/trade/presets.js")).orderTake()) !== 5)
            errors.push("step reduced 5% take");
    }
    await p.keyboard.press("Escape");
    await checkActivePrice(p);
    await openCores(p);
    const orders = [];
    p.on("request", r => { if (r.url().endsWith("/api/chart/order")) orders.push(r.postData()); });
    const canvas = "#coin-view canvas";
    const side = '[data-trade="long"]';
    await pointerAt(p, side, "pointerdown", 1);
    await pointerAt(p, canvas, "pointerdown", 2);
    if (await p.isVisible(".coin-drawer")) errors.push("drawer covered pick");
    await p.evaluate(async () => {
        const { viewChart: chart } = await import("/v/preview/js/chart/coin-view.js");
        if (!chart.preview) throw new Error("no held pick");
        chart.putY(1, 2, 0);
        chart.draw();
    });
    await pointerAt(p, canvas, "pointerup", 2);
    await pointerAt(p, side, "pointerup", 1);
    await settle(p);
    if (orders.length) errors.push("off-screen order sent");
    await p.waitForSelector(side + ":enabled");
    await p.evaluate(async () => {
        const { viewChart: chart } = await import("/v/preview/js/chart/coin-view.js");
        chart.fitY();
        chart.draw();
    });
    await pointerAt(p, side, "pointerdown", 3);
    await pointerAt(p, canvas, "pointerdown", 4);
    await pointerAt(p, canvas, "pointerup", 4);
    await pointerAt(p, side, "pointerup", 3);
    await p.evaluate(async () => {
        const { openMarketTab } = await import("/v/preview/js/tabs/market-link.js");
        openMarketTab({ core: 2002, market: "XBETAUSDT", coin: "XBETA", futures: false });
    });
    await p.waitForSelector(".trade-toast.pos:visible");
    const text = await toastText(p);
    if (orders.length !== 1 || await p.isVisible(".coin-drawer")) errors.push("expected one visible receipt");
    if (!text.includes("XALPHA/USDT") || !text.includes("BinF1")) errors.push("unattributed receipt " + text);
    if (errors.length) throw new Error(errors.join(", "));
}

/** Window errors wait behind trade feedback, even if the command takes longer than the notice. */
async function deferredWindowNotice(p, t) {
    await openChartTab(p);
    await p.click(".chart-more");
    await p.click("#app-fullscreen");
    await p.keyboard.press("Escape");
    await pointerAt(p, '[data-trade="long"]', "pointerdown", 1);
    await p.evaluate(() => window.previewScreen.fail("FAILED"));
    await p.waitForTimeout(4200);
    if (await p.isVisible("#fullscreen-status")) throw new Error("window notice interrupted an armed trade");
    await pointerAt(p, '[data-trade="long"]', "pointerup", 1);
    await settle(p);
    if (!await p.isVisible("#fullscreen-status") || await p.innerText("#fullscreen-status") !== t.mini_fullscreen_failed)
        throw new Error("window failure expired behind a held price pick");
    await p.waitForSelector("#fullscreen-status", { state: "hidden", timeout: 5000 });
    await p.click(".chart-more");
    await p.click("#app-fullscreen");
    await p.evaluate(() => window.previewScreen.fail("FAILED"));
    await settle(p);
    if (await p.isVisible("#sheet") && await p.isVisible("#fullscreen-status")) throw new Error("window status expires under More");
    await p.keyboard.press("Escape");
    await p.waitForSelector("#fullscreen-status:visible");
}

/** Rows retained in the inactive drawer must not offer an empty expansion. */
async function emptyCoreDrawer(p) {
    await openChartTab(p);
    await chartShortcut(p, "positions");
    await p.waitForSelector(".positions-row");
    await p.click(".coin-drawer .chart-close:visible");
    await openCores(p);
    await p.waitForSelector(".coin-empty");
    if (await p.isVisible(".drawer-expand")) throw new Error("empty core list offers details from Positions");
}

const ROWS_SCREENS = [
    ...[0.08880, 0.073].map(take => ({
        name: "phone-wait-" + take,
        api: () => {
            const feed = coinFeed({ mode: "no_tape" });
            return coinApi(raw => {
                const reply = feed(raw);
                reply.body.levels.find(l => l.kind === "take").price = take;
                return reply;
            });
        },
        run: async p => {
            await openChartTab(p);
            await settle(p);
            await assertNoOverlays(p);
            await p.evaluate(() => {
                const note = document.querySelector(".coin-watch-note");
                const tag = document.querySelector(".live-tag.connecting");
                if (!tag || getComputedStyle(tag).borderTopStyle === "none" || getComputedStyle(note).backgroundColor === "rgba(0, 0, 0, 0)")
                    throw new Error("missing badge or transparent waiting note");
                const cv = document.querySelector("#coin-view canvas");
                if (cv.drawnBoxes.labels.length !== 3) throw new Error("missing waiting-state labels");
            });
            await p.click(".chart-more");
            await p.click("#app-fullscreen");
            await p.evaluate(() => window.previewScreen.fail("FAILED"));
            await p.keyboard.press("Escape");
            await settle(p);
            if (!await p.isVisible("#fullscreen-status")) throw new Error("no-tape state suppressed window feedback");
            await assertNoOverlays(p);
            await p.waitForSelector("#fullscreen-status", { state: "hidden", timeout: 5000 });
            await p.waitForSelector(".coin-watch-note:visible");
        },
        viewports: [{ width: 390, height: 844 }, { width: 568, height: 320 }],
    })),
    { name: "phone-rail", api: () => coinApi(coinFeed()), run: async p => {
        await openChartTab(p);
        await settle(p);
        const bar = p.locator(".bar-scroll");
        if (await bar.getAttribute("data-fit") === "1,1") throw new Error("rail fixture must start wide");
        await p.locator(".coin-view").evaluate(v => v.style.height = "260px");
        await settle(p);
        if (await p.locator(".trade-actions").evaluate(b => getComputedStyle(b).display) !== "grid" ||
            await bar.getAttribute("data-fit") !== "1,1") throw new Error("action-only resize did not refit toolbar");
    }, viewports: [{ width: 844, height: 390 }] },
    { name: "phone-spot-card", api: () => {
        const feed = coinFeed();
        return {
            ...coinApi(raw => {
                const reply = feed(raw);
                // The feed shares its seed positions. Keep the pending buy local to this card.
                const [first, ...others] = reply.body.positions;
                reply.body.positions = [{ ...first, pending: true, is_short: false }, ...others];
                return reply;
            }),
            "/api/chart/market": raw => ({ body: { ...chartMarketReply(raw), futures: false } }),
        };
    }, run: async p => {
        await openCoinFromOrder(p);
        await p.waitForSelector('[data-trade="buy"]:enabled');
        await openCores(p);
        if (!/^BUY\b/.test(await p.innerText('.coin-core-row[data-core="2001"] .coin-core-pnl.wait')))
            throw new Error("spot buy labelled as a futures position");
    }, viewports: CHART_VIEWPORTS },
    { name: "phone-annotations", api: () => coinApi(coinFeed()), run: async p => {
        await openChartTab(p);
        await choosePreset(p, "sizes", 1);
        await p.click('[data-trade="join"]');
        await p.waitForSelector(".trade-toast.pos:visible");
        await settle(p);
        await p.evaluate(async () => {
            const { viewChart: c } = await import("/v/preview/js/chart/coin-view.js");
            const cv = c.canvas;
            const bottom = document.querySelector(".trade-toast").getBoundingClientRect().bottom - cv.getBoundingClientRect().top;
            for (let y = 8; y < cv.clientHeight - c.volH - 20; y += 6) {
                const price = c.priceAt(y);
                c.preview = { price, x: 90, y, side: "long", label: c.opts.previewLabel(price, "long") };
                c.draw();
                const hint = cv.previewFrame.texts.find(t => t.label === c.preview.label || t.label === c.preview.label.split(" · ")[1]);
                if (!hint || hint.y - 8 < bottom || cv.drawnBoxes.labels.some(l =>
                    hint.x - 6 < l.x + l.w && hint.y + 8 > l.y && hint.y - 8 < l.y + l.h))
                    throw new Error("hidden or obstructed hint at " + y);
            }
            c.preview = null;
            c.draw();
        });
    }, viewports: [{ width: 568, height: 320 }] },
    { name: "phone-contrast", api: () => coinApi(coinFeed()), run: async p => {
        await openChartTab(p);
        await choosePreset(p, "sizes", 1);
        await openCores(p);
        await settle(p);
        await p.evaluate(async () => {
            /** Relative luminance of the browser's resolved sRGB ink. */
            function luminance(color) {
                const rgb = color.startsWith("#") ? color.slice(1).match(/../g).map(v => parseInt(v, 16)) : color.match(/\d+/g).slice(0, 3).map(Number);
                const [r, g, b] = rgb.map(n => n / 255).map(n => n <= 0.04045 ? n / 12.92 : ((n + 0.055) / 1.055) ** 2.4);
                return 0.2126 * r + 0.7152 * g + 0.0722 * b;
            }
            const errors = [];
            function check(label, fg, bg) {
                const [lo, hi] = [luminance(fg), luminance(bg)].sort((a, b) => a - b);
                const ratio = (hi + 0.05) / (lo + 0.05);
                if (ratio < 4.5) errors.push(label + " " + fg + "/" + bg + " " + ratio.toFixed(2));
            }
            const style = selector => getComputedStyle(document.querySelector(selector));
            const chip = style(".trade-panel .preset-chip.on");
            check("selected", chip.color, chip.backgroundColor);
            check("profit", style(".coin-core-pnl.pos").color, style(".coin-core-row.hl").backgroundColor);
            const toast = document.querySelector(".trade-toast");
            for (const tone of ["pos", "neg"]) {
                toast.className = "trade-toast " + tone;
                check(tone, getComputedStyle(toast).color, getComputedStyle(toast).backgroundColor);
            }
            toast.className = "trade-toast";
            const note = style(".trade-stage .chart-provenance");
            check("source", note.color, note.backgroundColor);
            const { viewChart: c } = await import("/v/preview/js/chart/coin-view.js");
            const stop = c.levels.find(l => l.kind === "stop");
            const caption = c.canvas.previewFrame.texts.find(t => t.label === stop.label);
            check("stop", caption.ink, getComputedStyle(c.host).getPropertyValue("--card").trim());
            if (errors.length) throw new Error(errors.join(", "));
        });
    }, viewports: CHART_VIEWPORTS },
    { name: "phone-drag-guard", viewports: TRADE_GESTURE_VIEWPORTS, api: () => coinApi(coinFeed()), run: async (p, t) => {
        await openChartTab(p);
        const moves = [];
        p.on("request", r => { if (r.url().endsWith("/api/chart/move")) moves.push(r.postDataJSON().price); });
        const start = await p.evaluate(async () => {
            const { viewChart: c } = await import("/v/preview/js/chart/coin-view.js");
            const box = c.canvas.getBoundingClientRect();
            const take = c.levels.find(l => l.kind === "take" && l.movable);
            return { x: box.left + box.width / 2, y: box.top + 6 + (c.view.hi - take.price) / c.pricePerPx() };
        });
        await pointerAt(p, "#coin-view canvas", "pointerdown", 7, start.x, start.y);
        await p.waitForTimeout(650);
        await p.evaluate(async ({ x, y }) => {
            const { viewChart: c } = await import("/v/preview/js/chart/coin-view.js");
            const pointer = (type, dy) => c.canvas.dispatchEvent(new PointerEvent(type,
                { pointerType: "touch", pointerId: 7, clientX: x, clientY: y - dy, bubbles: true }));
            pointer("pointermove", 20);
            await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
            const first = c.canvas.previewFrame.texts.at(-1).label;
            pointer("pointermove", 39);
            if (first === c.canvas.previewFrame.texts.at(-1).label) throw new Error("drag did not replace " + first);
            pointer("pointerup", 39);
        }, start);
        await settle(p);
        if (moves.length || await toastText(p) !== t.mini_trade_price_moved)
            throw new Error("unpainted drag, moves " + moves + ", feedback " + await toastText(p));
    } },
    { name: "phone-book-arrival", viewports: TRADE_GESTURE_VIEWPORTS, api: () => coinApi(coinFeed()), run: async (p, t) => {
        await openChartTab(p);
        await choosePreset(p, "sizes", 1);
        const side = p.locator('[data-trade="long"]');
        await side.press("Enter");
        const orders = [];
        p.on("request", r => { if (r.url().endsWith("/api/chart/order")) orders.push(r.postData()); });
        await pointerAt(p, "#coin-view canvas", "pointerdown", 5);
        if (!await p.getAttribute("#coin-view .chart-wrap", "data-preview")) throw new Error("missing armed preview");
        const feed = coinFeed({ book: true });
        await p.route("**/api/coin/ticks", route => route.fulfill({ json: feed(route.request().postData()).body }));
        await p.waitForSelector('#coin-view .chart-wrap[data-book-x]:not([data-book-x=""])');
        await pointerAt(p, "#coin-view canvas", "pointerup", 5);
        await settle(p);
        const armed = await side.getAttribute("aria-pressed");
        if (orders.length || armed !== "false" || await toastText(p) !== t.mini_trade_price_moved)
            throw new Error("book arrival, orders " + orders + ", armed " + armed + ", feedback " + await toastText(p));
    } },
    { name: "phone-quote-guard", api: () => coinApi(coinFeed()), viewports: TRADE_GESTURE_VIEWPORTS, run: async (p, t) => {
        await openChartTab(p);
        await choosePreset(p, "sizes", 1);
        await settle(p);
        await p.waitForFunction(async () => !(await import("/v/preview/js/chart/coin-view.js")).viewLive.inflight);
        await p.evaluate(async warning => {
            const { viewChart: c, viewLive } = await import("/v/preview/js/chart/coin-view.js");
            // Only the two controlled book updates below should move the quote.
            clearTimeout(viewLive.timer);
            const errors = [];
            const sent = [];
            const cv = c.canvas;
            const r = cv.getBoundingClientRect();
            const x = r.right - 5, y = r.top + (r.height - c.volH - 12) / 2;
            const paint = () => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
            const pointer = (type, id, pointerType = "touch", button = 0, dx = 0) =>
                cv.dispatchEvent(new PointerEvent("pointer" + type, { bubbles: true, pointerType,
                    pointerId: id, button, clientX: x + dx, clientY: y }));
            /** Replace a snapped decimal in the same canvas row. */
            function quote(text) {
                c.putY(99, 101, 0);
                c.book = { bids: [], asks: [{ price: Number(text), text, qty: 1 }] };
                c.draw();
            }
            /** Catch any write crossing the chart boundary, even if a later busy check would block it. */
            function refused(kind) {
                const toast = document.querySelector(".trade-toast");
                if (sent.length) errors.push(kind + " sent " + sent.splice(0));
                if (!warning || toast.hidden || toast.textContent !== warning) errors.push(kind + " missing refusal");
                if (kind !== "direct") toast.textContent = "";
            }
            c.opts.onTradeTap = (_, side, text) => sent.push(side + " " + text);
            c.opts.cursorMode = () => true;
            c.opts.spotSingle = () => false;
            quote("100.010");
            pointer("move", 1, "mouse");
            pointer("down", 1, "mouse", 2);
            refused("unpainted right click");
            await paint();
            pointer("down", 1, "mouse");
            if (sent.length) errors.push("one left after rejected right sent " + sent.splice(0));
            pointer("down", 1, "mouse");
            if (sent.splice(0).join() !== "long 100.010") errors.push("valid double click lost");
            await new Promise(done => setTimeout(done, 350));
            for (const kind of ["double tap", "two fingers", "armed", "direct"]) {
                const preview = kind === "armed" || kind === "direct";
                c.opts.cursorMode = () => !preview;
                c.opts.armed = () => kind === "armed" ? "long" : null;
                c.opts.bookTap = () => kind === "direct" ? "buy" : null;
                c.opts.spotSingle = () => true;
                quote("100.010");
                await paint();
                if (kind === "double tap") {
                    pointer("down", 2);
                    pointer("up", 2);
                }
                pointer("down", 3);
                if (kind === "two fingers") pointer("down", 4);
                await paint();
                if (!cv.previewFrame.texts.some(t => t.label === "100.010")) errors.push(kind + " missing first tag");
                quote("100.005");
                if (preview) pointer("move", 3, "touch", 0, 1);
                if (!cv.previewFrame.texts.some(t => t.label === "100.005")) errors.push(kind + " missing replacement");
                pointer("up", 3);
                if (kind === "two fingers") pointer("up", 4);
                refused(kind);
            }
            if (errors.length) throw new Error(errors.join(", "));
        }, t.mini_trade_price_moved);
    } },
    { name: "phone-prices", api: () => coinApi(coinFeed()), run: async (p, t) => {
        await openChartTab(p);
        await choosePreset(p, "sizes", 1);
        await p.click(".chart-more");
        await p.click('[data-mode="cursor"]');
        const errors = await p.evaluate(async atMarket => {
            const { viewChart: c } = await import("/v/preview/js/chart/coin-view.js");
            const errors = [];
            if (document.querySelector(".mode-chip").textContent !== "1×") errors.push("missing futures cursor count");
            const cv = c.canvas;
            const r = cv.getBoundingClientRect();
            const h = r.height - c.volH - 18;
            const y = 6 + (h - 6) / 2;
            c.opts.dp = 2;
            c.putY(99, 101, 0);
            c.mark = 100.2;
            c.book = { bids: [], asks: [{ price: 100.02, text: "100.020", qty: 1 }] };
            let sent;
            c.opts.onTradeTap = (price, side, exact) => { sent = exact; };
            const mouse = { bubbles: true, pointerType: "mouse", clientX: r.right - 5, clientY: r.top + y, pointerId: 7 };
            cv.dispatchEvent(new PointerEvent("pointermove", mouse));
            await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
            const painted = c.host.dataset.cursor;
            if (painted !== "100.020" || !cv.previewFrame.texts.some(t => t.label === painted))
                errors.push("missing quote before the press " + painted);
            // The book expires between the hover and its next scheduled repaint.
            c.book.stale = true;
            cv.dispatchEvent(new PointerEvent("pointerdown", mouse));
            if (sent !== painted) errors.push("cursor " + painted + " submitted " + sent);
            sent = null;
            // A push replaces the quote in the canvas buffer before the next screen refresh.
            c.book = { bids: [], asks: [{ price: 100.01, text: "100.010", qty: 1 }] };
            c.draw();
            cv.dispatchEvent(new PointerEvent("pointerdown", { ...mouse, button: 2 }));
            if (sent) errors.push("traded a same-frame quote " + sent);
            sent = null;
            cv.dispatchEvent(new PointerEvent("pointerdown", { ...mouse, button: 2, clientY: mouse.clientY + 10 }));
            if (sent) errors.push("traded an unpainted mouse position " + sent);
            cv.dispatchEvent(new PointerEvent("pointermove", mouse));
            cv.dispatchEvent(new PointerEvent("pointerdown", mouse));
            if (sent) errors.push("traded a same-frame hover " + sent);
            c.cursor = null;
            c.book = null;
            c.draw();
            const rows = JSON.stringify(cv.drawnBoxes.tags);
            for (const price of [98.9, 101.1]) {
                c.preview = { price, x: 30, y, side: "long" };
                c.draw();
                if (JSON.stringify(cv.drawnBoxes.tags) !== rows) errors.push("hidden pick moved tags at " + price);
            }
            c.book = { bids: [], asks: [{ price: 100, text: "100", qty: 1 }] };
            c.preview = { price: 100, x: 30, y, side: "long", label: c.opts.previewLabel(100, "long") };
            c.draw();
            if (!c.host.dataset.previewLabel.includes(atMarket)) errors.push("missing initial fill hint");
            c.book.asks[0].price = 101;
            c.draw();
            if (c.host.dataset.previewLabel.includes(atMarket) || c.preview.price !== 100) errors.push("stale fill hint");
            return errors;
        }, t.mini_trade_at_market);
        if (errors.length) throw new Error(errors.join(", "));
    }, viewports: [{ width: 568, height: 320 }] },
    { name: "phone-covered", api: () => ({ ...coinApi(coinFeed()), "/api/chart/join": () => ({ delay: 600, body: OK }) }),
        run: async (p) => {
            await openChartTab(p);
            await choosePreset(p, "sizes", 1);
            await p.click('[data-trade="join"]');
            const dim = await p.locator(".preset-chip.on").first().evaluate(b => {
                if (b.disabled) return b.getAttribute("aria-disabled") !== "true";
                for (; b; b = b.parentElement) if (Number(getComputedStyle(b).opacity) < 1) return true;
                return false;
            });
            await p.click(".chart-more");
            await p.waitForSelector(".trade-sending", { state: "hidden" });
            await p.waitForTimeout(4200);
            await p.keyboard.press("Escape");
            await settle(p);
            if (dim || !await p.isVisible(".trade-toast.pos")) throw new Error("active chip dimmed=" + dim + ", visible receipt=" + await p.isVisible(".trade-toast.pos"));
        }, viewports: [{ width: 568, height: 320 }] },
    { name: "phone-guards", before: p => p.addInitScript(() => {
        localStorage.setItem("mt_chart_tabs", JSON.stringify([{ c: 2001, m: "XALPHAUSDT", n: "XALPHA", f: true }]));
    }), api: () => ({
        ...coinApi(coinFeed()),
        "/api/chart/order": () => ({ delay: 600, body: fixture("chart_order_sent") }),
    }), run: chartGuards, viewports: [{ width: 568, height: 320 }] },
    { name: "phone-leverage-denied", api: () => coinApi(coinFeed()), run: async p => {
        await openChartTab(p);
        await p.click('[data-trade="leverage"]');
        await p.waitForSelector('[data-lev="5"]:enabled');
        await p.route("**/api/coin/ticks", route => route.fulfill({ status: 403, body: "{}" }));
        await p.evaluate(async () => (await import("/v/preview/js/chart/coin-view.js")).viewLive.poll());
        await p.waitForSelector("#coin-view .chart-state-title");
        if (await p.isVisible("#sheet [data-lev]:enabled")) throw new Error("leverage still actionable after denial");
    }, viewports: CHART_VIEWPORTS },
    { name: "phone-write-denied", viewports: TRADE_GESTURE_VIEWPORTS, api: () => ({ ...coinApi(coinFeed()), "/api/chart/join": () => ({ status: 403 }) }), run: async p => {
        await openChartTab(p);
        const pick = p.locator(".market-pick");
        if (!await pick.isVisible()) throw new Error("owner starts without Add Market");
        await p.route("**/api/chart/market", route => route.fulfill({ status: 503, json: { error: "busy" } }), { times: 1 });
        const failed = p.waitForResponse(r => r.url().endsWith("/api/chart/market") && r.status() === 503);
        await p.click('[data-trade="join"]');
        await failed;
        await settle(p);
        if (!await p.isVisible(".chart-screen.watch-only") || await p.isVisible(".trade-btn:enabled") || await pick.isVisible())
            throw new Error("direct denial restored trading after a failed reread");
        await shellShot(p, "write-denied");
        await p.waitForSelector('[data-trade="long"]:enabled');
        if (!await pick.isVisible()) throw new Error("same-market retry lost Add Market");
        await pick.click();
        await p.waitForSelector("#sheet .picker-kinds");
    } },
    { name: "phone-intent-denied", api: receiptApi, viewports: TRADE_GESTURE_VIEWPORTS, run: async p => {
        const check = await holdIntentUnderPicker(p);
        const writes = [];
        p.on("request", r => { if (r.url().endsWith("/api/chart/leverage")) writes.push(r.postData()); });
        await check.fulfill({ status: 403, json: {} });
        await settle(p);
        const choice = p.locator('[data-lev="5"]:enabled');
        if (await choice.isVisible()) await choice.press("Enter");
        await settle(p);
        if (writes.length || await p.isVisible(".lev-grid") || !await p.isVisible(".chart-screen.watch-only"))
            throw new Error("intent denial failed to revoke B's picker, writes: " + writes);
    } },
    { name: "phone-leverage-results", api: receiptApi, run: p => checkQueuedResults(p, false), viewports: CHART_VIEWPORTS },
    { name: "phone-detached-results", api: receiptApi, run: p => checkQueuedResults(p, true), viewports: CHART_VIEWPORTS },
    { name: "phone-two-results", api: () => {
        const feed = coinFeed();
        return {
            ...coinApi(raw => {
                const reply = feed(raw);
                reply.body.chart_core.name = "2001";
                reply.body.positions = [];
                return reply;
            }),
            "/api/chart/join": () => ({ status: 504, body: {} }),
            "/api/chart/intent": () => ({ delay: 1800, body: { state: "done", result: { ok: false, error: "refused", refusal: "not_ready" } } }),
            "/api/panic": () => ({ delay: 400, body: OK }),
        };
    }, run: async p => {
        await openChartTab(p);
        if ((await p.textContent(".market-tab.on .market-tab-core")).includes("2001"))
            throw new Error("routing id shown as a market tab name");
        const checking = p.waitForRequest("**/api/chart/intent");
        await p.click('[data-trade="join"]');
        await p.waitForSelector("[data-trade-checking]");
        await p.evaluate(async () => {
            const { openMarketTab } = await import("/v/preview/js/tabs/market-link.js");
            openMarketTab({ core: 2002, market: "XBETAUSDT", coin: "XBETA", futures: false });
        });
        await p.waitForSelector('[data-trade="buy"]:enabled');
        await checking;
        await p.evaluate(async () => (await import("/v/preview/js/trade/order.js")).sendPanic({ core: 2002, market: "XBETAUSDT" }));
        await p.waitForSelector(".trade-sending:visible");
        if (await p.locator('.trade-btn:disabled:visible:not([aria-disabled="true"])').count())
            throw new Error("sending lock was not announced");
        await p.waitForSelector(".trade-toast.neg:visible", { timeout: 5000 });
        const first = await toastText(p);
        if (!first.includes("XALPHA/USDT") || first.includes("2001")) throw new Error("wrong receipt name " + first);
        await p.waitForSelector(".trade-toast.pos:visible", { timeout: 8000 });
    }, viewports: CHART_VIEWPORTS },
    { name: "phone-intent-source", api: () => ({
        ...coinApi(coinFeed()), "/api/chart/join": () => ({ status: 504, body: {} }),
        "/api/chart/intent": { state: "done", result: { ok: false, error: "refused", refusal: "not_ready" } },
    }), run: async (p, t) => {
        await openChartTab(p);
        await p.click('[data-trade="join"]');
        await p.waitForSelector("[data-trade-checking]");
        await p.evaluate(async () => {
            const { openMarketTab } = await import("/v/preview/js/tabs/market-link.js");
            openMarketTab({ core: 2002, market: "XBETAUSDT", coin: "XBETA", futures: false });
        });
        await p.waitForSelector(".trade-toast.neg:visible");
        const line = await toastText(p);
        if (!line.includes("XALPHA/USDT") || !line.includes("BinF1") ||
            !line.includes(t.mini_trade_refused.replace("{reason}", t.mini_refusal_not_ready)))
            throw new Error("unattributed intent refusal " + line);
    }, viewports: [{ width: 390, height: 844 }] },
    { name: "phone-window-wait", api: () => coinApi(coinFeed()), run: deferredWindowNotice, viewports: CHART_VIEWPORTS },
    { name: "phone-empty-cores", api: () => coinApi(coinFeed({ mode: "empty" })), run: emptyCoreDrawer, viewports: CHART_VIEWPORTS },
    { name: "phone-identity", scales: ["medium", "large"], before: (p) => p.addInitScript(() => {
        localStorage.setItem("mt_chart_tabs", JSON.stringify([{ c: 2001, m: "UNIT0USDT", n: "UNIT0", f: true }]));
    }), api: () => {
        const feed = coinFeed({ book: true });
        return coinApi((raw) => {
            const reply = feed(raw);
            reply.body.price_decimals = 10;
            reply.body.chart_core = { name: "CORE_A with a long account name",
                balance: { state: "live", free_text: "12 345 678.90$", total_text: "23 456 789.01$" } };
            return reply;
        });
    }, run: async (p) => {
        await openChartTab(p);
        await settle(p);
        await p.evaluate(() => {
            const name = document.querySelector(".chart-core-name").getBoundingClientRect();
            const balance = document.querySelector(".chart-core-balance").getBoundingClientRect();
            const modes = document.querySelector(".coin-modes").getBoundingClientRect();
            if (name.bottom <= balance.top || name.right > balance.left || name.width < 30 ||
                balance.right > modes.left || modes.right > innerWidth)
                throw new Error("account must shorten beside the full balance");
        });
        await p.setViewportSize({ width: 568, height: 320 });
        await settle(p);
        await p.evaluate(async () => {
            const scroll = document.querySelector(".chart-scroll");
            const balance = document.querySelector(".chart-core-balance");
            if (balance.getBoundingClientRect().right > document.querySelector(".chart-side").getBoundingClientRect().right ||
                balance.scrollWidth > balance.clientWidth + 1) throw new Error("grouped balance escaped rail");
            const row = document.querySelector(".market-tab.on").getBoundingClientRect();
            if (row.bottom > scroll.getBoundingClientRect().bottom + 1 || row.top < scroll.getBoundingClientRect().top - 1)
                throw new Error("selection outside landscape rail");
            scroll.scrollTop = 0;
            const { paintChart } = await import("/v/preview/js/tabs/chart/tab.js");
            paintChart();
            await new Promise((resolve) => requestAnimationFrame(resolve));
            const names = [...document.querySelectorAll(".market-tab-core")];
            if (scroll.scrollTop || names.length !== 2 || names.some((n) => !n.textContent.includes("CORE_A")))
                throw new Error("refresh lost account names or manual rail offset");
        });
    }, viewports: [{ width: 390, height: 844 }] },
    { name: "phone-pick", api: () => coinApi(coinFeed()), run: async (p) => {
        await openChartTab(p);
        await choosePreset(p, "sizes", 1);
        await p.click(".chart-more");
        await p.click("#app-fullscreen");
        await p.keyboard.press("Escape");
        await p.evaluate(() => window.previewScreen.fail("FAILED"));
        await p.waitForSelector("#fullscreen-status:visible");
        const box = await p.locator("#coin-view canvas").boundingBox();
        await pointerAt(p, '[data-trade="long"]', "pointerdown", 1);
        await pointerAt(p, "#coin-view canvas", "pointerdown", 2, box.x + box.width * 0.62, box.y + box.height * 0.6);
        await p.evaluate(async () => {
            const { viewChart: chart } = await import("/v/preview/js/chart/coin-view.js");
            if (document.getElementById("fullscreen-status").offsetHeight || chart.bookWidth ||
                Math.abs(chart.plotWidth() + chart.axisWidth - chart.canvas.clientWidth) > 1)
                throw new Error("window notification or empty depth obscures the pick");
            const { x, y, label } = chart.preview;
            const text = chart.canvas.previewFrame.texts.find((t) => t.label === label);
            if (!text || (text.x - 6 < x + 20 && text.x + text.width + 6 > x - 20 && Math.abs(y - text.y) < 28))
                throw new Error("preview under the finger " + JSON.stringify({ x, y, text }));
        });
    }, viewports: [{ width: 844, height: 390 }] },
    { name: "phone-drawers", api: () => {
        const feed = coinFeed({ book: true });
        return { ...coinApi(raw => {
            const reply = feed(raw);
            reply.body.positions = reply.body.positions.map(pos => pos.pending ? { ...pos, is_short: true, pnl_pct: 9.09 } : pos);
            return reply;
        }), "/api/orders": { orders: [COIN_ORDER, { ...COIN_ORDER, core: 2002, core_name: "CORE_A" }], can_control: true } };
    }, run: async (p) => {
        await openChartTab(p);
        for (const kind of ["cores", "positions"]) {
            await chartShortcut(p, kind);
            await settle(p);
            await p.evaluate(() => {
                const panel = document.querySelector(".coin-drawer");
                const plot = document.querySelector("#coin-view .chart-wrap");
                if (panel.getBoundingClientRect().right > plot.getBoundingClientRect().left + Number(plot.dataset.plotW) + 1 ||
                    panel.scrollWidth > panel.clientWidth || !panel.querySelector(".coin-core-row.hl"))
                    throw new Error("drawer overlaps prices, overflows or lacks its selection");
                if (panel.dataset.kind === "positions") {
                    const rows = [...panel.querySelectorAll(".positions-row .coin-core-name")];
                    if (rows.length !== 2 || rows.some(row => row.children.length !== 2 ||
                        [...row.children].some(n => n.scrollWidth > n.clientWidth))) throw new Error("indistinguishable accounts");
                } else {
                    const pending = panel.querySelector(".coin-core-pnl.wait");
                    if (pending.textContent !== "SHORT · +9.09 %" || !pending.closest("button").title.includes(pending.textContent))
                        throw new Error("pending direction or distance disagrees with host");
                }
                for (const b of panel.querySelectorAll(".coin-core-row")) {
                    // A mouse's target is lower than two lines of text, so there a row takes its text.
                    if (b.offsetHeight && (b.offsetHeight > 44 || b.offsetHeight < previewTap || b.scrollWidth > b.clientWidth))
                        throw new Error("drawer row is clipped or too tall " + b.outerHTML);
                }
            });
            await p.screenshot({ path: path.join(SHOTS_OUT, kind + "-" + p.viewportSize().width + "-" + await p.evaluate(() => window.Telegram.WebApp.colorScheme) + ".png") });
            await p.click(".coin-drawer .drawer-expand");
            await p.waitForSelector(".drawer-detail:visible");
            await p.click(".coin-drawer .chart-close:visible");
        }
    }, viewports: [{ width: 568, height: 320 }, { width: 390, height: 844 }] },
    { name: "phone-long-only", api: () => ({
        ...coinApi(coinFeed({ book: true, session: 14.6 })),
        "/api/chart/market": { ...fixture("chart_market_futures"), short_allowed: false,
            position: { qty: "1234567.890123", side: "long", entry: "0.0000001234" } },
    }), run: async (p, t) => {
        await openChartTab(p);
        if (await p.locator(".chart-notes-list .trade-note").evaluate(n => n.scrollWidth > n.clientWidth || n.scrollHeight > n.clientHeight))
            throw new Error("sensor instructions truncated");
        if (await p.isVisible('[data-trade="short"]') || !(await p.innerText(".chart-notes-list")).includes(t.mini_trade_gesture_hint))
            throw new Error("a long-only market must omit Short and keep the first sensor hint");
        await p.click(".chart-more");
        await p.click('[data-mode="cursor"]');
        if (await p.locator(".chart-notes-list .trade-note").evaluate(n => n.scrollWidth > n.clientWidth || n.scrollHeight > n.clientHeight))
            throw new Error("cursor instructions truncated");
        if (!(await p.innerText(".chart-notes-list")).includes(t.mini_chart_mode_cursor_note))
            throw new Error("the first-use gesture must describe the selected mode");
        await p.waitForSelector(".trade-session.pos");
        await assertChartCaptions(p);
        await chartShortcut(p, "layers");
        await p.waitForSelector("[data-settings-chart]");
        await nav(p, "chart");
        await p.waitForSelector(".trade-session.pos");
        await settle(p);
    }, viewports: [{ width: 390, height: 844 }] },
    { name: "phone-viewer", api: () => ({ ...coinApi(coinFeed()), "/api/chart/market": () => ({ status: 403, body: {} }) }), run: async (p) => {
        await openChartTab(p, false);
        for (const viewport of [{ width: 390, height: 844 }, { width: 844, height: 390 }, { width: 568, height: 320 }]) {
            await p.setViewportSize(viewport);
            await settle(p);
            if (await p.locator(".trade-actions:visible, .trade-btn:visible, .chart-status:visible, .chart-core-balance:visible, .market-pick:visible").count())
                throw new Error("a viewer must never see trading or a balance");
            if (await p.isVisible(".trade-panel") !== (viewport.width > viewport.height))
                throw new Error("only landscape keeps the market name above a viewer's chart");
            await p.click(".chart-more");
            if (await p.locator("[data-mode], [data-shortcut=scale]").count() || await p.locator("[data-shortcut]").count() !== 4)
                throw new Error("viewer More has only cores, positions, layers and settings beside fullscreen");
            await p.keyboard.press("Escape");
        }
    }, viewports: [{ width: 390, height: 844 }] },
    { name: "phone-stale", scales: ["medium", "large"], api: () => {
        const feed = coinFeed({ book: true, bookAge: 12000 });
        return coinApi((raw) => {
            const { body } = feed(raw);
            return { body: { ...body, price_decimals: 10, state: "stale", last_tick_ms: body.now_ms - 12000 } };
        });
    }, run: async (p) => {
        await openChartTab(p);
        // Measure the viewport edge only after the chart's entrance animation finishes.
        await settle(p);
        if (await p.evaluate(() => {
            const wrap = document.querySelector("#coin-view .chart-wrap");
            const bottom = document.querySelector(".trade-stage .chart-provenance").getBoundingClientRect().bottom;
            return bottom > wrap.getBoundingClientRect().bottom - 18 - Number(wrap.dataset.vol);
        })) throw new Error("stale note covers the volume or time strip");
        if (await p.isVisible(".chart-core-balance") || !await p.isVisible(".trade-stage .chart-provenance") ||
            !await p.isVisible(".coin-hero .live-tag.stale") || await p.locator(".coin-hero").evaluate(h =>
                Math.abs(h.getBoundingClientRect().height - previewTap * Math.max(1, parseFloat(getComputedStyle(h).getPropertyValue("--ui-scale")))) > 0.1 ||
                h.querySelector(".coin-modes").getBoundingClientRect().right > innerWidth ||
                h.querySelector(".chart-core-name").clientWidth < 30 ||
                getComputedStyle(h.querySelector(".live-tag")).borderTopStyle === "none"))
            throw new Error("stale portrait must drop the balance and keep the lag and last tick");
        await p.setViewportSize({ width: 844, height: 390 });
        await p.waitForSelector(".chart-side .chart-core-balance");
        for (const width of [844, 568]) {
            await p.setViewportSize({ width, height: width === 568 ? 320 : 390 });
            await settle(p);
            if (await p.evaluate(() => {
                const rail = document.querySelector(".chart-side").getBoundingClientRect();
                const badge = document.querySelector(".live-tag.stale").getBoundingClientRect();
                return badge.right > rail.right || badge.bottom > document.querySelector(".chart-status").getBoundingClientRect().top;
            })) throw new Error("lag badge escaped " + width + " rail");
        }
        await p.setViewportSize({ width: 390, height: 844 });
        await settle(p);
    }, viewports: [{ width: 390, height: 844 }] },
    { name: "phone-denied", api: () => coinApi(() => ({ status: 403, body: {} })), run: async (p, t) => {
        await openCoinFromOrder(p);
        await chartBox(p, t.mini_chart_error);
        if (await p.isVisible(".chart-retry") || !(await p.innerText(".chart-state")).includes(t.mini_shell_denied))
            throw new Error("a denied tape must keep the re-link hint and omit Retry");
    }, viewports: [{ width: 390, height: 844 }] },
    { name: "phone-sending", api: () => ({ ...coinApi(coinFeed()), "/api/chart/join": () => ({ delay: 1200, body: OK }) }), run: async (p, t) => {
        await openChartTab(p);
        await p.click(".chart-more");
        await p.click("#app-fullscreen");
        await p.keyboard.press("Escape");
        await p.evaluate(() => window.previewScreen.fail("FAILED"));
        await p.waitForSelector("#fullscreen-status:visible");
        const canvas = p.locator("#coin-view canvas");
        await settle(p);
        const before = await canvas.boundingBox();
        await p.click('[data-trade="join"]');
        await p.waitForSelector(".trade-sending:visible");
        if (await p.isVisible("#fullscreen-status") || await p.locator(".trade-btn:enabled:visible").count() || await p.innerText(".trade-sending") !== t.mini_trade_sending ||
            JSON.stringify(before) !== JSON.stringify(await canvas.boundingBox()))
            throw new Error("sending must lock all actions without moving the plot");
        await p.screenshot({ path: path.join(SHOTS_OUT, "sending-" + await p.evaluate(() => window.Telegram.WebApp.colorScheme) + ".png") });
        await p.waitForSelector(".trade-toast.pos");
        if (await p.isVisible("#fullscreen-status") || await p.isVisible(".trade-sending") || JSON.stringify(before) !== JSON.stringify(await canvas.boundingBox()))
            throw new Error("a receipt replaces the sending notice without changing geometry");
    }, viewports: [{ width: 390, height: 844 }] },
    { name: "phone-feedback", api: () => coinApi(coinFeed()), run: async (p, t) => {
        await openChartTab(p);
        for (const viewport of [{ width: 390, height: 844 }, { width: 568, height: 320 }, { width: 844, height: 390 }]) {
            await p.setViewportSize(viewport);
            await settle(p);
            await p.click(".chart-more");
            await p.click("#app-fullscreen");
            await p.keyboard.press("Escape");
            await p.evaluate(([command, failure]) => {
                document.getElementById("cmd-status").textContent = command;
                window.previewScreen.fail("FAILED");
                const plot = document.querySelector("#coin-view canvas").getBoundingClientRect();
                for (const [id, message] of [["cmd-status", command], ["fullscreen-status", failure]]) {
                    const status = document.getElementById(id);
                    const r = status.getBoundingClientRect();
                    if (status.textContent !== message || !r.height || r.top < plot.top || r.left < plot.left ||
                        r.right > plot.left + Number(document.querySelector("#coin-view .chart-wrap").dataset.plotW) + 1 ||
                        r.bottom > plot.bottom) throw new Error(id + " must stay over the plot");
                }
            }, [t.mini_cmd_unknown, t.mini_fullscreen_failed]);
            await settle(p);
            await assertNoOverlays(p);
        }
        await p.waitForSelector(".coin-change[title]");
        const silent = coinFeed({ mode: "no_tape" });
        await p.route("**/api/coin/ticks", (route) => route.fulfill({ json: silent(route.request().postData()).body }));
        await p.waitForSelector(".coin-change.sub", { state: "attached" });
        if (await p.getAttribute(".coin-change", "title")) throw new Error("old change tooltip survived loss of tape");
    }, viewports: [{ width: 390, height: 844 }] },
    // The safe areas model Telegram chrome. A turn must reuse the live view and its controls.
    { name: "phone-layout", scales: ["small", "medium", "large"], api: () => coinApi(coinFeed({ book: true, session: 3.27 })), run: async (p) => {
        await openChartTab(p);
        await p.click('[data-trade="sizes"] .preset-chip:first-child');
        await p.waitForSelector(".chart-status .trade-session.pos");
        await p.evaluate(() => { window.rotationCanvas = document.querySelector("#coin-view canvas"); });
        for (const [width, height, top, side, bottom] of [[896, 405, 44, 47, 21], [568, 320, 44, 0, 0], [800, 340, 0, 0, 0], [390, 844, 91, 0, 34], [844, 390, 44, 47, 21], [568, 320, 0, 0, 0], [390, 844, 0, 0, 0], [360, 780, 0, 0, 0]]) {
            await p.setViewportSize({ width, height });
            await p.evaluate(([top, side, bottom]) => {
                for (const [key, px] of Object.entries({ top, left: side, right: side, bottom }))
                    document.documentElement.style.setProperty("--tg-safe-area-inset-" + key, px + "px");
            }, [top, side, bottom]);
            await settle(p);
            await p.evaluate(([width, height, top, side, bottom]) => {
                const rect = (selector) => document.querySelector(selector).getBoundingClientRect();
                const cv = rect("#coin-view canvas");
                const nav = rect("#app-nav");
                const panic = rect('[data-trade="panic"]');
                const cancel = rect('[data-trade="cancel"]');
                const long = rect('[data-trade="long"]');
                const landscape = width > height;
                if (innerWidth !== width || innerHeight !== height) throw new Error("wrong preview viewport");
                if (!landscape) {
                    const balance = rect(".chart-core-balance");
                    if (balance.right > rect(".chart-core").right + 0.5 || rect(".chart-core-name").width < 24 ||
                        rect(".coin-modes").right > width + 0.5) throw new Error("clipped balance, core or timeframes");
                }
                if (window.rotationCanvas !== document.querySelector("#coin-view canvas") || rect(".app-header-row").height ||
                    rect(".chart-detects").width || Math.abs(rect(".chart-screen").top - top) > 1 || nav.bottom > height - bottom + 1)
                    throw new Error("rotation must preserve the canvas and clear the safe areas, header and detects");
                if (landscape) {
                    // The holds pair up only where five stacked targets do not fit the plot's height.
                    const paired = height - top - bottom - previewTap < 280;
                    const rail = paired ? 120 : 84;
                    if (paired && document.querySelector(".bar-scroll").dataset.fit !== "1,1")
                        throw new Error("short phone must show only the selected size and take");
                    const balance = rect(".chart-core-balance");
                    const session = rect(".trade-session");
                    const take = rect('[data-trade="take"]');
                    const short = rect('[data-trade="short"]');
                    if (panic.right > width - side || long.bottom > height - bottom)
                        throw new Error("clipped action rail " + JSON.stringify({ panic, long }));
                    if ((session.left < balance.right && session.top < balance.bottom) ||
                        take.top < Math.max(cancel.bottom, panic.bottom) || short.top < take.bottom || long.top < short.bottom)
                        throw new Error("overlap in the pinned status or wrong side button order");
                    const tap = height <= 400 ? previewTap : previewTap * Math.max(1, parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--ui-scale")));
                    // A mouse lowers the rails and leaves them their width.
                    if (Math.abs(cv.left - side - 4 * tap * 44 / previewTap) > 0.1 || cv.right !== width - side - rail || nav.right !== cv.left ||
                        Math.abs(cv.top - top - tap) > 0.1 || cv.bottom !== height - bottom || long.left < cv.right ||
                        (paired ? panic.left - cancel.right !== 12 || cancel.top !== panic.top : cancel.top - panic.bottom !== 20))
                        throw new Error("wrong landscape rails or hold separation " + JSON.stringify({ cv, nav, panic, cancel }));
                } else if (panic.left >= cancel.left || long.right < width - 10 || nav.top < long.bottom ||
                    Math.abs(cv.top - top - 4 * (height <= 800 ? previewTap : Math.max(previewTap, previewTap * parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--ui-scale"))))) > 0.1 ||
                    cv.bottom > panic.top) throw new Error("wrong portrait action order or caption height");
                for (const b of document.querySelectorAll(".chart-screen button, #app-nav button")) {
                    if (!b.getBoundingClientRect().width) continue;
                    const scroller = b.closest(".chart-scroll");
                    if (scroller) b.scrollIntoView({ block: "center" });
                    const area = scroller?.getBoundingClientRect();
                    const r = b.getBoundingClientRect();
                    const w = Math.min(r.right, width - side) - Math.max(r.left, side);
                    const h = Math.min(r.bottom, area?.bottom ?? height - bottom) - Math.max(r.top, area?.top ?? top);
                    if (w < previewTap - 0.01 || h < previewTap - 0.01 || b.scrollWidth > b.clientWidth + 1)
                        throw new Error(`clipped target ${w}x${h} ${b.outerHTML}`);
                }
                document.querySelector(".chart-scroll").scrollTop = 0;
            }, [width, height, top, side, bottom]);
            await assertTopBar(p);
            await p.screenshot({ path: path.join(SHOTS_OUT, "phone-" + width + "x" + height + "-" + top + "-" + await p.evaluate(() => window.Telegram.WebApp.colorScheme + "-" + localStorage.mt_ui_scale) + ".png") });
            await p.click(".chart-more");
            await settle(p);
            await p.evaluate(([top, bottom]) => {
                for (const b of document.querySelectorAll("#sheet button, #sheet .chart-updated")) {
                    const r = b.getBoundingClientRect();
                    if (r.top < top || r.bottom > innerHeight - bottom + 0.5 || b.scrollWidth > b.clientWidth + 1 ||
                        (b.matches("button") && Math.min(r.width, r.height) < previewTap))
                        throw new Error("More clips " + b.outerHTML);
                }
            }, [top, bottom]);
            if (await p.locator(".chart-more-grid .mode-choices").first().evaluate((row) => row.scrollWidth > row.clientWidth + 1))
                throw new Error("mode segments overlap the next shortcut");
            await p.screenshot({ path: path.join(SHOTS_OUT, "more-" + width + "x" + height + "-" + top + "-" + await p.evaluate(() => window.Telegram.WebApp.colorScheme + "-" + localStorage.mt_ui_scale) + ".png") });
            await p.keyboard.press("Escape");
        }
    }, viewports: [{ width: 390, height: 844 }] },
    { name: "rows", api: () => coinApi(coinFeed({ book: true, marks: true, session: 3.27 })), run: async (p) => {
        await openChartTab(p);
        await settle(p);
        await assertChartRows(p);
        await assertNoOverlays(p);
        await assertTopBar(p);
        const fit = await p.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1 && document.scrollingElement.scrollHeight <= innerHeight + 1);
        if (!fit) throw new Error("the Chart tab must not scroll");
        // The book runs past the plot's edge or says where it ends.
        const book = await p.evaluate(() => {
            const w = document.querySelector("#coin-view .chart-wrap");
            return { levels: w.getAttribute("data-book"), ends: w.getAttribute("data-book-ends") };
        });
        if (book.levels !== "60,60") throw new Error(`the whole fixture book is drawn: ${JSON.stringify(book)}`);
    } },
    // A turn: the rows follow the height both ways and the view keeps running.
    { name: "rows-turn", api: () => coinApi(coinFeed({ book: true })), run: async (p) => {
        await openChartTab(p);
        await settle(p);
        const first = await assertChartRows(p);
        const vp = p.viewportSize();
        await p.setViewportSize({ width: vp.height, height: vp.width });
        await settle(p);
        const turned = await assertChartRows(p);
        await assertNoOverlays(p);
        if (first.aside === turned.aside) throw new Error(`a turn must move the rows: ${JSON.stringify({ first, turned })}`);
        await p.click('[data-range="1m"]');
        await p.waitForFunction(() => +(document.querySelector("#coin-view .chart-wrap") || {}).getAttribute?.("data-span") > 3600000, null, { timeout: 5000 });
        await p.setViewportSize(vp);
        await settle(p);
        await assertChartRows(p);
    }, viewports: [{ width: 390, height: 844 }] },
    // A Telegram Desktop window stretched wider at the same height: the rows stay on top.
    { name: "rows-stretch", api: () => coinApi(coinFeed({ book: true })), run: async (p) => {
        await openChartTab(p);
        await settle(p);
        const narrow = await assertChartRows(p);
        await p.setViewportSize({ width: 1150, height: 720 });
        await settle(p);
        const wide = await assertChartRows(p);
        await assertNoOverlays(p);
        if (narrow.aside || wide.aside) throw new Error(`400x720 -> 1150x720 keeps the rows on top: ${JSON.stringify({ narrow, wide })}`);
    }, viewports: [{ width: 400, height: 720 }] },
].map((screen) => ({ ...screen, viewports: screen.viewports || ROWS_VIEWPORTS }));

// Checks of the tick chart's minute history that need one phone width only.
const HISTORY_SCREENS = [
    // A 404 (the chat lost the core for now): the chart is the tape alone and the page waits out
    // the retry instead of asking at every answer.
    { name: "chart-history-old-host", api: () => {
        const gone = () => { gone.calls += 1; return { status: 404, body: {} }; };
        gone.calls = 0;
        oldHostHistory = gone;
        return { ...coinApi(coinFeed({ seedMs: 120000 })), "/api/coin/history": gone };
    }, run: async (p) => {
        await openChartTab(p);
        await p.waitForTimeout(3000);
        const bars = await p.getAttribute("#coin-view .chart-wrap", "data-history");
        if (bars !== "0") throw new Error(`a failed history read draws no history, drew ${bars}`);
        if (oldHostHistory.calls !== 1) throw new Error(`a 404 must wait out the retry, asked ${oldHostHistory.calls} times`);
        if (+(await p.getAttribute("#coin-view .chart-wrap", "data-ticks")) <= 0) throw new Error("the tape must still draw");
    } },
    // The host still fetches minutes from the venue (`pending`): the page asks again within
    // seconds and the fuller answer replaces the first.
    { name: "chart-history-pending", api: () => historyApi({ pendingFirst: true }), run: async (p) => {
        await openChartTab(p);
        await historyDrawn(p);
        await zoomOutFully(p);
        await p.waitForFunction(() => +document.querySelector("#coin-view .chart-wrap").getAttribute("data-history") > 30, null, { timeout: 8000 });
        await assertHistoryCut(p);
    } },
    // The 1m tab is unchanged: its own candles, no history layer on it.
    { name: "chart-history-1m", api: () => historyApi(), run: async (p) => {
        await openChartTab(p);
        await historyDrawn(p);
        await p.click('.chart-screen .coin-modes [data-range="1m"]');
        await p.waitForFunction(() => +(document.querySelector("#coin-view .chart-wrap") || {}).getAttribute?.("data-span") > 3600000, null, { timeout: 5000 });
        await settle(p);
        const bars = await p.getAttribute("#coin-view .chart-wrap", "data-history");
        if (bars !== "0") throw new Error(`the 1m tab draws no history layer, drew ${bars}`);
    } },
].map((screen) => ({ ...screen, viewports: CHART_VIEWPORTS }));

// Each screen starts from a fresh page; `api` overrides replace fixture routes.
/** Lose a toggle reply only after the user has left its list for another tab. */
async function lateToggle(p, tab) {
    await nav(p, "strategies");
    await openFirstGroup(p, "strategies");
    let pending;
    await p.route("**/api/strategy/toggle", route => { pending = route; });
    await p.locator(".strategy-check").first().click();
    await nav(p, tab);
    if (tab === "settings" && !await p.isVisible('[data-settings="profit"]'))
        await p.click('[data-settings-category="notifications"]');
    await pending.fulfill({ status: 504, json: {} });
    await p.waitForSelector("#cmd-status .neg");
    await settle(p);
    await shellShot(p, "late-" + tab);
    await screenContrast(p, ["#cmd-status .neg"]);
    if (await p.evaluate(() => document.documentElement.scrollWidth > innerWidth))
        throw new Error("Horizontal overflow after late toggle on " + tab);
}

/** Exercise the shared shell against the served module graph, including late replies and reads. */
async function shellFrames(p, t) {
    const { width, height } = p.viewportSize();
    const theme = await p.evaluate(() => window.Telegram.WebApp.colorScheme);
    const shot = async (name) => {
        await settle(p);
        const bad = await p.evaluate(() => {
            const issues = [];
            for (const b of document.querySelectorAll('#app-nav button, #app-more, #sheet .sheet-close, #sheet .chart-shortcut, #sheet .chart-chip, #app-fullscreen, .stale-bar button, .error button, .order-actions button')) {
                const r = b.getBoundingClientRect();
                if (r.width && (r.width < previewTap || r.height < previewTap || r.left < 0 || r.right > innerWidth + 1 || b.scrollWidth > b.clientWidth + 1))
                    issues.push(b.outerHTML.slice(0, 100));
            }
            for (const label of document.querySelectorAll(".nav-label")) {
                if (!label.clientWidth || label.scrollWidth > label.clientWidth) issues.push(label.textContent);
            }
            return issues;
        });
        if (bad.length) throw new Error(name + " undersized or clipped " + bad);
        await p.screenshot({ path: path.join(SHOTS_OUT, `shell-${name}-${width}x${height}-${theme}.png`) });
    };
    await p.waitForSelector("#report-body .hero");
    await shot("report");
    await p.evaluate(async base => (await import(base + "/js/ui/pull.js")).paintPull(72), ASSET_BASE);
    await shot("pull");
    // The period controls move into the rail in landscape. The report body then starts the pane.
    const paneStart = await p.evaluate(() => document.body.classList.contains("side-nav") ? "#report-body" : "#report-period");
    const clearPull = await p.evaluate(selector => {
        const disc = document.querySelector("#pull-refresh").getBoundingClientRect();
        const pane = document.querySelector(selector).getBoundingClientRect();
        return disc.bottom <= pane.top && Math.abs(disc.left + disc.width / 2 - (pane.left + pane.width / 2)) < 2;
    }, paneStart);
    if (!clearPull) throw new Error("Armed pull must sit above the active pane");
    await p.evaluate(async base => {
        const { paintPull, setSpinning } = await import(base + "/js/ui/pull.js");
        paintPull(null);
        setSpinning(true);
    }, ASSET_BASE);
    await shot("spinning");
    if (await p.evaluate(selector => document.getElementById("pull-refresh").getBoundingClientRect().bottom
        > document.querySelector(selector).getBoundingClientRect().top + 1, paneStart))
        throw new Error("Released pull covered the first row");
    await p.evaluate(async base => (await import(base + "/js/ui/pull.js")).setSpinning(false), ASSET_BASE);
    await settle(p);
    await p.click('[data-period="month"]');
    await p.waitForSelector(".day-table");
    await p.click("#app-more");
    const clock = await p.textContent(".chart-updated");
    if (!clock.includes(t.mini_period_month) || !clock.includes(await p.getAttribute("#app-updated", "title")))
        throw new Error("More must use the active period’s clock");
    await shot("more");
    if (await p.evaluate(() => {
        const clock = document.querySelector(".shell-more .chart-updated");
        return clock.offsetHeight < 36 || getComputedStyle(clock).borderBottomStyle === "none"
            || [...document.querySelectorAll(".shell-more button")].some(b => b.offsetHeight < 48);
    })) throw new Error("Compact shell More lost its row sizes or clock divider");
    await p.click("#app-fullscreen");
    await shot("pending");
    await p.evaluate(() => window.previewScreen.fail("FAILED"));
    await shot("fullscreen-error");
    await p.keyboard.press("Escape");
    await p.evaluate(async (base) => {
        const { showCmdLine } = await import(base + "/js/ui/cmd-line.js");
        showCmdLine(window.telegramLabels.mini_cmd_sent, "pos");
    }, ASSET_BASE);
    await shot("stack");
    await nav(p, "settings");
    await p.waitForSelector(".settings-category");
    await p.clock.fastForward(181000);
    if (!await p.isVisible(".updated.manual:not(.overdue) b")) throw new Error("Settings must stay neutral");
    await shot("settings");
    await p.route("**/api/notify", route => route.fulfill({ status: 500, json: {} }));
    await p.evaluate(async base => (await import(base + "/js/tabs/shell.js")).refreshCurrent(), ASSET_BASE);
    await p.waitForSelector(".stale-bar button");
    await shot("manual");
    await p.click('[data-settings-category="notifications"]');
    await p.click('[data-settings-card="trades"] [data-settings="card-on"]');
    if (await p.isVisible(".stale-bar button") || !(await p.innerText(".stale-bar")).includes(t.mini_stale_hold))
        throw new Error("Draft must hold the stale retry");
    await shot("draft");
    if (!await p.isVisible(".stale-bar > .stale-held")) throw new Error("Held retry needs its own slot");
    await p.evaluate(() => { window.previewBack(); window.previewBack(); });
    await p.waitForSelector("#report-period .active[data-period=month]");
    await p.route("**/api/report", route => route.abort());
    await p.clock.fastForward(46000);
    await p.waitForSelector(".stale-bar button");
    const stale = await p.innerText(".stale-bar");
    if (!stale.includes(t.mini_error_noreply_note) || !stale.includes(t.mini_stale_auto) || !await p.isVisible(".updated.overdue"))
        throw new Error("A stale report needs its age, neutral reason and retry: " + stale);
    await shot("stale");
    if (!(await p.textContent(".stale-reason")).includes(" · " + t.mini_stale_auto)) throw new Error("Missing inline retry note");
    await scrollReport(p, 500);
    await shot("scrolled-stale");
    if (!await p.evaluate(() => {
        const bar = document.querySelector(".stale-bar").getBoundingClientRect();
        const head = document.querySelector(".day-table th").getBoundingClientRect();
        const top = document.body.classList.contains("side-nav") ? 0 : document.querySelector(".app-header").getBoundingClientRect().bottom;
        return bar.top >= top - 1 && bar.bottom <= head.top + 1;
    })) throw new Error("Scrolled warning disappeared or covered the day header");
    await scrollReport(p, 0);
    await p.unroute("**/api/report");
    await p.click(".stale-bar button");
    await p.waitForSelector(".stale-bar", { state: "detached" });
    let firstRead;
    await p.route("**/api/detects", route => { firstRead = route; }, { times: 1 });
    await nav(p, "detects");
    await p.click("#app-more");
    await shot("loading-more");
    if (!await p.isVisible("#app-updated.none")) throw new Error("More must show the neutral header before a first read");
    await p.keyboard.press("Escape");
    if (!await p.isVisible("#app-updated.loading")) throw new Error("Missing loading header after closing More");
    await firstRead.fulfill({ status: 200, contentType: "application/json", body: "{" });
    await p.waitForSelector(".error h3");
    if (await p.textContent(".error h3") !== t.mini_error_unreadable) throw new Error("Missing malformed response error");
    await shot("unreadable");
    const documentIcon = await p.getAttribute(".error svg path", "d");
    await p.route("**/api/detects", route => route.abort());
    await p.click(".error button");
    await p.waitForSelector(".error .auto-note");
    await shot("feed-error");
    if (documentIcon === await p.getAttribute(".error svg path", "d")) throw new Error("Broken link and unreadable response share an icon");
    await p.click("#app-more");
    if (await p.textContent(".chart-updated") !== t.mini_more_no_read) throw new Error("Clock leaked across tabs");
    await shot("no-read");
    await p.keyboard.press("Escape");
    await nav(p, "deals");
    await p.click('[data-seg="orders"]');
    await openFirstGroup(p, "orders");
    await p.click(".order-row .chev");
    await p.waitForSelector(".chart-actions .cmd-cancel");
    await shot("sheet");
    // Delay the next complete snapshot. The lost reply must outlive unrelated reads and timers.
    let abortCancel;
    await p.route("**/api/order/cancel", route => { abortCancel = () => route.abort(); });
    await p.route("**/api/orders", route => route.fulfill({ status: 500, json: {} }));
    const ordersTime = await p.getAttribute("#app-updated", "title");
    const orderKeys = () => p.locator(".order-row").evaluateAll(rows => rows.map(row => row.dataset.order).join());
    const savedOrders = await orderKeys();
    if (!ordersTime || !savedOrders) throw new Error("Missing initial Orders snapshot");
    await p.click(".chart-actions .cmd-cancel");
    await p.waitForSelector(".sheet-outcomes .pending");
    await shot("sending");
    if (await p.textContent(".sheet-outcomes .pending") !== t.mini_cmd_sending_cancel)
        throw new Error("Cancel confirmation needs its specific pending label");
    await abortCancel();
    await p.waitForSelector(".sheet-outcomes .neg");
    await p.clock.fastForward(6000);
    if (!(await p.textContent(".sheet-outcomes")).includes(t.mini_cmd_unknown)) throw new Error("unknown expired early");
    await shot("unknown");
    await p.keyboard.press("Escape");
    await p.waitForSelector(".stale-bar button");
    await shot("order-failed");
    for (const state of ["order-more", "back-orders"]) {
        if (await orderKeys() !== savedOrders || !await p.isVisible(".order-row") || !await p.isVisible(".stale-bar button"))
            throw new Error("Lost Orders or Retry in " + state);
        await p.click("#app-more");
        await shot(state);
        const expected = t.mini_more_clock.replace("{time}", ordersTime).replace("{tab}", t.mini_tab_trades + " · " + t.mini_deals_open);
        if (await p.getAttribute("#app-updated", "title") !== ordersTime || await p.textContent(".chart-updated") !== expected)
            throw new Error("Lost or redated the last good Orders clock in " + state);
        if (state === "order-more") {
            await nav(p, "settings");
            await p.evaluate(() => window.previewBack());
            await p.waitForSelector(".stale-bar button");
        } else await p.keyboard.press("Escape");
    }
    await p.unroute("**/api/orders");
    // The first complete snapshot after the lost cancel no longer contains that uid.
    const refreshed = fixture("orders");
    refreshed.orders[0].uid = "7001";
    await p.route("**/api/orders", route => route.fulfill({ json: refreshed }));
    await nav(p, "cores");
    await openFirstGroup(p, "cores");
    await nav(p, "report");
    if (await p.evaluate(() => window.Telegram.WebApp.BackButton.isVisible)) throw new Error("A hidden group owns Back");
    await p.click("#app-more");
    if (!(await p.textContent("#cmd-status")).includes(t.mini_cmd_cancel_order)) throw new Error("lost original target");
    await shot("late");
    await p.keyboard.press("Escape");
    await nav(p, "deals");
    await p.waitForSelector("#cmd-status:empty", { state: "attached" });
    // Deliver a refusal after the original sheet closed and another order took its place.
    await p.unroute("**/api/order/cancel");
    let release;
    await p.route("**/api/order/cancel", route => { release = () => route.fulfill({ status: 503, json: { error: "unavailable" } }); });
    const orders = p.locator(".order-row .chev");
    await orders.first().click();
    const original = await p.innerText("#sheet-title");
    await p.click(".chart-actions .cmd-cancel");
    await p.waitForSelector(".sheet-outcomes .pending");
    await p.keyboard.press("Escape");
    await orders.nth(1).click();
    await settle(p);
    await release();
    await p.waitForSelector("#cmd-status .neg");
    await shot("late-order");
    const late = await p.innerText("#cmd-status");
    const result = await p.locator("#cmd-status .neg").boundingBox();
    const close = await p.locator("#sheet .sheet-close").boundingBox();
    if (original === await p.innerText("#sheet-title") || !late.includes(original) || !late.includes(t.mini_cmd_failed) ||
        await p.textContent(".sheet-outcomes") || (result.y + result.height > close.y && result.x + result.width > close.x))
        throw new Error("A late answer must identify the original order and leave the new sheet controls clear");
    await p.keyboard.press("Escape");
    await p.route("**/api/orders", route => route.fulfill({ status: 401, json: {} }));
    await p.clock.fastForward(3000);
    await p.waitForSelector("section:not([hidden]) .error h3");
    if (await p.isVisible("section:not([hidden]) .error button") || await p.getAttribute("#app-updated", "title") ||
        await p.locator(".pane-summary:visible").count() || await p.textContent("section:not([hidden]) .error h3") !== t.mini_error_expired)
        throw new Error("An expired session must lose its data, retry and clock");
    await shot("expired");
    if (width > height && height <= 540) {
        const rail = await p.locator("#app-nav").boundingBox();
        if (rail.width !== 176 || rail.height < 2 * tapOf(p) || rail.height > 112) throw new Error("wrong landscape rail");
    }
}

/** Verify localized host reasons and scope arithmetic against independent cases. */
async function shellOutcomes(page) {
    await page.evaluate(async base => {
        const { failure } = await import(base + "/js/core/api.js");
        const { commandResult } = await import(base + "/js/tabs/outcomes.js");
        const { reportRead } = await import(base + "/js/ui/cmd-line.js");
        const t = window.telegramLabels;
        for (const [status, error, expected] of [
            [0, "", t.mini_error_noreply_note], [401, "", t.mini_error_stale_session],
            [403, "", t.mini_shell_denied], [503, "busy", t.mini_error_busy],
            [503, "unavailable", t.mini_cmd_failed], [503, "", t.mini_error_timeout], [504, "busy", t.mini_error_timeout],
        ]) {
            const result = failure(status, { error }, "/api/order/cancel");
            if (!expected || !result.error.startsWith(expected) || result.retry !== ![401, 403].includes(status))
                throw new Error("failure mapping " + status + " " + error + ": " + result.error);
        }
        const stack = document.getElementById("cmd-status");
        const last = () => stack.lastElementChild.textContent;
        for (const [path, error, expected] of [
            ["/api/core/cancel_all", "unavailable", t.mini_cancel_partial + " " + t.mini_check_buys.replace("{core}", "8")],
            ["/api/order/cancel", "not_found", t.mini_cmd_not_found],
            ["/api/core/switch", "not_found", t.mini_cmd_core_not_found],
            ["/api/strategy/toggle", "not_found", t.mini_strategy_missing],
            ["/api/order/cancel", "offline", t.mini_cmd_offline],
        ]) {
            commandResult(path, { core: 8 }, { ok: true, data: { ok: false, error } }, {});
            if (!expected || last() !== expected) throw new Error(path + ": " + last());
        }
        const scope = data => commandResult("/api/cores/switch", { cores: [1, 2, 3, 4, 5] }, { ok: true, data }, {});
        scope({ ok: true, sent: 5, already: 0, requested: 5 });
        if (last() !== t.mini_cmd_sent_count.replace("{sent}", 5)) throw new Error("All sent: " + last());
        scope({ ok: true, sent: 2, already: 3, requested: 5 });
        if (last() !== t.mini_cmd_split.replace("{sent}", 2).replace("{already}", 3)) throw new Error(last());
        scope({ ok: false, sent: 1, already: 2, requested: 5 });
        if (last() !== t.mini_cmd_partial_split.replace("{sent}", 1).replace("{already}", 2).replace("{failed}", 2).replace("{n}", 5))
            throw new Error(last());
        scope({ ok: false, sent: 1, already: 2, requested: 4, offline: 1 });
        if (!stack.textContent.includes(t.mini_cmd_vanished.replace("{k}", 1).replace("{n}", 5)) ||
            last() !== t.mini_cmd_partial_offline.replace("{sent}", 3).replace("{n}", 4).replace("{offline}", 1))
            throw new Error(last());
        const body = { core: 8, switch: "trading", on: false };
        const target = { target: "CORE_A", action: t.mini_trading };
        const success = { ok: true, data: { ok: true } };
        commandResult("/api/core/switch", body, success, target);
        if (!last().includes(t.mini_cmd_wait_cores)) throw new Error(last());
        reportRead("cores", { cores: [{ id: 8, trading: true }] });
        if (last() !== t.mini_core_still.replace("{core}", "CORE_A").replace("{state}", t.mini_settings_on)) throw new Error(last());
        reportRead("cores", { cores: [{ id: 8, trading: false }] });
        if (!last().includes(t.mini_settings_off) || !last().includes("CORE_A") || !/\d\d:\d\d:\d\d/.test(last())) throw new Error(last());
        commandResult("/api/core/reconnect", body, success, target);
        if (!last().includes(t.mini_cmd_wait_core)) throw new Error(last());
        commandResult("/api/core/switch", body, failure(0), target);
        reportRead("cores", { cores: [{ id: 9 }] });
        if (![t.mini_cmd_unknown_core, t.mini_cmd_wait_cores, target.action, target.target].every(part => last().includes(part)))
            throw new Error("Missing unresolved switch context " + last());
        reportRead("cores", { cores: [{ id: 8 }] });
        if (stack.textContent.includes(t.mini_cmd_unknown_core)) throw new Error("fresh core did not settle unknown");
        for (const [path, status] of [["/api/core/switch", 504], ["/api/core/reconnect", 0]]) {
            commandResult(path, body, failure(status), target);
            if (!last().includes(t.mini_cmd_unknown_core) || !last().includes(t.mini_cmd_wait_cores))
                throw new Error("Missing observation notice for " + path);
            reportRead("cores", { cores: [{ id: 8 }] });
        }
        commandResult("/api/cores/switch", { cores: [8, 9], switch: "trading", on: false }, failure(504), target);
        const group = stack.lastElementChild;
        reportRead("cores", { cores: [{ id: 8 }] });
        if (!group.isConnected || !last().includes(t.mini_cmd_unknown_core)) throw new Error("Missing group targets");
        reportRead("cores", { cores: [{ id: 8 }, { id: 9 }] });
        if (group.isConnected) throw new Error("Group survived a complete core read");
        commandResult("/api/core/cancel_all", { core: 8 }, failure(0), target);
        reportRead("cores", { cores: [{ id: 8 }] });
        if (!last().includes(t.mini_cmd_unknown)) throw new Error("A status read cannot settle a lost cancellation");
        reportRead("orders", { orders: [] });
        if (stack.textContent.includes(t.mini_cmd_unknown)) throw new Error("Lost cancellation survived a complete snapshot");
        commandResult("/api/core/cancel_all", { core: 8 }, success, target);
        if (!last().includes(t.mini_check_open)) throw new Error("Cancellation cannot promise a count");
        commandResult("/api/core/reconnect", { core: 8 }, failure(504), target);
        const reconnect = stack.lastElementChild;
        reportRead("cores", { cores: [{ id: 9 }] });
        if (!reconnect.isConnected || !last().includes(t.mini_cmd_wait_cores) || last().includes(t.mini_error_later))
            throw new Error("Lost reconnect must wait for its own core: " + last());
        reportRead("cores", { cores: [{ id: 8 }] });
        if (reconnect.isConnected) throw new Error("Reconnect survived its core read");
        const toggle = { action: t.mini_strategy_toggle, target: "UNIT_01 · CORE_A", alwaysLabel: true };
        const expected = t.mini_cmd_late.replace("{action}", toggle.action).replace("{target}", toggle.target)
            .replace("{result}", t.mini_strategy_check);
        commandResult("/api/strategy/toggle", { core: 8, id: "77", on: true }, failure(0), toggle);
        reportRead("cores", { cores: [{ id: 8 }] });
        const strategy = (core, id) => ({ core, folders: [{ strategies: [{ id }] }] });
        reportRead("strategies", { cores: [strategy(8, "76"), strategy(9, "77")] });
        if (last() !== expected) throw new Error("unrelated read cleared a strategy result");
        reportRead("strategies", { cores: [strategy(8, "77")] });
        if (stack.textContent.includes(t.mini_strategy_check)) throw new Error("matching strategy did not settle unknown");
        commandResult("/api/core/switch", body, success, target);
    }, ASSET_BASE);
    await page.clock.fastForward(11000);
    await page.evaluate(async base => {
        const { reportRead } = await import(base + "/js/ui/cmd-line.js");
        reportRead("cores", { cores: [{ id: 8, trading: true }] });
        const t = window.telegramLabels;
        if (!document.querySelector("#cmd-status").textContent.includes(t.mini_core_timeout.replace("{state}", t.mini_settings_on)))
            throw new Error("An unchanged switch needs a timeout after ten seconds");
    }, ASSET_BASE);
}

/** Capture intermediate states before the next navigation or four-second dismissal. */
async function shellShot(p, name) {
    const { width, height } = p.viewportSize();
    const theme = await p.evaluate(() => window.Telegram.WebApp.colorScheme);
    await p.screenshot({ path: path.join(SHOTS_OUT, `shell-${name}-${width}x${height}-${theme}.png`) });
}

/** Release actual holds and intent checks after leaving the chart. The next read must still paint. */
async function shellTrade(p, t) {
    await openChartTab(p);
    for (const kind of ["refused", "intent", "late"]) {
        const intent = kind === "intent";
        const route = intent ? "**/api/chart/intent" : "**/api/panic";
        if (intent) await p.route("**/api/chart/cancel_buys", r => r.fulfill({ status: 504, json: {} }));
        let pending;
        await p.route(route, r => { pending = r; }, { times: 1 });
        const request = p.waitForRequest(route, { timeout: 6000 });
        const control = intent ? '[data-trade="cancel"]' : '[data-trade="panic"]';
        await p.waitForSelector(control + ":enabled");
        await pointerAt(p, control, "pointerdown", 7);
        await request;
        await pointerAt(p, control, "pointerup", 7);
        await nav(p, "report");
        if (kind === "late") await p.click("#app-more");
        await pending.fulfill(kind === "refused" ? { status: 503, json: { error: "unavailable" } }
            : { json: intent ? { state: "done", result: { ok: true } } : { ok: true } });
        await settle(p);
        await shellShot(p, "panic-" + kind);
        const line = await p.locator("#cmd-status").innerText();
        const words = kind === "refused" ? [t.mini_cmd_failed] : [t.mini_cmd_sent];
        if (kind === "late") words.push(t.mini_panic_sell, "XALPHAUSDT", "BinF1");
        if (words.some(w => !line.includes(w))) throw new Error(kind + " lost trade outcome " + line);
        if (kind === "late") await p.keyboard.press("Escape");
        await nav(p, "cores");
        await p.waitForSelector(".group-head:visible", { timeout: 3000 });
        await nav(p, "chart");
    }
    await p.click(".chart-more");
    if (await p.textContent("#sheet .chart-updated") === t.mini_more_no_read)
        throw new Error("Missing successful Chart read");
    const denial = p.waitForResponse(r => r.url().endsWith("/api/coin/ticks") && r.status() === 403);
    await p.route("**/api/coin/ticks", r => r.fulfill({ status: 403, json: {} }));
    await denial;
    // Access loss closes More and removes its privileged actions. A fresh sheet
    // must not expose the time of the discarded snapshot.
    await p.waitForSelector("#sheet", { state: "hidden" });
    await p.click(".chart-more");
    if (await p.textContent("#sheet .chart-updated") !== t.mini_more_no_read ||
        await p.locator('[data-shortcut="cores"], [data-shortcut="positions"]').count())
        throw new Error("More kept a clock or account actions after tick access was lost");
    await p.keyboard.press("Escape");
    await nav(p, "report");
    if (!await p.getAttribute("#app-updated", "title")) throw new Error("Chart denial erased Report time");
    await p.route("**/api/chart/market", r => r.fulfill({ status: 403, json: {} }));
    await nav(p, "chart");
    await p.click(".chart-more");
    await settle(p);
    if (await p.textContent("#sheet .chart-updated") !== t.mini_more_no_read)
        throw new Error("Denied Chart kept its last clock");
}

/** Keep two uncertain writes and the full window notice readable without covering the empty Chart picker. */
async function shellStack(p) {
    const issues = [];
    if (await p.evaluate(() => document.body.classList.contains("side-nav"))) {
        const row = p.locator("#report-body .report-section").first();
        const before = await row.boundingBox();
        await p.evaluate(async base => {
            const { showCmdLine } = await import(base + "/js/ui/cmd-line.js");
            window.dismissTestLine = showCmdLine(window.telegramLabels.mini_cmd_sent, "pos");
        }, ASSET_BASE);
        await settle(p);
        await shellShot(p, "rail");
        const after = await row.boundingBox();
        if (Math.abs(before.y - after.y) > 1) issues.push("Status shifted the Report list");
        await p.evaluate(() => window.dismissTestLine());
    }
    await nav(p, "deals");
    await p.click('[data-seg="orders"]');
    await openFirstGroup(p, "orders");
    await p.click(".order-row .chev");
    await p.route("**/api/orders", r => r.fulfill({ status: 500, json: {} }));
    for (const [action, endpoint] of [["cancel", "order/cancel"], ["danger", "panic"]]) {
        await p.route("**/api/" + endpoint, r => r.abort());
        await p.click(".order-actions .cmd-" + action);
        await p.waitForSelector(".sheet-outcomes .neg" + (action === "danger" ? ":nth-child(2)" : ""), { timeout: 3000 });
    }
    await settle(p);
    await shellShot(p, "order-both");
    if (await p.evaluate(() => document.body.classList.contains("side-nav"))) {
        for (const variant of ["stock", "safe", "long"]) {
            await p.evaluate(variant => {
                if (variant === "safe") {
                    for (const [side, value] of Object.entries({ top: 44, bottom: 21, left: 47, right: 47 }))
                        document.documentElement.style.setProperty("--tg-safe-area-inset-" + side, value + "px");
                }
                if (variant === "long") document.querySelector("#sheet .trade-meta").append(" / Example account".repeat(12));
            }, variant);
            await settle(p);
            const space = await p.evaluate(() => {
                const box = document.querySelector(".sheet-scroll").getBoundingClientRect();
                const chip = document.querySelector(".sheet-scroll .chart-chip").getBoundingClientRect();
                const buttons = document.querySelector(".order-actions").getBoundingClientRect();
                return { height: box.height, tap: chip.height, bottom: buttons.bottom };
            });
            await shellShot(p, "sheet-" + variant);
            if (space.height + 1 < space.tap || space.bottom > p.viewportSize().height - (variant === "stock" ? 0 : 21) + 1)
                issues.push(variant + " collapsed " + JSON.stringify(space));
            if (variant === "long") await p.evaluate(() => {
                for (const side of ["top", "bottom", "left", "right"]) document.documentElement.style.removeProperty("--tg-safe-area-inset-" + side);
                document.querySelector("#sheet .trade-meta").lastChild.remove();
            });
        }
        await settle(p);
    }
    const clipped = await p.evaluate(() => {
        const slot = document.querySelector(".sheet-outcomes");
        const box = slot.getBoundingClientRect();
        const latest = slot.lastElementChild.getBoundingClientRect();
        const actions = document.querySelector(".order-actions").getBoundingClientRect();
        if (latest.top < box.top - 1 || latest.bottom > box.bottom + 1 || box.bottom > actions.top + 1 || actions.bottom > innerHeight + 1) return true;
        slot.scrollTop = 0;
        return slot.firstElementChild.getBoundingClientRect().top < box.top - 1;
    });
    if (clipped) throw new Error("Unreachable write or controls in the order sheet");
    const viewport = p.viewportSize();
    await p.setViewportSize({ width: viewport.width + 2, height: viewport.height + 2 });
    await settle(p);
    if (await p.locator(".sheet-outcomes").evaluate(slot => slot.scrollTop > 1))
        issues.push("Resize moved the reader away from the earlier result");
    await p.setViewportSize(viewport);
    await p.focus("#sheet .sheet-close");
    await p.keyboard.press("Shift+Tab");
    if (!await p.evaluate(() => !!document.activeElement.closest("#sheet"))) issues.push("Shift+Tab escaped the sheet");
    await p.keyboard.press("Escape");
    await nav(p, "cores");
    await openFirstGroup(p, "cores");
    if (await p.evaluate(() => document.body.classList.contains("side-nav"))) {
        await p.click('section[data-tab="cores"] .core-row');
        await p.waitForSelector(".detail-actions .action-btn:not(.cmd-danger)");
        await p.locator(".detail-actions").scrollIntoViewIfNeeded();
        await settle(p);
    }
    await shellShot(p, "closed-both");
    const overlap = await p.evaluate(() => {
        if (!document.body.classList.contains("side-nav")) return false;
        const stack = document.querySelector(".cstack").getBoundingClientRect();
        return Array.from(document.querySelectorAll("button")).filter(b => {
            const r = b.getBoundingClientRect();
            return r.width && r.left < stack.right && r.right > stack.left && r.top < stack.bottom && r.bottom > stack.top;
        }).map(b => b.outerHTML.slice(0, 100)).join();
    });
    if (overlap) throw new Error("Closed-sheet feedback covers an active command " + overlap);
    for (const chart of [false, true]) {
        if (chart) await nav(p, "chart");
        await p.click(chart ? ".chart-more" : "#app-more");
        if (!chart) {
            await p.click("#app-fullscreen");
            await p.evaluate(() => window.previewScreen.fail("FAILED"));
        }
        await settle(p);
        await shellShot(p, chart ? "chart-both" : "more-both");
        const bad = await p.evaluate(() => {
            const list = document.getElementById("cmd-status");
            const box = list.getBoundingClientRect();
            const top = document.getElementById("sheet").getBoundingClientRect().top;
            const hit = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
            return list.childElementCount !== 2 || !list.contains(hit) || box.bottom > top + 1 || box.height < 40;
        });
        if (bad) throw new Error("Late outcomes obscured or cover More on " + (chart ? "Chart" : "Cores"));
        await p.keyboard.press("Escape");
    }
    await settle(p);
    await shellShot(p, "empty-feedback");
    const covered = await p.evaluate(() => {
        const box = document.querySelector(".cstack").getBoundingClientRect();
        const prompt = document.querySelector(".chart-screen.no-market .empty");
        const native = document.getElementById("fullscreen-status");
        if (!native.clientHeight || native.scrollHeight > native.clientHeight + 1)
            throw new Error(`Empty Chart fullscreen notice needs ${native.scrollHeight}px, has ${native.clientHeight}px`);
        const parts = [...prompt.children].filter(c => c.offsetWidth);
        return !parts.length || parts.some(c => {
            const r = c.getBoundingClientRect();
            return r.left < box.right && box.left < r.right && r.top < box.bottom && box.top < r.bottom;
        });
    });
    if (covered) issues.push("Feedback over the empty Chart");
    const picker = p.locator(".chart-screen.no-market .empty .retry");
    const withFeedback = await picker.boundingBox();
    await p.evaluate(async base => {
        const { reportRead, showScreenStatus } = await import(base + "/js/ui/cmd-line.js");
        reportRead("orders", { orders: [] });
        showScreenStatus("");
    }, ASSET_BASE);
    await settle(p);
    const quiet = await picker.boundingBox();
    if (Math.abs(withFeedback.y - quiet.y) > 1) issues.push("Dismissing feedback shifted the picker by " + (quiet.y - withFeedback.y));
    if (issues.length) throw new Error(issues.join(", "));
}

/** A chart write can outlive its tab. Only the matching Orders state retires lost Panic. */
async function shellWrites(p, t) {
    await openChartTab(p);
    const issues = [];
    for (const kind of ["minimum", "cancel", "checked", "unknown"]) {
        const panic = kind === "unknown";
        const order = kind === "minimum";
        const route = "**/api/" + (panic ? "panic" : order ? "chart/order" : "chart/cancel_buys");
        let pending;
        await p.route(route, r => { pending = r; }, { times: 1 });
        const sent = p.waitForRequest(route);
        if (order) {
            await p.evaluate(async base => {
                const { sendChartWrite } = await import(base + "/js/trade/order.js");
                sendChartWrite("/api/chart/order", { core: 2001, market: "XALPHAUSDT", side: "long", price: "0.07", usd: 1 });
            }, ASSET_BASE);
        } else {
            const control = panic ? '[data-trade="panic"]' : '[data-trade="cancel"]';
            await pointerAt(p, control, "pointerdown", 7);
            await sent;
            await pointerAt(p, control, "pointerup", 7);
        }
        await sent;
        await nav(p, "report");
        if (!order) await p.click("#app-more");
        const metadata = p.waitForResponse(r => r.url().endsWith("/api/chart/market") && r.ok(), { timeout: 8000 });
        if (panic) await pending.abort();
        else if (kind === "checked") {
            let check;
            await p.route("**/api/chart/intent", r => { check = r; }, { times: 1 });
            const poll = p.waitForRequest("**/api/chart/intent");
            await pending.fulfill({ status: 504, json: {} });
            await poll;
            await settle(p);
            await shellShot(p, "checking");
            const line = await p.innerText("#cmd-status");
            if (!line.includes("Cancel Buy") || !line.includes(t.mini_trade_checking)) issues.push("checking context");
            await check.fulfill({ json: { state: "done", result: { ok: true } } });
        } else await pending.fulfill({ json: order ? { ok: false, error: "refused", refusal: "below_minimum" } : { ok: true } });
        await metadata;
        await settle(p);
        await shellShot(p, "write-" + kind);
        const line = await p.innerText("#cmd-status");
        const required = [panic ? t.mini_panic_sell : "Cancel Buy", "XALPHAUSDT", "BinF1", panic ? t.mini_cmd_unknown : t.mini_cmd_sent];
        const words = order ? ["Long", "XALPHAUSDT", "BinF1", t.mini_cmd_below_minimum] : required;
        if (words.some(word => !line.includes(word)) || (order && line.includes("$"))) issues.push(kind + " -> " + line);
        if (!order) await p.keyboard.press("Escape");
        if (!panic) await nav(p, "chart");
    }
    await p.route("**/api/orders", r => r.fulfill({ json: {
        can_control: true, orders: [{ ...COIN_ORDER, panic_armed: true }]
    } }));
    await nav(p, "deals");
    await p.waitForSelector(".order-row .order-armed");
    await p.waitForSelector("#cmd-status:empty", { state: "attached", timeout: 4000 });
    if (issues.length) throw new Error(issues.join(", "));
}

/** Drive the real scroll owner in portrait, split landscape and folded landscape. */
async function scrollReport(p, y) {
    return p.evaluate(y => {
        const node = document.querySelector(".side-nav .report-lists:not(.folded) .report-list") ||
            document.getElementById("report-body");
        if (y != null) node.scrollTop = y;
        if (y && !node.scrollTop) throw new Error("The report did not scroll");
        return node.scrollTop;
    }, y);
}

/** Exercise clocks with and without cached data and measure the actual right pane. */
async function shellReads(p, t) {
    const issues = [];
    await p.waitForSelector("#report-body .hero");
    const initialPeriod = await p.getAttribute("#report-period .active", "data-period");
    let pending;
    await p.route("**/api/report", r => { pending = r; }, { times: 1 });
    await p.evaluate(async base => (await import(base + "/js/tabs/shell.js")).refreshCurrent(), ASSET_BASE);
    await p.waitForSelector("#app-updated.refreshing");
    await settle(p);
    await shellShot(p, "refresh");
    issues.push(...await p.evaluate(() => {
        const issues = [];
        const more = document.querySelector("#app-more").getBoundingClientRect();
        const summary = document.querySelector(".pane-summary").getBoundingClientRect();
        const row = document.querySelector(".app-header-row").getBoundingClientRect();
        if (document.body.classList.contains("side-nav") && (summary.top < more.bottom - 1 || summary.top < row.bottom - 1))
            issues.push("summary covered the refreshing header");
        const disc = getComputedStyle(document.getElementById("pull-refresh"));
        const dot = getComputedStyle(document.getElementById("app-updated"), "::before");
        const swatch = document.createElement("span");
        document.body.appendChild(swatch);
        const color = value => { swatch.style.color = value; return getComputedStyle(swatch).color; };
        if (disc.color !== color("var(--shell-link)") || disc.backgroundColor !== color("var(--shell-panel)")
            || disc.borderTopColor !== color("var(--shell-line)")) issues.push("disc colors");
        if (!dot.boxShadow.includes(color("color-mix(in srgb, var(--shell-link) 30%, transparent)"))) issues.push("refresh halo");
        swatch.remove();
        return issues;
    }));
    await pending.fulfill({ status: 500, json: {} });
    await p.waitForSelector(".stale-bar button");
    await p.click('[data-period="month"]');
    await p.waitForSelector(".day-table");
    await p.route("**/api/report", r => r.fulfill({ status: 500, json: {} }), { times: 1 });
    await p.clock.fastForward(46000);
    await p.waitForSelector(".stale-bar button");
    await p.route("**/api/report", r => { pending = r; }, { times: 1 });
    await p.click(".stale-bar button");
    await p.waitForSelector(".pull-refresh.spinning");
    await settle(p);
    await shellShot(p, "retry-top");
    await scrollReport(p, 500);
    await settle(p);
    await shellShot(p, "retry-scrolled-later");
    if (await p.evaluate(() => {
        const disc = document.getElementById("pull-refresh");
        const warning = document.querySelector(".stale-bar").getBoundingClientRect();
        return !document.querySelector("#app-updated.refreshing") || (disc.getClientRects().length &&
            disc.getBoundingClientRect().bottom > warning.top + 1 && getComputedStyle(disc).visibility !== "hidden");
    })) issues.push("scrolling a pending retry covered its warning");
    await pending.fulfill({ status: 500, json: {} });
    await p.waitForSelector(".pull-refresh.spinning", { state: "detached" });
    await p.route("**/api/report", r => { pending = r; }, { times: 1 });
    await p.click(".stale-bar button");
    await p.waitForSelector("#app-updated.refreshing");
    await settle(p);
    await shellShot(p, "retry-scrolled");
    if (await p.isVisible(".pull-refresh.spinning")) issues.push("spinner covered scrolled warning");
    await p.click("#app-more");
    await settle(p);
    await shellShot(p, "retry-modal");
    if (await p.evaluate(() => document.querySelector(".stale-bar").getBoundingClientRect().top < -1))
        issues.push("warning disappeared behind More");
    await p.keyboard.press("Escape");
    await pending.fulfill({ status: 500, json: {} });
    await scrollReport(p, 0);
    await p.route("**/api/report", r => r.fulfill({ status: 500, json: {} }));
    await p.click('[data-period="' + initialPeriod + '"]');
    await p.waitForSelector("#report-body .error");
    await p.click("#app-more");
    await settle(p);
    await shellShot(p, "returned-period");
    if (await p.getAttribute("#app-updated", "title") || await p.textContent(".chart-updated") !== t.mini_more_no_read)
        issues.push("discarded period still has a clock");
    await p.keyboard.press("Escape");
    await p.route("**/api/detects", r => r.fulfill({ status: 500, json: {} }));
    await nav(p, "detects");
    await p.waitForSelector("section:not([hidden]) .error");
    await shellShot(p, "center-error");
    if (await p.evaluate(() => {
        if (!document.body.classList.contains("side-nav")) return false;
        const box = document.querySelector('section:not([hidden]) .error');
        const center = (box.firstElementChild.getBoundingClientRect().top + box.lastElementChild.getBoundingClientRect().bottom) / 2;
        return Math.abs(center - innerHeight / 2) > 2;
    })) issues.push("error off center");
    if (issues.length) throw new Error(issues.join(", "));
}

/** A held list shows its real age and is asked for again soon; its age alone never repaints it. */
async function heldTrades(p) {
    const asks = [];
    const body = fixture("trades");
    let age = 90000;
    await p.route("**/api/trades", r => { asks.push(age); return r.fulfill({ json: { ...body, age_ms: age } }); });
    const answered = n => p.waitForFunction(() => !document.querySelector("#app-updated.refreshing"))
        .then(() => { if (asks.length !== n) throw new Error("asked " + asks.length + " times, expected " + n); });
    await nav(p, "deals");
    await p.click('[data-seg="trades"]');
    await p.waitForSelector('section[data-tab="trades"] .trade-row');
    await settle(p);
    await answered(1);
    const shown = await p.textContent("#app-updated .num");
    if (!/^1\D/.test(shown)) throw new Error("a 90 s old list says " + shown);
    await p.evaluate(() => { document.querySelector('section[data-tab="trades"] .trade-row').heldMark = true; });
    const marked = () => p.evaluate(() => !!document.querySelector('section[data-tab="trades"] .trade-row').heldMark);
    age = 0;
    await p.clock.fastForward(2100);
    await settle(p);
    await answered(2);
    if (!await marked()) throw new Error("the same rows were painted again for a new age");
    if (await p.locator("#app-updated.overdue").count()) throw new Error("the fresh list still looks overdue");
    // A fresh answer goes back to the tab's own pace.
    await p.clock.fastForward(5000);
    await settle(p);
    await answered(2);
    await p.clock.fastForward(11000);
    await settle(p);
    await answered(3);
}

/** A lost chart write can start checking before its user ever leaves the chart. */
async function shellIntent(p, t) {
    await openChartTab(p);
    const issues = [];
    await p.route("**/api/chart/cancel_buys", r => r.fulfill({ status: 504, json: {} }));
    for (const covered of [false, true]) {
        let reply;
        const poll = p.waitForRequest("**/api/chart/intent", { timeout: 10000 });
        await p.route("**/api/chart/intent", r => { reply = r; }, { times: 1 });
        const control = '[data-trade="cancel"]';
        await p.waitForSelector(control + ":enabled");
        await pointerAt(p, control, "pointerdown", 7);
        await p.waitForSelector("[data-trade-checking]");
        await pointerAt(p, control, "pointerup", 7);
        await poll;
        await settle(p);
        if (await p.locator("#cmd-status .warn").count()) issues.push("duplicate on Chart");
        if (!covered) await shellShot(p, "checking-chart");
        await nav(p, "report");
        for (const more of [false, true]) {
            if (more) await p.click("#app-more");
            await settle(p);
            const state = more ? "more" : "report";
            if (!covered) await shellShot(p, "checking-" + state);
            const lines = await p.locator("#cmd-status .warn").allTextContents();
            if (lines.length !== 1 || [t.mini_trade_checking, "Cancel Buy", "XALPHAUSDT", "BinF1"].some(word => !lines[0].includes(word)))
                issues.push("lost check on " + state);
        }
        if (covered) {
            await p.keyboard.press("Escape");
            // Reads share a serial transport with intent polls. Allow a full snapshot
            // between two polls instead of inspecting the previous cached Orders DOM.
            const read = p.waitForResponse(r => r.url().endsWith("/api/orders") && r.ok());
            const next = p.waitForRequest("**/api/chart/intent", { timeout: 8000 });
            await p.route("**/api/chart/intent", r => { reply = r; }, { times: 1 });
            await reply.fulfill({ json: { state: "pending" } });
            await nav(p, "deals");
            await read;
            await p.waitForSelector("#app-updated.fresh");
            await nav(p, "report");
            await next;
            if (await p.locator("#cmd-status .warn").count()) issues.push("covered check returned");
            await nav(p, "chart");
            await shellShot(p, "covered-lock");
            if (!await p.isVisible("[data-trade-checking]") || !await p.isDisabled('[data-trade="cancel"]'))
                issues.push("covered intent lost its Chart lock explanation");
            await nav(p, "report");
            if (await p.locator("#cmd-status .warn").count()) issues.push("covered check escaped Chart");
        }
        await reply.fulfill({ json: { state: "done", result: { ok: true } } });
        await settle(p);
        if (await p.locator("#cmd-status .warn").count() || !(await p.innerText("#cmd-status")).includes(t.mini_cmd_sent))
            issues.push("definitive result did not replace check");
        if (!covered) {
            await shellShot(p, "done-more");
            await p.keyboard.press("Escape");
            await nav(p, "chart");
        }
    }
    if (issues.length) throw new Error(issues.join(", "));
}

/** Real navigation hit tests with synthetic Telegram insets and two unresolved actions. */
async function shellRail(p, t) {
    await p.waitForSelector("#report-body .hero");
    const issues = [];
    const landscape = await p.evaluate(() => document.body.classList.contains("side-nav"));
    if (landscape) await p.evaluate(() => {
        for (const [edge, px] of Object.entries({ top: 44, bottom: 21, left: 47, right: 47 }))
            document.documentElement.style.setProperty("--tg-safe-area-inset-" + edge, px + "px");
    });
    await settle(p);
    await shellShot(p, "period-insets");
    const clipped = await p.evaluate(() => Array.from(document.querySelectorAll("#report-period button")).filter(b => {
        const text = document.createRange();
        text.selectNodeContents(b);
        const box = b.getBoundingClientRect();
        const label = text.getBoundingClientRect();
        return label.left < box.left - 1 || label.right > box.right + 1 || box.height < previewTap;
    }).map(b => b.textContent));
    if (clipped.length) issues.push("overlapping periods " + clipped);
    for (const both of [false, true]) {
        if (both) await p.evaluate(async base => {
            const { showCmdLine } = await import(base + "/js/ui/cmd-line.js");
            for (const action of ["mini_cmd_cancel_order", "mini_panic_sell"])
                showCmdLine(window.telegramLabels.mini_cmd_unknown, "neg", { detail: window.telegramLabels[action], until: () => false });
        }, ASSET_BASE);
        await p.click("#app-more");
        await p.click("#app-fullscreen");
        await p.evaluate(() => window.previewScreen.fail("FAILED"));
        await p.keyboard.press("Escape");
        await settle(p);
        await shellShot(p, both ? "rail-native-safe" : "native-only");
        if (!(await p.textContent("#fullscreen-status")).includes(t.mini_fullscreen_failed)) issues.push("no native error");
        issues.push(...await p.evaluate(both => {
            const problems = [];
            const stack = document.querySelector(".cstack");
            const box = stack.getBoundingClientRect();
            const nav = document.getElementById("app-nav").getBoundingClientRect();
            const periods = document.getElementById("report-period").getBoundingClientRect();
            const report = document.getElementById("report-body").getBoundingClientRect();
            const inRail = box.left < nav.right - 1;
            if (box.height < previewTap || box.bottom > innerHeight + 1 || (inRail && box.bottom > nav.top + 1) ||
                (box.left < periods.right && box.top < periods.bottom - 1) ||
                (!inRail && box.top < report.bottom - 1))
                problems.push("feedback overlaps controls or report " + JSON.stringify(box));
            const native = document.getElementById("fullscreen-status").getBoundingClientRect();
            if (native.height <= box.height && (native.top < box.top - 1 || native.bottom > box.bottom + 1))
                problems.push("new native reply was not revealed");
            for (const b of document.querySelectorAll("#app-nav button")) {
                const r = b.getBoundingClientRect();
                for (const y of [r.top + 2, r.top + r.height / 2, r.bottom - 2]) {
                    if (!b.contains(document.elementFromPoint(r.left + r.width / 2, y))) problems.push("blocked nav " + b.dataset.tab);
                }
            }
            if (both && !document.getElementById("cmd-status").clientHeight) problems.push("collapsed commands");
            for (const row of stack.querySelectorAll(".cmd-status")) {
                for (const end of [false, true]) {
                    row.scrollIntoView({ block: end ? "end" : "start" });
                    const r = row.getBoundingClientRect();
                    if (end ? r.bottom > box.bottom + 1 : r.top < box.top - 1) problems.push("unreachable row " + row.textContent);
                }
            }
            return problems;
        }, both));
    }
    // A native failure can still be active when another sheet replaces More.
    await p.evaluate(async base => {
        const { chartSheet } = await import(base + "/js/ui/sheet.js");
        chartSheet(window.telegramLabels.mini_trade_lev, () => {});
    }, ASSET_BASE);
    await settle(p);
    await shellShot(p, "native-modal");
    const styles = await p.evaluate(() => {
        const native = getComputedStyle(document.getElementById("fullscreen-status"));
        const command = getComputedStyle(document.querySelector("#cmd-status .cmd-status"));
        return [native.fontSize, command.fontSize, native.paddingTop, command.paddingTop];
    });
    if (styles[0] !== styles[1] || styles[2] !== styles[3]) issues.push("rail styles in a modal " + styles);
    if (issues.length) throw new Error(issues.join(", "));
}

/** Collect contrast on resolved, composited backgrounds, including translucent selections. */
function contrastReader(p, samples) {
    /** Paint each ancestor down to the actual control before computing relative luminance. */
    return async function measure(selectors) {
        samples.push(...await p.evaluate(selectors => {
            const ctx = document.createElement("canvas").getContext("2d", { willReadFrequently: true });
            const paint = color => { ctx.fillStyle = color; ctx.fillRect(0, 0, 1, 1); };
            const luminance = () => {
                const channels = [...ctx.getImageData(0, 0, 1, 1).data].slice(0, 3).map(v => {
                    const x = v / 255;
                    return x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4;
                });
                return channels[0] * 0.2126 + channels[1] * 0.7152 + channels[2] * 0.0722;
            };
            return selectors.map(selector => {
                const [query, pseudo] = selector.split("::");
                const element = document.querySelector(query);
                if (!element?.getClientRects().length) throw new Error("Missing contrast sample " + selector);
                const layers = [];
                for (let n = element; n; n = n.parentElement) layers.unshift(getComputedStyle(n).backgroundColor);
                ctx.clearRect(0, 0, 1, 1);
                layers.forEach(paint);
                const bg = luminance();
                paint(getComputedStyle(element, pseudo ? "::" + pseudo : null).color);
                const fg = luminance();
                return [selector, (Math.max(fg, bg) + 0.05) / (Math.min(fg, bg) + 0.05)];
            });
        }, selectors));
    };
}

/** Use the same AA threshold for individual screens and the full navigation sweep. */
function assertContrast(samples) {
    const failed = samples.filter(([, ratio]) => ratio < 4.5);
    if (failed.length) throw new Error("Below 4.5:1 " + JSON.stringify(failed));
}

/** Measure controls already on screen without navigating away from their fixture. */
async function screenContrast(p, selectors) {
    const samples = [];
    await contrastReader(p, samples)(selectors);
    assertContrast(samples);
}

/** Apply the phone safe areas before measuring the available landscape pane. */
async function phoneInsets(p) {
    const inline = await p.evaluate(() => {
        if (!document.body.classList.contains("side-nav")) return false;
        for (const [edge, px] of Object.entries({ top: 44, bottom: 21, left: 47, right: 47 }))
            document.documentElement.style.setProperty("--tg-safe-area-inset-" + edge, px + "px");
        return true;
    });
    if (inline) await settle(p);
    return inline;
}

/** Measure controls on the real tabs after navigation. */
async function shellContrast(p) {
    const samples = [];
    const measure = contrastReader(p, samples);
    await p.waitForSelector("#report-body .hero");
    await measure(["#app-nav button.active", "#report-period button.active", "#report-period button:not(.active)"]);
    await nav(p, "settings");
    await p.waitForSelector(".settings-category");
    await shellShot(p, "contrast-settings");
    await measure(["#app-more.active", ".settings-category-title", ".settings-choice.on .settings-label"]);
    await p.click('[data-settings-category="notifications"]');
    await p.click('[data-settings-card="trades"] [role=switch]');
    await measure([".settings-chips .on", ".settings-save"]);
    await nav(p, "strategies");
    await openFirstGroup(p, "strategies");
    await measure([".strategy-run", ".strategy-run.cmd-danger", ".strategy-tools .text-btn", ".strategy-open"]);
    await nav(p, "deals");
    await p.click('[data-seg="orders"]');
    await openFirstGroup(p, "orders");
    await p.click(".order-row .chev");
    await p.waitForSelector(".chart-actions .cmd-danger:enabled");
    await settle(p);
    await measure([".order-row .order-side.pos", ".order-row .order-side.neg", "#sheet .cmd-danger:enabled",
        "#sheet .chart-chip.on:not(.chart-follow)", "#sheet .chart-follow.on", "#sheet .chart-chip:not(.on)"]);
    if (await p.isVisible(".order-details-toggle")) {
        await measure(["#sheet .compact-core"]);
        await p.click(".order-details-toggle");
    }
    await measure(["#sheet .trade-meta", "#sheet .trade-meta .name-part", "#sheet .trade-when"]);
    await p.keyboard.press("Escape");
    await nav(p, "detects");
    await p.waitForSelector(".detect-kind");
    await measure([".detect-kind"]);
    await nav(p, "cores");
    await p.waitForSelector(".core-attention");
    await measure([".core-attention", ".core-attention span span"]);
    console.log("Contrast", await p.evaluate(() => window.Telegram.WebApp.colorScheme), JSON.stringify(samples));
    assertContrast(samples);
}

/** Capture both tabs using the real navigation and controls, including narrow pane layouts. */
async function preferenceFrames(p, t) {
    const { width, height } = p.viewportSize();
    const theme = await p.evaluate(() => window.Telegram.WebApp.colorScheme);
    /** Check visible targets inside each independent scroll container, including offscreen rows. */
    async function frame(name) {
        await settle(p);
        const issues = await p.evaluate(width => {
            const bad = [];
            if (innerWidth !== width || document.documentElement.scrollWidth > width) bad.push("viewport");
            for (const host of document.querySelectorAll('section[data-tab="settings"], section[data-tab="strategies"], .strategy-sheet')) {
                if (!host.getClientRects().length) continue;
                for (const el of host.querySelectorAll('input, textarea, select, button, [role=separator]')) {
                    if (!el.getClientRects().length) continue;
                    const box = el.getBoundingClientRect();
                    if (box.width < previewTap - 0.01 || box.height < previewTap - 0.01 || box.right > width + 1 || box.left < -1 ||
                        (el.matches("button, textarea") && el.scrollWidth > el.clientWidth + 1)) {
                        bad.push([el.className, box.width, box.height, box.right, el.scrollWidth]);
                    }
                }
            }
            return bad;
        }, width);
        await p.screenshot({ path: path.join(SHOTS_OUT, name + "-" + width + "x" + height + "-" + theme + ".png") });
        if (issues.length) throw new Error(name + " targets: " + JSON.stringify(issues.slice(0, 5)));
    }
    await nav(p, "settings");
    await frame("preferences-root");
    await p.click("#app-more");
    if (await p.isVisible('[data-shortcut="settings"]')) throw new Error("recursive settings shortcut");
    await frame("preferences-more");
    await p.keyboard.press("Escape");
    for (const id of ["detects", "chart", "notifications"]) {
        await p.click('[data-settings-category="' + id + '"]');
        await frame("preferences-" + id);
        if (id === "notifications") break;
        if (id === "chart") {
            await p.locator('[data-settings="chart-span:600000"]').scrollIntoViewIfNeeded();
            await frame("preferences-chart-end");
        }
        if (!await p.isVisible(".settings-menu")) await p.evaluate(() => window.previewBack());
    }
    await p.click('[data-settings-card="trades"] [role=switch]');
    await p.click('[data-settings="scope-only"]');
    await p.click('[data-settings-core="1"]');
    await p.fill("[data-settings-search]", "Beta");
    await frame("preferences-filtered");
    await p.fill('[data-settings="min-volume"]', "0." + "0".repeat(49) + "1");
    await frame("preferences-long");
    await p.fill('[data-settings="profit"]', "-1");
    await frame("preferences-invalid");
    await nav(p, "strategies");
    await openFirstGroup(p, "strategies");
    await frame("tree-open");
    await p.locator(".strategy-open").first().click();
    await p.waitForSelector(".strategy-form");
    await p.fill('[aria-label="OrderSize"]', "75");
    await frame("editor-draft");
    await p.fill(".strategy-editor-search", "size");
    await frame("editor-search");
    const note = await p.locator(".strategy-sec-note").first().textContent();
    if (!note.includes(t.mini_editor_found.replace("{n}", "1").replace("{total}", "5"))) throw new Error(note);
    await p.fill(".strategy-editor-search", "xyz");
    await frame("editor-no-match");
    await p.click(".strategy-editor-tools .settings-search button");
    await p.click(".sheet-head .sheet-close");
    await p.click(".strategy-tools .text-btn");
    await p.locator(".strategy-pick").first().check();
    await frame("tree-selecting");
    await p.locator(".strategy-folder .strategy-pick").first().check();
    await p.click(".strategy-edit-picked");
    await p.waitForSelector(".strategy-form");
    await frame("editor-group");
    await p.click(".strategy-field-empty");
    await frame("editor-empty");
    const empty = await p.locator(".strategy-field-pair small").textContent();
    if (!empty.includes("3") || await p.locator('[aria-label="StrategyName"]').count()) throw new Error("unsafe group editor");
    await p.click(".sheet-head .sheet-close");
    const grip = p.locator("section[data-tab=strategies] .settings-divider");
    if (await grip.isVisible()) {
        await grip.press("End");
        await frame("tree-wide");
        await grip.press("Home");
        await frame("tree-narrow");
    }
}

/** Capture the grouped lists and exercise their commands through the actual request queue. */
async function listScreens(p, t) {
    /** Check actual hit targets and numeric overflow before saving each state. */
    async function shot(name) {
        const issues = await p.evaluate(() => {
            const issues = [];
            for (const root of document.querySelectorAll("section[data-tab]:not([hidden]), #sheet:not([hidden])")) {
                for (const node of root.querySelectorAll("button, [role=button], [role=separator], .num, .split-list, .split-detail, .sheet-scroll")) {
                    if (!node.getClientRects().length) continue;
                    const r = previewTarget(node);
                    if (node.matches("button, [role=button], [role=separator]") && (r.width < previewTap - 0.01 || r.height < previewTap - 0.01))
                        issues.push(node.className + " " + r.width + "x" + r.height);
                    if (node.clientWidth && node.scrollWidth > node.clientWidth + 1)
                        issues.push(node.className + " overflows " + node.scrollWidth + "/" + node.clientWidth);
                }
            }
            return issues;
        });
        if (issues.length) throw new Error(name + ": " + issues.slice(0, 5).join(", "));
        await shellShot(p, "lists-" + name);
    }
    await nav(p, "cores");
    if (!await p.isVisible(".core-attention")) throw new Error("Missing unhealthy core link");
    if (!(await p.textContent(".core-attention")).includes(t.mini_core_disconnected.toLowerCase()))
        throw new Error("The attention shortcut must explain the failure");
    await shot("masked");
    const mass = p.waitForRequest("**/api/cores/switch");
    await p.click(".mass-pair .cmd-danger");
    const group = (await mass).postDataJSON();
    if (group.on !== false || group.switch !== "trading" || group.cores.length !== fixture("cores").cores.length)
        throw new Error("Mass switch scope must include every core");
    await p.waitForSelector(".mass-actions .core-outcomes .warn");
    await shot("mass");
    await p.click(".eye-btn");
    await openFirstGroup(p, "cores");
    await p.click(".coin-chev");
    await shot("coins");
    await p.click(".core-row");
    await p.waitForSelector(".detail-switch");
    await shot("core");
    const request = p.waitForRequest("**/api/core/switch");
    await p.click('.detail-switch button[aria-pressed="false"]');
    const sent = (await request).postDataJSON();
    if (sent.core !== 1001 || sent.switch !== "trading" || sent.on !== false) throw new Error("Wrong switch target");
    await p.waitForSelector(".core-outcomes .pending");
    await shot("switch");
    await p.waitForFunction(() => document.querySelector(".detail-switch button:last-child").getAttribute("aria-pressed") === "true");
    if (!(await p.innerText(".detail-controls .core-outcomes")).includes(t.mini_settings_off)) throw new Error("Unconfirmed switch");
    await shot("switched");
    await p.click(".detail-actions .cmd-danger");
    await p.waitForSelector(".detail-controls .core-outcomes .neg");
    if (!(await p.innerText(".detail-controls .core-outcomes")).includes(t.mini_cancel_partial)) throw new Error("Missing partial cancellation");
    await shot("partial");
    await p.click(".detail-actions .cmd:not(.cmd-danger)");
    await p.waitForFunction(text => document.querySelector(".detail-controls .core-outcomes").textContent.includes(text), t.mini_cmd_wait_core);
    await shot("reconnect");
    await p.waitForSelector(".detail-controls .core-outcomes:empty", { state: "attached" });
    await nav(p, "deals");
    await p.click('[data-seg="orders"]');
    await p.waitForSelector(".order-row");
    if (await p.locator('section[data-tab="orders"] .group-head[aria-expanded="true"]').count() < 2)
        throw new Error("Order groups must open on first visit");
    await shot("orders");
    await p.click(".order-row .chev");
    await p.waitForSelector(".chart-wrap[data-ticks]");
    await settle(p);
    await shot("order");
    const trail = await p.evaluate(() => ({
        text: document.querySelector("#sheet canvas").previewFrame.texts.some(x => x.label === "2.4270"),
        dotted: [...document.querySelectorAll("#sheet .chart-legend i")].some(i => getComputedStyle(i).borderTopStyle === "dotted"),
    }));
    if (!trail.text || !trail.dotted) throw new Error("Missing trailing take: " + JSON.stringify(trail));
    const facts = await p.locator("#sheet .chart-details .row").allTextContents();
    if (!facts.some(row => row.includes(t.mini_chart_trail_take) && row.includes("2.4270")) ||
        !facts.some(row => row.includes(t.mini_trade_entry) && /\d\d:\d\d:\d\d/.test(row)) ||
        facts.some(row => row.includes(t.mini_chart_now) && row.includes("%")) || await p.textContent("#sheet .chart-provenance"))
        throw new Error("Incomplete or repeated live facts: " + JSON.stringify(facts));
    const grip = p.locator('section[data-tab="orders"] .list-grip');
    if (await grip.isVisible()) {
        const reachable = await grip.evaluate(g => {
            const box = g.getBoundingClientRect();
            return [0.5, 43.5].every(offset => document.elementFromPoint(box.left + offset, box.top + box.height / 2) === g);
        });
        if (!reachable) throw new Error("The sheet or list stole part of the 44px drag target");
        const before = await grip.getAttribute("aria-valuenow");
        await grip.press("ArrowLeft");
        if (+await grip.getAttribute("aria-valuenow") !== +before - 10) throw new Error("Keyboard resize failed");
        await p.click("#app-more");
        await p.keyboard.press("Escape");
        await p.waitForSelector("#sheet .chart-wrap[data-ticks]");
        if (!await p.isVisible(".order-row.selected-row")) throw new Error("More lost the selected order");
    }
    if (await p.isVisible(".order-details-toggle")) {
        await p.click(".order-details-toggle");
        if (await p.isVisible("#sheet .chart-area")) throw new Error("Order plot covered the detail rows");
        await shot("details");
        await p.click(".order-details-toggle");
    }
    await p.click(".order-actions .cmd-danger");
    await p.waitForSelector(".sheet-outcomes .pos");
    if (!(await p.innerText(".sheet-outcomes")).includes(t.mini_panic_armed)) throw new Error("Missing armed reply");
    await shot("armed");
    await p.click(".order-actions .cmd-cancel");
    await p.waitForSelector(".sheet-outcomes .neg");
    if (!(await p.innerText(".sheet-outcomes")).includes(t.mini_cmd_not_found)) throw new Error("Missing not_found");
    await shot("gone");
    await p.keyboard.press("Escape");
    await p.route("**/api/detects", route => route.fulfill({ status: 504, json: {} }));
    await nav(p, "detects");
    await p.waitForSelector(".auto-note");
    if (await p.textContent(".auto-note") !== t.mini_error_auto_note) throw new Error("No automatic retry notice");
    await shot("detect-retry");
    await p.unroute("**/api/detects");
    await p.click(".retry");
    const expand = p.locator(".detect-more:visible").first();
    await expand.waitFor();
    await shot("detects");
    await expand.click();
    if (!await p.isVisible('.detect-more[aria-expanded="true"]')) throw new Error("Missing disclosure");
}

/** Reflect the switch on the next poll and delay reconnect confirmation independently. */
function listReplies() {
    const cores = fixture("cores");
    const orders = fixture("orders");
    const detects = fixture("detects");
    let reconnect = false;
    return {
        "/api/cores": () => ({ body: cores, delay: reconnect ? 900 : 0 }),
        "/api/cores/switch": { ok: false, requested: cores.cores.length, sent: cores.cores.length - 2, already: 1, offline: 1 },
        "/api/core/switch": raw => {
            cores.cores[0].trading = JSON.parse(raw).on;
            return { body: OK, delay: 500 };
        },
        "/api/core/cancel_all": { ok: false, error: "unavailable" },
        "/api/core/reconnect": () => { reconnect = true; return { body: OK }; },
        "/api/orders": orders,
        "/api/order/ticks": liveFeed({ trail: 2.427 }),
        "/api/order/cancel": { ok: false, error: "not_found" },
        "/api/panic": () => {
            orders.orders[0].panic_armed = true;
            return { body: { ok: true, armed: true } };
        },
        "/api/detects": () => {
            const now = Date.now();
            return { body: { ...detects, now_ms: now, detects: detects.detects.map((d, i) => ({
                ...d, time_ms: now - 1000 * (i + 1), ttl_ms: 60000,
                text: i ? d.text : "ALPHA ".repeat(33), market: i ? d.market : ""
            })) } };
        },
    };
}

/** Validate terminal and viewer states against changing snapshots of the same selected order. */
async function listStates(p, t) {
    const orders = { orders: [CHART_ORDER], can_control: true };
    const feed = liveFeed({ mode: "stale" });
    let mode = "stale";
    await p.route("**/api/orders", route => route.fulfill({ json: orders }));
    await p.route("**/api/order/ticks", route => {
        const { body } = feed(route.request().postData());
        if (mode === "denied") return route.fulfill({ status: 403, json: {} });
        return route.fulfill({ json: { ...body, state: mode } });
    });
    await openChartOrder(p);
    await p.waitForSelector("#sheet .live-tag.stale");
    if (await p.locator('section[data-tab="orders"] .group-head').count()) throw new Error("Repeated single-core total");
    await shellShot(p, "lists-stale-tick");
    orders.can_control = false;
    await p.waitForFunction(text => document.querySelector(".order-scope")?.textContent === text, t.mini_view_only);
    if (await p.locator("#sheet .order-actions button").count()) throw new Error("Actions after permission loss");
    await shellShot(p, "lists-viewer");
    orders.can_control = true;
    await p.waitForSelector("#sheet .order-actions button");
    mode = "closing";
    await p.waitForSelector("#sheet .chart-banner");
    if (await p.locator("#sheet .order-actions button").count()) throw new Error("Closing left commands available");
    await shellShot(p, "lists-closing");
    if (await p.isVisible('section[data-tab="orders"] .list-grip')) {
        await p.click("#app-more");
        await p.keyboard.press("Escape");
        await p.waitForSelector("#sheet .chart-banner");
        if (await p.locator("#sheet .order-actions button").count()) throw new Error("More revived a closing order");
    }
    mode = "closed";
    const late = t.mini_chart_closing_late + " " + t.mini_trade_if_closed;
    await p.waitForFunction(text => document.querySelector("#sheet .chart-banner").textContent === text, late);
    await p.waitForSelector("#sheet .order-closed");
    if (await p.isVisible('section[data-tab="orders"] .list-grip')) {
        await p.click("#app-more");
        await p.keyboard.press("Escape");
        await p.waitForSelector("#sheet .order-closed");
        await p.waitForSelector("#sheet .chart-wrap[data-ticks]");
        if (await p.textContent("#sheet .chart-banner") !== late) throw new Error("More lost the frozen reply");
    }
    await shellShot(p, "lists-no-result");
    await p.click("#sheet .order-closed");
    await p.waitForSelector('[data-seg="trades"][aria-pressed="true"]');
    mode = "denied";
    await p.click('[data-seg="orders"]');
    await p.click(".order-row");
    await p.waitForSelector("#sheet .chart-state-title");
    if (await p.locator("#sheet .order-actions, #sheet .chart-retry, #sheet .chart-details .num, #sheet .hero-value").count())
        throw new Error("Denied tape left sensitive numbers, a retry or commands");
    await shellShot(p, "lists-denied");
    await p.keyboard.press("Escape");
    mode = "stale";
    orders.orders = [{ ...CHART_ORDER, market: "" }];
    await p.waitForSelector(".order-row:not(:has(.coin-btn))");
    await p.click(".order-row");
    if (!await p.isVisible("#sheet .cmd-cancel") || await p.isVisible("#sheet .cmd-danger, #sheet .order-chart"))
        throw new Error("Marketless order should only offer cancellation");
    await settle(p);
}

/** Each empty list explains the next step without a second refresh control. */
async function listEmpty(p, t) {
    const issues = [];
    /** Save the actual owner/viewer state before inspecting its accessible content. */
    async function check(tab, title, note) {
        const pane = p.locator("section[data-tab=" + tab + "] .empty");
        await pane.waitFor();
        await shellShot(p, "empty-" + tab + (note ? "-owner" : "-viewer"));
        if (!await pane.locator("svg path").count() || !await pane.locator("h3").count() ||
            await pane.locator("h3").textContent() !== title || await pane.locator("button").count() ||
            (note && !await pane.locator("p").count()) || (!note && await pane.locator("p").count())) issues.push(tab + " " + title);
    }
    await p.route("**/api/orders", route => route.fulfill({ json: { orders: [] } }));
    await nav(p, "deals");
    await p.click('[data-seg="orders"]');
    await check("orders", t.mini_empty_orders, true);
    let owner = true;
    await p.route("**/api/cores", route => route.fulfill({ json: { cores: [], can_control: owner } }));
    await nav(p, "cores");
    await check("cores", t.mini_empty_cores, true);
    owner = false;
    await p.waitForFunction(text => document.querySelector("section[data-tab=cores]").textContent.includes(text), t.mini_no_grants);
    await check("cores", t.mini_no_grants, false);
    await p.route("**/api/detects", route => route.fulfill({ json: { detects: [], now_ms: Date.now() } }));
    await nav(p, "detects");
    await check("detects", t.mini_empty_detects, true);
    if (issues.length) throw new Error("Missing headings or guidance " + issues.join(", "));
}

/** Keep the owner's scope, coin disclosure and pending command tied to their own targets. */
async function listCores(p, t) {
    const issues = [];
    const data = fixture("cores");
    let failed = false, writes = 0;
    await p.route("**/api/cores", route => route.fulfill(failed ? { status: 500, json: {} } : { json: data }));
    await p.route("**/api/core/*", route => { writes++; return route.abort(); });
    await nav(p, "cores");
    await p.waitForSelector(".core-attention");
    const samples = [];
    await contrastReader(p, samples)([".core-attention"]);
    console.log("Attention", JSON.stringify(samples));
    if (samples[0][1] < 4.5 || !await p.$(".core-attention svg")) issues.push("attention contrast or icon");
    if (!await p.$(".cores-hero .core-today + .hero-sub .badge") ||
        !await p.$(".mass-group + .core-outcomes + .mass-scope") ||
        !await p.$(".mass-actions + .section-label") ||
        !(await p.textContent(".mass-title")).includes(String(data.cores.length))) issues.push("summary order or scope");
    await openFirstGroup(p, "cores");
    await p.click(".coin-chev");
    await p.click(".core-row");
    await shellShot(p, "cores-selected");
    if (await p.$(".core-overview .coin-list, .core-overview .coin-chev") ||
        !await p.$(".split-list .coin-list") ||
        !(await p.textContent(".core-overview")).includes(data.cores[0].coins[0].coin)) issues.push("duplicate or missing coins");
    if (await p.isVisible(".list-grip") && !await p.isVisible(".split-list .mass-actions")) issues.push("global actions lost");
    await p.click(".detail-actions .cmd-danger");
    await p.waitForSelector(".detail-controls .neg, #cmd-status .neg");
    await p.waitForSelector(".detail-controls");
    await p.evaluate(() => window.previewBack());
    await p.click(".core-row[data-core='1002']");
    const receipt = p.locator("#cmd-status .neg").first();
    await receipt.waitFor();
    await settle(p);
    await shellShot(p, "cores-late");
    if (!await receipt.evaluate(n => n.matches("button, [role=button]") && n.tabIndex === 0 && n.offsetHeight >= previewTap)) issues.push("inaccessible receipt");
    await receipt.click();
    if (!await p.$(".split-detail[data-core='1001']") || writes !== 1) issues.push("wrong target or replay");
    failed = true;
    await p.click('.detail-switch button[aria-pressed="false"]:enabled');
    await p.waitForSelector(".stale-bar, section[data-tab=cores] .error");
    await shellShot(p, "cores-lost");
    const result = await p.textContent(".detail-controls .neg:last-child, #cmd-status .neg:last-child");
    if (![t.mini_cmd_unknown_core, t.mini_cmd_wait_cores, data.cores[0].name].every(part => result.includes(part)))
        issues.push("missing switch context");
    if (!await p.isVisible(".detail-controls") || !await p.isVisible(".stale-bar button") ||
        !await p.getAttribute("#app-updated", "title")) issues.push("lost snapshot after switch");
    failed = false;
    await p.click(".stale-bar button, section[data-tab=cores] .retry");
    await p.waitForFunction(text => !Array.from(document.querySelectorAll(".cmd-status")).some(n => n.textContent.includes(text)), t.mini_cmd_unknown_core);
    if (issues.length) throw new Error(issues.join(", "));
}

/** Separate a missing route, unreadable reply, expired snapshot and filter shortcut. */
async function listDetects(p, t) {
    const issues = [];
    let status = 404;
    let release;
    const afterExpiry = new Promise(resolve => { release = resolve; });
    await p.route("**/api/detects", async route => {
        if (status === "late") {
            await afterExpiry;
            return route.fulfill({ status: 500, json: {} });
        }
        if (status !== 200) return route.fulfill({ status, json: {} });
        const now = Date.now();
        const card = { ...fixture("detects").detects[0], ttl_ms: 60000, time_ms: now };
        return route.fulfill({ json: { detects: [card], now_ms: now } });
    });
    await nav(p, "detects");
    await p.waitForSelector("section[data-tab=detects] .empty");
    await shellShot(p, "detects-missing");
    if (!await p.isVisible("#app-updated.none") || !await p.isVisible(".empty h3") || await p.isVisible(".retry") ||
        !(await p.textContent("section[data-tab=detects]")).includes(t.mini_detects_missing)) issues.push("legacy host clock or instructions");
    status = 500;
    await nav(p, "cores");
    await nav(p, "detects");
    await p.waitForSelector(".error .retry");
    await shellShot(p, "detects-unreadable");
    if (await p.textContent(".error h3") !== t.mini_error_unreadable ||
        await p.textContent(".error p") !== t.mini_error_unreadable_note || await p.$(".auto-note")) issues.push("500 title or retry");
    status = 200;
    await p.click(".error .retry");
    await p.waitForSelector(".detect-card");
    const late = await p.evaluate(() => document.documentElement.dataset.scheme === "dark");
    status = late ? "late" : 500;
    if (!late) await p.waitForSelector(".stale-bar");
    await p.clock.fastForward(61000);
    await p.waitForSelector(".detect-empty");
    release();
    await p.waitForSelector(".stale-bar");
    await shellShot(p, "detects-expired");
    if (!await p.isVisible(".detect-empty h3") || !await p.isVisible(".detect-empty p") ||
        !(await p.textContent(".detect-empty")).includes(t.mini_detect_expired)) issues.push("expired feed guidance");
    await p.click("#app-more");
    const link = p.locator('[data-shortcut="settings"]');
    await settle(p);
    await shellShot(p, "detects-more");
    await screenContrast(p, ['[data-shortcut="settings"] small']);
    if (!(await link.textContent()).includes(t.mini_settings_detects_atc)) issues.push("filter subtitle");
    await link.click();
    await settle(p);
    await shellShot(p, "detects-filter");
    if (!await p.isVisible("[data-settings-detects]")) issues.push("filter destination");
    if (issues.length) throw new Error(issues.join(", "));
}

/** Exercise independent order snapshots, including a tape that differs from the list. */
async function listOrders(p, t) {
    const issues = [];
    let mode = "live";
    let failed = false;
    const orders = { orders: [{ ...CHART_ORDER, coin: "ALPHA" }], can_control: true };
    const denial = await p.evaluate(() => document.documentElement.dataset.scheme === "dark" ? 401 : 403);
    const feed = liveFeed({ trail: 2.427 });
    await p.route("**/api/orders", route => route.fulfill(failed ? { status: 500, json: {} } : { json: orders }));
    await p.route("**/api/order/ticks", route => {
        if (mode === "denied") return route.fulfill({ status: denial, json: {} });
        const { body } = feed(route.request().postData());
        if (mode === "manual") return route.fulfill({ json: { state: "closed", trade: { ...CHART_TRADE, manual: true } } });
        if (mode === "quiet" || mode === "pending") return route.fulfill({ json: liveFeed({ mode, pending: mode === "pending" })().body });
        return route.fulfill({ json: { ...body, state: mode, pnl_text: "-7.77$", change_text: "-2.22%", pnl_sign: -1 } });
    });
    await openChartOrder(p);
    await chartDrawn(p);
    await settle(p);
    const hold = () => p.evaluate(async base => (await import(base + "/js/tabs/sheets/chart-slot.js")).sheetChart.opts.hold, ASSET_BASE);
    const span = await hold();
    if (!span || Math.abs(span[1] - span[0] - 130000) > 4000) issues.push("missing entry-to-now span");
    /** The plot and its axis must be visible without scrolling the detail. */
    async function fit(name) {
        await settle(p);
        await shellShot(p, "orders-" + name);
        const bounds = await p.evaluate(() => {
            const box = s => document.querySelector("#sheet " + s).getBoundingClientRect();
            const plot = box("canvas"), note = document.querySelector("#sheet .chart-waiting")?.getBoundingClientRect();
            return [plot.top, plot.bottom, box(".sheet-scroll").top, box(".chart-actions").top, note?.top, note?.bottom];
        });
        const [top, bottom, start, end, noteTop, noteBottom] = bounds;
        if (await p.isVisible(".order-details-toggle") && (top < start - 1 || (noteBottom || bottom) > end + 1))
            issues.push(name + " clipped " + bounds);
        if (noteTop != null && noteTop < bottom - 1) issues.push("note covers levels");
        await axisOverlaps(p, noteTop ? 3 : 5).catch(e => issues.push(e.message));
    }
    await fit("live");
    mode = "closed";
    await p.waitForSelector("#sheet .order-closed");
    const frozen = await hold();
    if (await p.isVisible('section[data-tab="orders"] .list-grip')) {
        await p.click("#app-more");
        await p.keyboard.press("Escape");
        await p.waitForSelector("#sheet .order-closed");
        await shellShot(p, "orders-resumed");
        const result = await p.locator("#sheet .chart-hero .num.neg").allTextContents();
        if (result.join() !== "-7.77$,-2.22%" || await p.textContent("#sheet .compact-result") !== "-7.77$" ||
            !frozen || JSON.stringify(await hold()) !== JSON.stringify(frozen)) issues.push("lost frozen estimate or interval " + result);
    }
    /** Each selection must start with an independent tape. */
    async function reopen(next) {
        await p.keyboard.press("Escape");
        mode = next;
        await p.click(".order-row .chev");
    }
    await reopen("pending");
    await chartDrawn(p);
    if (await hold()) issues.push("unfilled entry shaded");
    await reopen("quiet");
    await p.waitForSelector("#sheet .chart-waiting");
    await fit("quiet");
    if (await p.locator("#sheet .chart-legend i").count() !== 3) issues.push("quiet print legend");
    await reopen("manual");
    await p.waitForSelector("#sheet .order-closed");
    await settle(p);
    await shellShot(p, "orders-manual");
    // The close stands beside the exit, so it needs no row of its own.
    const facts = await p.locator("#sheet .chart-details .row").allTextContents();
    if (await p.textContent("#sheet .chart-provenance") || !facts[1].startsWith(t.mini_trade_exit) || !facts[1].endsWith(CHART_TRADE.closed_clock_text) ||
        facts.some((row) => row.startsWith(t.mini_trade_closed))) issues.push("manual close caption or row");
    await reopen("live");
    await chartDrawn(p);
    failed = true;
    await p.route("**/api/panic", route => route.abort());
    await p.click(".order-actions .cmd-danger");
    await p.waitForSelector(".sheet-outcomes .neg");
    await p.keyboard.press("Escape");
    await p.waitForSelector(".stale-bar, section[data-tab=orders] .error");
    await shellShot(p, "orders-lost");
    if (!await p.isVisible(".order-row") || !await p.isVisible(".stale-bar button") ||
        !await p.isVisible("#cmd-status .neg") || !await p.getAttribute("#app-updated", "title")) issues.push("lost snapshot after Panic");
    failed = false;
    orders.orders[0].panic_armed = true;
    await p.click(".stale-bar button, section[data-tab=orders] .retry");
    await p.waitForSelector(".order-row");
    await p.waitForSelector("#cmd-status .neg", { state: "detached" });
    mode = "denied";
    await p.click(".order-row .chev");
    await p.waitForSelector("#sheet .chart-state-title");
    await settle(p);
    await shellShot(p, "orders-denied");
    if (await p.textContent("#sheet .chart-state-title") !== (denial === 401 ? t.mini_error_expired : t.mini_error_denied) ||
        await p.$(".order-row, .order-summary, #sheet .order-actions, #sheet .chart-retry") ||
        !await p.isVisible("#app-updated.none") || (await p.textContent("#sheet")).includes(CHART_ORDER.core_name))
        issues.push("denied list, clock or private title");
    if (issues.length) throw new Error(issues.join(", "));
}

/** A malformed successful response must not advance the feed clock or evict a live card. */
async function detectEnvelope(p, t) {
    const issues = [];
    let rows = "unreadable";
    await p.route("**/api/detects", r => r.fulfill({ json: { detects: rows, now_ms: Date.now() } }));
    await nav(p, "detects");
    await p.waitForSelector(".error .retry, .detect-empty");
    await shellShot(p, "feed-invalid");
    if (!await p.isVisible("#app-updated.failed") || await p.getAttribute("#app-updated", "title") || await p.isVisible(".auto-note") ||
        !await p.isVisible(".error .retry") || await p.textContent(".error h3") !== t.mini_error_unreadable)
        issues.push("invalid first feed accepted");
    rows = [{ ...fixture("detects").detects[0], ttl_ms: 60000, time_ms: Date.now() }];
    if (await p.isVisible(".error .retry")) await p.click(".error .retry");
    await p.waitForSelector(".detect-card");
    const stamp = await p.getAttribute("#app-updated", "title");
    rows = {};
    await p.waitForSelector(".stale-bar, .detect-empty");
    await shellShot(p, "feed-stale");
    if (!await p.isVisible(".detect-card") || !await p.isVisible(".stale-bar") ||
        await p.getAttribute("#app-updated", "title") !== stamp) issues.push("lost live feed or timestamp");
    rows = [];
    if (await p.isVisible(".stale-bar")) await p.click(".stale-bar button");
    await p.waitForSelector(".detect-empty");
    if (await p.isVisible(".stale-bar")) issues.push("empty array rejected");
    if (issues.length) throw new Error(issues.join(", "));
}

/** A fully laid out message may still be behind a pinned action, a name or its own scroll edge. */
async function checkMessage(p, selector, issues) {
    const box = await p.locator(selector).evaluate(node => {
        const range = document.createRange();
        range.selectNodeContents(node);
        const rects = [node.getBoundingClientRect(), ...range.getClientRects()];
        const pane = node.closest(".sheet-scroll, .split-detail, .sheet-outcomes");
        const pin = pane.querySelector(".core-pin.stuck > div");
        const port = pane.getBoundingClientRect();
        return {
            top: Math.min(...rects.map(r => r.top)), bottom: Math.max(...rects.map(r => r.bottom)),
            start: Math.max(0, port.top, pin?.getBoundingClientRect().bottom || 0),
            end: Math.min(innerHeight, port.bottom), faded: pane.classList.contains("more-lines"),
            wide: rects.some(r => r.left < Math.max(0, port.left) - 0.5 || r.right > Math.min(innerWidth, port.right) + 0.5),
        };
    });
    console.log(selector, box);
    if (box.top < box.start || box.bottom > box.end || box.bottom <= box.top || box.faded || box.wide)
        issues.push(selector + " clipped " + JSON.stringify(box));
}

/** A wrapped symbol must leave room for retry, then stale data and a timed error together. */
async function shortOrderErrors(p, t) {
    const issues = [];
    const order = { ...CHART_ORDER, coin: "1000000BABYDOGE", core_name: "CORE_" + "X".repeat(48) };
    const feed = liveFeed({ trail: 2.427 });
    let timeout = true, status = 503;
    await p.route("**/api/orders", r => r.fulfill({ json: { orders: [order], can_control: true } }));
    await p.route("**/api/order/ticks", r => timeout ? r.fulfill({ status: 504, json: {} })
        : r.fulfill({ json: feed(r.request().postData()).body }));
    await p.route("**/api/order/cancel", r => r.fulfill({ status, json: { error: "busy" } }));
    await nav(p, "deals");
    await p.click('[data-seg="orders"]');
    await p.click(".order-row .chev");
    await p.waitForSelector("#sheet .chart-retry", { timeout: 15000 });
    await shellShot(p, "short-retry");
    await checkMessage(p, "#sheet .chart-retry", issues);
    if ((await p.locator("#sheet .chart-retry").boundingBox()).height < tapOf(p) ||
        !(await p.innerText("#sheet .chart-state")).includes(t.mini_error_timeout)) issues.push("retry size or reason");
    timeout = false;
    await p.click("#sheet .chart-retry");
    await chartDrawn(p);
    timeout = true;
    await p.waitForSelector("#sheet .chart-provenance.failed");
    await shellShot(p, "short-stale");
    if (!(await p.innerText("#sheet .chart-provenance")).includes(t.mini_error_timeout)) issues.push("stale reason");
    await checkMessage(p, "#sheet .chart-provenance", issues);
    // A busy answer is a refusal, and the next command clears it. A late one is a sent command:
    // its line stays until a read of the orders settles it.
    for (status of [503, 504]) {
        await p.click("#sheet .cmd-cancel");
        const line = "#sheet .sheet-outcomes " + (status === 504 ? ".warn" : ".neg");
        await p.waitForSelector(line);
        await settle(p);
        await shellShot(p, "short-cancel-" + status);
        const text = await p.innerText(line);
        const parts = status === 504 ? [t.mini_cmd_sent, t.mini_cmd_wait_orders]
            : [t.mini_error_busy, order.coin, order.core_name.slice(0, 12) + "…"];
        if (![...parts, t.mini_cmd_cancel_order].every(s => text.includes(s))) issues.push(text);
        await checkMessage(p, line, issues);
        await checkMessage(p, "#sheet .chart-provenance", issues);
        for (const button of await p.locator("#sheet .order-actions .cmd").all()) {
            const box = await button.boundingBox();
            if (!box || box.height < tapOf(p) || box.y + box.height > p.viewportSize().height) issues.push("clipped action");
        }
    }
    if (issues.length) throw new Error(issues.join(", "));
}

/** Capture simultaneous refusals and offline targets, then the originating core of a partial cancel. */
async function coreCounts(p, t) {
    const data = fixture("cores");
    data.cores = data.cores.slice(0, 5);
    data.cores[0].name = "CORE_A";
    let reply = { ok: false, requested: 5, sent: 2, already: 1, offline: 1 };
    let cancels = 0;
    await p.route("**/api/cores", r => r.fulfill({ json: data }));
    await p.route("**/api/cores/switch", r => r.fulfill({ json: reply }));
    await p.route("**/api/core/cancel_all", r => {
        cancels++;
        return r.fulfill({ json: { ok: false, error: "unavailable" } });
    });
    await nav(p, "cores");
    const issues = [];
    for (const [name, tone, expected] of [
        ["mixed", "warn", t.mini_cmd_mixed?.replace("{sent}", 2).replace("{already}", 1)
            .replace("{offline}", 1).replace("{failed}", 1).replace("{n}", 5)],
        ["sent", "pos", t.mini_cmd_sent_count?.replace("{sent}", 5)]
    ]) {
        await p.click(".mass-pair .cmd-danger");
        const line = p.locator(".mass-actions .core-outcomes ." + tone);
        await line.waitFor();
        await shellShot(p, "cores-" + name);
        if (await line.textContent() !== expected) issues.push(name + ": " + await line.textContent());
        reply = { ok: true, requested: 5, sent: 5, already: 0, offline: 0 };
    }
    await openFirstGroup(p, "cores");
    await p.click(".core-row[data-core='1001']");
    await p.click(".detail-actions .cmd-danger");
    const result = await p.textContent(".detail-controls .core-outcomes .neg");
    await settle(p);
    await shellShot(p, "cores-partial");
    if (await p.isVisible(".side-nav .core-detail"))
        await checkMessage(p, ".detail-controls .core-outcomes .neg", issues);
    if (!result.includes("CORE_A") || !result.includes(t.mini_cancel_partial) ||
        !result.includes(t.mini_check_buys?.replace("{core}", "CORE_A")) || cancels !== 1)
        issues.push("partial: " + result);
    if (issues.length) throw new Error(issues.join(", "));
}

/** A dropped reply needs the same reveal as a partial cancellation, even without an expiry timer. */
async function shortCoreErrors(p, t) {
    await coreCounts(p, t);
    await p.route("**/api/core/cancel_all", r => r.abort());
    await p.locator(".core-detail").evaluate(card => {
        const detail = card.closest(".split-detail");
        detail.scrollTop = detail.scrollHeight;
    });
    await p.click(".detail-actions .cmd-danger");
    const line = ".detail-controls .core-outcomes .neg";
    await p.locator(line).filter({ hasText: t.mini_cmd_unknown }).waitFor();
    await settle(p);
    await shellShot(p, "cores-unresolved");
    const issues = [];
    await checkMessage(p, line, issues);
    if (issues.length) throw new Error(issues.join(", "));
}

/** Exercise the real minimum divider and measure text inside the pinned, timed slot. */
async function narrowOrders(p, t) {
    const issues = [], samples = [];
    const core = "CORE_" + "X".repeat(54) + "_END";
    const order = { ...CHART_ORDER, core_name: core, side: "sell", mark_text: null };
    const data = { orders: [order], can_control: true };
    await p.route("**/api/orders", r => r.fulfill({ json: data }));
    await p.route("**/api/panic", r => r.fulfill({ json: { ok: true, armed: true } }));
    await nav(p, "deals");
    await p.click('[data-seg="orders"]');
    const row = p.locator(".order-row").first();
    await row.waitFor();
    if (!(await row.textContent()).includes("→ —")) issues.push("missing mark");
    await row.locator(".chev").click();
    const grip = p.locator('section[data-tab="orders"] .list-grip');
    const split = await grip.isVisible();
    if (split) await contrastReader(p, samples)([".selected-row .order-side.neg"]);
    await p.click(".order-actions .cmd-danger");
    await p.waitForSelector(".sheet-outcomes .pos");
    await shellShot(p, "orders-receipt");
    const readReceipt = () => p.locator(".sheet-outcomes").evaluate(slot => {
        const range = document.createRange();
        range.selectNodeContents(slot.firstElementChild);
        const box = slot.getBoundingClientRect();
        const visible = [...range.getClientRects()].every(r => r.top >= box.top && r.bottom <= box.bottom + 1);
        return { visible, text: slot.innerText, height: slot.scrollHeight, budget: slot.clientHeight };
    });
    const receipt = await readReceipt();
    if (!receipt.visible || receipt.height > receipt.budget + 1 || !receipt.text.includes(order.coin) ||
        !receipt.text.includes(core.slice(0, 12) + "…") || !receipt.text.includes(t.mini_panic_armed))
        issues.push("receipt " + JSON.stringify(receipt));
    await p.click(".order-actions .cmd-cancel");
    await p.waitForSelector(".sheet-outcomes .pos");
    const cancel = await readReceipt();
    if (!cancel.visible || cancel.height > cancel.budget + 1 || !cancel.text.includes(t.mini_cmd_cancel_order) ||
        !cancel.text.includes(core.slice(0, 12) + "…")) issues.push("cancel " + JSON.stringify(cancel));
    await p.keyboard.press("Escape");
    if (!(await p.textContent("#cmd-status")).includes(core)) issues.push("late receipt lost core");
    data.orders = Array.from({ length: 4 }, (_, i) => ({ ...order, uid: String(i + 1), pnl_usd: i ? 3 : 2.05 }));
    data.orders.push({ ...CHART_ORDER, core: 5, entry_text: null, market: "" });
    await p.waitForSelector(".order-row:nth-of-type(4)");
    if (split) {
        for (let i = 0; i < 3; i++) await grip.press("ArrowLeft");
        if (await grip.getAttribute("aria-valuenow") !== "200") issues.push("minimum width");
        await settle(p);
        await shellShot(p, "orders-minimum");
        const box = await row.evaluate(node => {
            const list = node.closest(".split-list");
            const head = list.querySelector(".group-head");
            const pinned = getComputedStyle(head).position === "sticky" ? head.offsetHeight : 0;
            list.scrollTop += node.getBoundingClientRect().top - list.getBoundingClientRect().top - pinned;
            const r = node.getBoundingClientRect();
            const top = Math.max(r.top, head.getBoundingClientRect().bottom, list.getBoundingClientRect().top);
            const bottom = Math.min(r.bottom, list.getBoundingClientRect().bottom);
            return { head: head.offsetHeight, room: bottom - top, x: r.right - 32, y: top + 22 };
        });
        if (box.room < tapOf(p)) issues.push("blocked first order " + JSON.stringify(box));
        else {
            await p.mouse.click(box.x, box.y);
            if (!await row.evaluate(n => n.classList.contains("selected-row"))) issues.push("first order missed");
            else await contrastReader(p, samples)([".selected-row .order-side.neg"]);
            await p.keyboard.press("Escape");
        }
        data.orders[0].core_name = core.repeat(7);
        await p.waitForFunction(name => document.querySelector(".core-full")?.textContent === name, data.orders[0].core_name);
        await settle(p);
        if (await p.locator(".core-head").first().evaluate(h => getComputedStyle(h).position === "sticky"))
            issues.push("oversize header stayed pinned");
    }
    const missing = p.locator(".order-row").last();
    if (!(await missing.textContent()).includes("— →")) issues.push("missing entry");
    await missing.locator(".chev").click();
    await shellShot(p, "orders-marketless");
    if (!t.mini_order_no_market || !(await p.textContent(".order-scope")).includes(t.mini_order_no_market))
        issues.push("no market reason");
    console.log("Selected SHORT", samples);
    if (samples.some(([, ratio]) => ratio < 4.5)) issues.push("selected contrast");
    if (issues.length) throw new Error(issues.join(", "));
}

/** Test actual glyph separation after an error, and tell order lines apart from fills. */
async function orderTape(p, t) {
    const issues = [], samples = [];
    let mode = "error";
    const orders = { orders: [{ ...CHART_ORDER, side: "sell" }], can_control: true };
    await p.route("**/api/orders", r => r.fulfill({ json: orders }));
    await p.route("**/api/order/ticks", r => {
        if (mode === "error") return r.fulfill({ status: 500, json: {} });
        const { body } = liveFeed({ mode: mode === "final" ? "closed" : "live", trail: 2.427 })();
        if (mode === "buy" || mode === "buy_placed") {
            body.entry_ms = 0;
            body.levels = [{ kind: mode, price: body.entry_price }];
        }
        if (mode === "unknown") body.state = "closed";
        body.take_dist_text = "-1.23%";
        body.stop_dist_text = "+4.56%";
        return r.fulfill({ json: body });
    });
    await openChartOrder(p);
    await p.waitForSelector(".chart-retry");
    await settle(p);
    await shellShot(p, "tape-error");
    await contrastReader(p, samples)(["#sheet .chart-retry"]);
    console.log("Retry", samples);
    if (samples[0][1] < 4.5) issues.push("retry contrast");
    const compact = await p.isVisible(".order-details-toggle");
    const clears = selector => p.locator("#sheet " + selector).evaluate(node => {
        const r = node.getBoundingClientRect();
        const port = node.closest(".sheet-scroll").getBoundingClientRect();
        return r.top >= port.top - 1 && r.bottom <= port.bottom + 1;
    });
    if ((await p.locator(".chart-retry").boundingBox()).height < tapOf(p) || compact && !await clears(".chart-retry"))
        issues.push("retry clipped");
    mode = "live";
    await p.click(".chart-retry");
    await chartDrawn(p);
    await settle(p);
    const labels = await p.evaluate(() => document.querySelector("#sheet canvas").previewFrame.texts.map(t => t.label));
    if (!labels.includes(t.mini_chart_level_take + " -1.23%") || !labels.includes(t.mini_chart_level_stop + " +4.56%") ||
        !labels.includes(t.mini_chart_trail_take)) issues.push("distances " + labels);
    if (await p.locator("#sheet .chart-legend .fill-mark.down").count() !== 1) issues.push("short entry key");
    mode = "error";
    await p.waitForSelector("#sheet .chart-provenance.failed");
    await settle(p);
    await shellShot(p, "tape-stale");
    const plot = await p.evaluate(() => {
        const c = document.querySelector("#sheet canvas");
        const priceX = +c.parentNode.dataset.plotW;
        const gap = texts => Math.min(...texts.sort((a, b) => a.y - b.y).slice(1).map((v, i) => v.y - texts[i].y));
        const prices = c.previewFrame.texts.filter(v => v.x >= priceX);
        const names = c.previewFrame.texts.filter(v => v.x === 7);
        return { height: c.clientHeight, gap: Math.min(gap(prices), gap(names)), tags: c.drawnBoxes.tags.length,
            times: c.drawnBoxes.times.length };
    });
    console.log("Stale plot", plot);
    if (plot.gap < 12 || plot.tags < 3 || (plot.height < 80 && plot.times)) issues.push("crowded plot");
    if (compact && !await clears(".chart-provenance")) issues.push("warning clipped");
    for (mode of ["buy", "buy_placed", "final", "unknown"]) {
        await p.keyboard.press("Escape");
        await p.click(".order-row .chev");
        await chartDrawn(p);
        await settle(p);
        if (mode === "unknown") {
            const banner = await p.textContent("#sheet .chart-banner");
            if (!t.mini_trade_if_closed || !banner.includes(t.mini_trade_if_closed) || compact && !await clears(".chart-banner"))
                issues.push("unknown guidance " + banner);
        } else {
            if (compact) await p.click(".order-details-toggle");
            const keys = await p.locator("#sheet .chart-legend .fill-mark").count();
            if (mode === "final") {
                const marks = await p.locator("#sheet .chart-legend .fill-mark").evaluateAll(nodes =>
                    nodes.map(n => [n.classList.contains("down"), n.style.background, n.parentNode.textContent]));
                if (keys !== 2 || !marks[0][0] || marks[1][0] || marks[0][2] !== t.mini_trade_entry ||
                    marks[1][2] !== t.mini_trade_exit || marks.some(m => !m[1].includes("--tick-sell")))
                    issues.push("fill keys " + JSON.stringify(marks));
            } else {
                const fact = await p.locator("#sheet .chart-details .row").first().textContent();
                if (keys || !fact.toLowerCase().includes(t.mini_chart_buy_order.toLowerCase()) ||
                    !fact.includes("2.4185") || fact.includes(t.mini_limit_placed) !== (mode === "buy_placed"))
                    issues.push(mode + " " + fact);
            }
        }
        await shellShot(p, "tape-" + mode);
    }
    if (issues.length) throw new Error(issues.join(", "));
}

/** The list identifies pending orders before tape success. Only a live tape proves placement. */
async function pendingFacts(p, t) {
    const order = { ...CHART_ORDER, to_entry_text: "0.91%", to_entry_pct: 0.91, change_text: null,
        change_pct: null, pnl: null, pnl_usd: null, pnl_text: null, pnl_sign: 0 };
    let mode = "error";
    await p.route("**/api/orders", r => r.fulfill({ json: { orders: [order], can_control: true } }));
    await p.route("**/api/order/ticks", r => {
        if (mode === "error") return r.fulfill({ status: 500, json: {} });
        const { body } = liveFeed({ pending: true })();
        body.levels[0].kind = "buy_placed";
        return r.fulfill({ json: { ...body, state: mode, entry_ms: 0 } });
    });
    const issues = [];
    /** Check the word and cue in each phase, including the hidden landscape details. */
    async function check(placed) {
        const fact = await p.locator("#sheet .chart-details .row").first().textContent();
        if (!fact.includes(t.mini_chart_buy_order) || !fact.includes(order.entry_text) ||
            fact.includes(t.mini_limit_placed) !== placed) issues.push(mode + " " + fact);
        await shellShot(p, "pending-" + mode);
    }
    await openChartOrder(p);
    await p.waitForSelector("#sheet .chart-retry");
    await check(false);
    mode = "live";
    await p.click("#sheet .chart-retry");
    await chartDrawn(p);
    await check(true);
    mode = "closing";
    await p.waitForSelector("#sheet .chart-banner");
    await check(false);
    mode = "closed";
    await p.waitForSelector("#sheet .order-closed");
    await check(false);
    if (issues.length) throw new Error(issues.join(", "));
}

/** A queued command can land after a 504. Never invite a second write or clear on stale state. */
async function lateCommand(p, t, path, selector) {
    const coreAction = path.startsWith("core/");
    const pane = coreAction ? "cores" : "orders";
    const cores = fixture("cores");
    const core = cores.cores[0];
    core.name = "CORE_A";
    core.pending_buys = 2;
    const order = { ...CHART_ORDER };
    const snapshot = coreAction ? cores : { orders: [order], can_control: true };
    let writes = 0;
    let release;
    const hold = new Promise(resolve => { release = resolve; });
    await p.route("**/api/" + pane, async route => {
        if (writes) await hold;
        await route.fulfill({ json: snapshot });
    });
    await p.route("**/api/" + path, route => {
        writes++;
        return route.fulfill({ status: 504, json: { error: "timeout" } });
    });
    if (coreAction) {
        await nav(p, "cores");
        await openFirstGroup(p, "cores");
        await p.click(".core-row[data-core='1001']");
    } else await openChartOrder(p);
    await p.click(selector);
    const slot = coreAction ? ".detail-controls .core-outcomes" : ".sheet-outcomes";
    const result = p.locator(slot + " .cmd-status:not(.pending)");
    await result.waitFor();
    const text = await result.textContent();
    const waiting = coreAction ? t.mini_cmd_wait_cores : t.mini_cmd_wait_orders;
    if (!text.includes(t.mini_cmd_sent) || !text.includes(waiting) || text.includes(t.mini_error_timeout) ||
        text.includes(t.mini_error_later) || text.includes(t.mini_cmd_failed) || writes !== 1)
        throw new Error(path + " wrote " + writes + " times, receipt: " + text);
    await shellShot(p, path.replace("/", "-") + "-checking");
    core.pending_buys = 1;
    order.mark_text = "2.4500";
    release();
    if (path !== "core/reconnect") {
        await p.waitForFunction(async ([base, pane]) => {
            const { payloads } = await import(base + "/js/core/store.js");
            return pane === "cores" ? payloads.cores.cores[0].pending_buys === 1 : payloads.orders.orders[0].mark_text === "2.4500";
        }, [ASSET_BASE, pane]);
        if (!await result.isVisible()) throw new Error(path + " cleared before its state changed");
        if (path === "panic") order.panic_armed = true;
        else if (path === "order/cancel") snapshot.orders = [{ ...order, uid: "18446744073709551002" }];
        else core.pending_buys = 0;
        await p.evaluate(async base => (await import(base + "/js/tabs/shell.js")).refreshCurrent(), ASSET_BASE);
    }
    await result.waitFor({ state: "detached" });
    if (writes !== 1) throw new Error(path + " was replayed");
    if (path === "panic" && !await p.isVisible(".order-actions .armed")) throw new Error("Panic state missing");
    if (path === "order/cancel" && await p.isVisible(".order-actions")) throw new Error("Cancelled order still actionable");
}

const SCREENS = [
    ...denseScreens({ nav, settle, fixture, openFirstGroup, tapOf, scaleFor }),
    ...stateScreens({ nav, settle, fixture, openChartTab, openChartOrder, coinApi, coinFeed, coinHeld: COIN_HELD, liveFeed, chartOrders,
        CHART_ORDER, CHART_TRADE, detectsReply, shot: shellShot, locales: fs.readdirSync(LOCALES).filter((code) => /^[a-z]{2}$/.test(code)),
        labelsOf: (locale) => labels(loadDeps().yaml, locale) }),
    { name: "list-short-orders", scales: ["large"], viewports: [{ width: 568, height: 320 }], run: shortOrderErrors },
    { name: "list-short-cores", scales: ["large"], viewports: [{ width: 568, height: 320 }], run: shortCoreErrors },
    ...[
        ["panic", ".order-actions .cmd-danger"],
        ["order/cancel", ".order-actions .cmd-cancel"],
        ["core/cancel_all", ".detail-actions .cmd-danger"],
        ["core/reconnect", ".detail-actions .cmd:not(.cmd-danger)"],
    ].map(([path, selector]) => ({
        name: "late-" + path.replace("/", "-"), run: (p, t) => lateCommand(p, t, path, selector)
    })),
    { name: "list-pending", run: pendingFacts },
    { name: "list-narrow", run: narrowOrders },
    { name: "list-tape", run: orderTape },
    { name: "list-counts", run: coreCounts },
    { name: "list-envelope", run: detectEnvelope },
    { name: "list-orders", run: listOrders },
    { name: "list-detects", run: listDetects, clock: true },
    { name: "list-cores", run: listCores },
    { name: "list-empty", run: listEmpty },
    { name: "phone-minimum", api: () => ({ ...receiptApi(), "/api/chart/order": () => ({ status: 504, body: {} }),
        "/api/chart/intent": { state: "done", result: { ok: false, error: "refused", refusal: "below_minimum" } } }),
    run: async (p, t) => {
        await openChartTab(p);
        await p.evaluate(async () => {
            const { sendChartWrite } = await import("/v/preview/js/trade/order.js");
            sendChartWrite("/api/chart/order", { core: 2001, market: "XALPHAUSDT", side: "long", price: "0.07", usd: 1 });
        });
        await p.waitForSelector("[data-trade-checking]");
        await p.click(".market-tab.on .market-tab-close");
        await p.waitForSelector("#cmd-status .neg");
        const line = await p.innerText("#cmd-status");
        if (!["XALPHA/USDT", "BinF1", "Long", t.mini_cmd_below_minimum].every(s => line.includes(s)) || line.includes("$"))
            throw new Error("unnamed or stale minimum: " + line);
    } },
    ...["long", "scrolling"].map(kind => ({
        name: "phone-" + kind + "-receipt", scales: ["large"],
        viewports: kind === "long" ? TRADE_GESTURE_VIEWPORTS : [{ width: 568, height: 320 }],
        api: () => {
            const feed = coinFeed({ book: true });
            return coinApi(raw => {
                const reply = feed(raw);
                reply.body.chart_core.name = "CORE_A_" + "X".repeat(kind === "long" ? 150 : 600);
                return reply;
            });
        },
        run: async (p, t) => {
            await openChartTab(p);
            await p.evaluate(() => {
                document.documentElement.style.setProperty("--tg-safe-area-inset-top", "64px");
                document.documentElement.style.setProperty("--tg-safe-area-inset-bottom", "20px");
            });
            await p.click('[data-trade="join"]');
            await p.waitForSelector(".trade-toast.pos");
            await settle(p);
            await p.evaluate(({ scrolling, result }) => {
                const toast = document.querySelector(".trade-toast");
                const stage = toast.closest(".trade-stage").getBoundingClientRect();
                const r = toast.getBoundingClientRect();
                const target = "XALPHA/USDT · CORE_A_" + "X".repeat(scrolling ? 600 : 150);
                const overflow = toast.scrollHeight > toast.clientHeight + 1;
                if (!toast.textContent.includes(target) || !toast.textContent.includes(result) ||
                    r.bottom > stage.bottom + 1 || r.top < stage.top - 1 || overflow !== scrolling)
                    throw new Error("clipped result " + JSON.stringify({ stage, r, text: toast.textContent }));
                if (!scrolling) return;
                const style = getComputedStyle(toast);
                if (!toast.textContent.startsWith(result) || toast.scrollTop || toast.tabIndex !== 0 ||
                    style.overflowY !== "auto" || style.pointerEvents === "none")
                    throw new Error("oversized receipt must lead with its outcome and allow reading the full target");
            }, { scrolling: kind === "scrolling", result: t.mini_cmd_sent });
        },
    })),
    // Narrow the plot after the receipt has painted and its four-second clock has started.
    { name: "phone-refit-receipt", scales: ["large"], clock: true, api: () => coinApi(coinFeed()), viewports: TRADE_GESTURE_VIEWPORTS, run: async (p, t) => {
        const { width } = p.viewportSize();
        const rotate = width !== 568;
        const name = "CORE_A_" + "X".repeat(rotate ? 150 : 238);
        const feed = coinFeed({ book: true });
        let book = rotate;
        await p.route("**/api/coin/ticks", route => {
            const { body } = feed(route.request().postData());
            body.chart_core.name = name;
            if (!book) body.book = null;
            return route.fulfill({ json: body });
        });
        await openChartTab(p);
        await p.evaluate(() => {
            document.documentElement.style.setProperty("--tg-safe-area-inset-top", "64px");
            document.documentElement.style.setProperty("--tg-safe-area-inset-bottom", "20px");
        });
        await p.click('[data-trade="join"]');
        await p.waitForSelector(".trade-toast.pos");
        await settle(p);
        await p.clock.fastForward(1500);
        if (rotate) await p.setViewportSize({ width: 568, height: 320 });
        else {
            book = true;
            await p.waitForSelector('#coin-view .chart-wrap[data-book-x]:not([data-book-x=""])');
        }
        await settle(p);
        await p.evaluate(({ name, result }) => {
            const toast = document.querySelector(".trade-toast.pos");
            const stage = toast.closest(".trade-stage").getBoundingClientRect();
            const box = toast.getBoundingClientRect();
            const start = toast.textContent.indexOf(result);
            if (start < 0 || !toast.textContent.includes(name)) throw new Error("receipt lost its outcome or target");
            const range = document.createRange();
            range.setStart(toast.firstChild, start);
            range.setEnd(toast.firstChild, start + result.length);
            const line = range.getBoundingClientRect();
            if (!line.height || line.top < Math.max(stage.top, box.top) - 1 || line.bottom > Math.min(stage.bottom, box.bottom) + 1 ||
                (toast.scrollHeight > toast.clientHeight + 1 && getComputedStyle(toast).overflowY !== "auto"))
                throw new Error("clipped live receipt " + JSON.stringify({ stage, box, line }));
        }, { name, result: t.mini_cmd_sent });
        await shellShot(p, "refit-from-" + (rotate ? width : "no-book"));
        await p.clock.fastForward(2600);
        if (await p.isVisible(".trade-toast.pos")) throw new Error("refitting restarted receipt expiry");
    } },
    { name: "phone-numeric-receipt", api: () => {
        const feed = coinFeed();
        return coinApi(raw => {
            const reply = feed(raw);
            reply.body.chart_core.name = "12345";
            reply.body.positions = reply.body.positions.map(row => Number(row.core) === COIN.core ? { ...row, core_name: "12345" } : row);
            return reply;
        });
    }, run: async p => {
        await openChartTab(p);
        await p.click('[data-trade="join"]');
        await p.waitForSelector(".trade-toast.pos");
        const result = await toastText(p);
        if (!result.includes("XALPHA/USDT · 12345")) throw new Error("missing numeric name " + result);
    } },
    { name: "phone-minimized", api: receiptApi, clock: true, run: async p => {
        await openChartTab(p);
        const pending = interceptIntent(p);
        await p.click('[data-trade="join"]');
        const check = await pending;
        await p.evaluate(() => window.previewScreen.active(false));
        await check.fulfill({ json: { state: "done", result: { ok: true } } });
        await p.waitForFunction(async () => !(await import("/v/preview/js/trade/order.js")).writeLocked(2001, "XALPHAUSDT"));
        await settle(p);
        await p.clock.fastForward(5000);
        await p.evaluate(() => window.previewScreen.active(true));
        await settle(p);
        const receipt = p.locator(".trade-toast.pos:visible");
        if (!await receipt.isVisible() || !(await receipt.innerText()).includes("XALPHA/USDT")) throw new Error("receipt expired while minimized");
        await shellShot(p, "reactivated");
        await p.clock.fastForward(2000);
        await p.evaluate(() => window.previewScreen.active(false));
        await p.clock.fastForward(6000);
        await p.evaluate(() => window.previewScreen.active(true));
        await settle(p);
        if (!await receipt.isVisible()) throw new Error("hidden time counted");
        await p.clock.fastForward(2200);
        if (await receipt.isVisible()) throw new Error("visible time reset");
    } },
    { name: "phone-panic-stack", api: receiptApi, scales: ["large"], viewports: [{ width: 568, height: 320 }], run: async (p, t) => {
        const check = await holdIntentUnderPicker(p);
        await p.keyboard.press("Escape");
        await p.evaluate(async () => {
            const { sendPanic } = await import("/v/preview/js/trade/order.js");
            const { viewLive } = await import("/v/preview/js/chart/coin-view.js");
            viewLive.data.chart_core.name = "CORE_B_" + "X".repeat(150);
            sendPanic({ core: 2002, market: "XBETAUSDT" });
        });
        await p.click(".market-tab.on .market-tab-close");
        await p.click(".market-tab.on .market-tab-close");
        await p.evaluate(() => {
            document.documentElement.style.setProperty("--tg-safe-area-inset-top", "64px");
            document.documentElement.style.setProperty("--tg-safe-area-inset-bottom", "20px");
        });
        await p.route("**/api/panic", route => route.fulfill({ status: 504, json: {} }));
        await check.fulfill({ json: { state: "done", result: { ok: true } } });
        await p.waitForSelector("#cmd-status .warn");
        const receipt = await p.innerText("#cmd-status .warn");
        if (!receipt.includes(t.mini_cmd_sent) || !receipt.includes(t.mini_cmd_wait_orders) ||
            receipt.includes(t.mini_error_timeout) || receipt.includes(t.mini_error_later))
            throw new Error("Chart Panic invited another hold: " + receipt);
        await settle(p);
        await p.evaluate(() => {
            const stack = document.querySelector("#cmd-status");
            const first = stack.querySelector(".pos");
            const r = first.getBoundingClientRect(), box = stack.getBoundingClientRect();
            if (!first.textContent.includes("XALPHA/USDT") || !stack.textContent.includes("CORE_B_") ||
                stack.scrollHeight <= stack.clientHeight || r.top < box.top - 1 || r.bottom > box.bottom + 1)
                throw new Error("Panic clipped first result: " + JSON.stringify({ r, box, text: stack.textContent }));
        });
        await shellShot(p, "before-panic");
        await p.waitForSelector("#cmd-status .pos", { state: "detached", timeout: 6000 });
        if (!(await p.innerText("#cmd-status")).includes("CORE_B_")) throw new Error("lost unresolved Panic");
        // A fast exit can remove the position before any poll sees its armed flag.
        await p.evaluate(async base => {
            const { reportRead } = await import(base + "/js/ui/cmd-line.js");
            reportRead("orders", { orders: [{ core: 2002, market: "OTHER", panic_armed: false }] });
        }, ASSET_BASE);
        if (await p.innerText("#cmd-status")) throw new Error("Closed market left a stale Panic check");
    } },
    { name: "preference-frames", run: preferenceFrames },
    { name: "lists-states", run: listStates },
    { name: "lists", run: listScreens, api: listReplies },
    { name: "shell-contrast", run: shellContrast },
    { name: "shell-rail", run: shellRail },
    { name: "shell-intent", api: () => coinApi(coinFeed()), run: shellIntent },
    { name: "shell-reads", clock: true, run: shellReads },
    { name: "held-trades", clock: true, run: heldTrades },
    { name: "shell-modal", run: async p => {
        await p.click('[data-period="month"]');
        await p.waitForSelector(".day-table");
        await scrollReport(p, 500);
        await settle(p);
        const before = await scrollReport(p);
        await p.click("#app-more");
        await settle(p);
        const issues = [];
        await shellShot(p, "scroll-modal");
        if (await p.evaluate(() => document.querySelector("#app-more").getBoundingClientRect().top < -1 ||
            document.querySelector(".day-table th").getBoundingClientRect().top < -1)) issues.push("sticky elements moved");
        for (const key of ["Tab", "Tab", "Tab", "Tab", "Shift+Tab"]) {
            await p.keyboard.press(key);
            if (!await p.evaluate(() => !!document.activeElement.closest("#sheet"))) issues.push(key + " escaped");
        }
        await p.keyboard.press("Escape");
        await settle(p);
        if (!await p.evaluate(() => document.activeElement.id === "app-more") || Math.abs(await scrollReport(p) - before) >= 1)
            issues.push("did not return to opener and scroll position");
        if (issues.length) throw new Error(issues.join(", "));
    } },
    { name: "shell-writes", api: () => coinApi(coinFeed()), run: shellWrites },
    { name: "shell-stack", run: shellStack },
    { name: "shell-trade", api: () => coinApi(coinFeed()), run: shellTrade },
    { name: "shell", clock: true, run: shellFrames },
    { name: "late-unconfirmed", clock: true, api: () => chartOrders(liveFeed()), run: async (p, t) => {
        await p.evaluate(async base => {
            const { commandResult } = await import(base + "/js/tabs/outcomes.js");
            const { failure } = await import(base + "/js/core/api.js");
            const target = { action: "Cancel", target: "CORE_A" };
            commandResult("/api/order/cancel", { core: 8, uid: "77" }, failure(504), target);
            commandResult("/api/core/cancel_all", { core: 9 }, failure(0), target);
            commandResult("/api/core/cancel_all", { core: 10 }, failure(504), { ...target, target: "CORE_B" });
        }, ASSET_BASE);
        await p.clock.fastForward(11000);
        await p.evaluate(async base => {
            const { reportRead } = await import(base + "/js/ui/cmd-line.js");
            const last = document.querySelector("#cmd-status .cmd-status:last-child");
            reportRead("orders", { orders: [{ core: 8, uid: "77" }, { core: 9 }, { core: 10, pnl: 1 }] });
            if (!last.isConnected || !last.textContent.includes(window.telegramLabels.mini_cmd_wait_cores))
                throw new Error("A filled position expired the pending-buy check");
            reportRead("cores", { cores: [{ id: 8, pending_buys: 0 }, { id: 9, pending_buys: null }, { id: 10, pending_buys: 0 }] });
            if (last.isConnected) throw new Error("Zero pending buys did not settle the original check");
        }, ASSET_BASE);
        const lines = await p.locator("#cmd-status .warn").allTextContents();
        if (lines.length !== 2 || lines.some(line => !line.includes(t.mini_cmd_unknown) || line.includes(t.mini_error_later)))
            throw new Error("Missing final warning for an unobserved cancellation: " + lines);
        await shellShot(p, "unconfirmed");
        await p.clock.fastForward(4100);
        if (await p.textContent("#cmd-status")) throw new Error("Unconfirmed cancellation stayed forever");
        // A sheet already supplies its own compact target. Do not label it twice on expiry.
        await openChartOrder(p);
        await p.route("**/api/order/cancel", route => route.fulfill({ status: 504, json: {} }));
        await p.click(".order-actions .cmd-cancel");
        await p.waitForSelector(".sheet-outcomes .warn");
        await p.clock.fastForward(11000);
        await p.waitForFunction(text => document.querySelector(".sheet-outcomes")?.textContent.includes(text), t.mini_cmd_unknown);
        const warning = await p.textContent(".sheet-outcomes");
        if (warning.split(t.mini_cmd_cancel_order).length !== 2 || warning.split(CHART_ORDER.core_name).length !== 2)
            throw new Error("Expected one cancellation target in the sheet: " + warning);
    } },
    { name: "shell-start", ready: "#startup .skeleton", api: { "/api/session": () => ({ delay: 5000, body: { ok: true } }) }, run: async () => {} },
    { name: "shell-check-failed", ready: "#startup .error", api: { "/api/session": () => ({ status: 500 }) }, run: async (p, t) => {
        if (!await p.isVisible("#startup .retry") || await p.textContent("#startup h3") !== t.mini_shell_check_failed)
            throw new Error("unverified connection needs retry");
    } },
    { name: "shell-timeout", ready: "#startup .error", api: { "/api/session": () => ({ status: 504 }) }, run: async (p, t) => {
        if (!await p.isVisible("#startup .retry") || await p.textContent("#startup h3") !== t.mini_error_timeout)
            throw new Error("timeout must not claim the terminal is busy");
    } },
    { name: "session-expired", api: { "/api/session": () => ({ status: 401 }) }, ready: "#startup .error", run: async (p, t) => {
        if (await p.isVisible("#startup .retry") || await p.isVisible(".app-header") || await p.textContent("#startup h3") !== t.mini_error_expired)
            throw new Error("an expired session cannot be retried");
    } },
    ...CHART_SCREENS,
    ...TRADE_SCREENS,
    ...HISTORY_SCREENS,
    ...TRADEBAR_SCREENS,
    ...ROWS_SCREENS,
    { name: "detects", run: async (p) => {
        await nav(p, "detects");
        await p.waitForSelector(".detect-card");
        await assertDetects(p);
    } },
    { name: "detects-fresh", api: () => {
        let calls = 0;
        const start = Date.now();
        return { "/api/detects": (raw) => {
            calls += 1;
            // Arrives on the second poll, a second after the page opened.
            const extra = calls > 1 ? [{ ...fixture("detects").detects[1], seq: 99, coin: "DOGE", market: "DOGEUSDT", time_ms: fixture("detects").now_ms + 1000 }] : [];
            return { body: detectsReply(raw, start, extra) };
        } };
    }, run: async (p) => {
        await nav(p, "detects");
        await p.waitForSelector(".detect-card.fresh", { timeout: 5000 });
        const top = await p.evaluate(() => document.querySelector(".detect-card").classList.contains("fresh"));
        if (!top) throw new Error("a newly arrived detect must be first and flash once");
    } },
    { name: "detects-empty", api: { "/api/detects": () => ({ body: { run: "r", now_ms: Date.now(), detects: [] } }) }, run: async (p) => {
        await nav(p, "detects");
        await p.waitForSelector(".detect-empty");
    } },
    { name: "detects-missing", api: { "/api/detects": () => ({ status: 404, body: {} }) }, run: async (p, texts) => {
        await nav(p, "detects");
        await p.waitForTimeout(300);
        const text = await p.locator('section[data-tab="detects"]').innerText();
        if (!text.includes(texts.mini_detects_missing)) throw new Error("an old host must get the calm update note");
        if (await p.locator('section[data-tab="detects"] .error').count()) throw new Error("a missing route is not an error box");
    } },
    { name: "detects-error", api: { "/api/detects": () => ({ status: 500, body: {} }) }, run: async (p) => {
        await nav(p, "detects");
        await p.waitForSelector('section[data-tab="detects"] .error .retry');
    } },
    { name: "detects-chart", api: { "/api/coin/ticks": coinFeed() }, run: async (p) => {
        await nav(p, "detects");
        await p.waitForSelector(".detect-card");
        await p.click(".detect-card");
        await p.waitForSelector("#coin-view");
        await coinDrawn(p);
        await settle(p); // the sheet's rise has finished before the shot
    } },
    { name: "settings-detects", run: async (p) => {
        await nav(p, "settings");
        await p.click('[data-settings-category="detects"]');
        await p.waitForSelector('[data-settings="detects-atc"]');
        if (await p.getAttribute('[data-settings="detects-atc"]', "aria-checked") !== "false") {
            throw new Error("AddToChart detects start hidden");
        }
        await p.click('[data-settings="detects-atc"]');
        await settle(p);
        if (await p.getAttribute('[data-settings="detects-atc"]', "aria-checked") !== "true") {
            throw new Error("the AddToChart switch must turn on");
        }
        await assertSettingsFit(p);
        // The next Detects read asks for them, the AddToChart card shows, and nothing flashes.
        await nav(p, "detects");
        await p.waitForFunction(() => [...document.querySelectorAll(".detect-coin")].some((n) => n.textContent === "XRP"), null, { timeout: 4000 })
            .catch(() => { throw new Error("with the switch on, the AddToChart detect must show"); });
        if (await p.locator(".detect-card.fresh").count()) throw new Error("turning the filter on must not flash the list");
        // Settings keeps the open category across tab changes; the switch is still on.
        await nav(p, "settings");
        await p.waitForSelector('[data-settings="detects-atc"]');
        if (await p.getAttribute('[data-settings="detects-atc"]', "aria-checked") !== "true") {
            throw new Error("the AddToChart choice must survive a tab change");
        }
    } },
    // Settings → Scale: Small puts data-ui-scale on <html>, keeps the choice on the device, and
    // shrinks the body face from 15px to 13.125px. Medium takes it all back.
    { name: "settings-scale", run: async (p) => {
        await nav(p, "settings");
        const bodyPx = () => p.evaluate(() => {
            const probe = document.createElement("span");
            probe.style.fontSize = "var(--fs-body)";
            document.body.appendChild(probe);
            const size = parseFloat(getComputedStyle(probe).fontSize);
            probe.remove();
            return size;
        });
        // From Medium whatever the run's --scale, so the sizes compare against the page's own.
        await p.click('[data-settings="ui-scale:medium"]');
        const before = await bodyPx();
        await p.click('[data-settings="ui-scale:small"]');
        const state = await p.evaluate(() => ({
            attr: document.documentElement.getAttribute("data-ui-scale"),
            stored: localStorage.getItem("mt_ui_scale"),
            pressed: document.querySelector('[data-settings="ui-scale:small"]').getAttribute("aria-pressed"),
        }));
        const after = await bodyPx();
        if (state.attr !== "small" || state.stored !== "small" || state.pressed !== "true") {
            throw new Error(`Small did not take: ${JSON.stringify(state)}`);
        }
        if (before !== 15 || Math.abs(after - 13.125) > 0.01) throw new Error(`body face ${before} → ${after}, want 15 → 13.125`);
        await p.reload();
        await p.waitForSelector("#app-nav:not([hidden])");
        if (await p.evaluate(() => document.documentElement.getAttribute("data-ui-scale")) !== "small") {
            throw new Error("the scale must survive a reload");
        }
        await nav(p, "settings");
        await p.click('[data-settings="ui-scale:medium"]');
        if (await p.evaluate(() => document.documentElement.hasAttribute("data-ui-scale")) || await bodyPx() !== 15) {
            throw new Error("Medium must drop the attribute and restore the sizes");
        }
    } },
    /** Reload must reset the category, including when the menu stays beside the detail. */
    { name: "settings-root", run: async (p) => {
        await nav(p, "settings");
        await assertSettingsRoot(p);
        await p.click('[data-settings-category="detects"]');
        await p.waitForSelector('[data-settings="detects-atc"]');
        await p.reload();
        await p.waitForSelector("#app-nav:not([hidden])");
        await nav(p, "settings");
        await assertSettingsRoot(p);
        await assertSettingsFit(p);
    } },
    /** Back must retain filtered selections in both layouts and long row names must wrap. */
    { name: "settings-many-cores", api: {
        "/api/notify": () => ({ body: fixture("notify_many") }),
    }, run: async (p) => {
        await nav(p, "settings");
        const split = await assertSettingsRoot(p);
        if (!split) await p.click('[data-settings-category="notifications"]');
        if (await p.locator("[data-settings-core]").count() !== 40) {
            throw new Error("many-core picker must contain 40 synthetic cores");
        }
        await p.fill("[data-settings-search]", "Synthetic 40");
        if (await p.locator("[data-settings-core]").count() !== 1) throw new Error("search must filter core names");
        await p.click('[data-settings-core="40"]');
        await p.fill("[data-settings-search]", "not-a-core");
        if (await p.locator("[data-settings-core]").count() !== 0) throw new Error("unmatched search must be empty");
        await p.fill("[data-settings-search]", "");
        if (await p.getAttribute('[data-settings-core="40"]', "aria-pressed") !== "true") {
            throw new Error("search must retain offscreen selection");
        }
        await p.locator('[data-settings-core="39"]').scrollIntoViewIfNeeded();
        await p.click('[data-settings-core="39"]');
        if (!(await p.evaluate(() => document.querySelector(".settings-core-list").scrollTop > 0))) {
            throw new Error("core selection must retain the list's scroll position");
        }
        for (const id of [40, 39]) {
            await p.evaluate(() => window.previewBack());
            if (split) {
                if (!await p.isVisible('section[data-tab="report"]')) throw new Error("Wide Settings Back must return to Report");
                await nav(p, "settings");
            }
            await assertSettingsRoot(p);
            if (!split) await p.click('[data-settings-category="notifications"]');
            if (await p.getAttribute(`[data-settings-core="${id}"]`, "aria-pressed") !== "true")
                throw new Error("Back lost the unsaved selection of core " + id);
        }
        await p.locator("[data-settings-search]").scrollIntoViewIfNeeded();
        await assertSettingsFit(p);
        const bounded = await p.evaluate(scale => {
            const list = document.querySelector(".settings-core-list");
            const names = [...list.querySelectorAll(".settings-core-name, .settings-exchange")];
            // Five tap targets plus the row dividers, with an unscaled floor even at Small.
            return list.clientHeight <= Math.ceil(5 * (previewTap * Math.max(1, scale) + scale))
                && list.scrollHeight > list.clientHeight && list.scrollWidth <= list.clientWidth + 1
                && names.length === 80 && names.every(n => n.clientWidth && n.scrollWidth <= n.clientWidth + 1
                    && n.scrollHeight <= n.clientHeight + 1 && getComputedStyle(n).textOverflow !== "ellipsis");
        }, scaleFor(p));
        if (!bounded) throw new Error("Core list must scroll within five rows and show full names and exchanges");
    } },
    /** A denial must clear Report and trade data even when a direct Chart read fails from Orders. */
    { name: "report-denial", api: () => ({
        "/api/report": () => ({ body: { ...fixture("report_today"), scope: "A", valid_until_ms: Date.now() + 60000 } }),
        "/api/cores": () => ({ status: 403 }),
    }), run: async p => {
        await p.waitForSelector("#report-body .hero");
        await nav(p, "deals");
        await p.waitForSelector(".trade-row");
        await nav(p, "cores");
        await p.waitForSelector('section[data-tab="cores"] .error');
        // Inspect the same turn as navigation, before any replacement request can finish.
        const leaks = await p.evaluate(async base => {
            const { hasData, lastRaw, payloads } = await import(base + "/js/core/store.js");
            const leaks = ["report", "trades"].filter(key => hasData[key] || lastRaw[key] || payloads[key]);
            if (document.querySelector("#report-body .hero, .trade-row")) leaks.push("retained view");
            for (const tab of ["report", "deals"]) {
                document.querySelector('#app-nav [data-tab="' + tab + '"]').click();
                if (!document.querySelector("section:not([hidden]) .skeleton") || document.querySelector(".stale-bar"))
                    leaks.push(tab + " first paint");
            }
            return leaks;
        }, ASSET_BASE);
        if (leaks.length) throw new Error("Access loss retained " + leaks.join(", "));
        await p.waitForSelector(".trade-row");
        await p.route("**/api/report", route => route.fulfill({ status: 403, json: {} }));
        await nav(p, "report");
        await p.waitForSelector("#report-body .error");
        if (await p.$(".trade-row")) throw new Error("Report denial retained trades");
        await p.unroute("**/api/report");
        await p.click('[data-period="month"]');
        await p.waitForSelector("#report-body .hero");
        await nav(p, "deals");
        await p.waitForSelector(".trade-row");
        await p.click('[data-seg="orders"]');
        await p.waitForSelector("section[data-tab=orders] .order-summary");
        // The Chart reader uses the API directly, outside the shell's tab-read lifecycle.
        await p.route("**/api/coin/ticks", route => route.fulfill({ status: 403, json: {} }));
        const denied = await p.evaluate(async base => {
            const { api } = await import(base + "/js/core/api.js");
            return (await api("/api/coin/ticks", {})).status;
        }, ASSET_BASE);
        if (denied !== 403 || await p.$("#report-body .hero, .trade-row"))
            throw new Error("A direct read denial retained financial views");
    } },
    { name: "report-late-toggle", clock: true, run: async p => {
        await phoneInsets(p);
        await lateToggle(p, "report");
        const poll = p.waitForResponse(r => r.url().endsWith("/api/report") && r.ok());
        await p.clock.fastForward(16000);
        await poll;
        await p.waitForSelector("#report-body .hero-value");
        await settle(p);
        const issues = await p.evaluate(() => {
            const blocked = [...document.querySelectorAll("#report-period button, #report-body .hero-value")].filter(node => {
                const r = node.getBoundingClientRect();
                return !node.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
            }).map(node => node.textContent);
            const feedback = document.querySelector(".cstack").getBoundingClientRect();
            const periods = document.querySelector("#report-period").getBoundingClientRect();
            if (feedback.height < previewTap || (feedback.left < periods.right && feedback.top < periods.bottom))
                blocked.push("feedback " + feedback.top + " periods end " + periods.bottom);
            return blocked;
        });
        if (issues.length) throw new Error("Late result obscures Report " + JSON.stringify(issues));
        for (const period of ["month", "last_month"]) {
            await p.click('[data-period="' + period + '"]');
            await p.waitForSelector("#report-body .hero-value");
            await settle(p);
        }
    } },
    { name: "report-read-failure", api: {
        "/api/report": () => ({ status: 500 }), "/api/trades": () => ({ status: 500 }),
    }, run: async (p, t) => {
        const failures = [];
        for (const tab of ["report", "deals"]) {
            if (tab === "deals") await nav(p, tab);
            const panel = p.locator("section:not([hidden]) .error");
            await panel.waitFor();
            if (await panel.locator("h3").textContent() !== t.mini_error_unreadable ||
                await panel.locator("p").textContent() !== t.mini_error_unreadable_note ||
                !await panel.locator(".retry").isEnabled()) failures.push(tab);
        }
        if (failures.length) throw new Error("Wrong 500 panel on " + failures.join(", "));
    } },
    // Measure against the visible pane, not a table widened by its own contents.
    { name: "report-wide-amount", api: () => {
        const data = fixture("report_month");
        data.by_core[0].name = "CORE_" + "X".repeat(59);
        data.by_core[0].money = { orders: 301, usdt: 1234567890.12, text: "+1234567890.12$" };
        return { "/api/report": data };
    }, run: async p => {
        await phoneInsets(p);
        const amount = p.getByText("+1234567890.12$", { exact: true });
        await amount.scrollIntoViewIfNeeded();
        const box = await amount.evaluate(cell => {
            const pane = cell.closest(".report-list");
            return { right: cell.getBoundingClientRect().right, edge: pane.getBoundingClientRect().right,
                name: cell.parentElement.cells[0].offsetWidth, overflow: pane.scrollWidth - pane.clientWidth };
        });
        if (box.right > box.edge + 0.5 || box.name < 96 || box.overflow > 0)
            throw new Error("core amount outside pane " + JSON.stringify(box));
    } },
    { name: "report-layout", api: {
        "/api/report": raw => {
            const data = fixture("report_month");
            if (JSON.parse(raw).period === "yesterday") data.total.orders = 0;
            data.by_core.forEach((row, i) => { row.name = "CORE_" + (i + 1) + "_" + "X".repeat(12 + i * 4); });
            data.by_core[8].money.text = "+1234567890.12$";
            return { body: data };
        },
        "/api/trades": { trades: [] },
    }, run: async p => {
        const issues = [];
        await p.waitForSelector(".show-more");
        await p.evaluate(() => {
            if (!document.body.classList.contains("side-nav")) return;
            document.documentElement.style.setProperty("--tg-safe-area-inset-top", "44px");
            document.documentElement.style.setProperty("--tg-safe-area-inset-bottom", "21px");
        });
        await settle(p);
        await shellShot(p, "report-insets");
        const layout = await p.evaluate(() => {
            const rect = selector => document.querySelector(selector).getBoundingClientRect();
            const total = rect("#report-body .hero-value");
            const x = total.left + total.width / 2;
            const y = total.top + total.height / 2;
            const periods = [...document.querySelectorAll("#report-period button")];
            return { visible: !!document.elementFromPoint(x, y)?.closest(".hero-value"),
                clipped: periods.some(button => {
                    const box = button.getBoundingClientRect();
                    return box.height < previewTap || document.elementFromPoint(box.left + box.width / 2, box.bottom - 1) !== button;
                }),
                rows: new Set([...document.querySelectorAll("#report-period button")].map(b => b.offsetTop)).size };
        });
        if (!layout.visible) issues.push("total obscured");
        if (layout.clipped) issues.push("period targets clipped");
        if (p.viewportSize().width >= 1000 && layout.rows !== 1) issues.push("periods wrapped");
        await p.locator(".show-more").scrollIntoViewIfNeeded();
        const anchor = p.getByText(/^CORE_8_/);
        const before = await anchor.boundingBox();
        const more = await p.locator(".show-more").boundingBox();
        if (Math.abs(more.y - before.y - before.height) > 1) issues.push("gap before Show all");
        await p.click(".show-more");
        const after = await anchor.boundingBox();
        if (Math.abs(before.y - after.y) > 1 || Math.abs(before.height - after.height) > 1)
            issues.push("eighth row shifted " + JSON.stringify({ before, after }));
        await shellShot(p, "report-expanded");
        await p.click('[data-period="yesterday"]');
        for (const tab of ["report", "deals"]) {
            if (tab === "deals") await nav(p, tab);
            const empty = p.locator("section:not([hidden]) .empty");
            await empty.waitFor();
            const style = await empty.evaluate(box => {
                const title = box.querySelector("p");
                const icon = box.querySelector("svg").getBoundingClientRect();
                return { weight: getComputedStyle(title).fontWeight, size: icon.width,
                    gap: title.getBoundingClientRect().top - icon.bottom, button: !!box.querySelector("button") };
            });
            if (style.weight < 600 || Math.abs(style.size - sz(p, 40)) > 1 ||
                Math.abs(style.gap - sz(p, 10)) > 1 || style.button) issues.push(tab + " empty " + JSON.stringify(style));
        }
        if (issues.length) throw new Error(issues.join(", "));
    } },
    { name: "report-transitions", clock: true, api: () => {
        let calls = 0;
        return { "/api/report": raw => {
            const { period } = JSON.parse(raw);
            if (period === "yesterday") return { status: 403 };
            const month = period === "month";
            const data = fixture(month ? "report_month" : "report_today");
            if (period === "last_month") data.total.orders = 0;
            if (month) {
                data.total.text = null;
                data.total.usdt = null;
                data.by_core[0].name = "CORE_" + "X".repeat(59);
                data.by_core[0].money.text = "+1234567890.12$";
            }
            return { delay: calls++ ? 180 : 0, body: { ...data, scope: "test", valid_until_ms: Date.now() + 60000 } };
        } };
    }, run: async (p, t) => {
        const { width, height } = p.viewportSize();
        const theme = await p.evaluate(() => document.documentElement.dataset.scheme);
        const shot = name => p.screenshot({ path: path.join(SHOTS_OUT, `report-${name}-${width}x${height}-${theme}.png`) });
        await p.waitForSelector("#report-body .hero");
        await p.click('[data-period="month"]');
        await shot("loading");
        await p.waitForSelector(".day-table");
        await shot("unvalued");
        if (await p.textContent("#report-body .hero-value") !== t.mini_unvalued)
            throw new Error("Missing valuation must keep its own slot");
        if (await p.isVisible(".report-grip")) {
            await p.locator(".report-grip").press("End");
            await shot("right");
            await p.locator(".report-grip").press("Home");
            await shot("left");
            await p.evaluate(async base => (await import(base + "/js/tabs/shell.js")).refreshCurrent(), ASSET_BASE);
            await p.waitForSelector("#app-updated.fresh");
            if (!await p.evaluate(() => document.activeElement.matches(".report-grip")))
                throw new Error("Background repaint replaced the focused divider");
        }
        const overflow = await p.evaluate(() => [...document.querySelectorAll("#report-period button, #report-body, .report-list, .report-section")]
            .filter(n => n.scrollWidth > n.clientWidth + 1).map(n => [n.className, n.scrollWidth, n.clientWidth]));
        if (overflow.length) throw new Error("Report overflow " + JSON.stringify(overflow));
        if (await p.$(".show-more")) {
            await p.locator(".show-more").scrollIntoViewIfNeeded();
            await shot("collapsed");
            const offsets = () => p.evaluate(() => Array.from(document.querySelectorAll("#report-body, .report-list"), node => node.scrollTop));
            const before = await offsets();
            await p.click(".show-more");
            if (before.join() !== (await offsets()).join() || await p.$(".show-more")) throw new Error("Expansion shifted the list");
            await shot("expanded");
        }
        await p.click('[data-period="last_month"]');
        await p.waitForSelector("#report-body .empty");
        if (await p.$("#report-body button")) throw new Error("Empty report must refresh itself");
        await shot("empty");
        await p.clock.fastForward(61000);
        if (!await p.evaluate(() => {
            document.querySelector('[data-period="month"]').click();
            return !!document.querySelector("#report-body .skeleton");
        })) throw new Error("An expired period must not be used");
        await p.waitForSelector(".day-table");
        await p.click('[data-period="yesterday"]');
        await p.waitForSelector("#report-body .error");
        await shot("denied");
        if (await p.$("#report-body .retry") || !await p.evaluate(() => {
            document.querySelector('[data-period="month"]').click();
            return !!document.querySelector("#report-body .skeleton");
        })) throw new Error("Access loss must discard period copies");
        await p.waitForSelector(".day-table");
    } },
    { name: "report-periods", api: () => {
        let scope = "A";
        return { "/api/report": raw => {
            const { period } = JSON.parse(raw);
            if (period === "yesterday") scope = "B";
            return { body: { ...fixture(period === "month" ? "report_month" : "report_today"),
                scope, valid_until_ms: Date.now() + 60000 } };
        } };
    }, run: async p => {
        await p.waitForSelector("#report-body .hero");
        const stamp = await p.getAttribute("#app-updated", "title");
        await p.click('[data-period="month"]');
        await p.waitForSelector(".day-table");
        // Inspect the same event turn, before even a local host could have replied.
        const instant = await p.evaluate(() => {
            document.querySelector('[data-period="today"]').click();
            return [document.querySelector("#report-body .hero-value")?.textContent,
                document.querySelector("#app-updated.refreshing")?.title, window.scrollY];
        });
        if (instant[0] !== fixture("report_today").total.text || instant[1] !== stamp || instant[2])
            throw new Error("Missing period copy or matching clock " + JSON.stringify(instant));
        await p.click('[data-period="yesterday"]');
        await p.waitForSelector("#app-updated.fresh");
        if (!await p.evaluate(() => {
            document.querySelector('[data-period="month"]').click();
            return !!document.querySelector("#report-body .skeleton");
        })) throw new Error("A changed grant must invalidate other periods");
        await p.waitForSelector(".day-table");
    } },
    { name: "report-old-host", run: async p => {
        await p.click('[data-period="month"]');
        await p.waitForSelector(".day-table");
        if (!await p.evaluate(() => {
            document.querySelector('[data-period="today"]').click();
            return !!document.querySelector("#report-body .skeleton");
        })) throw new Error("Old hosts have no descriptor for immediate reuse");
        await p.waitForSelector("#report-body .hero");
        await nav(p, "deals");
        await p.waitForSelector(".trade-row");
        const close = fixture("trades").trades[0];
        if (await p.$(".trade-day") || !(await p.locator(".trade-row").first().textContent()).includes(close.closed_short_text || close.closed_text))
            throw new Error("Old hosts need their original dates without synthetic groups");
    } },
    { name: "deals-late-toggle", clock: true, api: () => ({
        "/api/trades": { trades: fixture("trades").trades.slice(0, 50), limit: 50 },
    }), run: async p => {
        await nav(p, "deals");
        const rows = p.locator(".trade-row");
        await rows.nth(49).waitFor({ state: "attached" });
        const list = await p.locator(".trade-list").elementHandle();
        await lateToggle(p, "deals");
        const poll = p.waitForResponse(r => r.url().endsWith("/api/trades") && r.ok());
        await p.clock.fastForward(16000);
        await poll;
        await settle(p);
        const afterPoll = await rows.count();
        const retained = await list.evaluate(node => node.isConnected);
        await nav(p, "report");
        await nav(p, "deals");
        const afterReturn = await rows.count();
        await p.evaluate(async base => (await import(base + "/js/tabs/shell.js")).reloadPane("trades", false), ASSET_BASE);
        await p.waitForSelector("#app-updated.fresh");
        const afterCold = await rows.count();
        if (!retained || [afterPoll, afterReturn, afterCold].some(n => n !== 50))
            throw new Error("Missing Deals list " + JSON.stringify({ retained, afterPoll, afterReturn, afterCold }));
    } },
    { name: "deals-layout", run: async p => {
        const issues = [];
        const inline = await phoneInsets(p);
        let pending;
        await p.route("**/api/trades", route => { pending = route; }, { times: 1 });
        await nav(p, "deals");
        const list = p.locator('section[data-tab="trades"] .skeleton');
        await list.waitFor();
        await shellShot(p, "deals-loading");
        if (await list.locator(".skel-hero").count() || await list.locator(".skel-row .skel").count() !== 16)
            issues.push("expected eight pairs without a headline");
        const trade = { ...CHART_TRADE, coin: "1000000XALPHABET", market: "XALPHAUSD", side: "sell",
            profit: -2.4, profit_text: "-2.40$", profit_pct: -0.8, profit_pct_text: "-0.80%",
            closed_day: "2026-10-16", closed_time_text: "12:39" };
        const reply = { json: { trades: [trade], limit: 50 } };
        await pending.fulfill(reply);
        await p.route("**/api/trades", route => route.fulfill(reply));
        await p.waitForSelector(".trade-row");
        const segment = p.locator('[data-seg="orders"]');
        const before = await segment.boundingBox();
        await segment.click();
        await p.waitForSelector('section[data-tab="orders"] .pane-summary');
        await settle(p);
        await shellShot(p, "deals-open");
        const after = await segment.boundingBox();
        const summary = await p.locator('section[data-tab="orders"] .pane-summary').boundingBox();
        if (inline && (JSON.stringify(before) !== JSON.stringify(after) || summary.y < after.y + after.height))
            issues.push("switch moved or overlaps summary " + JSON.stringify({ before, after, summary }));
        if (inline) {
            const dismiss = await p.evaluateHandle(async base => {
                const { showCmdLine } = await import(base + "/js/ui/cmd-line.js");
                return ["mini_cmd_cancel_order", "mini_panic_sell"].map(key =>
                    showCmdLine(window.telegramLabels.mini_cmd_unknown, "neg", { detail: window.telegramLabels[key], until: () => false }));
            }, ASSET_BASE);
            await settle(p);
            await shellShot(p, "deals-feedback");
            const stack = await p.locator(".cstack").boundingBox();
            const line = await p.locator('section[data-tab="orders"] .pane-summary').boundingBox();
            if (stack.height < tapOf(p) || line.height < 24 || (stack.x < line.x + line.width && stack.y < line.y + line.height - 1))
                issues.push("feedback overlaps the rail " + JSON.stringify({ stack, line }));
            await dismiss.evaluate(actions => actions.forEach(close => close()));
            await dismiss.dispose();
        }
        await p.click('[data-seg="trades"]');
        let ticks;
        await p.route("**/api/trade/ticks", route => { ticks = route; }, { times: 1 });
        await p.locator(".trade-row").press("Enter");
        await p.waitForSelector(".closed-detail .chart-loading");
        await settle(p);
        await shellShot(p, "tape-loading");
        const plot = p.locator(".closed-detail .chart-area:visible");
        const loading = await plot.boundingBox();
        if (await plot.locator(".chart-loading .skel").count() !== 3) issues.push("expected three tape bars");
        await ticks.fulfill({ json: tradeTicks("ok") });
        await plot.locator("canvas").waitFor();
        if (Math.abs((await plot.boundingBox()).height - loading.height) > 1) issues.push("tape shifted");
        const checkTape = async key => {
            const pane = await p.locator(".trade-detail .sheet-scroll").boundingBox();
            const box = await plot.boundingBox();
            if (box.y + box.height > pane.y + pane.height + 1 || box.height < 95)
                issues.push(key + " tape clipped " + JSON.stringify({ box, pane }));
        };
        if (inline) await checkTape("initial");
        if (await p.isVisible(".trade-panes .report-grip")) {
            const samples = [];
            await contrastReader(p, samples)([".selected .trade-profit", ".selected .trade-percent", ".selected .order-side",
                ".selected .trade-time", ".selected .trade-row-meta", ".selected .order-coin"]);
            console.log("Selected row", JSON.stringify(samples));
            if (samples.some(([, ratio]) => ratio < 4.5)) issues.push("low contrast");
            for (const key of ["Home", "End"]) {
                await p.locator(".trade-panes .report-grip").press(key);
                await settle(p);
                await shellShot(p, "tape-" + key);
                await checkTape(key);
            }
        }
        if (issues.length) throw new Error(issues.join(", "));
    } },
    { name: "deals-legacy", api: {
        "/api/trades": { trades: [{ ...fixture("trades").trades[0], coin: "1000000XALPHABET",
            market: "XALPHABETUSD", core_name: "CORE_A", closed_short_text: "21.12 14:32",
            profit: 1234567.89, profit_text: "+1234567.89$", profit_pct: 1234.56, profit_pct_text: "+1234.56%" }] },
    }, run: async p => {
        await phoneInsets(p);
        await nav(p, "deals");
        const box = await p.locator(".trade-row").evaluate(row => {
            const list = row.closest(".trade-list");
            const time = row.querySelector(".trade-time");
            const name = row.querySelector(".order-top");
            return { width: name.offsetWidth, overflow: list.scrollWidth - list.clientWidth,
                date: time.textContent, days: list.querySelectorAll(".trade-day").length,
                end: time.getBoundingClientRect().bottom, bottom: row.getBoundingClientRect().bottom };
        });
        if (box.days || box.date !== "21.12 14:32" || box.width < 96 || box.overflow || box.end > box.bottom)
            throw new Error("legacy trade squeezed or grouped " + JSON.stringify(box));
    } },
    { name: "deals-states", api: () => {
        let calls = 0;
        const states = ["loading", "catching_up", "no_tape", "archive_pending", "failed", "ok", "denied"];
        return { ...CHART_TRADES, "/api/trade/ticks": () => {
            const state = states[calls++];
            if (state === "denied") return { status: 403 };
            if (state === "failed") return { status: 500 };
            return { body: { ...tradeTicks(state), retry_in_ms: 60000 } };
        } };
    }, run: async (p, t) => {
        const { width, height } = p.viewportSize();
        const theme = await p.evaluate(() => document.documentElement.dataset.scheme);
        await nav(p, "deals");
        for (const [state, expected] of [["loading", null], ["pending", t.mini_chart_pending],
            ["missing", t.mini_chart_no_tape], ["archive", t.mini_chart_archive], ["error", t.mini_chart_error]]) {
            await p.locator(".trade-row").first().press("Enter");
            await settle(p);
            const body = p.locator(".closed-detail.sheet-scroll:visible");
            if (expected ? !(await body.textContent()).includes(expected) : !await body.locator(".chart-loading").count())
                throw new Error("Missing tape state " + state);
            if (!!await body.locator(".chart-retry").count() !== (state === "error")) throw new Error("Wrong retry in " + state);
            await p.screenshot({ path: path.join(SHOTS_OUT, `deals-${state}-${width}x${height}-${theme}.png`) });
            if (state === "error") {
                await body.locator(".chart-retry").click();
                await body.locator("canvas").waitFor();
            }
            await p.keyboard.press("Escape");
            if (await p.$(".trade-row.selected, .closed-detail canvas")) throw new Error("Escape did not stop the tape");
        }
        await p.locator(".trade-row").first().press("Enter");
        await p.waitForSelector('section[data-tab="trades"] .error');
        if (await p.$(".trade-row, .closed-detail canvas, .error button, #sheet:not([hidden])"))
            throw new Error("Tape access loss must retire the sheet and list without a retry");
    } },
    { name: "deals-detail", api: () => {
        const trade = { ...CHART_TRADE, rec_id: 0, market: "XALPHAUSD", coin: "1000000XALPHABET",
            core_name: "CORE_" + "X".repeat(59), closed_day: "2026-10-16", closed_time_text: "12:39",
            profit_text: "+1234567.89$", profit_pct_text: "+1234.56%" };
        const other = { ...trade, coin: "XBETA", new_rec_id: 771122, market: null, core_name: "CORE_B" };
        let reads = 0;
        return { "/api/trades": () => ({ body: { trades: [[trade, other], [other, trade], [other]][Math.min(reads++, 2)], limit: 50 } }) };
    }, run: async p => {
        const { width, height } = p.viewportSize();
        const theme = await p.evaluate(() => document.documentElement.dataset.scheme);
        const frame = name => p.screenshot({ path: path.join(SHOTS_OUT, `deals-${name}-${width}x${height}-${theme}.png`) });
        const check = async () => {
            const issues = await p.evaluate(() => {
                const errors = [];
                for (const node of document.querySelectorAll(".trade-list, .trade-row, .order-coin, .closed-detail, .closed-detail button, .trade-row .num, .trade-row-meta, .report-grip")) {
                    const box = node.getBoundingClientRect();
                    if (!box.width) continue;
                    if (node.scrollWidth > node.clientWidth + 1 || box.right > innerWidth + 1 ||
                        (node.matches("button, .report-grip") && (previewTarget(node).width < previewTap || previewTarget(node).height < previewTap - 0.01)))
                        errors.push([node.className, box.width, node.scrollWidth, box.height]);
                }
                return errors;
            });
            if (issues.length) throw new Error("Clipped or undersized trade content " + JSON.stringify(issues));
        };
        await nav(p, "deals");
        await p.waitForSelector(".trade-row");
        await check();
        await frame("long-list");
        await p.locator(".trade-row").first().press("Enter");
        const canvas = p.locator(".closed-detail canvas:visible");
        await canvas.waitFor();
        await settle(p);
        await check();
        await frame("tape");
        await p.locator('.closed-detail [data-range="30"]').click();
        await canvas.click();
        await p.waitForSelector(".closed-detail .chart-tip:visible");
        await frame("cursor");
        await p.locator(".closed-detail.sheet-scroll:visible").evaluate(node => { node.scrollTop = node.scrollHeight; });
        await frame("details");
        const inline = await p.evaluate(() => document.body.classList.contains("side-nav"));
        if (inline) {
            const refresh = () => p.evaluate(async base => (await import(base + "/js/tabs/shell.js")).refreshCurrent(), ASSET_BASE);
            const folded = await p.isVisible(".trade-panes.folded");
            const before = await canvas.evaluate(node => node.toDataURL());
            await p.evaluate(theme => window.previewScreen.theme(theme === "light" ? "dark" : "light"), theme);
            await settle(p);
            if (await canvas.evaluate(node => node.toDataURL()) === before) throw new Error("Tape kept the previous theme");
            await p.evaluate(theme => window.previewScreen.theme(theme), theme);
            await refresh();
            const target = '.trade-row.selected[data-trade="1001:new:770001"]:nth-child(3)';
            await p.waitForSelector(target, { state: "attached" });
            if (await p.isVisible(".trade-panes.folded") !== folded) throw new Error("Reordering changed the split");
            if (!await p.isVisible(target) && !await p.isVisible(".trade-panes.folded .sheet-close"))
                throw new Error("An obscured selection must offer a way back to the list");
            if (!await p.$('.trade-detail [data-range="30"].on')) throw new Error("Poll reset the selected tape");
            await frame("reordered");
            await refresh();
            await p.waitForSelector(".trade-detail canvas", { state: "detached" });
            if (await p.$(".trade-row.selected")) throw new Error("Evicted selection retained");
        } else await p.keyboard.press("Escape");
        await p.locator(".trade-row").last().press("Enter");
        await canvas.waitFor();
        await settle(p);
        if (await p.$(".closed-detail.sheet-head .coin-btn")) throw new Error("No live chart for an unknown market");
    } },
    { name: "deals-days", api: () => {
        const trades = fixture("trades").trades.slice(0, 50).map((row, i) => ({ ...row,
            closed_day: i === 1 ? "" : i < 3 ? "2026-09-28" : "2026-09-27",
            closed_time_text: i === 1 ? "" : "00:17", market: i ? "XALPHA" : null }));
        return { "/api/trades": { trades, limit: 50 } };
    }, run: async (p, t) => {
        await nav(p, "deals");
        await p.waitForSelector(".trade-row");
        const days = await p.locator(".trade-day").allTextContents();
        if (days.length !== 3 || !days[0].startsWith("28.09") || !days[1].startsWith("27.09") ||
            days[2] !== t.mini_trades_no_close || await p.locator(".trade-row").first().locator("svg").count() ||
            await p.locator(".trade-time").last().textContent() !== "—" ||
            !(await p.locator(".trade-row").first().textContent()).includes("00:17"))
            throw new Error("Expected report-zone days, then unknown closes: " + days);
    } },
    { name: "report-today", run: async () => {} },
    { name: "report-month", run: async (p) => { await p.click('[data-period="month"]'); await settle(p); } },
    { name: "report-month-scrolled", run: async (p) => {
        await p.click('[data-period="month"]'); await settle(p);
        await p.evaluate(() => {
            const rows = document.querySelectorAll(".day-table tbody tr");
            if (rows.length) rows[Math.floor(rows.length / 2)].scrollIntoView({ block: "center" });
        });
        await settle(p);
    } },
    { name: "cores", run: async (p) => {
        await nav(p, "cores");
        await checkGroupLayout(p, "cores");
    } },
    { name: "cores-group-open", run: async (p) => {
        await nav(p, "cores"); await openFirstGroup(p, "cores");
        await checkGroupLayout(p, "cores");
    } },
    { name: "cores-long-name", api: () => {
        const data = fixture("cores");
        data.cores[0].name = LONG_CORE;
        data.cores[0].balance.state = "stale";
        return { "/api/cores": data };
    }, run: async (p) => {
        await nav(p, "cores"); await openFirstGroup(p, "cores");
        await fullNameProblems(p, ".core-row .core-name");
    } },
    { name: "core-detail", run: async (p) => {
        await nav(p, "cores"); await openFirstGroup(p, "cores");
        await p.click('section[data-tab="cores"] .core-row'); await settle(p);
    } },
    // Exercise the armed chip and the distance of an emulated pending order beside a held one.
    { name: "trades-open-group-open", api: () => {
        const data = fixture("orders");
        const [held, armed] = data.orders;
        armed.panic_armed = true;
        const pending = { ...held, uid: "3", coin: "CCC", market: "CCCUSDT", emulator: true,
            pnl: null, pnl_usd: null, pnl_text: null, change_pct: null, change_text: null,
            to_entry_pct: 0.4, to_entry_text: "0.40%", entry_text: "0.4200", mark_text: null, volume_text: "500.0$" };
        data.orders.splice(2, 0, pending);
        return { "/api/orders": data };
    }, run: async (p) => {
        await nav(p, "deals"); await p.click('[data-seg="orders"]'); await openFirstGroup(p, "orders");
    } },
    { name: "deals-default-and-memory", run: async (p) => {
        await nav(p, "deals");
        await checkDealsSelection(p, "trades");
        await p.click('[data-seg="orders"]'); await settle(p);
        await checkDealsSelection(p, "orders");
        await nav(p, "cores"); await nav(p, "deals");
        await checkDealsSelection(p, "orders");
        await p.click('[data-seg="trades"]'); await settle(p);
        await nav(p, "report"); await nav(p, "deals");
        await checkDealsSelection(p, "trades");
    } },
    // A previous day's timestamp must leave even near-identical linked symbols distinct.
    { name: "trades-dated", api: {
        "/api/trades": { trades: ["XALPHAB", "XALPHABC"].map((coin) => ({
            ...fixture("trades").trades[0], coin, market: coin + "USD", core_name: LONG_CORE, closed_short_text: "28.09 14:13",
        })), limit: 50 },
    }, run: async (p) => {
        await nav(p, "deals");
        await fullNameProblems(p, ".trade-row-meta");
        const sizes = await p.locator(".trade-row .coin-btn").evaluateAll((buttons) =>
            buttons.map((b) => [b.scrollWidth, b.clientWidth]));
        if (sizes.length !== 2 || sizes.some(([need, have]) => need > have + 1)) {
            throw new Error("dated trades clip the coin or glyph: " + JSON.stringify(sizes));
        }
    } },
    // The second confirmation on the same sheet must reverse the accepted command.
    { name: "order-sheet-panic", api: () => {
        const order = { ...CHART_ORDER, emulator: true };
        const real = { ...CHART_ORDER, uid: "555", entry_text: "2.4189" };
        const other = { ...real, uid: "556", market: "OTHER", entry_text: "9.9999" };
        return {
            "/api/orders": { orders: [order, real, other], can_control: true },
            "/api/panic": (raw) => {
                order.panic_armed = JSON.parse(raw).on;
                return { body: { ...OK, armed: order.panic_armed } };
            },
        };
    }, run: async (p, t) => {
        await openChartOrder(p);
        const panic = p.locator("#sheet .cmd-danger");
        await p.evaluate(() => {
            window.confirms = [];
            window.Telegram.WebApp.showConfirm = (text, done) => { window.confirms.push(text); done(true); };
        });
        const targets = [];
        for (const label of [t.mini_panic_sell, t.mini_panic_off]) {
            const shown = await panic.innerText();
            const sent = p.waitForRequest("**/api/panic");
            await panic.click();
            targets.push((await sent).postDataJSON().on);
            await p.waitForSelector("#sheet .cmd-danger:enabled");
            if (!shown.includes(label)) throw new Error("stale Panic Sell label: " + shown + " targets " + targets);
        }
        const confirms = await p.evaluate(() => window.confirms);
        if (!confirms[0].includes("LONG 2.4185 (E)") || !confirms[0].includes("LONG 2.4189") ||
            confirms[0].includes("9.9999") || !confirms[0].includes(t.mini_panic_other_cores.replace("{coin}", CHART_ORDER.coin)))
            throw new Error("Incorrect Panic market: " + confirms[0]);
        if (targets.join() !== "true,false" || confirms[1] !== t.mini_panic_off_confirm.replace("{coin}", CHART_ORDER.coin).replace("{core}", CHART_ORDER.core_name)) {
            throw new Error("stale Panic Sell confirmation or target: " + JSON.stringify({ confirms, targets }));
        }
    } },
    // Queue the sheet's first tick behind a pull, then cancel both in the same event turn.
    { name: "order-sheet-resume", api: () => chartOrders(liveFeed()), run: async (p) => {
        await nav(p, "deals"); await p.click('[data-seg="orders"]'); await openFirstGroup(p, "orders");
        await p.evaluate(() => {
            window.scrollTo(0, 0);
            // Bubble past the list's touchend handler, which starts the read synchronously.
            document.addEventListener("touchend", () => {
                if (!document.querySelector(".pull-refresh.spinning")) throw new Error("expected a pending pull");
                document.querySelector(".order-row").click();
                document.querySelector("#sheet .cmd-danger").click();
            }, { once: true });
        });
        await touchDrag(p, 'section[data-tab="orders"]', [180, 160], [180, 380]);
        await p.waitForSelector("#sheet .chart-wrap[data-ticks]", { timeout: 5000 });
    } },
    { name: "trades-closed", run: async (p) => {
        await nav(p, "deals"); await p.click('[data-seg="trades"]');
        await p.waitForSelector('section[data-tab="trades"] .trade-row, section[data-tab="trades"] .group-head');
        await settle(p);
    } },
    { name: "trade-sheet", run: async (p) => {
        await nav(p, "deals"); await p.click('[data-seg="trades"]');
        const head = await p.$('section[data-tab="trades"] .group-head');
        if (head) { await head.click(); await settle(p); }
        await p.click('section[data-tab="trades"] .trade-row'); await settle(p);
    } },
    { name: "trade-sheet-no-volume", api: {
        "/api/trades": { trades: [{ ...fixture("trades").trades[0], volume_text: null }], limit: 50 },
    }, run: async (p) => { await openTrade(p, 0); } },
    // Row 2 names its strategy, row 6 carries none and is not marked manual (row 1 is manual).
    { name: "trade-sheet-strategy", run: async (p) => { await openTrade(p, 1); } },
    { name: "trade-sheet-unknown", run: async (p) => { await openTrade(p, 5); } },
    { name: "strategy-markets", api: () => {
        const api = coinStrategies();
        const cores = api["/api/strategies"].cores;
        cores.forEach((core, i) => { core.core_name = "CORE_A / " + "X".repeat(26) + "_" + i; });
        cores[0].folders[0].strategies[0].coins = ["XALPHA", "XBETA", "XGAMMA", "XDELTA", "XEPSILON"]
            .map(coin => ({ coin, market: coin + "USD" }));
        return api;
    }, run: async p => {
        await phoneInsets(p);
        await nav(p, "strategies");
        await openFirstGroup(p, "strategies");
        const buttons = p.locator(".strategy-coins").first().locator("button");
        const height = await buttons.evaluateAll((nodes, gap) => {
            let bottom = nodes[0].closest(".strategy-details").querySelector(".strategy-open").getBoundingClientRect().bottom;
            let top = -Infinity;
            for (const node of nodes) {
                const box = node.getBoundingClientRect();
                if (box.height < previewTap || (box.top !== top && box.top < bottom + gap - 0.1))
                    throw new Error("strategy coin targets overlap or lack their gap: " + (box.top - bottom));
                top = box.top;
                bottom = box.bottom;
            }
            return nodes[0].offsetHeight;
        }, sz(p, 6));
        await checkGroupLayout(p, "strategies");
        const clipped = await p.locator(".strategy-sticky").evaluateAll(heads => heads.slice(0, 2).some(head =>
            head.scrollHeight > head.clientHeight + 1 || head.scrollWidth > head.clientWidth + 1));
        if (clipped) throw new Error("adjacent core names must fit their headings");
        await screenContrast(p, [".strategy-coins button", ".strategy-sum", ".strategy-list .core-name"]);
        await buttons.first().evaluate(node => node.scrollIntoView({ block: "end" }));
        await shellShot(p, "strategy-coins");
        const sent = p.waitForRequest("**/api/coin/ticks");
        await buttons.first().click({ position: { x: 12, y: height - 4 } });
        if ((await sent).postDataJSON().market !== "XALPHAUSD") throw new Error("wrong market at button edge");
    } },
    { name: "strategies-open", run: async (p) => {
        await nav(p, "strategies"); await openFirstGroup(p, "strategies");
        await checkGroupLayout(p, "strategies");
    } },
    // The editor of one strategy, then a draft typed into it.
    { name: "strategy-editor", run: async (p) => {
        await openStrategyEditor(p);
        await checkEditorLayout(p);
    } },
    // A wide screen keeps the editor beside the tree, as the terminal's Strategies window: no
    // sheet, the open row marked, a setting being typed survives the list's poll, and Close
    // empties the pane.
    { name: "strategy-editor-wide", viewports: [{ width: 1180, height: 820 }, { width: 820, height: 1180 }], run: async (p) => {
        await openStrategyEditor(p);
        await checkEditorLayout(p);
        const state = await p.evaluate(() => ({
            inPane: !!document.querySelector(".strategy-pane .strategy-form"),
            sheet: !!document.querySelector("#sheet:not([hidden]) .strategy-form"),
            current: document.querySelectorAll(".strategy-row.current").length,
            pane: getComputedStyle(document.querySelector(".strategy-pane-col")).display,
        }));
        if (!state.inPane || state.sheet || state.current !== 1 || state.pane === "none") {
            throw new Error(`the editor must open beside the tree: ${JSON.stringify(state)}`);
        }
        const input = p.locator('.strategy-pane .strategy-field-value textarea').first();
        await input.click();
        await input.fill("31");
        // Repaint the list column while typing (the poll does the same on new data; a script
        // click on Select repaints it now without moving the focus): the pane is not part of it.
        const typed = await p.evaluate(() => {
            const before = document.querySelector(".strategy-list .strategy-row");
            document.querySelector('section[data-tab="strategies"] .strategy-tools .text-btn').click();
            const repainted = !before.isConnected;
            const node = document.activeElement;
            return { repainted, inPane: !!(node && node.closest(".strategy-pane")), value: node ? node.value : null };
        });
        if (!typed.repainted) throw new Error("the check must repaint the list column");
        if (!typed.inPane || typed.value !== "31") throw new Error(`the list's poll must leave the pane alone: ${JSON.stringify(typed)}`);
        await settle(p);
    } },
    { name: "strategy-editor-wide-closed", viewports: [{ width: 1180, height: 820 }], run: async (p) => {
        await openStrategyEditor(p);
        await p.click(".strategy-pane .sheet-close");
        const state = await p.evaluate(() => ({
            empty: !!document.querySelector(".strategy-pane .strategy-pane-empty"),
            form: !!document.querySelector(".strategy-pane .strategy-form"),
            current: document.querySelectorAll(".strategy-row.current").length,
        }));
        if (!state.empty || state.form || state.current !== 0) throw new Error(`Close must empty the pane: ${JSON.stringify(state)}`);
    } },
    { name: "strategy-editor-draft", run: async (p, t) => {
        await openStrategyEditor(p);
        const note = p.locator(".strategy-sec-note").first();
        const total = await note.innerText();
        await p.fill('.strategy-field-input[aria-label="OrderSize"]', "30");
        checkSectionCountText(await note.innerText(), total, t, 1);
        await p.fill('.strategy-field-input[aria-label="OrderSize"]', "25");
        if (await note.innerText() !== total) throw new Error("restoring a value must clear the section's change count");
        await p.fill('.strategy-field-input[aria-label="OrderSize"]', "30");
        await p.fill('.strategy-field-input[aria-label="MaxActiveOrders"]', "3x");
        checkSectionCountText(await note.innerText(), total, t, 2);
        await settle(p);
    } },
    // Discard takes effect even if the replacement read never delivers a new form.
    { name: "strategy-editor-discard", api: () => {
        let first = true;
        return { "/api/strategy/params": (raw) => {
            if (!first) return { status: 500 };
            first = false;
            return { body: strategyParamsReply(raw) };
        } };
    }, run: async (p, t) => {
        await openStrategyEditor(p);
        const size = p.locator('[aria-label="OrderSize"]');
        const note = p.locator(".strategy-sec-note").first();
        const total = await note.innerText();
        await size.fill("30");
        await p.locator(".strategy-editor-footer").getByRole("button", { name: t.mini_editor_reload }).click();
        await p.waitForSelector(".strategy-editor-msg.neg");
        if (await size.inputValue() !== "25" || await note.innerText() !== total ||
            await p.locator(".strategy-field.edited").count() || !await p.locator(".strategy-editor-save").isDisabled()) {
            throw new Error(`discard left OrderSize=${await size.inputValue()}, count=${await note.innerText()}`);
        }
    } },
    // Another client applied one of two drafts. Only the other should survive the new revision.
    { name: "strategy-editor-reopen", api: () => {
        let first = true;
        return { "/api/strategy/params": (raw) => {
            const body = strategyParamsReply(raw);
            if (!first) {
                body.targets[0].revision++;
                body.sections[0].fields.find((field) => field.name === "OrderSize").value = "30";
            }
            first = false;
            return { body };
        } };
    }, run: async (p, t) => {
        await openStrategyEditor(p);
        const note = p.locator(".strategy-sec-note").first();
        const total = await note.innerText();
        await p.fill('[aria-label="OrderSize"]', "30");
        await p.fill('[aria-label="MaxActiveOrders"]', "4");
        await p.click(".sheet-head .sheet-close");
        await p.click('section[data-tab="strategies"] .strategy-open');
        await p.waitForSelector(".strategy-form");
        const count = await note.innerText();
        const edit = await submitStrategyEdit(p);
        if (JSON.stringify(edit.fields) !== '{"MaxActiveOrders":"4"}' || edit.targets[0].revision !== 1765400000001) {
            throw new Error(`reopened count=${count}, submitted ${JSON.stringify(edit)}`);
        }
        checkSectionCountText(count, total, t, 1);
    } },
    // A folder selected for a group edit, and the editor it opens: shared settings, mixed values.
    { name: "strategies-selecting", run: async (p) => { await selectFirstFolder(p); } },
    // Folders the core lists interleaved (A, X, A/B, then A again, and Deep/Er/Est with nothing
    // but folders above it): each still sits under its parent, as in the terminal's tree.
    { name: "strategies-tree-nested", api: { "/api/strategies": (() => {
        const base = fixture("strategies");
        const one = (i, kind) => ({ ...base.cores[0].folders[0].strategies[0], id: String(900 + i), name: "Tree Strategy " + i, kind });
        const folders = [
            // `names` and `keys` as the host sends them, decoded by MoonProto.
            { path: "", names: [], keys: [], strategies: [one(1, "MoonShot")] },
            { path: "A", names: ["A"], keys: ["A"], strategies: [one(2, "Drops")] },
            { path: "X", names: ["X"], keys: ["X"], strategies: [one(3, "Delta")] },
            { path: "A/B", names: ["A", "B"], keys: ["A", "A/B"], strategies: [one(4, "Drops")] },
            { path: "A", names: ["A"], keys: ["A"], strategies: [one(5, "Drops")] },
            { path: "Deep/Er/Est", names: ["Deep", "Er", "Est"], keys: ["Deep", "Deep/Er", "Deep/Er/Est"], strategies: [one(6, "Watcher")] },
        ];
        return { ...base, cores: [{ ...base.cores[0], folders }] };
    })() }, run: async (p) => {
        await nav(p, "strategies"); await openFirstGroup(p, "strategies");
        const rows = await p.locator('section[data-tab="strategies"] .strategy-folder-name, section[data-tab="strategies"] .strategy-open').allInnerTexts();
        const want = ["Tree Strategy 1", "A", "Tree Strategy 2", "Tree Strategy 5", "B", "Tree Strategy 4", "X", "Tree Strategy 3", "Deep", "Er", "Est", "Tree Strategy 6"];
        // Folder names are drawn upper-case by the stylesheet, so the text compares case-blind; a
        // running strategy's name carries the "●" dot, which is not part of the order.
        const norm = (list) => JSON.stringify(list.map((t) => t.replace("●", "").trim().toLowerCase()));
        if (norm(rows) !== norm(want)) throw new Error(`tree order ${JSON.stringify(rows)}`);
    } },
    { name: "strategy-editor-group", run: async (p) => {
        await selectFirstFolder(p);
        await p.click(".strategy-edit-picked"); await p.waitForSelector(".strategy-form"); await settle(p);
        if (!await p.evaluate(() => document.querySelector(".strategy-field-check").indeterminate)) {
            throw new Error("a mixed checkbox must not look unchecked");
        }
    } },
    // Searching rebuilds the mixed control. Erasing must still revert, and only Empty may clear.
    { name: "strategy-editor-group-empty", run: async (p, t) => {
        await selectFirstFolder(p);
        await p.click(".strategy-edit-picked");
        const coins = p.locator('[aria-label="CoinsWhiteList"]');
        await coins.fill("ETH");
        await p.fill(".strategy-editor-search", "Coins");
        await coins.fill("");
        if (!await p.locator(".strategy-editor-save").isDisabled() || await p.locator(".strategy-field.edited").count() ||
            await coins.getAttribute("placeholder") !== t.mini_editor_mixed) {
            throw new Error("erasing mixed text after search must restore the mixed hint and disable Save");
        }
        await p.click(".strategy-field-empty");
        const edit = await submitStrategyEdit(p);
        if (edit.targets.length < 2 || JSON.stringify(edit.fields) !== '{"CoinsWhiteList":""}') {
            throw new Error(`explicit Empty must clear the group field: ${JSON.stringify(edit)}`);
        }
    } },
    // The core moved the strategy since the read: the save is refused and the drafts stay.
    { name: "strategy-editor-stale", api: {
        "/api/strategy/edit": { ok: false, error: "stale", stale: ["18446744073709551615"], invalid: [] },
    }, run: async (p) => {
        await openStrategyEditor(p);
        await p.fill('.strategy-field-input[aria-label="OrderSize"]', "30");
        await p.click(".strategy-editor-save"); await settle(p);
    } },
    { name: "strategy-keyboard", viewports: [{ width: 844, height: 390 }], run: async p => {
        await openStrategyEditor(p);
        const size = p.locator('[aria-label="OrderSize"]');
        await size.fill("30x");
        await p.setViewportSize({ width: p.viewportSize().width, height: 176 });
        await settle(p);
        const field = await size.boundingBox();
        const footer = await p.locator(".strategy-editor-footer").boundingBox();
        const form = await p.locator(".strategy-editor-form").boundingBox();
        if (await p.isVisible(".strategy-editor-search") || field.y < form.y - 1 ||
            field.y + field.height > footer.y + 1 || footer.y + footer.height > 177 || field.height < tapOf(p) ||
            !await size.evaluate(n => n === document.activeElement)) throw new Error("Keyboard covers field " + JSON.stringify({ field, form, footer }));
    } },
    { name: "strategy-list-stale", viewports: [{ width: 844, height: 390 }], run: async p => {
        await openStrategyEditor(p);
        const size = p.locator('[aria-label="OrderSize"]');
        await size.fill("30");
        const split = await p.isVisible(".strategy-pane");
        const before = await size.boundingBox();
        await p.route("**/api/strategies", route => route.fulfill({ status: 500, json: {} }));
        await p.evaluate(async base => (await import(base + "/js/tabs/shell.js")).refreshCurrent(), ASSET_BASE);
        await p.waitForSelector(".stale-bar", { state: "attached" });
        await settle(p);
        const bar = await p.locator(".stale-bar").boundingBox();
        const list = await p.locator(".strategy-list").boundingBox();
        if (split && (bar.x + bar.width > list.x + list.width + 1 || Math.abs((await size.boundingBox()).y - before.y) > 1 ||
            !await size.evaluate(n => n === document.activeElement && n.value === "30")))
            throw new Error("List warning moved the draft " + JSON.stringify({ before, bar, list }));
    } },
    { name: "strategy-stale-target", api: {
        "/api/strategy/edit": raw => ({ body: { ok: false, error: "stale", stale: [JSON.parse(raw).targets[1].id] } }),
    }, run: async (p, t) => {
        await selectFirstFolder(p);
        await p.click(".strategy-edit-picked");
        await p.fill('[aria-label="OrderSize"]', "31");
        await p.click(".strategy-editor-save");
        await p.waitForSelector(".strategy-editor-msg.neg");
        const names = await p.locator(".strategy-row.picked .strategy-open").allTextContents();
        const msg = await p.innerText(".strategy-editor-msg");
        if (!msg.includes(names[1].replace("●", "")) || msg.includes(names[0].replace("●", "")) || !msg.includes(t.mini_editor_stale))
            throw new Error("Wrong stale target " + msg);
    } },
    { name: "strategy-refused", api: {
        "/api/strategy/edit": { ok: false, error: "invalid", invalid: ["OrderSize", "MaxActiveOrders"] },
    }, run: async p => {
        await openStrategyEditor(p);
        await p.fill('[aria-label="OrderSize"]', "257");
        await p.fill('[aria-label="MaxActiveOrders"]', "256");
        await p.click(".strategy-editor-save");
        await p.waitForSelector(".strategy-editor-msg.neg");
        await p.fill('[aria-label="MaxActiveOrders"]', "4");
        const msg = await p.innerText(".strategy-editor-msg");
        if (msg.includes("MaxActiveOrders") || !msg.includes("OrderSize")) throw new Error("Stale field refusal " + msg);
        await p.fill('[aria-label="OrderSize"]', "42");
        if (await p.textContent(".strategy-editor-msg")) throw new Error("Correction left a refusal");
    } },
    { name: "strategy-start", clock: true, api: { "/api/core/switch": OK }, run: async (p, t) => {
        await nav(p, "strategies");
        await openFirstGroup(p, "strategies");
        await p.locator(".strategy-run").first().click();
        await p.waitForSelector(".cmd-status.pos");
        await p.clock.fastForward(3000);
        const msg = await p.innerText("#cmd-status");
        await p.clock.fastForward(1200);
        if (!msg.includes(t.mini_strategy_start) || !msg.includes(t.mini_cmd_sent) || await p.textContent("#cmd-status"))
            throw new Error("Start acknowledgement duration or label " + msg);
    } },
    { name: "strategy-read-error", api: { "/api/strategies": () => ({ status: 500 }) }, run: async (p, t) => {
        await nav(p, "strategies");
        const panel = p.locator('section[data-tab="strategies"] .error');
        const title = await panel.locator("h3").textContent();
        const icon = await panel.locator("path").first().getAttribute("d");
        await shellShot(p, "strategy-500");
        await screenContrast(p, [".error h3", ".error .retry"]);
        await p.route("**/api/strategies", route => route.abort(), { times: 1 });
        await panel.locator(".retry").click();
        await settle(p);
        const offline = await panel.locator("h3").textContent();
        if (title !== t.mini_error_read || offline !== t.mini_error_noreply ||
            icon === await panel.locator("path").first().getAttribute("d"))
            throw new Error("Strategies 500 and offline states " + JSON.stringify({ title, offline }));
    } },
    ...["search", "schema", "common"].map(kind => ({
        name: "strategy-empty-" + kind,
        api: { "/api/strategy/params": raw => {
            const body = strategyParamsReply(raw);
            if (kind === "schema") body.schema = false;
            if (kind === "common") body.sections = [];
            return { body };
        } },
        run: async p => {
            await phoneInsets(p);
            if (kind === "common") {
                await selectFirstFolder(p);
                await p.click(".strategy-edit-picked");
            } else {
                await nav(p, "strategies");
                await openFirstGroup(p, "strategies");
                await p.click(".strategy-open");
                if (kind === "search") await p.fill(".strategy-editor-search", "xyz");
            }
            const empty = p.locator(".strategy-editor-empty");
            await empty.waitFor();
            await settle(p);
            await screenContrast(p, [".strategy-editor-empty"]);
            const missingReason = await p.locator(".strategy-editor-footer button:disabled").evaluateAll(buttons =>
                buttons.some(b => b.getAttribute("aria-disabled") !== "true" || !b.title));
            if (missingReason) throw new Error("Unexplained disabled editor action");
            const box = await empty.evaluate(node => ({
                height: node.clientHeight, needed: node.scrollHeight, overflow: node.scrollWidth - node.clientWidth,
                pageOverflow: document.documentElement.scrollWidth - innerWidth,
            }));
            if (box.height < box.needed || box.overflow || box.pageOverflow)
                throw new Error("Clipped editor message " + JSON.stringify(box));
        },
    })),
    { name: "strategy-lost-away", run: async (p, t) => {
        await nav(p, "strategies");
        await openFirstGroup(p, "strategies");
        let pending;
        await p.route("**/api/strategy/toggle", route => { pending = route; });
        await p.locator(".strategy-check").first().click();
        await nav(p, "settings");
        await pending.fulfill({ status: 504, json: {} });
        const line = p.locator("#cmd-status .neg");
        await line.waitFor();
        await settle(p);
        await shellShot(p, "strategy-away");
        const core = fixture("strategies").cores[0];
        const expected = t.mini_cmd_late.replace("{action}", t.mini_strategy_toggle)
            .replace("{target}", core.folders[0].strategies[0].name + " · " + core.core_name)
            .replace("{result}", t.mini_strategy_check);
        if (!t.mini_strategy_check || await line.textContent() !== expected)
            throw new Error("incorrect late receipt " + await line.textContent());
        await nav(p, "strategies");
        await line.waitFor({ state: "detached" });
    } },
    { name: "strategy-stop-lost", clock: true, api: { "/api/core/switch": () => ({ status: 504 }) }, run: async (p, t) => {
        await nav(p, "strategies");
        await openFirstGroup(p, "strategies");
        await p.locator(".strategy-run.cmd-danger").first().click();
        await p.waitForSelector(".cmd-status.neg");
        await p.clock.fastForward(4500);
        const msg = await p.innerText("#cmd-status");
        if (!msg.includes(t.mini_strategy_stop) || !msg.includes(t.mini_cmd_unknown_core))
            throw new Error("Missing unresolved stop receipt " + msg);
    } },
    ...[false, true].map(lost => ({
        name: lost ? "strategy-lost" : "strategy-loading", run: async (p, t) => {
            if (lost) {
                await nav(p, "strategies");
                await openFirstGroup(p, "strategies");
                await p.route("**/api/strategy/toggle", route => route.fulfill({ status: 504, json: {} }));
            }
            await p.route("**/api/strategies", () => {});
            if (lost) await p.locator(".strategy-check").first().click();
            else await nav(p, "strategies");
            await p.waitForSelector(".strategy-list .skel");
            if (lost && !(await p.innerText(".cmd-status.neg")).includes(t.mini_strategy_unknown))
                throw new Error("missing live strategy refresh receipt");
            const rows = await p.locator(".strategy-list .skel-row").evaluateAll(rows => rows.map(n => [n.offsetHeight, n.childElementCount]));
            if (rows.length !== 8 || rows.some(([h, count]) => h < tapOf(p) || count !== 3) || lost && !await p.isVisible(".cmd-status.neg"))
                throw new Error("Wrong list skeleton or lost receipt " + JSON.stringify(rows));
        },
    })),
    { name: "strategy-no-rows", api: { "/api/strategies": { cores: [] } }, run: async p => {
        await nav(p, "strategies");
        await screenContrast(p, [".strategy-list .empty p"]);
    } },
    // A viewer reads the settings and has no save.
    { name: "strategy-editor-viewer", api: {
        "/api/strategy/params": (raw) => ({ body: { ...strategyParamsReply(raw), can_edit: false } }),
    }, run: async p => {
        await openStrategyEditor(p);
        await screenContrast(p, [".strategy-editor-search::placeholder", ".strategy-editor-footer .sub"]);
        if (await p.locator(".strategy-field-value :is(input:enabled,textarea,select)").count() ||
            !await p.locator(".strategy-field-check:disabled:checked").count() ||
            !await p.locator(".strategy-field-value").filter({ hasText: "25" }).count())
            throw new Error("Viewer needs plain readable values");
    } },
    { name: "strategy-viewer-denied", api: {
        "/api/strategy/params": raw => {
            const body = strategyParamsReply(raw);
            body.can_edit = false;
            const fields = body.sections.flatMap(s => s.fields);
            fields.find(f => f.name === "AutoBuy").value = "";
            fields.find(f => f.name === "StrategyName").value = "UNIT_".repeat(18);
            fields.find(f => f.name === "CoinsWhiteList").value = "";
            return { body };
        },
    }, run: async p => {
        await openStrategyEditor(p);
        const row = name => p.locator(".strategy-field").filter({ hasText: name });
        const long = await row("StrategyName").locator(".strategy-field-value").boundingBox();
        const short = await row("OrderSize").locator(".strategy-field-value").boundingBox();
        const empty = await row("CoinsWhiteList").locator(".strategy-field-value").innerText();
        const off = await row("AutoBuy").locator("input:disabled:not(:checked)").count();
        await p.route("**/api/strategies", route => route.fulfill({ status: 403, json: {} }));
        await p.evaluate(async base => (await import(base + "/js/tabs/shell.js")).refreshCurrent(), ASSET_BASE);
        await p.waitForSelector(".strategy-editor-msg.neg");
        const controls = await p.locator(".strategy-field-value :is(input:enabled,textarea,select)").count();
        if (long.width <= short.width || empty !== "—" || off !== 1 || controls)
            throw new Error("Viewer state " + JSON.stringify({ long, short, empty, off, controls }));
    } },
    // Cores carries the account total. Figures stay masked until the eye toggle.
    { name: "cores-total-masked", run: async (p) => { await nav(p, "cores"); await openFirstGroup(p, "cores"); } },
    { name: "cores-total-unmasked", run: async (p) => {
        await nav(p, "cores"); await p.click(".eye-btn"); await openFirstGroup(p, "cores");
    } },
    { name: "cores-coins-expanded", run: async (p) => {
        await nav(p, "cores");
        await p.click(".eye-btn");
        await openFirstGroup(p, "cores");
        await p.click('section[data-tab="cores"] .coin-chev');
        await settle(p);
        await assertCoinQtyFits(p);
    } },
    { name: "notify-late-toggle", run: async p => {
        await openNotifications(p);
        await p.click('[data-settings-card="trades"] [role=switch]');
        const profit = p.locator('[data-settings="profit"]');
        await profit.fill("42");
        const clock = p.locator("#app-updated");
        const stamp = await clock.getAttribute("title");
        let reads = 0;
        p.on("request", r => { if (r.url().endsWith("/api/notify")) reads++; });
        await lateToggle(p, "settings");
        const after = await clock.getAttribute("title");
        const draft = await profit.inputValue();
        const enabled = await p.isEnabled("[data-settings-save]");
        await p.click("#app-more");
        const more = await p.innerText("#sheet .chart-updated");
        if (!stamp || after !== stamp || !more.includes(stamp) || reads || draft !== "42" || !enabled)
            throw new Error("Settings snapshot changed " + JSON.stringify({ stamp, after, more, reads, draft, enabled }));
    } },
    { name: "notify-unconfirmed", api: { "/api/notify/save": () => ({ status: 504 }) }, run: async (p, t) => {
        await openNotifications(p);
        await p.click('[data-settings-card="trades"] [role=switch]');
        const save = p.locator("[data-settings-save]");
        const before = await save.boundingBox();
        await save.click();
        await p.waitForSelector(".settings-status button");
        const check = await p.locator(".settings-status button").boundingBox();
        const after = await save.boundingBox();
        if (Math.abs(after.y - before.y) > 1 || check.y + check.height > after.y + 1 ||
            await p.locator(".settings-status.error").count() || !(await p.innerText(".settings-status")).includes(t.mini_settings_unconfirmed))
            throw new Error("Unconfirmed save displaced the footer " + JSON.stringify({ before, after, check }));
    } },
    { name: "notify-late", api: { "/api/notify/save": () => ({ status: 504 }) }, run: async (p, t) => {
        await openNotifications(p);
        await p.click('[data-settings-card="trades"] [role=switch]');
        await p.click("[data-settings-save]");
        await p.waitForSelector(".settings-status button");
        const save = p.locator("[data-settings-save]");
        const before = await save.boundingBox();
        await p.evaluate(async ([base, text]) => {
            (await import(base + "/js/ui/cmd-line.js")).showCmdLine(text, "warn");
        }, [ASSET_BASE, t.mini_strategy_unknown]);
        await settle(p);
        const after = await save.boundingBox();
        const footer = await p.locator(".settings-save-wrap").boundingBox();
        const receipt = await p.locator("#cmd-status .cmd-status").boundingBox();
        if (Math.abs(after.y - before.y) > 1 || (receipt.x + receipt.width > footer.x && receipt.y + receipt.height > footer.y + 1))
            throw new Error("Late result overlaps or moves footer " + JSON.stringify({ before, after, receipt, footer }));
    } },
    { name: "notify-wrap", viewports: [{ width: 844, height: 390 }], scales: ["large"], run: async p => {
        await openNotifications(p);
        await p.click('[data-settings-card="trades"] [role=switch]');
        const grip = p.locator(".settings-divider:visible");
        const amount = p.locator('[data-settings="profit"]');
        const text = "0." + "0".repeat(33) + "1";
        if (await grip.count()) await grip.press("Home");
        await amount.fill(text);
        if (await grip.count()) await grip.press("End");
        await settle(p);
        await amount.scrollIntoViewIfNeeded();
        const size = await amount.evaluate(n => [n.scrollHeight, n.clientHeight]);
        if (size[0] > size[1] + 1 || await amount.inputValue() !== text) throw new Error("Amount clipped " + size);
    } },
    ...["all", "only"].map(kind => ({
        name: "notify-empty-" + kind, api: () => {
            const data = fixture("notify");
            data.cores = [];
            data.settings.trades.cores = { kind, ids: [] };
            return { "/api/notify": data };
        }, run: async (p, t) => {
            await openNotifications(p);
            if (kind === "all") await p.click('[data-settings="scope-only"]');
            const reason = await p.innerText(".settings-core-error");
            if (await p.isVisible("[data-settings-search]") || reason.includes(t.mini_settings_no_access) !== (kind === "only") ||
                !await p.isDisabled("[data-settings-save]") || await p.getAttribute('[data-settings="scope-only"]', "aria-pressed") !== "true")
                throw new Error("Unexpected zero-core picker " + reason);
        },
    })),
    { name: "notify-skeleton", run: async p => {
        let resume;
        const held = new Promise(resolve => { resume = resolve; });
        await p.route("**/api/notify", async route => {
            await held;
            await route.fulfill({ json: fixture("notify") });
        });
        await nav(p, "settings");
        const large = p.locator('[data-settings="ui-scale:large"]');
        const box = await large.boundingBox();
        const before = await p.evaluate(() => localStorage.getItem("mt_ui_scale"));
        await p.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
        const active = await large.evaluate(b => { b.focus(); return document.activeElement === b; });
        const chevron = await p.isVisible(".settings-loading .chev");
        resume();
        await p.waitForSelector(".settings-loading", { state: "detached" });
        if (active || chevron || before !== await p.evaluate(() => localStorage.getItem("mt_ui_scale")))
            throw new Error("Loading controls are active or show navigation");
        await large.press("Space");
        if (await large.getAttribute("aria-pressed") !== "true") throw new Error("Scale remained inert");
    } },
    { name: "notify-cloud", before: p => p.addInitScript(() => {
        window.Telegram.WebApp.CloudStorage = {
            getItem() {}, setItem() {}, getItems: (_, done) => { window.finishCloud = done; },
        };
    }), run: async p => {
        await nav(p, "settings");
        await p.click('[data-settings-category="chart"]');
        const compact = p.locator('[data-settings="chart-detects:true"]');
        await compact.press("Space");
        const kept = await compact.evaluate(b => {
            const menu = document.querySelector(".settings-menu");
            const detail = b.closest(".settings-content");
            const y = detail.scrollTop;
            const left = menu?.scrollTop;
            window.finishCloud(null, {});
            return b === document.activeElement && b.isConnected && b.getAttribute("aria-pressed") === "true" &&
                y === detail.scrollTop && left === menu?.scrollTop;
        });
        if (!kept) throw new Error("Cloud reply lost chart focus or scroll");
    } },
    { name: "notify-cloud-adopt", before: p => p.addInitScript(() => {
        window.Telegram.WebApp.CloudStorage = {
            getItem(key, done) { if (key === "mt_detects_add_to_chart") window.finishDetects = done; },
            setItem() {},
            getItems(_, done) { window.finishCloud = done; },
        };
    }), run: async (p, t) => {
        await nav(p, "settings");
        await p.click('[data-settings-category="chart"]');
        const compact = p.locator('[data-settings="chart-detects:true"]');
        await compact.focus();
        const focused = await compact.evaluate(b => {
            window.finishCloud(null, { mt_chart_layers: JSON.stringify({ v: 2, compact: true, mark: false }) });
            window.finishDetects(null, "1");
            return b === document.activeElement;
        });
        if (!focused || await compact.getAttribute("aria-pressed") !== "true" ||
            await p.getAttribute('[data-settings="chart-mark"]', "aria-checked") !== "false" ||
            !await p.getByText(t.mini_settings_chart_compact_note, { exact: true }).count())
            throw new Error("Adopted chart choices or note lost");
        if (!await p.isVisible(".settings-menu")) await p.evaluate(() => window.previewBack());
        const summary = id => p.innerText('[data-settings-category="' + id + '"] .settings-category-summary');
        if (await summary("chart") !== t.mini_settings_chart_detects_compact_short ||
            await summary("detects") !== t.mini_settings_detects_shown) throw new Error("Cloud summaries not adopted");
    } },
    { name: "notify-rule", api: () => {
        const data = fixture("notify");
        data.settings.trades.on = true;
        data.settings.trades.min_volume_usd = 100;
        return { "/api/notify": data };
    }, run: async (p, t) => {
        await openNotifications(p);
        const hint = p.locator("[data-settings-hint]");
        const volume = p.locator('[data-settings="min-volume"]');
        const rule = amount => t.mini_settings_filter_rule.replace("{trades}", t.mini_settings_filter_volume.replace("{volume}", amount));
        if (await hint.innerText() !== t.mini_settings_preview.replace("{trades}", rule("100")))
            throw new Error("Missing current filter label " + await hint.innerText());
        await volume.fill("200");
        if (await hint.innerText() !== t.mini_settings_after.replace("{trades}", rule("200")))
            throw new Error("Missing draft filter label " + await hint.innerText());
        await volume.fill("");
        if (await hint.innerText() !== t.mini_settings_after.replace("{trades}", t.mini_settings_filter_all))
            throw new Error("Blank amount retained a filter label");
    } },
    // Bot-only filters override the dollar rule even when the dollar fields are blank.
    { name: "settings-currency", api: () => {
        const data = fixture("notify");
        data.settings.trades.on = true;
        data.settings.trades.by_quote = [{ quote: "EUR", profit_at_least: 100 }];
        return { "/api/notify": data };
    }, run: async (p, t) => {
        await openNotifications(p);
        const hint = p.locator("[data-settings-hint]");
        const text = await hint.innerText();
        if (!text.endsWith("\n" + t.mini_settings_currency_rules) || text.includes(t.mini_settings_filter_all) ||
            !text.includes(t.mini_settings_no_usd)) {
            throw new Error("currency rules missing: " + text);
        }
        await p.fill('[data-settings="loss"]', "10");
        if (!(await hint.innerText()).includes(t.mini_settings_currency_rules)) throw new Error("dollar edits hid currency rules");
    } },
    // A deleted core must neither enable Save nor travel alongside a newly selected core.
    { name: "settings-unavailable", api: () => {
        const data = fixture("notify");
        data.settings.trades.on = true;
        data.settings.trades.cores = { kind: "only", ids: [9] };
        return { "/api/notify": data };
    }, run: async (p, t) => {
        await openNotifications(p);
        await p.fill('[data-settings="profit"]', "5");
        const hint = await p.innerText(".settings-core-error");
        if (hint !== t.mini_settings_missing || !await p.isDisabled("[data-settings-save]")) {
            throw new Error("unavailable cores allowed: " + hint);
        }
        await p.click('[data-settings-core="1"]');
        const sent = p.waitForRequest("**/api/notify/save");
        await p.click("[data-settings-save]");
        const scope = (await sent).postDataJSON().settings.trades.cores;
        if (scope.kind !== "only" || scope.ids.join() !== "1") throw new Error("invalid saved scope " + JSON.stringify(scope));
        await p.waitForSelector("[data-settings-status]:visible");
    } },
    // A save finishing on another tab must release the controls even with no repainting read.
    ...[false, true].map((fail) => ({
        name: fail ? "settings-return-error" : "settings-return-saved",
        api: fail ? { "/api/notify/save": { error: SETTINGS_SAVE_ERROR } } : {},
        run: async (p, t) => {
            await openNotifications(p);
            await p.click('[data-settings-card="trades"] [role="switch"]');
            const report = p.waitForResponse("**/api/report");
            await p.evaluate(() => {
                document.querySelector("[data-settings-save]").click();
                document.querySelector('button[data-tab="report"]').click();
            });
            await report;
            await nav(p, "settings");
            const status = await p.textContent("[data-settings-status]");
            if (await p.isDisabled('[data-settings="profit"]') || await p.locator(".settings-spin").count()
                || await p.isDisabled("[data-settings-save]") === fail
                || status !== (fail ? t.mini_settings_err_save : t.mini_settings_saved)) {
                throw new Error("save did not settle on return: " + status);
            }
        },
    })),
    // The host returns numbers, so even exponent-sized values must be editable after saving.
    { name: "settings-decimal", run: async (p) => {
        await openNotifications(p);
        await p.click('[data-settings-card="trades"] [role="switch"]');
        await p.fill('[data-settings="profit"]', "0.0000001");
        await p.click("[data-settings-save]");
        await p.waitForSelector("[data-settings-status]:visible");
        const value = await p.inputValue('[data-settings="profit"]');
        await p.fill('[data-settings="loss"]', "1");
        if (value !== "0.0000001" || await p.isDisabled("[data-settings-save]")) throw new Error("invalid adopted threshold " + value);
    } },
    // Both endpoints can act before a 504. Do not retry a write to discover its result.
    { name: "notify-timeout", api: () => {
        let saved = fixture("notify");
        return {
            "/api/notify": () => ({ body: saved, delay: saved.revision ? 800 : 0 }),
            "/api/notify/save": raw => {
                saved = { ...saved, revision: saved.revision + 1, settings: JSON.parse(raw).settings };
                return { status: 504 };
            },
            "/api/strategy/toggle": () => ({ status: 504 }),
        };
    }, run: async (p, t) => {
        const writes = [];
        p.on("request", req => {
            const route = new URL(req.url()).pathname;
            if (route === "/api/strategy/toggle" || route === "/api/notify/save") writes.push(route);
        });
        await nav(p, "strategies");
        await openFirstGroup(p, "strategies");
        const fresh = p.waitForResponse("**/api/strategies");
        await p.locator(".strategy-check").first().click();
        await fresh;
        await openNotifications(p);
        await p.click('[data-settings-card="trades"] [role=switch]');
        await p.click("[data-settings-save]");
        await p.waitForSelector(".settings-status button");
        if (!(await p.innerText(".settings-status")).includes(t.mini_settings_unconfirmed)) throw new Error("lost receipt");
        await p.fill('[data-settings="loss"]', "4");
        await p.click(".settings-status button");
        if (!await p.isDisabled("[data-settings-save]")) throw new Error("Save during verification");
        await p.fill('[data-settings="profit"]', "2");
        await p.waitForSelector(".settings-status.saved");
        if (await p.inputValue('[data-settings="loss"]') !== "4" || await p.inputValue('[data-settings="profit"]') !== "2" ||
            await p.isDisabled("[data-settings-save]") || await p.innerText(".settings-status") !== t.mini_settings_verified ||
            writes.join() !== "/api/strategy/toggle,/api/notify/save") throw new Error("unexpected writes " + writes);
    } },
    { name: "strategy-editor-denied", run: async (p, t) => {
        await openStrategyEditor(p);
        await p.fill('[aria-label="OrderSize"]', "99");
        await p.route("**/api/strategies", route => route.fulfill({ status: 403, json: {} }));
        await p.evaluate(async base => (await import(base + "/js/tabs/shell.js")).refreshCurrent(), ASSET_BASE);
        await p.waitForSelector(".strategy-editor-msg.neg");
        if (await p.isVisible(".strategy-pane")) {
            const divider = await p.locator(".settings-divider:visible").boundingBox();
            const msg = await p.locator(".strategy-editor-msg").boundingBox();
            if (Math.abs(divider.width - tapOf(p)) > 0.1 || msg.y + msg.height > p.viewportSize().height + 1)
                throw new Error("Access failure displaced editor " + JSON.stringify({ divider, msg }));
        }
        if (await p.innerText(".strategy-editor-msg") !== t.mini_shell_denied ||
            !await p.isDisabled('[aria-label="OrderSize"]') || !await p.isDisabled(".strategy-editor-save"))
            throw new Error("access loss must lock an open editor");
    } },
    // The pending value is the host's echo. It cannot confirm acceptance by the core.
    ...["applied", "reverted", "lost"].map(result => ({
        name: "editor-" + result,
        api: () => {
            let reads = 0;
            let sent = false;
            return {
                "/api/strategy/edit": () => {
                    sent = true;
                    return result === "lost" ? { status: 504 } : { body: EDIT_OK };
                },
                "/api/strategy/params": raw => {
                    const body = strategyParamsReply(raw);
                    if (sent) {
                        body.targets[0].pending = result !== "lost" && reads++ === 0;
                        if (result !== "reverted" || body.targets[0].pending)
                            body.sections[0].fields.find(f => f.name === "OrderSize").value = "71";
                    }
                    return { body };
                },
            };
        },
        run: async (p, t) => {
            await openStrategyEditor(p);
            await p.fill('[aria-label="OrderSize"]', "71");
            await p.click(".strategy-editor-save");
            if (result !== "lost") {
                await p.waitForFunction(text => document.querySelector(".sheet-head .sub").textContent.includes(text), t.mini_strategy_pending);
                if (await p.innerText(".strategy-editor-msg") !== t.mini_editor_sent) throw new Error("pending echo confirmed an edit");
            }
            const text = { applied: t.mini_editor_applied, reverted: t.mini_editor_unconfirmed, lost: t.mini_editor_delivered }[result];
            await p.waitForFunction(text => document.querySelector(".strategy-editor-msg").textContent === text, text);
            if (!await p.isDisabled(".strategy-editor-save")) throw new Error("matching or accepted draft still submittable");
        },
    })),
    { name: "strategy-editor-partial", api: () => {
        let sent = false;
        return {
            "/api/strategy/edit": () => { sent = true; return { body: EDIT_OK }; },
            "/api/strategy/params": raw => {
                const body = strategyParamsReply(raw);
                if (sent) body.sections[0].fields.find(f => f.name === "OrderSize").values = ["31", "25"];
                return { body };
            },
        };
    }, run: async (p, t) => {
        await selectFirstFolder(p);
        await p.click(".strategy-edit-picked");
        await p.fill('[aria-label="OrderSize"]', "31");
        if (await p.locator('[aria-label="StrategyName"]').count()) throw new Error("group can rename");
        await submitStrategyEdit(p);
        await p.waitForSelector(".strategy-editor-msg.warn");
        const names = await p.locator(".strategy-row.picked .strategy-open").allTextContents();
        const expected = t.mini_editor_partial.replace("{n}", "1").replace("{m}", "2").replace("{name}", names[1].replace("●", ""));
        if (await p.innerText(".strategy-editor-msg") !== expected) throw new Error("wrong partial result: " + expected);
    } },
    // A verification read can fail, disagree, or match the older baseline. Only a match with
    // the submitted draft can advance the revision used by the next write.
    ...["failed", "other", "old"].map(outcome => ({
        name: "notify-check-" + outcome,
        api: () => {
            let lost = false;
            const data = fixture("notify");
            return {
                "/api/notify": () => {
                    if (!lost) return { body: data };
                    if (outcome === "failed") return { status: 500 };
                    if (outcome === "other") return { body: { ...notifyTradesOn(), revision: 3 } };
                    return { body: data };
                },
                "/api/notify/save": () => { lost = true; return { status: 504 }; },
            };
        },
        run: async (p, t) => {
            await openNotifications(p);
            await p.click('[data-settings-card="trades"] [role=switch]');
            await p.click("[data-settings-save]");
            await p.click(".settings-status button");
            const message = { failed: t.mini_settings_check_failed, other: t.mini_settings_other, old: t.mini_settings_not_saved }[outcome];
            await p.waitForFunction(text => document.querySelector(".settings-status").textContent.startsWith(text), message);
            if (!await p.isVisible(outcome === "failed" ? ".settings-status.failed" : ".settings-status.warning"))
                throw new Error("Wrong verification tone " + outcome);
            if (await p.isVisible(".settings-status button") !== (outcome === "failed")) throw new Error("incorrect check action");
            const request = p.waitForRequest("**/api/notify/save");
            await p.click("[data-settings-save]");
            const retry = (await request).postDataJSON();
            if (retry.revision !== 0 || !retry.settings.trades.on) throw new Error("overwrote a draft or advanced its revision");
            await p.waitForSelector(".settings-status button");
        },
    })),
    { name: "notify-denied", api: { "/api/notify": () => ({ status: 403 }) }, run: async (p, t) => {
        await nav(p, "settings");
        await p.waitForSelector(".settings-category-error");
        if (!(await p.innerText(".settings-category-error")).includes(t.mini_shell_denied) ||
            await p.isVisible(".settings-category-error .retry") || await p.isVisible("[data-settings-save]") ||
            !await p.isVisible('[data-settings-category="chart"]')) throw new Error("denied notifications exposed stale data or hid local settings");
    } },
    // The verified write and a newer draft can have different sets of cores.
    { name: "notify-check-access", run: async (p, t) => {
        await openNotifications(p);
        await p.click('[data-settings-card="trades"] [role=switch]');
        await p.click('[data-settings="scope-only"]');
        await p.click('[data-settings-core="1"]');
        let saved, check;
        await p.route("**/api/notify/save", route => {
            saved = route.request().postDataJSON().settings;
            return route.fulfill({ status: 504, json: {} });
        });
        await p.click("[data-settings-save]");
        await p.route("**/api/notify", route => { check = route; });
        await p.click(".settings-status button");
        await p.click('[data-settings-core="2"]');
        const search = p.locator("[data-settings-search]");
        await search.fill("a");
        const data = fixture("notify");
        await check.fulfill({ json: { ...data, revision: 1, settings: saved, cores: data.cores.filter(c => c.id !== 2) } });
        await p.waitForSelector(".settings-status.saved");
        const count = t.mini_settings_selected.replace("{n}", 1).replace("{m}", 2);
        const actual = await p.innerText(".settings-core-picker");
        if (await search.inputValue() !== "a" || !await search.evaluate(node => node === document.activeElement)
            || await p.locator('[data-settings-core="2"]').count() || !actual.includes(count) || !actual.includes("Beta")
            || !await p.isDisabled("[data-settings-save]") || !await p.isVisible('[data-settings-core="1"][aria-pressed=true]'))
            throw new Error("stale or unlabelled selection after verification " + actual);
    } },
    { name: "notify-gone", api: () => {
        const saved = notifyTradesOn();
        return {
            "/api/notify": saved,
            "/api/notify/save": { ...saved, cores: saved.cores.slice(2), fault: "cores", error: "internal" },
        };
    }, run: async (p) => {
        await openNotifications(p);
        await p.fill('[data-settings="profit"]', "99");
        await p.click("[data-settings-save]");
        await p.waitForSelector(".settings-core-error");
        if (!await p.isDisabled("[data-settings-save]") || await p.textContent(".settings-status") ||
            await p.inputValue('[data-settings="profit"]') !== "99" || await p.locator("[data-settings-core]").count() !== 1)
            throw new Error("refusal must keep draft and remove missing cores");
    } },
    // A malformed first reply cannot date Settings or take away local preferences.
    { name: "notify-unreadable", api: { "/api/notify": { settings: {} } }, run: async (p, t) => {
        await nav(p, "settings");
        await p.waitForSelector("#app-updated.manual.failed");
        if (await p.innerText("#app-updated") !== t.mini_age_failed ||
            !await p.isVisible(".settings-category-error .retry") || !await p.isVisible('[data-settings-category="chart"]')) {
            throw new Error("failed read must leave Retry in Notifications and local settings available");
        }
        await checkManualClock(p);
    } },
    { name: "notify-revert", api: { "/api/notify": () => ({ body: notifyTradesOn() }) }, run: async (p) => {
        await openNotifications(p);
        const toggle = kind => p.click('[data-settings-card="' + kind + '"] [role=switch]');
        await p.fill('[data-settings="profit"]', "-1");
        await p.fill('[data-settings="loss"]', "4");
        await toggle("trades");
        await toggle("down");
        await p.fill('[data-settings="minutes"]', "1441");
        await toggle("down");
        if (await p.inputValue('[data-settings="profit"]') !== "5" ||
            await p.inputValue('[data-settings="loss"]') !== "4" ||
            await p.inputValue('[data-settings="minutes"]') !== "5" ||
            await p.locator(".settings-reverted").count() !== 2 || await p.isDisabled("[data-settings-save]")) {
            throw new Error("muting must restore only bad fields from the saved snapshot");
        }
        await p.evaluate(async base => {
            const { paintUpdated } = await import(base + "/js/ui/updated.js");
            const now = Date.now;
            Date.now = () => now() + 120000;
            try { paintUpdated(); } finally { Date.now = now; }
        }, ASSET_BASE);
        await checkManualClock(p);
    } },
    { name: "notify-empty-selection", api: { "/api/notify": () => ({ body: notifyTradesOn() }) }, run: async (p, t) => {
        await openNotifications(p);
        await p.click('[data-settings-core="1"]');
        await p.click('[data-settings-core="2"]');
        await p.click('[data-settings-card="trades"] [role=switch]');
        if (await p.getAttribute('[data-settings="scope-all"]', "aria-pressed") !== "false" ||
            !await p.isVisible(".settings-core-error") || !await p.isDisabled("[data-settings-save]") ||
            await p.isDisabled('[data-settings-core="1"]')) throw new Error("empty selection must remain explicit and repairable");
        const hint = p.locator("[data-settings-hint]");
        if (await hint.textContent() !== t.mini_settings_after.replace("{trades}", t.mini_settings_summary_off))
            throw new Error("missing off preview beside an empty selection");
        await hint.scrollIntoViewIfNeeded();
        await screenContrast(p, ["[data-settings-hint]", ".settings-core-error"]);
    } },
    { name: "settings-default", run: async (p) => {
        await openNotifications(p);
        await p.waitForSelector('[data-settings-card="trades"]');
        await assertSettingsDefault(p);
    } },
    { name: "settings-trades-on", api: { "/api/notify": () => ({ body: notifyTradesOn() }) }, run: async (p) => {
        await openNotifications(p);
        await p.waitForSelector('[data-settings-card="trades"]');
        await assertSettingsTradesOn(p);
    } },
    // The enabled form must describe the filter as it changes, before a save.
    { name: "settings-loss-only", run: async (p, t) => {
        await openNotifications(p);
        await p.click('[data-settings-card="trades"] [role="switch"]');
        await p.click('[data-settings-card="down"] [role="switch"]');
        await p.fill('[data-settings="loss"]', "10");
        const summary = await p.innerText("[data-settings-hint]");
        if (!summary.includes(t.mini_settings_filter_loss.replace("{loss}", "10"))
            || await p.getAttribute('[data-settings="profit"]', "placeholder") !== t.mini_settings_any
            || await p.locator('[data-settings="minutes"]').isDisabled()) {
            throw new Error("loss-only rule or core delay is missing: " + summary);
        }
        await assertSettingsFit(p);
    } },
    { name: "settings-save-error", api: {
        "/api/notify/save": () => ({ body: Object.assign({}, fixture("notify"), { error: SETTINGS_SAVE_ERROR }) }),
    }, run: async (p, t) => {
        await openNotifications(p);
        await p.waitForSelector('[data-settings-card="trades"] [data-settings="card-on"]');
        await p.click('[data-settings-card="trades"] [data-settings="card-on"]');
        await settle(p);
        await p.click("[data-settings-save]");
        await p.waitForFunction((wanted) => {
            const node = document.querySelector("[data-settings-status]");
            return node && !node.hidden && node.textContent === wanted;
        }, t.mini_settings_err_save);
        const pressed = await p.getAttribute('[data-settings-card="trades"] [data-settings="card-on"]', "aria-checked");
        if (pressed !== "true") throw new Error("a refused save must keep the draft switch on");
        if (await p.locator("[data-settings-save]").isDisabled()) {
            throw new Error("save stays enabled after a refused save while the draft is still valid");
        }
        await p.locator("[data-settings-status]").scrollIntoViewIfNeeded();
        await assertSettingsFit(p);
    } },
    { name: "settings-draft-survives", run: async (p) => {
        await openNotifications(p);
        await p.waitForSelector('[data-settings-card="trades"] [data-settings="card-on"]');
        await p.click('[data-settings-card="trades"] [data-settings="card-on"]');
        await settle(p);
        await p.fill('[data-settings="min-volume"]', "42");
        await p.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
        await p.waitForTimeout(600);
        const state = await p.evaluate(() => {
            const card = document.querySelector('[data-settings-card="trades"] [data-settings="card-on"]');
            const input = document.querySelector('[data-settings="min-volume"]');
            return {
                pressed: card ? card.getAttribute("aria-checked") : null,
                value: input ? input.value : null,
                disabled: input ? input.disabled : null,
            };
        });
        if (state.pressed !== "true" || state.value !== "42" || state.disabled) {
            throw new Error(`a visibility return must keep the settings draft: ${JSON.stringify(state)}`);
        }
        await p.locator('[data-settings="min-volume"]').scrollIntoViewIfNeeded();
        await assertSettingsFit(p);
    } },
    { name: "empty-orders", api: { "/api/orders": { orders: [], can_control: true } }, run: async (p) => {
        await nav(p, "deals"); await p.click('[data-seg="orders"]'); await settle(p);
    } },
    { name: "empty-strategies", api: { "/api/strategies": { cores: [], can_control: true } }, run: async (p) => { await nav(p, "strategies"); } },
    { name: "error-cores", api: { "/api/cores": () => ({ status: 500, body: {} }) }, run: async (p) => { await nav(p, "cores"); await p.waitForTimeout(600); } },
    { name: "session-denied", api: { "/api/session": () => ({ status: 403, body: {} }) }, ready: "#startup .error", run: async (p, t) => {
        if (await p.isVisible("#startup .retry") || await p.textContent("#startup h3") !== t.mini_error_denied)
            throw new Error("denied chat cannot retry");
    } },
];

// Detect cards: newest first, each tone and an alert distinct, ages shown, bars running, nothing
// past the viewport.
async function assertDetects(page) {
    const state = await page.evaluate((min) => {
        const cards = [...document.querySelectorAll(".detect-card")];
        return {
            coins: cards.map((c) => c.querySelector(".detect-coin").textContent),
            tones: cards.map((c) => (c.className.match(/detect-(long|short|alert)/) || [])[1]),
            ages: cards.map((c) => c.querySelector(".detect-age").textContent),
            bars: cards.map((c) => c.querySelector(".detect-life-bar").style.transform),
            wide: document.documentElement.scrollWidth > window.innerWidth + 1,
            small: cards.some((c) => c.getBoundingClientRect().height < min),
        };
    }, sz(page, 44));
    const want = fixture("detects").detects.map((d) => d.coin);
    if (state.coins.join(",") !== want.join(",")) throw new Error(`detects must be newest first: ${JSON.stringify(state)}`);
    if (state.tones.join(",") !== "long,short,alert,long") throw new Error(`detect tones: ${JSON.stringify(state.tones)}`);
    if (state.ages.some((a) => !a) || state.bars.some((b) => !/^scaleX\(0?\.\d+|^scaleX\(1/.test(b))) {
        throw new Error(`every card shows its age and a lifetime bar: ${JSON.stringify(state)}`);
    }
    if (state.wide || state.small) throw new Error(`detect cards must fit the width and be tappable: ${JSON.stringify(state)}`);
    // A kind whose badge the user switched off arrives with an empty label: no pill on that card.
    const pills = await page.evaluate(() => [...document.querySelectorAll(".detect-card")].map((c) => !!c.querySelector(".detect-kind")));
    const wantPills = fixture("detects").detects.map((d) => !!d.kind_label);
    if (pills.join(",") !== wantPills.join(",")) throw new Error(`a card shows a kind pill only with a label: ${JSON.stringify(pills)}`);
}

// Check the actual rendered entry-volume contract, including omission of unavailable figures.
async function volumeChecks(page, screen, texts) {
    if (screen === "trades-closed") {
        const first = fixture("trades").trades[0];
        const row = page.locator(".trade-row").first();
        const line = row.locator(".trade-time");
        if (await row.locator(".trade-row-meta").textContent() !== first.core_name
            || await row.locator(".trade-percent").textContent() !== first.profit_pct_text
            || await line.textContent() !== first.closed_short_text
            || !await line.evaluate(node => node.scrollWidth <= node.clientWidth && getComputedStyle(node).whiteSpace === "nowrap")) {
            throw new Error("keep the full core name alone and close time beside the percent");
        }
    }
    if (screen === "trades-open-group-open") {
        const rows = page.locator('section[data-tab="orders"] .card:has(.group-head)').first().locator(".order-row");
        if (await rows.locator(".order-actions, .cmd").count() || await rows.locator(".chev").count() !== 3
            || await rows.locator(".order-armed").count() !== 1
            || !(await rows.nth(1).innerText()).includes(texts.mini_panic_armed)
            || !(await rows.nth(2).innerText()).includes("(E)")
            || !(await rows.nth(2).innerText()).includes(texts.mini_orders_to_entry)
            || !(await rows.nth(2).innerText()).includes("0.40%")) {
            throw new Error("order rows must show status and navigation without owner actions");
        }
        const row = page.locator('section[data-tab="orders"] .order-row').first();
        const text = await row.innerText();
        const expected = fixture("orders").orders[0].volume_text;
        if (!text.includes(texts.mini_orders_volume) || !text.includes(expected)) {
            throw new Error("open order must display localized entry volume");
        }
        if (await row.locator('.order-flow .order-bit').count() !== 2) {
            throw new Error("open order must contain prices and volume without an extra quantity");
        }
        const overflow = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth);
        if (overflow) throw new Error("open-order volume must wrap without horizontal overflow");
    }
    if (screen === "trade-sheet" || screen === "trade-sheet-no-volume") {
        const text = await page.locator('.closed-detail.sheet-scroll:visible').innerText();
        if (!text.includes(texts.mini_trade_qty)) throw new Error("closed card must retain quantity");
        const hasVolume = text.includes(texts.mini_trade_volume);
        if (hasVolume !== (screen === "trade-sheet")) {
            throw new Error("closed card must show volume only when the DTO supplies it");
        }
        if (hasVolume && !text.includes(fixture("trades").trades[0].volume_text)) {
            throw new Error("closed card must render the Rust-formatted volume unchanged");
        }
    }
}

/** Give each market its own displayed quote pair and core name. */
function receiptFeed() {
    const feed = coinFeed();
    return raw => {
        const reply = feed(raw);
        if (JSON.parse(raw).market === "XBETAUSDT") {
            reply.body.market_display = "XBETA/USDT";
            reply.body.chart_core.name = "CORE_B";
        }
        return reply;
    };
}

/** Two distinct futures markets, with the first write resolved only by its intent. */
function receiptApi() {
    return {
        ...coinApi(receiptFeed()),
        "/api/chart/market": raw => ({ body: { ...fixture("chart_market_futures"), ...JSON.parse(raw) } }),
        "/api/chart/join": () => ({ status: 504, body: {} }),
    };
}

/** Resolve only when the fixture can actually release the intercepted lookup. */
function interceptIntent(p) {
    const request = p.waitForRequest("**/api/chart/intent");
    const held = new Promise((resolve, reject) => {
        p.route("**/api/chart/intent", route => resolve(route), { times: 1 }).catch(reject);
    });
    return Promise.all([request, held]).then(([, route]) => route);
}

/** Keep A's lookup pending while B's leverage picker is actionable. */
async function holdIntentUnderPicker(p) {
    const check = interceptIntent(p);
    await openChartTab(p);
    await p.click('[data-trade="join"]');
    await p.waitForSelector("[data-trade-checking]");
    await p.evaluate(async () => {
        const { openMarketTab } = await import("/v/preview/js/tabs/market-link.js");
        openMarketTab({ core: 2002, market: "XBETAUSDT", coin: "XBETA", futures: true });
    });
    await p.click('[data-trade="leverage"]:enabled');
    await p.waitForSelector('[data-lev="5"]:enabled');
    return check;
}

/** Resolve A under B's leverage picker, or both writes under More after the last tab closes. */
async function checkQueuedResults(p, detached) {
    const check = await holdIntentUnderPicker(p);
    const leverage = p.waitForResponse("**/api/chart/leverage");
    if (detached) {
        await p.click('[data-lev="5"]');
        await p.click(".market-tab.on .market-tab-close");
        await p.click(".market-tab.on .market-tab-close");
        await p.click(".chart-more");
        if (await p.isVisible(".app-header") || await p.locator(".trade-toast").count()) throw new Error("expected hidden header and no chart");
    }
    await check.fulfill({ json: { state: "done", result: { ok: false, error: "refused", refusal: "not_ready" } } });
    if (!detached) {
        await p.waitForFunction(async () => !(await import("/v/preview/js/trade/order.js")).writeLocked(2001, "XALPHAUSDT"));
        await p.click('[data-lev="5"]');
    }
    await leverage;
    await settle(p);
    if (detached) {
        // A shell result joins the shared stack in the very frame that More closes.
        await p.evaluate(async () => {
            const { showCmdLine } = await import("/v/preview/js/ui/cmd-line.js");
            const { onSheetToggle } = await import("/v/preview/js/ui/sheet.js");
            onSheetToggle(() => showCmdLine("Shell result"));
        });
        await p.keyboard.press("Escape");
        await settle(p);
        const rows = await p.locator("#cmd-status .cmd-status:visible").allTextContents();
        if (rows.length !== 2 || !rows.includes("Shell result")) throw new Error("receipt displaced a shell command: " + rows);
    }
    const line = p.locator(detached ? "#cmd-status" : ".trade-toast");
    await p.waitForSelector(detached ? "#cmd-status:visible" : ".trade-toast:visible");
    const first = await line.innerText();
    if (!first.includes("XALPHA/USDT") || !first.includes("BinF1") || first.includes("XBETA/USDT"))
        throw new Error("wrong first receipt: " + first);
    await shotAt(p, detached ? "detached-first" : "leverage-first");
    await p.waitForFunction(sel => document.querySelector(sel).textContent.includes("XBETA/USDT"),
        detached ? "#cmd-status" : ".trade-toast", { timeout: 8000 });
    const second = await line.innerText();
    if (!await line.isVisible() || !second.includes("CORE_B") || second.includes("XALPHA/USDT"))
        throw new Error("wrong second receipt: " + second);
}

// Every screen at every viewport and theme; returns the files and unexpected page errors.
async function shoot(browser, html, opts, texts) {
    const shots = [];
    const log = { errors: [], sent: [], assets: new Set() };
    for (const screen of SCREENS) {
        if (opts.only && !opts.only.includes(screen.name)) continue;
        for (const viewport of screen.viewports || opts.viewports || VIEWPORTS) for (const theme of THEMES) for (const scale of screen.scales || [PREVIEW_SCALE]) {
            // A function builds fresh routes per page, so a stateful feed starts over each time.
            const api = Object.assign(defaultApi(), (typeof screen.api === "function" ? screen.api() : screen.api) || {});
            const errorsFrom = log.errors.length;
            const { page, context } = await openPage(browser, html, viewport, theme, api, log, { scale, beforeGoto: screen.before, clock: screen.clock, hasTouch: screen.hasTouch, ...(screen.timezoneId ? { timezoneId: screen.timezoneId } : {}) });
            await page.waitForSelector(screen.ready || "#app-nav:not([hidden])");
            await settle(page);
            await assertNav(page);
            const file = path.join(opts.out, `${screen.name}-${viewport.width}x${viewport.height}-${theme}${screen.scales ? "-" + scale : ""}.png`);
            try {
                await screen.run(page, texts);
                await volumeChecks(page, screen.name, texts);
            } catch (error) {
                // Report the failing screen before closing the browser, which can take time.
                console.error("[FAIL]", screen.name, viewport, theme, error.message);
                await page.screenshot({ path: file.replace(/\.png$/, "-FAILED.png") }).catch(() => {});
                throw error;
            }
            await page.screenshot({ path: file });
            if (screen.name === "shell") await shellOutcomes(page);
            if (screen.name === "phone-write-denied" || screen.name === "list-short-orders") {
                const busy = log.errors.findIndex((e, i) => i >= errorsFrom && e.includes("status of 503"));
                if (busy !== -1) log.errors.splice(busy, 1);
            }
            if (["shell-stack", "shell-writes", "list-cores", "list-short-cores", "list-orders", "strategy-read-error"].includes(screen.name)) {
                const actual = log.errors.splice(errorsFrom);
                if (screen.name === "list-orders" && theme === "dark") {
                    const expired = actual.findIndex(e => e.includes("status of 401"));
                    if (expired !== -1) actual.splice(expired, 1);
                }
                for (let n = 0; n < (["shell-stack", "list-cores"].includes(screen.name) ? 2 : 1); n++) {
                    const lost = actual.findIndex(e => e.includes("net::ERR_FAILED"));
                    if (lost !== -1) actual.splice(lost, 1);
                }
                log.errors.push(...actual);
            }
            if (screen.name === "shell" || screen.name === "shell-trade" || screen.name === "session-expired") {
                const actual = log.errors.splice(errorsFrom).filter(e => !/status of 401|net::ERR_FAILED/.test(e));
                if (screen.name === "shell" || screen.name === "shell-trade") {
                    const rejected = actual.findIndex(e => e.includes("status of 503"));
                    if (rejected !== -1) actual.splice(rejected, 1);
                }
                log.errors.push(...actual);
            }
            shots.push(file);
            await context.close();
        }
    }
    // 500 and 403 are the error and denied screens, 504 the lost-reply (checking) screen. Unknown
    // routes still answer 404.
    return { shots, assets: log.assets, errors: log.errors.filter((e) => !/status of 500|status of 403|status of 404|status of 504/.test(e)) };
}

/** Catch headers squeezed out by counts, misplaced badges and actions smaller than a finger. */
async function checkGroupLayout(page, tab) {
    await page.evaluate((tab) => {
        const root = document.querySelector(`section[data-tab="${tab}"]`);
        const head = root.querySelector(".group-head");
        const name = head.querySelector(".name");
        const box = name.getBoundingClientRect();
        if (!box.width || name.scrollWidth > name.clientWidth + 1 || name.scrollHeight > name.clientHeight + 1) {
            throw new Error(`${name.textContent} clipped at ${box.width}px`);
        }
        if (tab === "cores") {
            const badges = [...head.querySelectorAll(".badge")].filter((badge) => badge.getClientRects().length);
            const expanded = head.getAttribute("aria-expanded") === "true";
            if (badges.length !== 2 || badges[0].getBoundingClientRect().top < box.bottom) {
                throw new Error("both exchange warnings belong under its name even when folded");
            }
            if (expanded) {
                const rows = root.querySelectorAll(".core-row");
                const status = rows[0].querySelector(".core-sub");
                const balance = rows[0].querySelector(".balance-figure");
                if (!balance.getBoundingClientRect().width || status.textContent.split(" · ").length !== 2 ||
                    !status.textContent.includes("25") || status.textContent.includes("6.3")) {
                    throw new Error("the list shows balance and ping, CPU and exchange ping belong in detail");
                }
                if (!rows[3].querySelector(".trading-off")) {
                    throw new Error("a stopped core must show the trading warning");
                }
                if (!rows[8].querySelector(".core-sub").textContent.endsWith("—") || rows[8].querySelector(".trading-off")) {
                    throw new Error("unknown trading must show a neutral dash");
                }
            }
        } else {
            const summary = head.querySelector(".strategy-sum");
            if (summary.children.length !== 2 || summary.scrollWidth > summary.clientWidth + 1 ||
                (summary.getBoundingClientRect().left < box.right - 1 && summary.getBoundingClientRect().top < box.bottom - 1)) {
                throw new Error("strategy counters must fit beside or below the full name");
            }
        }
        const actions = root.querySelectorAll(".mass-pair button, .strategy-tools button");
        if (actions.length !== (tab === "cores" ? 4 : 3)) throw new Error("missing group actions");
        for (const action of actions) {
            if (action.getBoundingClientRect().height < previewTap || action.getBoundingClientRect().width < previewTap ||
                (tab === "cores" && parseFloat(getComputedStyle(action).borderTopWidth))) {
                throw new Error(`${action.textContent} has the wrong target size or core action border`);
            }
        }
    }, tab);
}

/** The manual clock must stay neutral, including its dot and its elapsed number. */
async function checkManualClock(p) {
    const wrong = await p.evaluate(() => {
        const clock = document.querySelector("#app-updated");
        const probe = document.createElement("span");
        probe.style.color = "var(--shell-muted)";
        clock.append(probe);
        const grey = getComputedStyle(probe).color;
        probe.remove();
        return getComputedStyle(clock).color !== grey ||
            (clock.querySelector("b") && (getComputedStyle(clock.querySelector("b")).color !== grey ||
                getComputedStyle(clock, "::before").backgroundColor !== grey));
    });
    if (wrong) throw new Error("manual Settings clock changed colour");
}

/** Capture the actual write so an unchanged section count cannot hide a destructive payload. */
async function submitStrategyEdit(page) {
    const sent = page.waitForRequest("**/api/strategy/edit");
    await page.click(".strategy-editor-save");
    await page.waitForSelector(".strategy-editor-msg.info");
    return (await sent).postDataJSON();
}

/** Catch a plural-only caption before a fold or repaint can replace it. */
function checkSectionCountText(actual, total, texts, n) {
    const form = new Intl.PluralRules(texts.locale).select(n);
    const label = texts["mini_editor_changed_" + (form === "other" ? "many" : form)];
    if (!label || actual !== total + " · " + label.replace("{n}", String(n))) {
        throw new Error(`wrong section count for ${n} edits: ${actual}`);
    }
}

/** Regular fields share a row. Long values can use the entire width without clipping. */
async function checkEditorLayout(page) {
    await page.evaluate(() => {
        for (const control of document.querySelectorAll(".strategy-field-input")) {
            const row = control.closest("tr");
            const label = row.querySelector(".strategy-field-name").getBoundingClientRect();
            const input = control.getBoundingClientRect();
            if (input.height < previewTap || input.width < previewTap || input.right > window.innerWidth + 1 ||
                (input.left < label.right && input.top < label.bottom)) throw new Error("strategy field clipped: " + control.getAttribute("aria-label"));
            if (control.getAttribute("aria-label") === "OrderSize" && input.top >= label.bottom)
                throw new Error("regular value must share its label row");
        }
    });
}

/** Open the Strategies tab's first core and the editor of its first strategy. */
async function openStrategyEditor(p) {
    await nav(p, "strategies"); await openFirstGroup(p, "strategies");
    await p.click('section[data-tab="strategies"] .strategy-open');
    await p.waitForSelector(".strategy-form"); await settle(p);
}

/** Open the first core, start selecting and tick its first folder whole. */
async function selectFirstFolder(p) {
    await nav(p, "strategies"); await openFirstGroup(p, "strategies");
    await p.click('section[data-tab="strategies"] .strategy-tools .text-btn');
    await p.locator('section[data-tab="strategies"] .strategy-folder .strategy-pick').first().check();
    await settle(p);
}

// Owner commands: the exact bytes the page sends, and the line it shows on a refusal.
async function interactions(browser, html, texts) {
    const failures = [];
    const expect = (cond, what) => { if (!cond) failures.push(what); };
    const log = { errors: [], sent: [], assets: new Set() };
    const strategies = fixture("strategies");
    const core = strategies.cores[0];
    const target = core.folders[0].strategies[0];
    const orders = fixture("orders");
    const order = orders.orders[0];
    let reject = false;
    const api = Object.assign(defaultApi(), {
        "/api/strategies": { cores: [core], can_control: true },
        "/api/orders": { orders: [order], can_control: true },
        "/api/strategy/toggle": () => (reject ? { status: 400, body: { error: "json" } } : { body: OK }),
    });
    const { page, context } = await openPage(browser, html, VIEWPORTS[0], "light", api, log);
    await page.waitForSelector("#app-nav:not([hidden])");
    await nav(page, "strategies");
    await openFirstGroup(page, "strategies");
    const pill = `section[data-tab="strategies"] input.strategy-check[aria-label="${target.name}"]`;
    await page.click(pill);
    await page.waitForTimeout(500);
    const toggles = log.sent.filter((s) => s.path === "/api/strategy/toggle");
    const wanted = `{"core":${core.core},"id":"${target.id}","on":${!target.checked}}`;
    expect(toggles.length === 1, `strategy toggle sent ${toggles.length} times, expected 1`);
    expect(toggles[0] && toggles[0].raw === wanted, `strategy toggle body ${toggles[0] && toggles[0].raw} != ${wanted}`);

    reject = true;
    await page.waitForSelector(`${pill}:not([disabled])`);
    await page.click(pill);
    await page.waitForTimeout(500);
    const line = await page.evaluate(() => {
        const node = document.getElementById("cmd-status");
        return node && !node.hidden ? node.textContent : null;
    });
    const labelled = texts.mini_cmd_late.replace("{action}", texts.mini_strategy_toggle)
        .replace("{target}", target.name + " · " + core.core_name).replace("{result}", texts.mini_cmd_failed);
    expect(line === labelled, "400 reply lost the action, target or failure: " + line);
    reject = false;

    // The editor saves only the changed setting, with the revision it read; a typo blocks Save.
    await page.click('section[data-tab="strategies"] .strategy-open');
    await page.waitForSelector(".strategy-form");
    await page.fill('.strategy-field-input[aria-label="OrderSize"]', "30x");
    expect(await page.locator(".strategy-editor-save").isDisabled(), "a non-number in a Double setting must block Save");
    await page.fill('.strategy-field-input[aria-label="OrderSize"]', "30");
    await page.click(".strategy-editor-save");
    await page.waitForTimeout(500);
    const edits = log.sent.filter((s) => s.path === "/api/strategy/edit");
    const editWanted = `{"core":1001,"targets":[{"id":"${target.id}","revision":1765400000000}],"fields":{"OrderSize":"30"}}`;
    expect(edits.length === 1 && edits[0].raw === editWanted,
        `strategy edit sent ${JSON.stringify(edits.map((e) => e.raw))}, expected [${editWanted}]`);
    await page.click(".sheet-close");

    await nav(page, "deals");
    await page.click('[data-seg="orders"]');
    await openFirstGroup(page, "orders");
    await page.click(".order-row .chev");
    await page.click("#sheet .chart-actions .cmd-cancel:not([disabled])");
    await page.waitForTimeout(500);
    const cancels = log.sent.filter((s) => s.path === "/api/order/cancel");
    const cancelWanted = `{"core":${order.core},"uid":"${order.uid}","phase":"${order.phase}"}`;
    expect(cancels.length === 1 && cancels[0].raw === cancelWanted,
        `order cancel sent ${JSON.stringify(cancels.map((c) => c.raw))}, expected [${cancelWanted}]`);

    await page.click("#sheet .sheet-close");
    await openNotifications(page);
    await page.waitForSelector('[data-settings-card="trades"] [data-settings="card-on"]');
    await page.click('[data-settings-card="trades"] [data-settings="card-on"]');
    await settle(page);
    expect((await page.innerText("[data-settings-hint]")).includes(texts.mini_settings_filter_all), "empty thresholds include every trade");
    await page.click("[data-settings-save]");
    await page.waitForFunction((wanted) => {
        const node = document.querySelector("[data-settings-status]");
        return node && !node.hidden && node.textContent === wanted;
    }, texts.mini_settings_saved);
    const firstSaves = log.sent.filter((s) => s.path === "/api/notify/save");
    let firstSave = {};
    try { firstSave = JSON.parse(firstSaves[0] ? firstSaves[0].raw : ""); } catch { firstSave = {}; }
    expect(firstSaves.length === 1 && firstSave.revision === 0 && firstSave.settings && firstSave.settings.trades.on === true,
        `first settings save ${JSON.stringify(firstSaves.map((s) => s.raw))}`);
    await page.fill('[data-settings="min-volume"]', "10");
    await page.fill('[data-settings="profit"]', "5");
    await page.fill('[data-settings="loss"]', "-1");
    expect(await page.locator("[data-settings-save]").isDisabled(), "a negative threshold cannot be saved");
    await page.fill('[data-settings="loss"]', "2,5");
    const summary = await page.innerText("[data-settings-hint]");
    expect(summary.includes("10") && summary.includes(texts.mini_settings_filter_both.replace("{profit}", "5").replace("{loss}", "2.5")),
        "volume must qualify alongside either outcome: " + summary);
    await page.fill('[data-settings="loss"]', "");
    await page.click("[data-settings-save]");
    await page.waitForFunction((wanted) => {
        const node = document.querySelector("[data-settings-status]");
        return node && !node.hidden && node.textContent === wanted;
    }, texts.mini_settings_saved);
    const secondSaves = log.sent.filter((s) => s.path === "/api/notify/save");
    let secondSave = {};
    try { secondSave = JSON.parse(secondSaves[1] ? secondSaves[1].raw : ""); } catch { secondSave = {}; }
    expect(secondSaves.length === 2 && secondSave.revision === 1
        && secondSave.settings.trades.min_volume_usd === 10 && secondSave.settings.trades.profit_at_least_usd === 5
        && secondSave.settings.trades.loss_at_least_usd === null,
        `second settings save revision ${secondSave.revision}, bodies ${JSON.stringify(secondSaves.map((s) => s.raw))}`);
    await page.fill('[data-settings="min-volume"]', "");
    await page.fill('[data-settings="profit"]', "0");
    // Losing the search-independent scope or turning an empty explicit scope into All must fail.
    await page.click('[data-settings="scope-only"]');
    expect(await page.locator("[data-settings-save]").isDisabled(), "an empty explicit core scope must not save as All");
    await page.fill("[data-settings-search]", "Beta");
    await page.click('[data-settings-core="2"]');
    await page.evaluate(() => window.previewBack());
    expect((await page.locator('[data-settings-category="notifications"] .settings-category-summary').innerText()) === texts.mini_settings_summary_trades,
        "category summary must reflect enabled trades in the retained draft");
    await page.click('[data-settings-category="notifications"]');
    await page.click("[data-settings-save]");
    await page.waitForFunction((wanted) => document.querySelector("[data-settings-status]").textContent === wanted,
        texts.mini_settings_saved);
    const scopeSaves = log.sent.filter((s) => s.path === "/api/notify/save");
    const scopeSave = JSON.parse(scopeSaves[2].raw);
    expect(scopeSave.revision === 2 && scopeSave.settings.trades.min_volume_usd === null
        && scopeSave.settings.trades.profit_at_least_usd === 0 && scopeSave.settings.trades.cores.kind === "only"
        && JSON.stringify(scopeSave.settings.trades.cores.ids) === "[2]",
        "filtered selection must save the selected core ID with the existing revision contract");
    await context.close();
    // The refused toggle's own 400 is logged by the browser; that one is expected.
    for (const error of log.errors.filter((e) => !/status of 400/.test(e))) failures.push(`page error: ${error}`);
    return failures;
}

/**
 * One finger dragged over `selector` from `from` to `to` ([x, y] in page px) in `ms`, as touch
 * events a phone sends. Dispatched on the element under the start point.
 */
async function touchDrag(page, selector, from, to, ms = 160, steps = 8) {
    await page.evaluate(async ({ selector, from, to, ms, steps }) => {
        const target = document.querySelector(selector);
        if (!target) throw new Error(`no ${selector} to drag`);
        const fire = (type, x, y) => {
            const t = new Touch({ identifier: 7, target, clientX: x, clientY: y });
            const live = type === "touchend" ? [] : [t];
            target.dispatchEvent(new TouchEvent(type, {
                bubbles: true, cancelable: true, touches: live, targetTouches: live, changedTouches: [t],
            }));
        };
        fire("touchstart", from[0], from[1]);
        for (let i = 1; i <= steps; i++) {
            await new Promise((done) => setTimeout(done, ms / steps));
            fire("touchmove", from[0] + (to[0] - from[0]) * i / steps, from[1] + (to[1] - from[1]) * i / steps);
        }
        fire("touchend", to[0], to[1]);
    }, { selector, from, to, ms, steps });
}

const activeTab = (p) => p.evaluate(() => {
    if (document.querySelector('section[data-tab="settings"]:not([hidden])')) return "settings";
    const b = document.querySelector("#app-nav button.active");
    return b ? b.getAttribute("data-tab") : null;
});
const sentTo = (log, route) => log.sent.filter((s) => s.path === route);

/** Check Detects polling and lifetime, tab returns and swipes, pull-to-refresh, sheet dismissal
 * and chart gestures. A missing Report stop would strand users off the start screen. */
async function gestureInteractions(browser, html, texts) {
    const failures = [];
    const expect = (cond, what) => { if (!cond) failures.push(what); };
    const log = { errors: [], sent: [], assets: new Set() };
    const viewport = { width: 360, height: 780 };
    const open = async (api, clock = false) => {
        const opened = await openPage(browser, html, viewport, "dark", Object.assign(defaultApi(), api || {}), log, { hasTouch: true, clock });
        await opened.page.waitForSelector("#app-nav:not([hidden])");
        await settle(opened.page);
        return opened;
    };

    // The card about to run out leaves on the page's own clock: every later read is held back,
    // so no reply can be what removes it.
    let { page, context } = await open();
    await nav(page, "detects");
    await page.waitForSelector(".detect-card");
    expect(await page.evaluate(() => [...document.querySelectorAll(".detect-coin")].some((n) => n.textContent === "SOL")),
        "the card that runs out must be shown first");
    await page.route("**/api/detects", (route) => new Promise((done) => setTimeout(() => done(route.abort()), 9000)));
    await page.waitForFunction(() => ![...document.querySelectorAll(".detect-coin")].some((n) => n.textContent === "SOL"), null, { timeout: 7000 })
        .catch(() => failures.push("a detect must leave when its lifetime runs out"));
    expect(await page.locator(".detect-card").count() === 3, "only the run-out card may leave");
    await context.close();

    // A transient failure of the first read (busy channel, slow owner, dropped connection) shows
    // the busy state and keeps the 2 s feed alive: the cards arrive without a tap on Retry. The
    // faults below are served on purpose, so their console lines are not page errors.
    const faultErrorsFrom = log.errors.length;
    for (const fault of [{ status: 503 }, { status: 504 }, { abort: true }]) {
        let tries = 0;
        const begin = Date.now();
        ({ page, context } = await open({ "/api/detects": (raw) => {
            tries += 1;
            if (tries === 1 && fault.status) return { status: fault.status, body: {} };
            return { body: detectsReply(raw, begin) };
        } }));
        if (fault.abort) {
            let dropped = false;
            await page.route("**/api/detects", (route) => {
                if (!dropped) { dropped = true; tries += 1; return route.abort(); }
                return route.fallback();
            });
        }
        await nav(page, "detects");
        await page.waitForSelector('section[data-tab="detects"] .error', { timeout: 3000 })
            .catch(() => failures.push(`detects ${fault.status || "network"}: the first failed read must show its state`));
        const note = await page.locator('section[data-tab="detects"] .error > p').first().innerText().catch(() => "");
        const wanted = fault.status ? texts.mini_error_later : texts.mini_error_noreply_note;
        expect(await page.textContent(".auto-note") === texts.mini_error_auto_note, "Detects must explain automatic retry");
        expect(note === wanted, `detects ${fault.status || "network"}: the note must read "${wanted}", got "${note}"`);
        expect(tries === 1, `detects ${fault.status || "network"}: the failed read must not retry in the queue (${tries} reads)`);
        await page.waitForSelector(".detect-card", { timeout: 5000 })
            .catch(() => failures.push(`detects ${fault.status || "network"}: a transient failure must keep polling until the feed answers`));
        // Recovered: one poll every 2 s, not a second timer beside the first.
        const settledAt = tries;
        await page.waitForTimeout(4300);
        expect(tries - settledAt >= 2 && tries - settledAt <= 3, `detects ${fault.status || "network"}: after recovery one 2 s poll (${tries - settledAt} reads in 4.3 s)`);
        await context.close();
    }
    log.errors.splice(faultErrorsFrom).filter((e) => !/status of (503|504)|ERR_FAILED/.test(e)).forEach((e) => log.errors.push(e));

    // An old card the station pushed out of its seats and later sent again is not news: it neither
    // flashes nor buzzes when it comes back.
    {
        let reads = 0;
        const begin = Date.now();
        ({ page, context } = await open({ "/api/detects": (raw) => {
            reads += 1;
            const reply = detectsReply(raw, begin);
            // The second read leaves XALPHA out (a newer card took its seat); the third returns it.
            if (reads === 2) reply.detects = reply.detects.filter((d) => d.coin !== "XALPHA");
            return { body: reply };
        } }));
        await page.evaluate(() => {
            window.previewHaptics = [];
            window.Telegram.WebApp.HapticFeedback = {
                impactOccurred: (s) => window.previewHaptics.push("impact:" + s),
                selectionChanged: () => {},
                notificationOccurred: () => {},
            };
        });
        await nav(page, "detects");
        await page.waitForSelector(".detect-card");
        await page.waitForFunction(() => ![...document.querySelectorAll(".detect-coin")].some((n) => n.textContent === "XALPHA"), null, { timeout: 4000 })
            .catch(() => failures.push("the preview must push XALPHA out on the second read"));
        await page.waitForFunction(() => [...document.querySelectorAll(".detect-coin")].some((n) => n.textContent === "XALPHA"), null, { timeout: 4000 })
            .catch(() => failures.push("the preview must send XALPHA back on the third read"));
        const back = await page.evaluate(() => ({
            fresh: document.querySelectorAll(".detect-card.fresh").length,
            buzz: window.previewHaptics.filter((h) => h === "impact:light").length,
        }));
        expect(back.fresh === 0 && back.buzz === 0, `a returning old card must not flash or buzz: ${JSON.stringify(back)}`);
        await context.close();
    }

    // Detects poll every 2 s only while their tab and the page are shown, with the filter.
    ({ page, context } = await open({ "/api/coin/ticks": coinFeed() }));
    log.sent.length = 0;
    await nav(page, "detects");
    await page.waitForSelector(".detect-card");
    await page.waitForTimeout(4300);
    const polls = sentTo(log, "/api/detects");
    expect(polls.length >= 3 && polls.length <= 4, `detects must poll every 2 s while shown: ${polls.length} reads in 4.6 s`);
    expect(polls.every((s) => s.raw === '{"show_add_to_chart":false}'), `detects body: ${polls.map((s) => s.raw).join(" ")}`);
    await page.evaluate(() => {
        Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
        document.dispatchEvent(new Event("visibilitychange"));
    });
    const hiddenAt = sentTo(log, "/api/detects").length;
    await page.waitForTimeout(2600);
    expect(sentTo(log, "/api/detects").length === hiddenAt, "a hidden page must not poll detects");
    await page.evaluate(() => {
        Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "visible" });
        document.dispatchEvent(new Event("visibilitychange"));
    });
    await page.waitForTimeout(400);
    expect(sentTo(log, "/api/detects").length > hiddenAt, "a page shown again must read detects again");
    await nav(page, "cores");
    const leftAt = sentTo(log, "/api/detects").length;
    await page.waitForTimeout(2600);
    expect(sentTo(log, "/api/detects").length === leftAt, "another tab must not poll detects");

    await context.close();

    // A new detect flashes once and buzzes; the first list does neither.
    let calls = 0;
    const start = Date.now();
    ({ page, context } = await open({ "/api/detects": (raw) => {
        calls += 1;
        const extra = calls > 1 ? [{ ...fixture("detects").detects[1], seq: 77, coin: "NEWC", market: "NEWCUSDT", time_ms: fixture("detects").now_ms + 1000 }] : [];
        return { body: detectsReply(raw, start, extra) };
    } }));
    await page.evaluate(() => {
        window.previewHaptics = [];
        window.Telegram.WebApp.HapticFeedback = {
            impactOccurred: (s) => window.previewHaptics.push("impact:" + s),
            selectionChanged: () => window.previewHaptics.push("selection"),
            notificationOccurred: (k) => window.previewHaptics.push("note:" + k),
        };
    });
    await nav(page, "detects");
    await page.waitForSelector(".detect-card");
    expect(!(await page.$(".detect-card.fresh")), "the first list must not flash");
    await page.waitForSelector(".detect-card.fresh", { timeout: 5000 }).catch(() => failures.push("a new detect must flash"));
    const buzz = await page.evaluate(() => window.previewHaptics.filter((h) => h === "impact:light").length);
    expect(buzz === 1, `one light haptic for the new detect, got ${buzz}`);

    // A tap opens that market's coin chart for the core that saw it.
    await context.close();
    ({ page, context } = await open({ "/api/coin/ticks": coinFeed() }, true));
    await nav(page, "detects");
    await page.waitForSelector(".detect-card");
    log.sent.length = 0;
    await page.click(".detect-card");
    await page.waitForSelector("#coin-view");
    const coin = sentTo(log, "/api/coin/ticks")[0];
    expect(coin && coin.raw === '{"core":2001,"market":"XALPHAUSDT","tf":"ticks"}', `detect tap coin body ${coin && coin.raw}`);
    await coinDrawn(page);

    // Chart: a flick pans away from the live edge (a slow drag keeps time live, as the
    // terminal's), a double tap comes back.
    const box = await page.locator("#coin-view .chart-wrap").boundingBox();
    const cx = box.x + box.width * 0.4;
    const cy = box.y + box.height * 0.4;
    // Give the same six mouse moves two known speeds. Frame scheduling alone can
    // put a nominal flick on either side of the live edge's 1.9 px/ms threshold.
    await page.clock.pauseAt(new Date(await page.evaluate(() => Date.now()) + 1000));
    /** Move 180 px with an explicit interval between mouse samples. */
    const drag = async (interval) => {
        await page.mouse.move(cx, cy);
        await page.mouse.down();
        for (let i = 1; i <= 6; i++) {
            await page.clock.runFor(interval);
            await page.mouse.move(cx + 30 * i, cy);
        }
        await page.mouse.up();
        await page.clock.runFor(150);
    };
    await drag(30);
    expect(await page.getAttribute("#coin-view .chart-wrap", "data-follow") === "1", "a slow drag must keep time live");
    await drag(10);
    expect(await page.getAttribute("#coin-view .chart-wrap", "data-follow") === "0", "a flick must leave the live edge");
    await page.clock.resume();
    await page.mouse.click(cx, cy); await page.waitForTimeout(80); await page.mouse.click(cx, cy);
    await page.waitForTimeout(150);
    expect(await page.getAttribute("#coin-view .chart-wrap", "data-follow") === "1", "a double tap must return to the live edge");
    // A held press shows the crosshair readout and it follows the finger.
    const tipAt = () => page.evaluate(() => {
        const t = document.querySelector("#coin-view .chart-tip");
        return t && !t.hidden ? t.style.left : null;
    });
    await page.mouse.click(box.x + box.width - 4, box.y + 4); // clear the double tap's state
    await page.waitForTimeout(400);
    await page.mouse.move(box.x + box.width * 0.3, cy); await page.mouse.down(); await page.waitForTimeout(600);
    const held = await tipAt();
    await page.mouse.move(box.x + box.width * 0.6, cy + 20, { steps: 4 });
    const moved = await tipAt();
    await page.mouse.up();
    expect(await page.getAttribute("#coin-view .chart-wrap", "data-follow") === "1", "a long press must not pan");
    expect(held != null && moved != null && held !== moved, `a long press must show the readout and it must follow the finger: ${held} -> ${moved}`);

    // The sheet (an open order's): a short slow drag springs back, a long one closes it.
    await nav(page, "deals"); await page.click('[data-seg="orders"]'); await openFirstGroup(page, "orders");
    await page.click('section[data-tab="orders"] .order-row .order-flow');
    await page.waitForSelector("#sheet .chart-area");
    await settle(page);
    await touchDrag(page, "#sheet .sheet-head", [180, 200], [180, 230], 400);
    await page.waitForTimeout(250);
    expect(!(await page.locator("#sheet").isHidden()), "a short drag must not close the sheet");
    await touchDrag(page, "#sheet .sheet-head", [180, 200], [180, 380], 200);
    await page.waitForTimeout(250);
    expect(await page.locator("#sheet").isHidden(), "dragging the sheet down must close it");
    await context.close();

    // Tabs: a sideways swipe moves one tab along the bar, a vertical one never does.
    ({ page, context } = await open());
    for (const tab of ["deals", "cores", "detects", "strategies", "chart", "settings"]) {
        if (tab === "settings") await nav(page, tab);
        else await page.click(`button[data-tab="${tab}"]`);
        expect(await activeTab(page) === tab, `tap must open ${tab}`);
        await page.click('#app-nav button[data-tab="report"]');
        expect(await activeTab(page) === "report" && await page.isVisible("#report-body"), `Report must reopen from ${tab}`);
    }
    // A leftward finger drag advances to the right along the bar. Report is the left stop.
    for (const [direction, target] of [
        [-1, "report"], [1, "deals"], [-1, "report"], [1, "deals"], [1, "cores"], [1, "detects"], [-1, "cores"],
    ]) {
        const from = await activeTab(page);
        await touchDrag(page, "#app-main section:not([hidden])", [190, 400], [190 - direction * 110, 405]);
        expect(await activeTab(page) === target, `swipe from ${from} must open ${target}, got ${await activeTab(page)}`);
    }
    await touchDrag(page, 'section[data-tab="cores"]', [200, 600], [260, 300]);
    await settle(page);
    expect(await activeTab(page) === "cores", "a vertical drag must not change the tab");
    // Pull-to-refresh from the top reads the tab again. Report polls every 15 s, so a read in
    // this window is the pull's; pulling back up before release refreshes nothing.
    await nav(page, "report");
    await page.evaluate(() => window.scrollTo(0, 0));
    const before = sentTo(log, "/api/report").length;
    await touchDrag(page, "#report-body", [180, 200], [180, 420], 300);
    await page.waitForTimeout(500);
    expect(sentTo(log, "/api/report").length === before + 1, "pulling the list down must refresh it once");
    const afterPull = sentTo(log, "/api/report").length;
    await page.evaluate(async () => {
        const target = document.querySelector("#report-body");
        const fire = (type, y) => {
            const t = new Touch({ identifier: 9, target, clientX: 180, clientY: y });
            const live = type === "touchend" ? [] : [t];
            target.dispatchEvent(new TouchEvent(type, { bubbles: true, cancelable: true, touches: live, targetTouches: live, changedTouches: [t] }));
        };
        fire("touchstart", 200);
        for (const y of [260, 340, 420, 340, 260, 190]) { fire("touchmove", y); await new Promise((d) => setTimeout(d, 30)); }
        fire("touchend", 190);
    });
    await page.waitForTimeout(500);
    expect(sentTo(log, "/api/report").length === afterPull, "a pull taken back before release must not refresh");
    // A second finger can take over before touchend. Neither the disc nor the read may survive.
    const retracted = await page.evaluate(() => {
        const target = document.querySelector("#report-body");
        const touch = (id, y) => new Touch({ identifier: id, target, clientX: 180, clientY: y });
        const fire = (type, touches) => target.dispatchEvent(new TouchEvent(type, { bubbles: true, touches }));
        fire("touchstart", [touch(1, 200)]);
        fire("touchmove", [touch(1, 420)]);
        const disc = document.querySelector(".pull-refresh");
        const armed = disc.classList.contains("armed");
        fire("touchstart", [touch(1, 420), touch(2, 400)]);
        fire("touchend", []);
        return armed && !disc.matches(".pulling, .armed, .spinning") && !disc.style.opacity && !disc.style.transform;
    });
    await settle(page);
    expect(retracted && sentTo(log, "/api/report").length === afterPull, "a second finger must retract the pull without reading");
    await context.close();

    for (const error of log.errors.filter((e) => !/status of (404|500)/.test(e))) failures.push(`page error: ${error}`);
    return failures;
}

/** Dispatch one pointer event of `kind` (touch by default) at the centre of `selector`, or at
 * (x, y) in page px. Synthetic pointers have no capture; the page tolerates that. */
async function pointerAt(page, selector, type, id, x = null, y = null, kind = "touch") {
    await page.evaluate(async ({ selector, type, id, x, y, kind }) => {
        const node = document.querySelector(selector);
        if (!node) throw new Error(`no ${selector}`);
        const box = node.getBoundingClientRect();
        const cx = x == null ? box.left + box.width / 2 : x;
        const cy = y == null ? box.top + box.height / 2 : y;
        node.dispatchEvent(new PointerEvent(type, {
            pointerId: id, pointerType: kind, clientX: cx, clientY: cy, bubbles: true, cancelable: true, isPrimary: id === 1,
        }));
        // A normal pick holds through a paint. The same-frame refusal tests dispatch directly.
        if (type !== "pointerup" && node.matches("#coin-view canvas") &&
            (node.closest(".chart-wrap").dataset.preview || node.closest(".chart-wrap").dataset.cursor ||
                (type === "pointermove" && (await import("/v/preview/js/chart/coin-view.js")).viewChart?.dragLine)))
            await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
    }, { selector, type, id, x, y, kind });
}

/** Page y of `price` on the Chart tab's chart, by the mapping the chart draws with. */
async function chartYOf(page, price) {
    return page.evaluate((price) => {
        const wrap = document.querySelector("#coin-view .chart-wrap");
        const box = wrap.getBoundingClientRect();
        const lo = +wrap.getAttribute("data-lo");
        const hi = +wrap.getAttribute("data-hi");
        const plotH = box.height - 44 - 18;
        return box.top + 6 + (hi - price) / (hi - lo) * (plotH - 6);
    }, price);
}

const INTENT = /^[A-Za-z0-9_-]{8,64}$/;

/** Record every text the header's command line and the chart's trade toast show, so a check
 * can read one that already faded. */
const recordCmdLines = (page) => page.evaluate(() => {
    window.previewCmdLines = [];
    new MutationObserver(() => {
        const node = document.getElementById("cmd-status");
        if (node && node.textContent) window.previewCmdLines.push(node.textContent);
        const toast = document.querySelector(".trade-toast");
        if (toast && !toast.hidden && toast.textContent) window.previewCmdLines.push(toast.textContent);
    }).observe(document.body, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ["hidden"] });
});
/** The trade toast over the chart while it shows, else "". */
const toastText = (page) => page.evaluate(() => {
    const toast = document.querySelector(".trade-toast");
    return toast && !toast.hidden ? toast.textContent : "";
});
const cmdLines = (page) => page.evaluate(() => window.previewCmdLines || []);

/** The complete selected chip must fit inside the scrollable part of the market row. */
function selectedMarketVisible() {
    const tab = document.querySelector(".market-tab.on");
    const visible = tab.parentNode.getBoundingClientRect();
    const active = tab.getBoundingClientRect();
    return active.left >= visible.left - 1 && active.right <= visible.right + 1;
}

/** Switching or resizing markets must preserve the visible target and invalidate stale holds. */
async function checkMarketSwitch(open, log, sent, expect) {
    // Narrow the strip without moving the timeframes, then rotate with a manual offset.
    const { page, context } = await open({}, true, {
        clock: true,
        beforeGoto: (p) => p.addInitScript(() => {
            const tabs = ["XBETA", "XGAMMA", "XDELTA", "XEPSILON", "XZETA", "XETA", "XTHETA"].map((n, i) =>
                ({ c: 1001 + i, m: n + "USDT", n, f: false }));
            localStorage.setItem("mt_chart_tabs", JSON.stringify(tabs));
        }),
    });
    // Let ResizeObserver place the rows before reading offsets, even on a busy renderer.
    const resizeChart = async (width, height, rows = "top") => {
        await page.setViewportSize({ width, height });
        await page.waitForFunction(([w, h, layout]) => innerWidth === w && innerHeight === h
            && document.querySelector(".chart-screen").dataset.rows === layout, [width, height, rows]);
        await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
    };
    await resizeChart(820, 1180);
    await resizeChart(360, 780);
    expect(await page.evaluate(selectedMarketVisible), "narrowing the chart must reveal the active market");
    // Leave the active tab visible but away from the edge it would snap to on re-selection.
    await resizeChart(610, 780);
    await page.evaluate(() => document.querySelectorAll(".market-tab-open")[2].click());
    await settle(page);
    const offset = await page.evaluate(() => (document.querySelector(".market-list").scrollLeft = 100));
    await settle(page);
    expect(await page.evaluate(() => document.querySelector(".market-list").scrollLeft) === offset,
        "the fixture must have room for the manual scroll before rotation");
    expect(await page.evaluate(selectedMarketVisible), "the active chip must fit at the manual offset");
    await resizeChart(780, 360, "aside");
    expect(await page.isVisible(".chart-side"), "rotation must exercise the side panel");
    expect(await page.evaluate(() => {
        const area = document.querySelector(".chart-scroll").getBoundingClientRect();
        const row = document.querySelector(".market-tab.on").getBoundingClientRect();
        return row.top >= area.top - 0.5 && row.bottom <= area.bottom + 0.5;
    }), "rotation must reveal the active market vertically");
    await resizeChart(610, 780);
    expect(await page.evaluate(() => document.querySelector(".market-list").scrollLeft) === offset,
        "rotating back must preserve the horizontal market scroll");
    // A resumed page may rebuild the list in the same frame as the viewport changes.
    await page.setViewportSize({ width: 1000, height: 360 });
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    await page.waitForSelector('.chart-screen[data-rows="aside"]');
    await resizeChart(610, 780);
    expect(await page.evaluate(() => document.querySelector(".market-list").scrollLeft) === offset,
        "resuming during rotation must preserve the horizontal market scroll");

    // The old button never receives pointerup after the second finger replaces its market.
    for (const kind of ["cancel", "panic"]) {
        await page.evaluate(() => document.querySelector(".market-tab:last-child .market-tab-open").click());
        await page.waitForSelector('[data-trade="long"]:not([disabled])');
        log.sent.length = 0;
        await pointerAt(page, `[data-trade="${kind}"]`, "pointerdown", 1);
        await page.evaluate(() => document.querySelector(".market-tab-open").click());
        await page.waitForSelector('[data-trade="buy"]:not([disabled])');
        await page.clock.fastForward(700);
        await settle(page);
        expect(!sent("/api/panic").length && !sent("/api/chart/cancel_buys").length,
            `${kind} must not fire after switching market and core`);
    }
    await context.close();
    for (const status of [503, 504]) {
        const hold = await open({ "/api/panic": () => ({ status, body: {} }) }, true, { clock: true });
        log.sent.length = 0;
        const errorsFrom = log.errors.length;
        await pointerAt(hold.page, '[data-trade="panic"]', "pointerdown", 1);
        await hold.page.clock.fastForward(700);
        await settle(hold.page);
        await hold.page.clock.fastForward(1200);
        await settle(hold.page);
        expect(sent("/api/panic").length === 1, `one Panic hold must send once even on a ${status}`);
        await hold.context.close();
        // Chrome logs the deliberately failed response. Keep all other page errors.
        const expected = log.errors.findIndex((e, i) => i >= errorsFrom && e.includes("status of " + status));
        if (expected !== -1) log.errors.splice(expected, 1);
    }
}

/** Check what each chart gesture sends exactly once and what it must never send. */
async function tradeInteractions(browser, html, texts) {
    const failures = [];
    const expect = (cond, what) => { if (!cond) failures.push(what); };
    const log = { errors: [], sent: [], assets: new Set() };
    const sent = (route) => log.sent.filter((x) => x.path === route);
    const open = async (api, ready = true, extra = {}) => {
        const opened = await openPage(browser, html, { width: 360, height: 780 }, "dark", Object.assign(defaultApi(), coinApi(coinFeed()), api || {}), log, { hasTouch: true, ...extra });
        await opened.page.waitForSelector("#app-nav:not([hidden])");
        await openChartTab(opened.page, ready);
        await settle(opened.page);
        return opened;
    };
    // (fx, fy): where on the chart, as shares of its box, read after any scroll.
    const tapWith = async (page, side, fx, fy, kind = "touch") => {
        await page.locator(`[data-trade="${side}"]`).scrollIntoViewIfNeeded();
        const b = await page.locator("#coin-view .chart-wrap").boundingBox();
        const x = b.x + b.width * fx;
        const y = b.y + b.height * fy;
        if (kind === "mouse") {
            await page.mouse.click(...(await page.evaluate((s) => {
                const b = document.querySelector(`[data-trade="${s}"]`).getBoundingClientRect();
                return [b.left + b.width / 2, b.top + b.height / 2];
            }, side)));
            await page.mouse.move(x, y);
            await page.mouse.down();
            await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
            await page.mouse.up();
        } else {
            await pointerAt(page, `[data-trade="${side}"]`, "pointerdown", 1);
            await pointerAt(page, "#coin-view canvas", "pointerdown", 2, x, y);
            await pointerAt(page, "#coin-view canvas", "pointerup", 2, x, y);
            await pointerAt(page, `[data-trade="${side}"]`, "pointerup", 1);
        }
        await page.waitForTimeout(500);
    };

    let { page, context } = await open();
    const x = 0.5;
    const y = 0.3;
    // No size chosen: the gesture sends nothing and says why.
    log.sent.length = 0;
    await tapWith(page, "long", x, y);
    expect(sent("/api/chart/order").length === 0, "no order without a chosen size");
    expect((await toastText(page)) === texts.mini_trade_size_hint, "a size-less gesture must say a size is needed");
    // Futures: Long with the first size (50$) and the second take; one request, the price under the finger.
    await choosePreset(page, "sizes", 1);
    await choosePreset(page, "takes", 2);
    await settle(page);
    const lo = +(await page.getAttribute("#coin-view .chart-wrap", "data-lo"));
    const hi = +(await page.getAttribute("#coin-view .chart-wrap", "data-hi"));
    await tapWith(page, "long", x, y);
    const orders = sent("/api/chart/order");
    expect(orders.length === 1, `one Long gesture sends one order, got ${orders.length}`);
    const okLine = await toastText(page);
    const hostSent = fixture("chart_order_sent").sent;
    const source = "XALPHA/USDT · BinF1 · ";
    expect(okLine === source + texts.mini_trade_sent.replace("{side}", "Long").replace("{usd}", String(hostSent.usd)).replace("{price}", hostSent.price),
        `the success line repeats what the host sent: ${okLine}`);
    if (orders.length) {
        const body = JSON.parse(orders[0].raw);
        const keys = Object.keys(body).sort().join(",");
        expect(keys === "core,intent,market,price,side,stop_pct,take_pct,usd", `order body fields ${keys}`);
        expect(body.core === COIN.core && body.market === COIN.market && body.side === "long", `order target ${orders[0].raw}`);
        expect(body.usd === 50 && body.take_pct === 1 && body.stop_pct === null, `order presets ${orders[0].raw}`);
        expect(typeof body.price === "string" && /^\d+\.\d{6}$/.test(body.price), `order price is the chart's decimals: ${body.price}`);
        const p = Number(body.price);
        expect(p > lo && p < hi, `order price ${p} lies inside the chart's window ${lo}..${hi}`);
        expect(INTENT.test(body.intent), `intent ${body.intent}`);
    }
    // Short the same way; a new intent; the stop slider's value once it is on.
    await page.click('[data-trade="stop"]');
    await page.click("[data-stop-on]");
    await page.keyboard.press("Escape");
    await settle(page);
    await tapWith(page, "short", x, y);
    const two = sent("/api/chart/order");
    expect(two.length === 2, `the Short gesture sends one more order, got ${two.length}`);
    if (two.length === 2) {
        const a = JSON.parse(two[0].raw);
        const b = JSON.parse(two[1].raw);
        expect(b.side === "short" && b.stop_pct === 2, `short body ${two[1].raw}`);
        expect(a.intent !== b.intent, "every write carries a fresh intent");
    }
    // The fine take from the stop sheet (a narrow bar folds it there): the next order carries it
    // instead of the preset, which lets go.
    await page.click('[data-trade="stop"]');
    await page.evaluate(() => {
        const s = document.querySelector("[data-take-fine]");
        s.value = "0.42";
        s.dispatchEvent(new Event("input", { bubbles: true }));
        s.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await page.keyboard.press("Escape");
    await settle(page);
    await tapWith(page, "long", x, y);
    const three = sent("/api/chart/order");
    expect(three.length === 3, `the fine-take order sends one more order, got ${three.length}`);
    if (three.length === 3) {
        const c = JSON.parse(three[2].raw);
        expect(c.take_pct === 0.42 && c.stop_pct === 2, `fine take body ${three[2].raw}`);
    }
    // The S chip shows the folded fine take; picking the second take in the presets' sheet lets
    // go of it again (the steps below expect that preset).
    expect((await page.getAttribute('[data-trade="stop"]', "data-take-fine-on")) === "1", "the S chip lights for the active fine take");
    await page.dblclick('[data-trade="takes"] .preset-chip:not([hidden])');
    await page.click('[data-preset-pick="1"]');
    await page.keyboard.press("Escape");
    await settle(page);
    expect((await page.getAttribute('[data-trade="stop"]', "data-take-fine-on")) === "0", "a preset picked in the sheet lets go of the fine take");
    // Take: hold Take and tap; the market's take moves to that price.
    await tapWith(page, "take", x, y);
    const take = sent("/api/chart/take");
    expect(take.length === 1 && Object.keys(JSON.parse(take[0].raw)).sort().join(",") === "core,intent,market,price", `take body ${take.map((t) => t.raw)}`);
    // A mouse: a click arms Long, the next click on the chart places it.
    await tapWith(page, "long", x, y, "mouse");
    expect(sent("/api/chart/order").length === 4, "a mouse click on Long, then on the chart, places one order");
    // A held finger that only trembles near the take line moves nothing.
    const takeY = await chartYOf(page, 0.07165);
    const wrapBox = await page.locator("#coin-view .chart-wrap").boundingBox();
    const lineX = wrapBox.x + wrapBox.width * 0.5;
    await pointerAt(page, "#coin-view canvas", "pointerdown", 4, lineX, takeY);
    await page.waitForTimeout(650);
    await pointerAt(page, "#coin-view canvas", "pointermove", 4, lineX, takeY - 4);
    await pointerAt(page, "#coin-view canvas", "pointerup", 4, lineX, takeY - 4);
    await page.waitForTimeout(400);
    expect(sent("/api/chart/move").length === 0, "a hold that never moved past the threshold must not move the line");
    // A deliberate drag moves the line by the finger's travel, from where it was grabbed (6 px
    // off the line), not to the finger's own price; one move, on release.
    const grabY = takeY + 6;
    await pointerAt(page, "#coin-view canvas", "pointerdown", 4, lineX, grabY);
    await page.waitForTimeout(650);
    await pointerAt(page, "#coin-view canvas", "pointermove", 4, lineX, grabY - 30);
    expect(sent("/api/chart/move").length === 0, "a dragged line sends nothing until it is released");
    const wanted = await page.evaluate(({ from, to }) => {
        const wrap = document.querySelector("#coin-view .chart-wrap");
        const box = wrap.getBoundingClientRect();
        const lo = +wrap.getAttribute("data-lo");
        const hi = +wrap.getAttribute("data-hi");
        const plotH = box.height - 44 - 18;
        const at = (y) => hi - (y - box.top - 6) / (plotH - 6) * (hi - lo);
        return 0.07165 + at(to) - at(from);
    }, { from: grabY, to: grabY - 30 });
    await pointerAt(page, "#coin-view canvas", "pointerup", 4, lineX, grabY - 30);
    await page.waitForTimeout(400);
    const move = sent("/api/chart/move");
    expect(move.length === 1, `one release, one move: ${move.length}`);
    if (move.length) {
        const body = JSON.parse(move[0].raw);
        expect(body.core === COIN.core && body.uid === "70010" && body.phase === "SellSet" && body.line === "take", `move body ${move[0].raw}`);
        expect(Math.abs(Number(body.price) - wanted) <= 2e-6, `the line keeps its grab offset: sent ${body.price}, wanted ${wanted.toFixed(6)}`);
    }
    // The stop line arrives as not movable: a hold on it shows the crosshair and moves nothing.
    const stopY = await chartYOf(page, 0.07012);
    await pointerAt(page, "#coin-view canvas", "pointerdown", 4, lineX, stopY);
    await page.waitForTimeout(650);
    await pointerAt(page, "#coin-view canvas", "pointermove", 4, lineX, stopY - 30);
    await pointerAt(page, "#coin-view canvas", "pointerup", 4, lineX, stopY - 30);
    await page.waitForTimeout(400);
    expect(sent("/api/chart/move").length === 1, "a line the host does not offer as movable must not be dragged");
    // Cancel Buy: released early it does nothing; held 0.6 s it sends once.
    await pointerAt(page, '[data-trade="cancel"]', "pointerdown", 5);
    await page.waitForTimeout(250);
    await pointerAt(page, '[data-trade="cancel"]', "pointerup", 5);
    await page.waitForTimeout(500);
    expect(sent("/api/chart/cancel_buys").length === 0, "Cancel Buy released before 0.6 s must not fire");
    await pointerAt(page, '[data-trade="cancel"]', "pointerdown", 5);
    await page.waitForTimeout(850);
    await pointerAt(page, '[data-trade="cancel"]', "pointerup", 5);
    await page.waitForTimeout(400);
    expect(sent("/api/chart/cancel_buys").length === 1, "Cancel Buy held 0.6 s fires once");
    // Panic Sell: the existing route, armed on, no intent field.
    await pointerAt(page, '[data-trade="panic"]', "pointerdown", 6);
    await page.waitForTimeout(850);
    await pointerAt(page, '[data-trade="panic"]', "pointerup", 6);
    await page.waitForTimeout(400);
    const panic = sent("/api/panic");
    expect(panic.length === 1 && panic[0].raw === `{"core":${COIN.core},"market":"${COIN.market}","on":true}`, `panic body ${panic.map((x) => x.raw)}`);
    // Leverage, then Join and Split on the chart (shown while the market holds a position).
    await page.click('[data-trade="leverage"]');
    await page.click('[data-lev="5"]');
    await page.waitForTimeout(400);
    const lev = sent("/api/chart/leverage");
    expect(lev.length === 1 && JSON.parse(lev[0].raw).leverage === 5, `leverage body ${lev.map((x) => x.raw)}`);
    await page.click('[data-trade="join"]');
    await page.waitForTimeout(400);
    expect(sent("/api/chart/join").length === 1, "Join on the chart sends once");
    await page.click('[data-trade="split"]');
    await page.waitForTimeout(400);
    expect(sent("/api/chart/split").length === 1, "Split on the chart sends once");
    // A preset edited by a double tap keeps its value after a reload, with the tabs and choices.
    await choosePreset(page, "sizes", 2, true);
    // The sheet lists all six; the double-tapped one's field is the one being edited.
    expect(await page.locator(".preset-rows .preset-row").count() === 6, "the preset sheet lists all six sizes");
    await page.fill("[data-preset-input]", "42");
    await page.click("[data-preset-save]");
    await settle(page);
    await page.reload();
    await page.waitForSelector("#app-nav:not([hidden])");
    await nav(page, "chart");
    await page.waitForSelector('[data-trade="sizes"] .preset-chip.on:not([hidden])');
    const kept = await page.evaluate(() => ({
        first: document.querySelectorAll('[data-trade="sizes"] .preset-chip')[1].textContent,
        on: [...document.querySelectorAll('[data-trade="sizes"] .preset-chip')].findIndex((n) => n.classList.contains("on")),
        tabs: document.querySelectorAll("[data-market-tab]").length,
    }));
    // The double tap's first tap picked the edited chip, so it is the one on after the reload.
    expect(kept.first === "42$" && kept.on === 1 && kept.tabs === 1, `presets and tabs must survive a reload: ${JSON.stringify(kept)}`);
    await context.close();

    // A refusal shows its own words; nothing is sent again.
    ({ page, context } = await open({ "/api/chart/order": { ok: false, armed: null, error: "refused", refusal: "below_minimum" } }));
    await choosePreset(page, "sizes", 1);
    log.sent.length = 0;
    await tapWith(page, "long", x, y);
    await page.waitForTimeout(1500);
    expect(sent("/api/chart/order").length === 1, "a refused order is never resent");
    const minimum = texts.mini_refusal_below_minimum;
    expect((await toastText(page)) === source + texts.mini_trade_refused.replace("{reason}", minimum + " (5$)"), "a refusal shows its own words");
    await context.close();
    // A late reply (504) cannot tell whether it landed: say so, never resend.
    ({ page, context } = await open({ "/api/chart/order": () => ({ status: 504, body: {} }) }));
    await choosePreset(page, "sizes", 1);
    log.sent.length = 0;
    await tapWith(page, "long", x, y);
    await page.waitForTimeout(1500);
    expect(sent("/api/chart/order").length === 1, "an order with a late reply is never resent");
    expect((await page.innerText("[data-trade-checking]")) === texts.mini_trade_checking, "a late reply starts checking what became of it");
    await context.close();

    await checkMarketSwitch(open, log, sent, expect);

    // The picker: a search on the tab's own core, a spot result opens a tab with Buy and no Short.
    const pickerCores = fixture("cores");
    ({ page, context } = await open({ "/api/coin/ticks": receiptFeed(), "/api/cores": { ...pickerCores, cores: [{ ...pickerCores.cores[0], id: COIN.core, name: "CORE_A" }, ...pickerCores.cores] } }));
    log.sent.length = 0;
    await page.click("[data-market-pick]");
    await page.waitForSelector('[data-picker-core="1001"]');
    await page.click('[data-picker-core="1001"]');
    await page.fill("[data-picker-search]", "XB");
    await page.waitForSelector('[data-picker-market="XBETAUSDT"]');
    const search = sent("/api/markets/search");
    expect(search.length >= 1 && search[search.length - 1].raw === `{"core":1001,"query":"XB"}`, `search body ${search.map((x) => x.raw)}`);
    await page.click('[data-picker-market="XBETAUSDT"]');
    await page.waitForSelector('[data-market-tab="1001|XBETAUSDT"].market-tab.on');
    await page.waitForSelector('[data-trade="buy"]:not([hidden]):not([disabled])');
    expect(await page.evaluate(selectedMarketVisible), "the selected market must remain visible beside the timeframes");
    // Browsing another chip must survive a resize and a refresh of the same selection.
    await page.evaluate(() => { document.querySelector(".market-list").scrollLeft = 0; });
    await page.setViewportSize({ width: 365, height: 780 });
    await settle(page);
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    await settle(page);
    expect(await page.evaluate(() => document.querySelector(".market-list").scrollLeft === 0),
        "a manual scroll to the first market must survive resize and refresh");
    const spot = await page.evaluate(() => ({
        long: document.querySelector('[data-trade="long"]').hidden,
        short: document.querySelector('[data-trade="short"]').hidden,
        lev: !!document.querySelector('[data-trade="leverage"]'),
    }));
    expect(spot.long && spot.short && !spot.lev, `a spot market shows Buy alone and no leverage: ${JSON.stringify(spot)}`);
    // Buy on spot: the success line is the host's own report of a buy.
    await choosePreset(page, "sizes", 2);
    await tapWith(page, "buy", x, y);
    const buys = sent("/api/chart/order").filter((o) => JSON.parse(o.raw).side === "buy");
    const buySent = fixture("chart_buy_sent").sent;
    const buyLine = await toastText(page);
    expect(buys.length === 1 && buyLine === "XBETA/USDT · CORE_B · " + texts.mini_trade_sent.replace("{side}", "Buy").replace("{usd}", String(buySent.usd)).replace("{price}", buySent.price),
        `a spot Buy shows the host's buy report: ${buyLine}`);
    // The × closes the tab and the other one becomes active.
    await page.click('[data-market-tab="1001|XBETAUSDT"] .market-tab-close');
    await settle(page);
    expect(await page.locator("[data-market-tab]").count() === 1, "× closes the market tab");
    await context.close();

    // A host without the trading routes: a calm note, no trade buttons enabled.
    ({ page, context } = await open({ "/api/chart/market": () => ({ status: 404, body: {} }) }, false));
    const missing = await page.locator('section[data-tab="chart"]').innerText();
    expect(missing.includes(texts.mini_trade_missing), "an older host says trading needs an update");
    expect(await page.locator('[data-trade="long"]').isDisabled(), "no trading against an older host");
    await context.close();

    // An order whose reply is lost (504): this market locks, the same intent is checked, a second
    // tap sends nothing, and "done" shows the host's answer and unlocks.
    let checks = 0;
    ({ page, context } = await open({
        "/api/chart/order": () => ({ status: 504, body: {} }),
        "/api/chart/intent": () => {
            checks += 1;
            return { body: checks < 3 ? { state: "absent", result: null } : { state: "done", result: fixture("chart_order_sent") } };
        },
    }));
    await choosePreset(page, "sizes", 1);
    log.sent.length = 0;
    await tapWith(page, "long", x, y);
    await page.waitForSelector('[data-trade-checking]', { timeout: 3000 })
        .catch(() => failures.push("an order with a lost reply must show the checking state"));
    expect(await page.locator('[data-trade="long"]').isDisabled() && await page.locator('[data-trade="cancel"]').isDisabled(),
        "a market whose last write is unknown locks its trading buttons");
    await tapWith(page, "long", x, y);
    expect(sent("/api/chart/order").length === 1, "a second tap while the first order is unknown must not send a second order");
    await page.waitForFunction(() => !document.querySelector("[data-trade-checking]"), null, { timeout: 12000 })
        .catch(() => failures.push("the check must end once the host says done"));
    const intents = sent("/api/chart/intent").map((x) => JSON.parse(x.raw).intent);
    const ordered = sent("/api/chart/order").map((x) => JSON.parse(x.raw).intent);
    expect(intents.length >= 3 && intents.every((i) => i === ordered[0]), `the check asks about the order's own intent: ${JSON.stringify({ intents, ordered })}`);
    expect((await toastText(page)) === source + texts.mini_trade_sent.replace("{side}", "Long").replace("{usd}", String(hostSent.usd)).replace("{price}", hostSent.price),
        "a done check shows the host's answer");
    expect(!(await page.locator('[data-trade="long"]').isDisabled()), "a done check unlocks the market");
    expect(sent("/api/chart/order").length === 1, "the lost order is never sent again");
    await context.close();
    // Still absent after the write's slot has passed: not sent, unlocked, nothing resent.
    ({ page, context } = await open({ "/api/chart/order": () => ({ status: 504, body: {} }) }, true, { clock: true }));
    await choosePreset(page, "sizes", 1);
    await recordCmdLines(page);
    log.sent.length = 0;
    await tapWith(page, "long", x, y);
    await page.waitForSelector("[data-trade-checking]", { timeout: 3000 }).catch(() => failures.push("a lost reply must start the check (absent case)"));
    await page.clock.runFor(20000);
    await page.waitForFunction(() => !document.querySelector("[data-trade-checking]"), null, { timeout: 8000 })
        .catch(() => failures.push("an intent still absent after its slot must end the check"));
    expect((await cmdLines(page)).includes(source + texts.mini_trade_not_sent), "an absent intent says the order was not sent");
    expect(sent("/api/chart/order").length === 1, "an absent intent is never resent by the page");
    await context.close();
    // No answer for 120 s: unknown, check your orders; unlocked; nothing resent.
    ({ page, context } = await open({
        "/api/chart/order": () => ({ status: 504, body: {} }),
        "/api/chart/intent": () => ({ status: 504, body: {} }),
    }, true, { clock: true }));
    await choosePreset(page, "sizes", 1);
    await recordCmdLines(page);
    log.sent.length = 0;
    await tapWith(page, "long", x, y);
    await page.waitForSelector("[data-trade-checking]", { timeout: 3000 }).catch(() => failures.push("a lost reply must start the check (timeout case)"));
    // Just past the 120 s, before the header line's own 4 s fade.
    await page.clock.runFor(120500);
    await page.waitForFunction(() => !document.querySelector("[data-trade-checking]"), null, { timeout: 8000 })
        .catch(() => failures.push("the check must give up after 120 s"));
    expect((await cmdLines(page)).includes(source + texts.mini_trade_unknown_check), "a check that never got an answer says to check the orders");
    expect(sent("/api/chart/order").length === 1, "an order whose outcome stays unknown is never resent");
    await context.close();

    // The market is not available now: the last good data stays, the state is said, a later read
    // brings trading back. Never the "update the host" note.
    let marketReads = 0;
    ({ page, context } = await open({ "/api/chart/market": (raw) => {
        marketReads += 1;
        return marketReads === 2 ? { status: 404, body: { error: "market_unavailable" } } : { body: chartMarketReply(raw) };
    } }, true, { clock: true }));
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    await page.waitForFunction((t) => (document.querySelector('section[data-tab="chart"]') || {}).innerText?.includes(t), texts.mini_trade_market_unavailable, { timeout: 4000 })
        .catch(() => failures.push("an unavailable market must say so"));
    const unavailable = await page.evaluate(() => ({
        lev: (document.querySelector('[data-trade="leverage"]') || {}).textContent || "",
        long: document.querySelector('[data-trade="long"]').disabled,
    }));
    const panelText = await page.locator('section[data-tab="chart"]').innerText();
    expect(unavailable.lev === "x10" && unavailable.long && !panelText.includes(texts.mini_trade_missing),
        `an unavailable market keeps its last data, locks trading and is not an old host: ${JSON.stringify(unavailable)}`);
    await page.click(".chart-more");
    await page.click("#app-fullscreen");
    await page.keyboard.press("Escape");
    await page.evaluate(() => window.previewScreen.fail("FAILED"));
    await settle(page);
    expect(await page.isVisible("#fullscreen-status") && await page.isVisible(".trade-unavailable"),
        "a persistent market warning must leave room for fullscreen feedback");
    await assertNoOverlays(page);
    // The automatic retry must restore trading without another visit or a manual action.
    await page.clock.runFor(5200);
    await page.waitForSelector('#coin-view [data-trade="long"]:not([disabled])', { timeout: 5000 })
        .catch(() => failures.push("the next good read brings trading back"));
    expect(marketReads >= 3, "the unavailable market must be read again automatically");
    expect(!await page.isVisible("#fullscreen-status"), "the visible notice must expire normally");
    await page.click(".chart-more");
    await page.click("#app-fullscreen");
    await page.evaluate(() => window.previewScreen.fail("FAILED"));
    await page.clock.fastForward(9000);
    await page.keyboard.press("Escape");
    await page.waitForSelector("#fullscreen-status:visible");
    await page.clock.runFor(2000);
    expect(await page.isVisible("#fullscreen-status"), "the notice lost visible time to its deferral");
    await page.click(".chart-more");
    await page.click("#app-fullscreen");
    await page.evaluate(() => window.previewScreen.fail("FAILED"));
    await page.clock.fastForward(11000);
    await page.keyboard.press("Escape");
    await settle(page);
    expect(!await page.textContent("#fullscreen-status"), "a stale window error resurfaced");
    await context.close();

    // A real one-finger touch drag on the chart (CDP touches, which the browser could scroll
    // with): the chart pans, the page and the section never scroll, no tab swipe, no refresh.
    ({ page, context } = await open({}, true, { clock: true }));
    {
        const cdp = await context.newCDPSession(page);
        // Keep real touch delivery and hit testing, but exclude CDP latency from the flick speed.
        await page.clock.pauseAt(new Date(await page.evaluate(() => Date.now()) + 1000));
        const b = await page.locator("#coin-view .chart-wrap").boundingBox();
        const tx = Math.round(b.x + b.width * 0.3);
        const ty = Math.round(b.y + b.height * 0.5);
        log.sent.length = 0;
        await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: tx, y: ty }] });
        for (const [dx, dy] of [[30, 2], [90, 4], [180, 6]]) {
            await page.clock.runFor(10);
            await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: tx + dx, y: ty + dy }] });
        }
        await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
        await page.clock.runFor(500);
        await page.clock.resume();
        const after = await page.evaluate(() => ({
            follow: document.querySelector("#coin-view .chart-wrap").getAttribute("data-follow"),
            page: document.scrollingElement.scrollTop,
            section: document.querySelector('section[data-tab="chart"]').scrollTop,
        }));
        expect(after.follow === "0" && after.page === 0 && after.section === 0, `a touch drag must pan the chart and scroll nothing: ${JSON.stringify(after)}`);
        expect(await activeTab(page) === "chart", "a touch drag on the chart must not change the tab");
        expect(sent("/api/chart/market").length === 0 && sent("/api/cores").length === 0, "a touch drag on the chart must not refresh");
    }
    await context.close();
    // Futures with no position: Short, Take and Long; Split and Join wait for a position.
    ({ page, context } = await open({ "/api/chart/market": (raw) => ({ body: { ...chartMarketReply(raw), position: null } }) }));
    {
        const sides = await page.evaluate(() => ["short", "split", "take", "join", "long", "buy"].map((k) => !document.querySelector(`[data-trade="${k}"]`).hidden));
        expect(sides.join(",") === "true,false,true,false,true,false", `futures without a position: ${sides}`);
    }
    await context.close();

    // A chat without control sees the chart only: no panel, no trade buttons, no drag, no error.
    ({ page, context } = await open({ "/api/chart/market": () => ({ status: 403, body: {} }) }, false));
    log.sent.length = 0;
    const viewer = await page.evaluate(() => ({
        panel: !document.querySelector('[data-trade="sizes"]') && !document.querySelector('[data-trade="stop"]'),
        buttons: [...document.querySelectorAll("#coin-view .trade-btn")].every((b) => b.hidden || b.offsetParent === null),
        text: document.querySelector('section[data-tab="chart"]').innerText,
        pick: !!document.querySelector("[data-market-pick]:not([hidden])"),
    }));
    expect(viewer.panel && viewer.buttons && !viewer.pick, `a viewer sees no trading controls: ${JSON.stringify({ ...viewer, text: undefined })}`);
    expect(!viewer.text.includes(texts.mini_trade_market_error) && !viewer.text.includes(texts.mini_trade_missing), "a viewer gets no trading error");
    const vTakeY = await chartYOf(page, 0.07165);
    const vBox = await page.locator("#coin-view .chart-wrap").boundingBox();
    await pointerAt(page, "#coin-view canvas", "pointerdown", 4, vBox.x + vBox.width / 2, vTakeY);
    await page.waitForTimeout(650);
    await pointerAt(page, "#coin-view canvas", "pointermove", 4, vBox.x + vBox.width / 2, vTakeY - 30);
    await pointerAt(page, "#coin-view canvas", "pointerup", 4, vBox.x + vBox.width / 2, vTakeY - 30);
    await page.waitForTimeout(400);
    expect(sent("/api/chart/move").length === 0, "a viewer cannot drag a line");
    await context.close();

    // Another core's line: a lost move locks that core's market, so the same line cannot be dragged
    // again meanwhile, and the shown market says it is checking.
    ({ page, context } = await open({ "/api/chart/move": () => ({ status: 504, body: {} }) }));
    await openCores(page);
    await page.click('#coin-view .coin-core-row[data-core="2004"]');
    await closeCores(page);
    await settle(page);
    log.sent.length = 0;
    const dragOther = async () => {
        const y0 = await chartYOf(page, 0.07158);
        const b = await page.locator("#coin-view .chart-wrap").boundingBox();
        const lx = b.x + b.width * 0.5;
        await pointerAt(page, "#coin-view canvas", "pointerdown", 7, lx, y0);
        await page.waitForTimeout(650);
        await pointerAt(page, "#coin-view canvas", "pointermove", 7, lx, y0 - 30);
        await pointerAt(page, "#coin-view canvas", "pointerup", 7, lx, y0 - 30);
        await page.waitForTimeout(500);
    };
    await dragOther();
    const firstMove = sent("/api/chart/move");
    expect(firstMove.length === 1 && JSON.parse(firstMove[0].raw).core === 2004 && JSON.parse(firstMove[0].raw).uid === "70040",
        `the other core's line moves once: ${firstMove.map((x) => x.raw)}`);
    await page.waitForSelector("[data-trade-checking]", { timeout: 3000 })
        .catch(() => failures.push("a lost move on another core's line must show the checking state on its market"));
    await dragOther();
    expect(sent("/api/chart/move").length === 1, "a line whose last move is still being checked must not be dragged again");
    await context.close();

    // A plain limit buy (`buy_placed`, CORE_C) is the same entry line as a conditional one: it is
    // drawn, and dragged it moves the entry as `line: "buy"`, never as the wire's kind. Its solid
    // pen and colour are read off the coin screens' frames, not here.
    ({ page, context } = await open());
    await openCores(page);
    await page.click('#coin-view .coin-core-row[data-core="2003"]');
    await closeCores(page);
    await settle(page);
    log.sent.length = 0;
    const placed = await page.evaluate(() => (document.querySelector("#coin-view canvas").drawnBoxes || { labels: [] }).labels.length);
    expect(placed === 1, `CORE_C draws its one placed entry line, got ${placed}`);
    {
        const y0 = await chartYOf(page, 0.07071);
        const b = await page.locator("#coin-view .chart-wrap").boundingBox();
        const lx = b.x + b.width * 0.5;
        await pointerAt(page, "#coin-view canvas", "pointerdown", 8, lx, y0);
        await page.waitForTimeout(650);
        await pointerAt(page, "#coin-view canvas", "pointermove", 8, lx, y0 - 30);
        await pointerAt(page, "#coin-view canvas", "pointerup", 8, lx, y0 - 30);
        await page.waitForTimeout(500);
    }
    const placedMove = sent("/api/chart/move").map((x) => JSON.parse(x.raw));
    expect(placedMove.length === 1 && placedMove[0].core === 2003 && placedMove[0].uid === "70030" && placedMove[0].phase === "BuySet" && placedMove[0].line === "buy",
        `a placed entry moves once as the buy line: ${JSON.stringify(placedMove)}`);
    await context.close();

    // Search on a core the chat cannot reach now: that state, not "update the host".
    ({ page, context } = await open({ "/api/markets/search": () => ({ status: 404, body: { error: "market_unavailable" } }) }));
    await page.click("[data-market-pick]");
    await page.fill("[data-picker-search]", "XB");
    await page.waitForFunction((t) => (document.querySelector(".picker-list") || {}).innerText?.includes(t), texts.mini_trade_market_unavailable, { timeout: 4000 })
        .catch(() => failures.push("an unavailable core in search must say so"));
    expect(!(await page.locator(".picker-list").innerText()).includes(texts.mini_trade_missing), "an unavailable core is not an outdated host");
    await context.close();

    for (const error of log.errors.filter((e) => !/status of (403|404|504)/.test(e))) failures.push(`page error: ${error}`);
    return failures;
}

// Where the interaction checks leave their own screenshots (set from --out).
let SHOTS_OUT = HERE;
const shotAt = (page, name) => page.screenshot({ path: path.join(SHOTS_OUT, `${name}-${page.viewportSize().width}.png`) });

// The order book, orders picked on it, the confirmation, the scale, the modes, the top bar and
// Settings → Chart: moon-mobile's trading window, checked by what each gesture sends and draws.
async function bookInteractions(browser, html, texts) {
    const failures = [];
    const expect = (cond, what) => { if (!cond) failures.push(what); };
    const log = { errors: [], sent: [], assets: new Set() };
    const sent = (route) => log.sent.filter((x) => x.path === route);
    const spotMarket = (raw) => ({ body: { ...fixture("chart_market_spot"), core: String(JSON.parse(raw).core), market: JSON.parse(raw).market } });
    const open = async (api = {}, viewport = { width: 360, height: 780 }, feed = {}, ready = true) => {
        const routes = Object.assign(defaultApi(), coinApi(coinFeed({ book: true, marks: true, session: 3.27, ...feed })), api);
        const opened = await openPage(browser, html, viewport, "dark", routes, log, { hasTouch: true });
        await opened.page.waitForSelector("#app-nav:not([hidden])");
        await openChartTab(opened.page, ready);
        await opened.page.waitForFunction(() => (document.querySelector("#coin-view .chart-wrap") || {}).getAttribute?.("data-book") === "60,60", null, { timeout: 5000 })
            .catch(() => failures.push("the book must be drawn once the host sends it"));
        await settle(opened.page);
        return opened;
    };
    const wrapBox = (page) => page.locator("#coin-view .chart-wrap").boundingBox();
    const attr = (page, name) => page.getAttribute("#coin-view .chart-wrap", name);
    // A book level's own price text and its page y: the n-th ask (n >= 0) or bid (n < 0).
    const bookLevel = async (page, n) => {
        const ref = +(await attr(page, "data-ref"));
        const level = n >= 0 ? coinBook(ref).asks[n] : coinBook(ref).bids[-n - 1];
        return { text: level[0], y: await chartYOf(page, Number(level[0])) };
    };
    const bookX = async (page) => {
        const b = await wrapBox(page);
        return b.x + +(await attr(page, "data-book-x")) + 12;
    };

    // --- Futures: hold Long, the second finger on the book; the line shows, release sends. ---
    let { page, context } = await open();
    // The page's very first read, before it has seen a reply carrying `book`.
    const firstRead = JSON.parse((sent("/api/coin/ticks")[0] || { raw: "{}" }).raw);
    await choosePreset(page, "sizes", 1);
    await settle(page);
    log.sent.length = 0;
    let lvl = await bookLevel(page, -3);
    let bx = await bookX(page);
    await pointerAt(page, '[data-trade="long"]', "pointerdown", 1);
    await pointerAt(page, "#coin-view canvas", "pointerdown", 2, bx, lvl.y);
    const during = { preview: await attr(page, "data-preview"), label: await attr(page, "data-preview-label") };
    expect(sent("/api/chart/order").length === 0, "nothing is sent while the finger is down");
    expect(!!during.preview && during.label.includes(during.preview), `the price line and its label show while the finger is down: ${JSON.stringify(during)}`);
    expect(during.label.includes(texts.mini_trade_below.split("{pct}")[1].trim()) || during.label.includes(texts.mini_trade_at_market),
        `a Long under the market says how far below it stands: ${during.label}`);
    await pointerAt(page, "#coin-view canvas", "pointerup", 2, bx, lvl.y);
    await pointerAt(page, '[data-trade="long"]', "pointerup", 1);
    await page.waitForTimeout(500);
    const placed = sent("/api/chart/order");
    expect(placed.length === 1, `one release sends one order, got ${placed.length}`);
    if (placed.length) expect(JSON.parse(placed[0].raw).price === during.preview, `the order goes at the touched level's own price: ${placed[0].raw} vs ${during.preview}`);
    expect(await attr(page, "data-preview") === "", "the price line goes once the finger lifts");
    // The confirmation: a toast over the chart with the host's own report, green.
    const hostSent = fixture("chart_order_sent").sent;
    const toast = await page.evaluate(() => { const t = document.querySelector(".trade-toast"); return { text: t.textContent, hidden: t.hidden, tone: t.getAttribute("data-tone"), box: t.getBoundingClientRect().height }; });
    expect(!toast.hidden && toast.tone === "pos" && toast.box > 20 && toast.text === "XALPHA/USDT · BinF1 · " + texts.mini_trade_sent.replace("{side}", "Long").replace("{usd}", String(hostSent.usd)).replace("{price}", hostSent.price),
        `a placed order shows its confirmation toast: ${JSON.stringify(toast)}`);
    // Sliding off the book before release cancels: nothing sent.
    log.sent.length = 0;
    lvl = await bookLevel(page, 2);
    await pointerAt(page, '[data-trade="short"]', "pointerdown", 1);
    await pointerAt(page, "#coin-view canvas", "pointerdown", 2, bx, lvl.y);
    const b0 = await wrapBox(page);
    await pointerAt(page, "#coin-view canvas", "pointermove", 2, b0.x + b0.width * 0.4, lvl.y);
    expect(await attr(page, "data-preview") === "", "a finger that left the book drops the price line");
    await pointerAt(page, "#coin-view canvas", "pointermove", 2, bx, lvl.y);
    await pointerAt(page, "#coin-view canvas", "pointerup", 2, bx, lvl.y);
    await pointerAt(page, '[data-trade="short"]', "pointerup", 1);
    await page.waitForTimeout(400);
    expect(sent("/api/chart/order").length === 0, "a finger that slid off the book before release sends nothing");
    // With a book, a held button and a tap on the plot sends nothing and says where to tap.
    await pointerAt(page, '[data-trade="long"]', "pointerdown", 1);
    await pointerAt(page, "#coin-view canvas", "pointerdown", 2, b0.x + b0.width * 0.4, b0.y + b0.height * 0.3);
    await pointerAt(page, "#coin-view canvas", "pointerup", 2, b0.x + b0.width * 0.4, b0.y + b0.height * 0.3);
    await pointerAt(page, '[data-trade="long"]', "pointerup", 1);
    await page.waitForTimeout(300);
    expect(sent("/api/chart/order").length === 0 && (await toastText(page)) === texts.mini_trade_tap_book, "a tap on the plot with a book says the price is picked on the book");
    // Take: hold Take, tap the book: one take at that level.
    lvl = await bookLevel(page, 4);
    await pointerAt(page, '[data-trade="take"]', "pointerdown", 1);
    await pointerAt(page, "#coin-view canvas", "pointerdown", 2, bx, lvl.y);
    const takePrice = await attr(page, "data-preview");
    await pointerAt(page, "#coin-view canvas", "pointerup", 2, bx, lvl.y);
    await pointerAt(page, '[data-trade="take"]', "pointerup", 1);
    await page.waitForTimeout(400);
    const takes = sent("/api/chart/take");
    expect(takes.length === 1 && JSON.parse(takes[0].raw).price === takePrice, `Take on the book moves the take there: ${takes.map((x) => x.raw)}`);
    // The session's start goes with the read, and the host's «Сес:» figure is shown.
    const reads = sent("/api/coin/ticks").map((x) => JSON.parse(x.raw));
    const midnight = new Date(new Date().getFullYear(), new Date().getMonth(), new Date().getDate()).getTime();
    // The first read goes without the field (an older host refuses it); once a reply carries
    // `book`, every read names today's session start.
    expect(firstRead.core === COIN.core && firstRead.session_from_ms === undefined, `the first read goes without session_from_ms: ${JSON.stringify(firstRead)}`);
    expect(reads.length > 0 && reads.every((r) => r.session_from_ms === midnight),
        `reads after a reply with a book name today's session start: ${JSON.stringify(reads.slice(0, 2))}`);
    // On a phone «Сес:» rides the position line (the price caption has no room for it).
    const ses = await page.locator(".chart-status .trade-session").innerText().catch(() => "");
    expect(ses.includes(texts.mini_coin_session.replace("{usd}", "+3.27$")), `the session caption shows the host's figure: ${ses}`);
    // The mark line and the liquidations are drawn from the host's fields; the ticks reads after
    // the first carry only their delta, so the chart keeps what came before.
    const sinceReads = sent("/api/coin/ticks").filter((x) => typeof JSON.parse(x.raw).since_ms === "number").length;
    const held = { mark: +(await attr(page, "data-mark-line")), liq: +(await attr(page, "data-liq")) };
    expect(sinceReads >= 2 && held.mark >= 20 && held.liq >= 2, `the mark line and the liquidations survive delta reads: ${JSON.stringify({ sinceReads, ...held })}`);
    // A take chip flashes where the take would sit, then the flash goes.
    await choosePreset(page, "takes", 2);
    expect(await attr(page, "data-take-flash") === "1", "a chosen take flashes its levels");
    await page.waitForTimeout(700);
    expect(await attr(page, "data-take-flash") === "", "the take flash goes after half a second");
    // No stop line for an entry that has not filled: CORE_E's pending buy carries a stop.
    await openCores(page);
    await page.click('#coin-view .coin-core-row[data-core="2005"]');
    await closeCores(page);
    await settle(page);
    const stopDrawn = await page.evaluate((stop) => {
        const frame = document.querySelector("#coin-view canvas").previewFrame;
        return frame.texts.some((t) => t.label.includes("CORE_E") && t.label.includes(stop)) || frame.texts.some((t) => t.label === "0.069900");
    }, texts.mini_chart_stop);
    expect(!stopDrawn, "a pending entry's stop must not be drawn");
    // CORE_F trails its take: the target is drawn as its own line, a kind the page does not know
    // is left out.
    await openCores(page);
    await page.click('#coin-view .coin-core-row[data-core="2006"]');
    await closeCores(page);
    await settle(page);
    const trail = await page.evaluate((word) => {
        const frame = document.querySelector("#coin-view canvas").previewFrame;
        return { trail: frame.texts.some((t) => t.label.includes("CORE_F") && t.label.includes(word)), unknown: frame.texts.some((t) => t.label.includes("future_kind")) };
    }, texts.mini_chart_trail_take);
    expect(trail.trail && !trail.unknown, `the trailing target is drawn and an unknown kind is not: ${JSON.stringify(trail)}`);
    await context.close();

    // --- A book the host has not seen change for 15 s: dimmed, and an order near a level gets
    // the price under the finger, not the level's. ---
    ({ page, context } = await open({}, undefined, { bookAge: 15000 }));
    await choosePreset(page, "sizes", 1);
    await settle(page);
    expect(await attr(page, "data-book-stale") === "1", "a stale book is drawn dimmed");
    log.sent.length = 0;
    lvl = await bookLevel(page, -3);
    bx = await bookX(page);
    await pointerAt(page, '[data-trade="long"]', "pointerdown", 1);
    await pointerAt(page, "#coin-view canvas", "pointerdown", 2, bx, lvl.y + 3);
    const stalePick = await attr(page, "data-preview");
    await pointerAt(page, "#coin-view canvas", "pointerup", 2, bx, lvl.y + 3);
    await pointerAt(page, '[data-trade="long"]', "pointerup", 1);
    await page.waitForTimeout(400);
    const staleOrders = sent("/api/chart/order");
    expect(staleOrders.length === 1 && stalePick !== lvl.text && JSON.parse(staleOrders[0].raw).price === stalePick,
        `a stale book does not snap the price to a level: picked ${stalePick}, level ${lvl.text}, sent ${staleOrders.map((x) => x.raw)}`);
    await context.close();

    // --- The scale: "A" by default, a fixed share from the menu, a vertical pinch remembered. ---
    ({ page, context } = await open());
    expect((await scaleLabel(page)) === "A", "the scale starts at A");
    await chartShortcut(page, "scale");
    await page.click('[data-scale="10"]');
    await settle(page);
    {
        // The live feed may update between protocol calls. Measure the same drawn frame.
        const { ref, w } = await page.locator("#coin-view .chart-wrap").evaluate((node) => ({
            ref: Number(node.dataset.ref), w: Number(node.dataset.hi) - Number(node.dataset.lo),
        }));
        expect(Math.abs(w / ref - 0.1) < 1e-6, `10 % shows a window 10 % of the price: ${w / ref}`);
        expect((await scaleLabel(page)) === "10%", "the scale chip names the choice");
        const stored = await page.evaluate(() => JSON.parse(localStorage.getItem("mt_chart_view") || "{}"));
        expect(stored.scale === 10, `the choice is kept: ${JSON.stringify(stored)}`);
    }
    {
        const b = await wrapBox(page);
        const x = b.x + b.width * 0.4;
        const before = +(await attr(page, "data-hi")) - +(await attr(page, "data-lo"));
        await pointerAt(page, "#coin-view canvas", "pointerdown", 21, x, b.y + 150);
        await pointerAt(page, "#coin-view canvas", "pointerdown", 22, x + 4, b.y + 250);
        await pointerAt(page, "#coin-view canvas", "pointermove", 21, x, b.y + 100);
        await pointerAt(page, "#coin-view canvas", "pointermove", 22, x + 4, b.y + 300);
        await pointerAt(page, "#coin-view canvas", "pointerup", 21, x, b.y + 100);
        await pointerAt(page, "#coin-view canvas", "pointerup", 22, x + 4, b.y + 300);
        await settle(page);
        const after = +(await attr(page, "data-hi")) - +(await attr(page, "data-lo"));
        const chip = await scaleLabel(page);
        expect(after < before * 0.6 && chip === "5%", `a vertical spread stretches the prices to 5 %: ${before} -> ${after}, chip ${chip}`);
    }
    await chartShortcut(page, "scale");
    await page.click('[data-scale="0"]');
    await settle(page);
    expect((await scaleLabel(page)) === "A", "A comes back from the menu");
    // One finger moves the prices too; they return to the centre a while after it lifts.
    await chartShortcut(page, "scale");
    await page.click('[data-scale="10"]');
    await settle(page);
    {
        const b = await wrapBox(page);
        const lo0 = +(await attr(page, "data-lo"));
        await pointerAt(page, "#coin-view canvas", "pointerdown", 31, b.x + b.width * 0.4, b.y + 150);
        for (const dy of [10, 40, 80]) await pointerAt(page, "#coin-view canvas", "pointermove", 31, b.x + b.width * 0.4, b.y + 150 + dy);
        await pointerAt(page, "#coin-view canvas", "pointerup", 31, b.x + b.width * 0.4, b.y + 230);
        const lo1 = +(await attr(page, "data-lo"));
        expect(lo1 > lo0 && (await attr(page, "data-follow")) === "1", `an up-and-down drag moves the prices and stays live: ${lo0} -> ${lo1}`);
    }
    await context.close();

    // --- Spot: a tap on the book buys; in double-tap mode only the second tap does. ---
    ({ page, context } = await open({ "/api/chart/market": spotMarket }, undefined, {}, false));
    await page.waitForSelector('#coin-view [data-trade="buy"]:not([disabled])');
    await choosePreset(page, "sizes", 1);
    await settle(page);
    log.sent.length = 0;
    bx = await bookX(page);
    lvl = await bookLevel(page, -2);
    await pointerAt(page, "#coin-view canvas", "pointerdown", 41, bx, lvl.y);
    const spotPreview = await attr(page, "data-preview");
    await pointerAt(page, "#coin-view canvas", "pointerup", 41, bx, lvl.y);
    await page.waitForTimeout(400);
    const buys = sent("/api/chart/order");
    expect(buys.length === 1 && JSON.parse(buys[0].raw).side === "buy" && JSON.parse(buys[0].raw).price === spotPreview, `one tap on a spot book buys there: ${buys.map((x) => x.raw)}`);
    await page.click('[data-trade="mode"]');
    await page.click('[data-mode="spot-double"]');
    await settle(page);
    log.sent.length = 0;
    await pointerAt(page, "#coin-view canvas", "pointerdown", 42, bx, lvl.y);
    await pointerAt(page, "#coin-view canvas", "pointerup", 42, bx, lvl.y);
    await page.waitForTimeout(400);
    expect(sent("/api/chart/order").length === 0, "in double-tap mode one tap buys nothing");
    await pointerAt(page, "#coin-view canvas", "pointerdown", 43, bx, lvl.y);
    await pointerAt(page, "#coin-view canvas", "pointerup", 43, bx, lvl.y);
    await pointerAt(page, "#coin-view canvas", "pointerdown", 44, bx, lvl.y);
    await pointerAt(page, "#coin-view canvas", "pointerup", 44, bx, lvl.y);
    await page.waitForTimeout(400);
    expect(sent("/api/chart/order").length === 1, `a double tap on the spot book buys once, got ${sent("/api/chart/order").length}`);
    // A drag on the plot pans; it never buys.
    log.sent.length = 0;
    await assertChartPans(page);
    await page.click(".plot-live");
    await page.waitForSelector('#coin-view .chart-wrap[data-follow="1"]');
    expect(!await page.isVisible(".plot-live"), "returning to live hides the pill");
    expect(sent("/api/chart/order").length === 0, "a pan and a return to LIVE never buy");
    await context.close();

    // --- Cursor mode: the finger moves the cursor; a double tap on the book is Long there, a
    // two-finger tap Short. ---
    ({ page, context } = await open());
    await choosePreset(page, "sizes", 1);
    await page.click('[data-trade="mode"]');
    await page.click('[data-mode="cursor"]');
    await settle(page);
    expect((await page.evaluate(() => JSON.parse(localStorage.getItem("mt_chart_view") || "{}"))).cursor === true, "cursor mode is kept");
    log.sent.length = 0;
    {
        const b = await wrapBox(page);
        bx = await bookX(page);
        const y = b.y + b.height * 0.3;
        // Drag from the plot so the cursor lands on the book.
        await pointerAt(page, "#coin-view canvas", "pointerdown", 51, b.x + 100, y);
        for (const x of [b.x + 140, b.x + 200, bx]) await pointerAt(page, "#coin-view canvas", "pointermove", 51, x, y);
        await pointerAt(page, "#coin-view canvas", "pointerup", 51, bx, y);
        const cursor = await attr(page, "data-cursor");
        expect(!!cursor, "the finger moved the cursor");
        expect(sent("/api/chart/order").length === 0 && (await attr(page, "data-follow")) === "1", "moving the cursor neither trades nor pans");
        const tap = async (id) => {
            await pointerAt(page, "#coin-view canvas", "pointerdown", id, b.x + 120, b.y + 200);
            await pointerAt(page, "#coin-view canvas", "pointerup", id, b.x + 120, b.y + 200);
        };
        await tap(52);
        await tap(53);
        await page.waitForTimeout(400);
        const longs = sent("/api/chart/order");
        expect(longs.length === 1 && JSON.parse(longs[0].raw).side === "long" && Math.abs(Number(JSON.parse(longs[0].raw).price) - Number(cursor)) < 2e-5,
            `a double tap in cursor mode is Long at the cursor: ${longs.map((x) => x.raw)} cursor ${cursor}`);
        await pointerAt(page, "#coin-view canvas", "pointerdown", 54, b.x + 100, b.y + 200);
        await pointerAt(page, "#coin-view canvas", "pointerdown", 55, b.x + 200, b.y + 260);
        await pointerAt(page, "#coin-view canvas", "pointerup", 54, b.x + 100, b.y + 200);
        await pointerAt(page, "#coin-view canvas", "pointerup", 55, b.x + 200, b.y + 260);
        await page.waitForTimeout(400);
        const all = sent("/api/chart/order");
        expect(all.length === 2 && JSON.parse(all[1].raw).side === "short", `a two-finger tap in cursor mode is Short at the cursor: ${all.map((x) => x.raw)}`);
    }
    await context.close();

    // --- П: the open positions across the cores; a row opens its market. ---
    ({ page, context } = await open());
    await chartShortcut(page, "positions");
    await page.waitForSelector(".coin-drawer:not([hidden]) .positions-row");
    expect(await page.locator(".coin-drawer .positions-row").count() === 1, "П lists the open orders");
    await page.click(".coin-drawer .positions-row");
    await page.waitForSelector(".coin-drawer[hidden]", { state: "attached" });
    await context.close();

    // --- The top bar: one row, nothing over anything; six of each when there is room. ---
    for (const viewport of TRADE_VIEWPORTS) {
        ({ page, context } = await open({}, viewport));
        const bar = await page.evaluate(() => {
            const scroll = document.querySelector(".trade-panel .bar-scroll");
            const chips = [...document.querySelectorAll(".trade-panel button, .trade-panel span.bar-market")].filter((b) => !b.hidden && b.offsetParent);
            const boxes = chips.map((b) => b.getBoundingClientRect());
            let overlap = 0;
            for (let i = 0; i < boxes.length; i++) for (let j = i + 1; j < boxes.length; j++) {
                const a = boxes[i];
                const c = boxes[j];
                if (a.left < c.right - 0.5 && c.left < a.right - 0.5 && a.top < c.bottom - 0.5 && c.top < a.bottom - 0.5) overlap += 1;
            }
            const tops = new Set(boxes.map((b) => Math.round(b.top)));
            const right = Math.max(...boxes.map((b) => b.right));
            return {
                fit: scroll.getAttribute("data-fit"), overlap, rows: tops.size, overflow: scroll.scrollWidth - scroll.clientWidth,
                // Which control stands on which row, for whoever reads a failure.
                tops: tops.size > 1 ? chips.map((b, i) => `${b.getAttribute("data-trade") || b.className}@${boxes[i].top.toFixed(1)}`).join(" ") : "",
                right, width: innerWidth,
                sizes: [...document.querySelectorAll('[data-trade="sizes"] .preset-chip')].filter((c) => !c.hidden).length,
            };
        });
        const wide = viewport.width >= 600;
        expect(bar.overlap === 0 && bar.rows === 1 && bar.overflow <= 1 && bar.right <= bar.width, `${viewport.width}: the top bar is one row with nothing over anything: ${JSON.stringify(bar)}`);
        expect(wide ? bar.sizes === 6 : bar.sizes === 1, `${viewport.width}: ${wide ? "six" : "one"} size chips fit: ${JSON.stringify(bar)}`);
        // The detect column beside the chart on a wide screen only.
        const detects = await page.evaluate(() => { const d = document.querySelector(".chart-detects"); return d ? getComputedStyle(d).display : "none"; });
        expect(wide ? detects !== "none" : detects === "none", `${viewport.width}: the detect column shows on wide screens only (${detects})`);
        if (!wide) {
            // The chosen chip is always among the shown ones.
            await choosePreset(page, "sizes", 1, true);
            await page.click('[data-preset-pick="5"]');
            await page.keyboard.press("Escape");
            await settle(page);
            const shown = await page.evaluate(() => {
                const chips = [...document.querySelectorAll('[data-trade="sizes"] .preset-chip')];
                return chips.findIndex((c) => c.classList.contains("on") && !c.hidden);
            });
            expect(shown === 5, `the chosen sixth size stays visible: ${shown}`);
        }
        await assertChartFits(page);
        await context.close();
    }

    // --- Settings → Chart: defaults (moon-mobile's, the terminal's static grid), each one stored and drawn. ---
    ({ page, context } = await open({}, { width: 390, height: 844 }));
    await nav(page, "settings");
    await page.click('[data-settings-category="chart"]');
    await page.waitForSelector("[data-settings-chart]");
    const pressed = (attr) => page.getAttribute(`[data-settings="${attr}"]`, attr.includes(":") ? "aria-pressed" : "aria-checked");
    const defaults = {
        mark: await pressed("chart-mark"), liq: await pressed("chart-liq"), full: await pressed("chart-detects:false"),
        day: await pressed("chart-session:day"), join: await pressed("chart-join-split"), static: await pressed("chart-grid:true"),
        normal: await pressed("chart-grid-level:1"), theme: await pressed("chart-background:theme"), span: await pressed("chart-span:600000"),
    };
    expect(Object.values(defaults).every((v) => v === "true"), `Settings → Chart opens at its defaults: ${JSON.stringify(defaults)}`);
    // Off the default, so the grid switch itself has to write through.
    await page.click('[data-settings="chart-grid:false"]');
    await page.click('[data-settings="chart-grid-level:3"]');
    await page.click('[data-settings="chart-background:dark_gray"]');
    await page.click('[data-settings="chart-join-split"]');
    await page.click('[data-settings="chart-mark"]');
    await page.click('[data-settings="chart-span:120000"]');
    const stored = await page.evaluate(() => JSON.parse(localStorage.getItem("mt_chart_layers") || "{}"));
    expect(stored.gridStatic === false && stored.gridLevel === 3 && stored.background === "dark_gray" && stored.joinSplit === false && stored.mark === false && stored.span === 120000,
        `Settings → Chart stores each choice: ${JSON.stringify(stored)}`);
    await shotAt(page, "settings-chart");
    await nav(page, "chart");
    await page.waitForSelector("#coin-view .chart-wrap[data-grid]");
    await settle(page);
    const drawn = await page.evaluate(() => {
        const wrap = document.querySelector("#coin-view .chart-wrap");
        return {
            grid: wrap.getAttribute("data-grid"), mark: wrap.getAttribute("data-mark-line"), span: +wrap.getAttribute("data-span"),
            bg: document.querySelector("#coin-view").classList.contains("chart-bg-dark_gray"),
            join: document.querySelector('[data-trade="join"]').hidden, split: document.querySelector('[data-trade="split"]').hidden,
        };
    });
    expect(drawn.grid.startsWith("dynamic:3:") && drawn.mark === "0" && drawn.bg && drawn.join && drawn.split && drawn.span <= 125000,
        `the chart draws what Settings → Chart says: ${JSON.stringify(drawn)}`);
    await shotAt(page, "chart-dynamic-contrast-darkgray");
    await context.close();

    for (const error of log.errors.filter((e) => !/status of (403|404|504)/.test(e))) failures.push(`page error: ${error}`);
    return failures;
}

// Tick-chart behaviour: what the sheets request, when they stop, and how the view moves.
async function chartInteractions(browser, html, texts) {
    const failures = [];
    const expect = (cond, what) => { if (!cond) failures.push(what); };
    const log = { errors: [], sent: [], assets: new Set() };
    const count = (route) => log.sent.filter((s) => s.path === route).length;
    const viewport = CHART_VIEWPORTS[0];
    const span = async (page) => +(await page.getAttribute("#sheet .chart-wrap", "data-span"));
    const follows = async (page) => (await page.getAttribute("#sheet .chart-wrap", "data-follow")) === "1";
    const visibility = (page, state) => page.evaluate((value) => {
        Object.defineProperty(document, "visibilityState", { configurable: true, get: () => value });
        document.dispatchEvent(new Event("visibilitychange"));
    }, state);
    const fresh = async (api) => {
        const opened = await openPage(browser, html, viewport, "light", Object.assign(defaultApi(), api), log);
        await opened.page.waitForSelector("#app-nav:not([hidden])");
        return opened;
    };

    // Range chips move the view over the one fetched tape; they never refetch.
    let { page, context } = await fresh(CHART_TRADES);
    await openChartTrade(page); await chartDrawn(page);
    const dealSpan = await span(page);
    await page.click('#sheet [data-range="30"]'); await settle(page);
    const shortSpan = await span(page);
    await page.click('#sheet [data-range="300"]'); await settle(page);
    expect(count("/api/trade/ticks") === 1, `range chips refetched: ${count("/api/trade/ticks")} trade tick reads`);
    expect(shortSpan === 60000 && await span(page) === 600000 && dealSpan !== shortSpan,
        `range chips must set the window: deal ${dealSpan}, 30 s ${shortSpan}, 300 s ${await span(page)}`);
    expect((await page.getAttribute('#sheet [data-range="300"]', "aria-pressed")) === "true", "the picked range chip must be pressed");
    const sent = log.sent.find((s) => s.path === "/api/trade/ticks");
    expect(sent && sent.raw === `{"core":${CHART_TRADE.core},"rec_id":${CHART_TRADE.rec_id},"new_rec_id":${CHART_TRADE.new_rec_id},"range":"deal"}`,
        `trade tick body ${sent && sent.raw}`);

    // Tap draws the crosshair; drag pans; the wheel zooms.
    const canvas = await page.locator("#sheet .chart-canvas").boundingBox();
    await page.mouse.click(canvas.x + canvas.width * 0.4, canvas.y + canvas.height * 0.4); await settle(page);
    expect(await page.locator("#sheet .chart-tip").isVisible(), "a tap must show the crosshair readout");
    const before = await span(page);
    await page.mouse.move(canvas.x + canvas.width * 0.5, canvas.y + 100);
    await page.mouse.wheel(0, -300); await settle(page);
    expect(await span(page) < before, `wheel up must zoom in: ${before} -> ${await span(page)}`);
    await context.close();

    // A failed read offers retry, and retry reads again.
    let failOnce = true;
    ({ page, context } = await fresh({ ...CHART_TRADES, "/api/trade/ticks": () => {
        if (failOnce) { failOnce = false; return { status: 500, body: {} }; }
        return { body: tradeTicks("ok") };
    } }));
    const reads = count("/api/trade/ticks");
    await openChartTrade(page); await page.waitForSelector("#sheet .chart-retry");
    await page.click("#sheet .chart-retry"); await chartDrawn(page);
    expect(count("/api/trade/ticks") - reads === 2, "retry must read the tape again");
    await context.close();

    // Inclusive cursor keeps distinct same-ms prints and replaces the ring across a truncated gap.
    let phase = 0;
    const clock = Date.now() - 2000;
    const seed = [[clock, 2.4, 1, 1], [clock, 2.41, 2, 0], [clock + 1, 2.42, 3, 1]];
    const baseFeed = liveFeed();
    ({ page, context } = await fresh(chartOrders(() => {
        const reply = baseFeed("{}");
        reply.body.ticks = phase === 0 ? seed : phase === 1
            ? [seed[2], [clock + 1, 2.43, 4, 0]] : [[clock + 1000, 2.44, 5, 1]];
        reply.body.truncated = phase === 2;
        return reply;
    })));
    await openChartOrder(page); await chartDrawn(page);
    expect(+(await page.getAttribute("#sheet .chart-wrap", "data-ticks")) === 3, "first response dropped same-ms prints");
    phase = 1; await page.waitForTimeout(700);
    expect(+(await page.getAttribute("#sheet .chart-wrap", "data-ticks")) === 4, "inclusive merge lost a distinct print or repeated a duplicate");
    phase = 2; await page.waitForTimeout(700);
    expect(+(await page.getAttribute("#sheet .chart-wrap", "data-ticks")) === 1, "truncated delta appended across a hole");
    await context.close();

    // Tick endpoints leave busy retries to the sheet cadence: none inside runJob, three on the
    // sheet's own 3 s cadence, and only then the error box.
    for (const status of [503, 504]) {
        ({ page, context } = await fresh({ ...CHART_TRADES, "/api/trade/ticks": () => ({ status, body: {} }) }));
        const busyReads = count("/api/trade/ticks");
        await openChartTrade(page); await page.waitForTimeout(1100);
        expect(count("/api/trade/ticks") - busyReads === 1, `trade ${status} retried inside runJob`);
        expect(!await page.$("#sheet .chart-retry"), `trade ${status} must not show the error box on the first busy answer`);
        await page.waitForSelector("#sheet .chart-retry", { timeout: 15000 });
        expect(count("/api/trade/ticks") - busyReads === 4, `trade ${status} must be asked 4 times before the error: ${count("/api/trade/ticks") - busyReads}`);
        await context.close();
        ({ page, context } = await fresh(chartOrders(() => ({ status, body: {} }))));
        const liveBusyReads = count("/api/order/ticks");
        await openChartOrder(page); await page.waitForTimeout(1100);
        expect(count("/api/order/ticks") - liveBusyReads === 1, `live ${status} retried inside runJob`);
        await page.waitForSelector("#sheet .chart-retry", { timeout: 15000 });
        expect(count("/api/order/ticks") - liveBusyReads === 4, `live ${status} must be asked 4 times before the error`);
        await context.close();
    }

    // A tape still queued past the load budget turns into «catching up», never the error box.
    ({ page, context } = await fresh({ ...CHART_TRADES, "/api/trade/ticks": () => ({ body: { ...tradeTicks("loading"), retry_in_ms: 20 } }) }));
    await openChartTrade(page);
    await chartBox(page, texts.mini_chart_pending);
    expect(!await page.$("#sheet .chart-retry"), "an endless loading tape must not end in the error box");
    await context.close();

    // Row and keyboard navigation open the sheet without sending an owner command.
    const armed = { ...CHART_ORDER, panic_armed: true };
    ({ page, context } = await fresh({ ...chartOrders(liveFeed()), "/api/orders": { orders: [armed], can_control: true } }));
    await nav(page, "deals"); await page.click('[data-seg="orders"]'); await openFirstGroup(page, "orders");
    const row = page.locator('section[data-tab="orders"] .order-row');
    expect(await row.locator(".order-top .chart-glyph").count() === 1 && !await row.locator(".chart-hint, .cmd").count(),
        "only the coin glyph and sheet navigation belong on the row");
    const commands = () => log.sent.filter((s) => s.path === "/api/panic" || s.path === "/api/order/cancel");
    const beforeOpen = commands().length;
    await row.locator(".order-armed").click();
    await page.waitForSelector("#sheet .chart-area");
    expect(commands().length === beforeOpen, "the armed chip must open the sheet without disarming");
    await page.click("#sheet .chart-actions .cmd-danger");
    await page.waitForTimeout(500);
    expect(commands().length === beforeOpen + 1 && commands().at(-1).raw === JSON.stringify({ core: armed.core, market: armed.market, on: false }),
        "only the sheet action can disarm Panic Sell");
    await context.close();
    ({ page, context } = await fresh(CHART_TRADES));
    await nav(page, "deals"); await page.click('[data-seg="trades"]');
    const head = await page.$('section[data-tab="trades"] .group-head');
    if (head) { await head.click(); await settle(page); }
    await page.waitForSelector(".trade-row");
    const tradeRow = await page.evaluate(() => {
        const row = document.querySelector(".trade-row");
        return { glyph: !!row.querySelector(".chart-glyph"), link: !!row.querySelector(".coin-btn") };
    });
    expect(!tradeRow.glyph && !tradeRow.link, `unknown markets cannot offer chart navigation: ${JSON.stringify(tradeRow)}`);
    await context.close();

    // Live: since_ms after the first read, follow off on pan and back on the button, pinch zooms.
    ({ page, context } = await fresh(chartOrders(liveFeed())));
    await openChartOrder(page); await chartDrawn(page); await page.waitForTimeout(1300);
    const polls = log.sent.filter((s) => s.path === "/api/order/ticks").map((s) => JSON.parse(s.raw));
    expect(polls.length >= 2 && polls[0].since_ms === undefined && typeof polls[1].since_ms === "number"
        && polls[0].core === CHART_ORDER.core && polls[0].uid === CHART_ORDER.uid,
        `live reads must start full then ask since_ms: ${JSON.stringify(polls.slice(0, 2))}`);
    expect(await follows(page), "a live sheet opens following");
    const live = await page.locator("#sheet .chart-canvas").boundingBox();
    // A flick, as the terminal's chart lets go of the live edge only for one (a short or slow
    // drag keeps time live): six quick 30 px steps.
    await page.mouse.move(live.x + 150, live.y + 120);
    await page.mouse.down(); await page.mouse.move(live.x + 330, live.y + 120, { steps: 6 }); await page.mouse.up();
    await page.waitForTimeout(700);
    expect(!await follows(page), "a pan must stop following");
    expect((await page.getAttribute("#sheet .chart-follow", "aria-pressed")) === "false", "the follow button must release on pan");
    await page.click("#sheet .chart-follow"); await settle(page);
    expect(await follows(page), "the follow button must resume following");
    const wide = await span(page);
    await page.evaluate(() => {
        const cv = document.querySelector("#sheet .chart-canvas");
        const box = cv.getBoundingClientRect();
        const y = box.top + 100;
        const fire = (type, id, x) => cv.dispatchEvent(new PointerEvent(type, { pointerId: id, clientX: x, clientY: y, bubbles: true }));
        fire("pointerdown", 11, box.left + 120); fire("pointerdown", 12, box.left + 180);
        fire("pointermove", 11, box.left + 70); fire("pointermove", 12, box.left + 230);
        fire("pointerup", 11, box.left + 70); fire("pointerup", 12, box.left + 230);
    });
    await settle(page);
    expect(await span(page) < wide, `a spreading pinch must zoom in: ${wide} -> ${await span(page)}`);

    // The sheet's own actions send the order's original bodies.
    await page.click("#sheet .chart-actions .cmd-danger"); await page.waitForTimeout(500);
    const panic = log.sent.filter((s) => s.path === "/api/panic").pop();
    const panicWanted = `{"core":${CHART_ORDER.core},"market":"${CHART_ORDER.market}","on":true}`;
    expect(panic && panic.raw === panicWanted, `sheet panic body ${panic && panic.raw} != ${panicWanted}`);

    // Hidden stops polling; visible resumes it; closing stops it for good.
    await visibility(page, "hidden"); await page.waitForTimeout(700);
    const hidden = count("/api/order/ticks");
    await page.waitForTimeout(1500);
    expect(count("/api/order/ticks") === hidden, `a hidden page kept polling: ${count("/api/order/ticks") - hidden} reads`);
    await visibility(page, "visible"); await page.waitForTimeout(1500);
    expect(count("/api/order/ticks") > hidden, "a visible page must resume polling");
    await page.keyboard.press("Escape"); await page.waitForTimeout(700);
    const shut = count("/api/order/ticks");
    await page.waitForTimeout(2000);
    expect(count("/api/order/ticks") === shut, `a closed sheet kept polling: ${count("/api/order/ticks") - shut} reads`);

    // Keyboard activation reopens the sheet. Cancel must send exactly the selected order's ID.
    const cancels = count("/api/order/cancel");
    await page.focus('section[data-tab="orders"] .order-row');
    await page.keyboard.press("Enter");
    await page.waitForSelector("#sheet .chart-actions .cmd-cancel:not([disabled])");
    await page.click("#sheet .chart-actions .cmd-cancel"); await page.waitForTimeout(500);
    const sheetCancel = log.sent.filter((s) => s.path === "/api/order/cancel").pop();
    expect(count("/api/order/cancel") === cancels + 1 && sheetCancel.raw === JSON.stringify({ core: CHART_ORDER.core, uid: CHART_ORDER.uid, phase: CHART_ORDER.phase }), "sheet cancel must send the selected order");
    await context.close();

    // A late live reply after the sheet changed is dropped.
    ({ page, context } = await fresh({ ...chartOrders(liveFeed({ delayFirst: 1500 })), ...CHART_TRADES }));
    await openChartOrder(page);
    await page.keyboard.press("Escape"); await settle(page);
    await openTrade(page, 0); await chartDrawn(page); await page.waitForTimeout(1800);
    expect(!await page.$("#sheet .chart-hero") && +(await page.getAttribute("#sheet .chart-wrap", "data-ticks")) === TRADE_TICK_COUNT,
        "a late live reply must not draw into the trade sheet");
    await context.close();

    // The live ring keeps at most 4000 prints however many polls arrive.
    ({ page, context } = await fresh(chartOrders(liveFeed({ seedCount: 3990, perPoll: 40 }))));
    await openChartOrder(page); await chartDrawn(page);
    const ringStart = count("/api/order/ticks");
    const deadline = Date.now() + 60000;
    while (count("/api/order/ticks") - ringStart < 50 && Date.now() < deadline) await page.waitForTimeout(500);
    expect(count("/api/order/ticks") - ringStart >= 50, "the live sheet stopped polling before 50 reads");
    const held = +(await page.getAttribute("#sheet .chart-wrap", "data-ticks"));
    expect(held > 3900 && held <= 4000, `live ring holds ${held} prints after 50 polls, expected at most 4000`);
    await context.close();

    for (const error of log.errors.filter((e) => !/status of (500|503|504)/.test(e))) failures.push(`page error: ${error}`);
    return failures;
}

// The Chart tab's live push channel: a host offering it streams the tape over a WebSocket while the
// poll slows to the heavy fields; a drop falls back to the poll at once and reconnects silently; a
// busy host keeps the page on the poll while it retries; an older host is polled exactly as before.
async function liveInteractions(browser, html) {
    const failures = [];
    const expect = (cond, what) => { if (!cond) failures.push(what); };
    const log = { errors: [], sent: [], assets: new Set() };
    const reads = () => log.sent.filter((x) => x.path === "/api/coin/ticks").length;
    const open = async (feed, viewport = { width: 360, height: 780 }, mode = "live") => {
        let host = null;
        const beforeGoto = async (p) => { host = await liveHost(p); host.mode = mode; };
        const opened = await openPage(browser, html, viewport, "dark", Object.assign(defaultApi(), coinApi(feed)), log, { hasTouch: true, beforeGoto });
        await opened.page.waitForSelector("#app-nav:not([hidden])");
        await openChartTab(opened.page);
        return { ...opened, host };
    };
    const liveBy = (page, ms) => page.waitForFunction(() => document.querySelector("#coin-view").getAttribute("data-stream") === "live", null, { timeout: ms }).then(() => true, () => false);
    // How the page's newest print moves: sampled every 50 ms for `ms`.
    const sampleLast = async (page, ms) => {
        const marks = [];
        const started = Date.now();
        let prev = null;
        while (Date.now() - started < ms) {
            const last = await page.getAttribute("#coin-view", "data-last");
            if (last !== prev) { marks.push(Date.now()); prev = last; }
            await page.waitForTimeout(50);
        }
        const gaps = marks.slice(1).map((t, i) => t - marks[i]);
        return { changes: marks.length - 1, maxGap: gaps.length ? Math.max(...gaps) : Infinity };
    };

    // --- Live: the socket admits, the tape advances every ~100 ms, the poll slows. ---
    let { page, context, host } = await open(coinFeed({ book: true, stream: true }));
    expect(await liveBy(page, 5000), "a host that offers the channel streams the tape");
    const hello = host.hellos[0] || {};
    expect(hello.init_data === "preview" && hello.core === COIN.core && hello.market === COIN.market && typeof hello.since_ms === "number",
        `the first message carries the launch, the market and the tape cursor: ${JSON.stringify(hello)}`);
    const ticksBefore = +(await page.getAttribute("#coin-view .chart-wrap", "data-ticks"));
    const readsBefore = reads();
    const flow = await sampleLast(page, 2000);
    expect(flow.changes >= 12 && flow.maxGap <= 350, `streamed prints reach the tape about every 100 ms, not in batches: ${JSON.stringify(flow)}`);
    await page.waitForTimeout(2200);
    const polled = reads() - readsBefore;
    expect(polled >= 1 && polled <= 3, `while streaming the poll only refreshes the slow fields, every 2 s: ${polled} reads in 4.2 s`);
    // The poll asks from its own cursor (about one poll back), not from the streamed newest print,
    // so the mark line and liquidations the host windows by `since_ms` have no gap.
    const streamedReads = log.sent.filter((x) => x.path === "/api/coin/ticks").slice(readsBefore).map((x) => ({ at: x.at, since: JSON.parse(x.raw).since_ms }));
    expect(streamedReads.length > 0 && streamedReads.every((r) => typeof r.since === "number" && r.since <= r.at - 1000),
        `while streaming the poll's since_ms trails the streamed tape by a poll: ${JSON.stringify(streamedReads.map((r) => r.at - r.since))}`);
    const ticksAfter = +(await page.getAttribute("#coin-view .chart-wrap", "data-ticks"));
    expect(ticksAfter > ticksBefore, `the streamed prints are drawn: ${ticksBefore} -> ${ticksAfter}`);
    await shotAt(page, "live-streaming");

    // --- Drop: the poll takes over at once, the socket comes back on its own from the cursor. ---
    const lastBefore = +(await page.getAttribute("#coin-view", "data-last"));
    const readsAtDrop = reads();
    const droppedAt = Date.now();
    host.drop();
    await page.waitForFunction(() => document.querySelector("#coin-view").getAttribute("data-stream") === "poll", null, { timeout: 2000 })
        .catch(() => failures.push("a dropped socket hands the tape back to the poll"));
    const fallbackBy = Date.now() + 1500;
    while (reads() === readsAtDrop && Date.now() < fallbackBy) await page.waitForTimeout(50);
    expect(reads() > readsAtDrop, `the poll reads again within 1.5 s of the drop (${Date.now() - droppedAt} ms)`);
    expect(await liveBy(page, 4000), "the socket reconnects by itself after a drop");
    const again = host.hellos[1] || {};
    expect(host.hellos.length === 2 && typeof again.since_ms === "number" && again.since_ms >= lastBefore,
        `the reconnect resumes from the tape's cursor: ${JSON.stringify(again)} vs ${lastBefore}`);

    // --- Away from the tab the socket closes; back on it, it opens again. ---
    await nav(page, "deals");
    await page.waitForTimeout(400);
    expect(host.open() === 0, "the socket closes when the Chart tab is left");
    const helloCount = host.hellos.length;
    await page.waitForTimeout(1500);
    expect(host.hellos.length === helloCount, "no socket is opened behind another tab");
    await nav(page, "chart");
    expect(await liveBy(page, 4000), "back on the Chart tab the socket opens again");
    await context.close();

    // --- Busy host: every socket refused; the page stays on the 1 s poll and retries quietly. ---
    ({ page, context, host } = await open(coinFeed({ stream: true }), { width: 360, height: 780 }, "refuse"));
    const busyReads = reads();
    await page.waitForTimeout(4000);
    expect(reads() - busyReads >= 3, `a refused socket leaves the tape on the 1 s poll: ${reads() - busyReads} reads in 4 s`);
    expect(host.hellos.length >= 2 && host.hellos.length <= 4, `a refused socket is retried with a growing wait: ${host.hellos.length} tries in ~4 s`);
    expect(await streamState(page) !== "live", "a refused socket never reads as live");
    await context.close();

    // --- A tape with no prints: the pushes move the tape, but the poll keeps its own cursor (none
    // until a reply of its own carried a print), so no mark or liquidation is skipped. ---
    ({ page, context, host } = await open(coinFeed({ mode: "no_tape", stream: true })));
    expect(await liveBy(page, 5000), "an empty tape streams too");
    const emptyFrom = reads();
    await page.waitForTimeout(4500);
    const emptyReads = log.sent.filter((x) => x.path === "/api/coin/ticks").slice(emptyFrom).map((x) => JSON.parse(x.raw));
    expect(emptyReads.length >= 1 && emptyReads.every((r) => !("since_ms" in r)),
        `pushes never move the poll's cursor: ${JSON.stringify(emptyReads.map((r) => r.since_ms))}`);

    // --- Mode switch: back on the tape the socket waits for the first ticks reply, so streamed
    // prints never cut that reply's window short. ---
    await page.click('.chart-screen .coin-modes [data-range="5m"]');
    await page.waitForTimeout(600);
    expect(host.open() === 0, "candles close the socket");
    const helloCount2 = host.hellos.length;
    const switchedAt = reads();
    await page.click('.chart-screen .coin-modes [data-range="ticks"]');
    expect(await liveBy(page, 5000), "back on the tape the socket opens again");
    const firstTicks = log.sent.filter((x) => x.path === "/api/coin/ticks").slice(switchedAt).find((x) => JSON.parse(x.raw).tf === "ticks");
    const reopenedAt = (host.helloAt || [])[helloCount2];
    expect(firstTicks && reopenedAt && reopenedAt > firstTicks.at, `the socket opens only after the tape's first reply: read ${firstTicks && firstTicks.at}, hello ${reopenedAt}`);
    await context.close();

    // --- Older host: no offer, no socket; polled exactly as before. ---
    ({ page, context, host } = await open(coinFeed({ book: true })));
    const oldReads = reads();
    await page.waitForTimeout(3000);
    expect(host.sockets.length === 0, `an older host is never asked for a socket: ${host.sockets.length}`);
    expect(reads() - oldReads >= 2, `an older host keeps its 1 s poll: ${reads() - oldReads} reads in 3 s`);
    expect(await streamState(page) === null, "an older host's chart has no stream state");
    await context.close();

    // --- A history that ends before the tape's first print is asked for again at once, once. ---
    for (const staleAlways of [false, true]) {
        const history = coinHistory({ staleMs: 300000, staleAlways });
        // Force a minute rollover on the second read while the delayed host is still behind.
        const read = (raw) => {
            const result = history(raw);
            if (staleAlways && history.calls === 2) {
                for (const bar of result.body.candles) bar[0] += 60000;
            }
            return result;
        };
        const opened = await openPage(browser, html, { width: 360, height: 780 }, "dark",
            Object.assign(defaultApi(), coinApi(coinFeed({ seedMs: 120000 })), { "/api/coin/history": read }), log, { hasTouch: true });
        await opened.page.waitForSelector("#app-nav:not([hidden])");
        await openChartTab(opened.page);
        await opened.page.waitForTimeout(9000);
        expect(history.calls === 2, `a tape that outran the history asks again once (${staleAlways ? "the host still lags" : "the host catches up"}): ${history.calls} reads`);
        await opened.context.close();
    }

    for (const error of log.errors.filter((e) => !/status of (404|500|503|504)/.test(e))) failures.push(`page error: ${error}`);
    return failures;
}

// The coin button: a tap or Enter opens the coin sheet with the frozen request body, while a tap
// on the rest of the row still opens the row's own sheet.
async function coinInteractions(browser, html) {
    const failures = await chartLifecycle(browser, html);
    const expect = (cond, what) => { if (!cond) failures.push(what); };
    const log = { errors: [], sent: [], assets: new Set() };
    const open = async (api) => {
        const opened = await openPage(browser, html, CHART_VIEWPORTS[0], "light", Object.assign(defaultApi(), api), log);
        await opened.page.waitForSelector("#app-nav:not([hidden])");
        return opened;
    };
    const feed = coinFeed();
    let oldest;
    const pages = [];
    let { page, context } = await open({
        ...coinApi((raw) => {
            const result = feed(raw);
            if (result.body.candles.length) oldest = result.body.candles[0][0];
            return result;
        }),
        "/api/coin/history": (raw) => {
            const body = JSON.parse(raw);
            if (!body.before_ms) return coinHistory()(raw);
            pages.push(body);
            const width = 300000;
            if (pages.length === 2) return { body: { tf_ms: width, candles: [], pending: false, now_ms: Date.now() } };
            const candles = Array.from({ length: 288 }, (_, i) =>
                [body.before_ms - (288 - i) * width, COIN_PRICE, COIN_PRICE, COIN_PRICE, COIN_PRICE, 4]);
            return { body: { tf_ms: width, candles, pending: false, now_ms: Date.now() } };
        },
    });
    await openCoinFromOrder(page);
    await page.waitForTimeout(400);
    const first = log.sent.find((s) => s.path === "/api/coin/ticks");
    const wanted = `{"core":${COIN.core},"market":"${COIN.market}","tf":"ticks"}`;
    expect(first && first.raw === wanted, `coin tap body ${first && first.raw} != ${wanted}`);
    await page.waitForTimeout(2600);
    const later = log.sent.filter((s) => s.path === "/api/coin/ticks").slice(1);
    expect(later.length >= 1, "the coin sheet must poll again");
    expect(later.every((s) => JSON.parse(s.raw).since_ms > 0), `tick polls must carry since_ms: ${JSON.stringify(later.map((s) => s.raw))}`);
    await page.click('.chart-screen .coin-modes [data-range="5m"]'); await page.waitForTimeout(600);
    const candle = log.sent.filter((s) => s.path === "/api/coin/ticks").pop();
    expect(candle && JSON.parse(candle.raw).tf === "5m" && !("since_ms" in JSON.parse(candle.raw)), `candle poll body ${candle && candle.raw}`);
    const boundary = oldest;
    await page.evaluate(async () => {
        const { viewChart } = await import("/v/preview/js/chart/coin-view.js");
        viewChart.zoomSpan(86400000, 0.5, true, null);
    });
    await page.waitForFunction(async () => {
        const { viewChart } = await import("/v/preview/js/chart/coin-view.js");
        return viewChart.visibleCandles().length >= 259;
    });
    expect(pages.length === 1 && pages[0].tf === "5m" && pages[0].before_ms === boundary,
        "day zoom must request exactly the missing page before the oldest loaded bar");
    await page.waitForTimeout(1200);
    const latest = JSON.parse(log.sent.filter((s) => s.path === "/api/coin/ticks").at(-1).raw);
    expect(latest.tf === "5m" && latest.since_ms > 0, "subsequent candle polls must carry a print cursor");
    const detached = await page.evaluate(async () => {
        const { viewChart, viewLive } = await import("/v/preview/js/chart/coin-view.js");
        viewChart.canvas.dispatchEvent(new WheelEvent("wheel", { deltaX: -100000 }));
        return !viewChart.follow && viewChart.visibleCandles().length > 0 && viewLive.candles.length >= 378;
    });
    expect(detached, "a horizontal wheel pan must retain history through a poll and stop inside the series");
    await page.waitForFunction(async () => {
        const { viewLive } = await import("/v/preview/js/chart/coin-view.js");
        return !viewLive.historyBusy;
    });
    expect(pages.length === 2 && pages[1].before_ms === boundary - 86400000, "a pan must page from the new exclusive boundary");
    await page.waitForTimeout(1200);
    expect(pages.length === 2, "a poll must not retry a completed empty page");
    await page.evaluate(() => document.querySelector("#coin-view canvas").dispatchEvent(new WheelEvent("wheel", { deltaX: -100000 })));
    await page.waitForFunction(async () => !(await import("/v/preview/js/chart/coin-view.js")).viewLive.historyBusy);
    expect(pages.length === 3 && pages[2].before_ms === boundary - 2 * 86400000, "another pan must step past an empty day");
    // Away from the Chart tab its view stops polling.
    await nav(page, "deals");
    const awayAt = log.sent.filter((s) => s.path === "/api/coin/ticks").length;
    await page.waitForTimeout(2400);
    expect(log.sent.filter((s) => s.path === "/api/coin/ticks").length === awayAt, "the Chart tab's view must not poll behind another tab");
    // The rest of the row opens the order sheet, never the Chart tab.
    await page.click('section[data-tab="orders"] .order-row .order-flow');
    await page.waitForSelector("#sheet .chart-area");
    expect(await activeTab(page) === "deals", "a row tap outside the coin must open the order sheet");
    await page.keyboard.press("Escape"); await page.waitForTimeout(500);
    // Enter on the focused coin opens the Chart tab and stops before the row handler.
    const before = log.sent.filter((s) => s.path === "/api/order/ticks").length;
    await page.focus('section[data-tab="orders"] .order-row .coin-btn');
    await page.keyboard.press("Enter"); await page.waitForTimeout(600);
    expect(await activeTab(page) === "chart" && !!(await page.$("#coin-view")), "Enter on the coin must open the Chart tab");
    expect(log.sent.filter((s) => s.path === "/api/order/ticks").length === before, "Enter on the coin must not reach the row handler");
    await context.close();

    // A trade row's coin with a market opens the coin sheet; the rest of the row the trade sheet.
    ({ page, context } = await open({
        "/api/trades": { trades: [{ ...CHART_TRADE, market: "XALPHAUSDT" }], limit: 50 },
        "/api/coin/ticks": coinFeed(),
    }));
    await openTrade(page, 0); await page.waitForSelector("#sheet .chart-area");
    expect(await activeTab(page) === "deals", "a trade row tap must open the trade sheet");
    await page.keyboard.press("Escape"); await page.waitForTimeout(500);
    await page.click('section[data-tab="trades"] .trade-row .coin-btn'); await page.waitForSelector("#coin-view");
    await context.close();
    // Without a market the coin stays plain text.
    ({ page, context } = await open({ "/api/trades": { trades: [CHART_TRADE], limit: 50 } }));
    await nav(page, "deals"); await page.click('[data-seg="trades"]');
    const head = await page.$('section[data-tab="trades"] .group-head');
    if (head) { await head.click(); await settle(page); }
    expect(!(await page.$('section[data-tab="trades"] .coin-btn')), "a trade without a market must not offer a coin button");
    await context.close();
    for (const error of log.errors.filter((e) => !/status of (404|500)/.test(e))) failures.push(`page error: ${error}`);
    return failures;
}

/** The same chart survives a tab detour, but a hidden page discards the model and clock. */
async function chartLifecycle(browser, html) {
    const errors = [];
    const log = { errors: [], sent: [], assets: new Set() };
    const feed = coinFeed({ stream: true, session: 3.27 });
    let denied = false;
    const pages = [];
    const api = Object.assign(defaultApi(), coinApi((raw) => denied ? { status: 403, body: {} } : feed(raw)), {
        "/api/coin/history": (raw) => {
            const { before_ms: before } = JSON.parse(raw);
            if (!before) return coinHistory()(raw);
            pages.push(before);
            const first = pages.length === 1;
            return { body: { tf_ms: 300000, pending: first, exhausted: !first,
                candles: [[before - 300000, 1, 3, 1, first ? 1 : 2, 5]] } };
        }
    });
    const { page, context } = await openPage(browser, html, CHART_VIEWPORTS[0], "light", api, log, {
        beforeGoto: (p) => p.addInitScript(() => {
            window.WebSocket = class {
                constructor() {
                    window.socket = this;
                    queueMicrotask(() => this.onopen());
                }
                send() { this.onmessage({ data: JSON.stringify({ t: "ready" }) }); }
                close() {}
            };
        }),
    });
    try {
        await page.waitForSelector("#app-nav:not([hidden])");
        await openChartTab(page);
        await page.evaluate(async () => {
            window.coin = await import("/v/preview/js/chart/coin-view.js");
            window.resizeCount = 0;
            const add = window.addEventListener;
            window.addEventListener = function (name, ...args) {
                if (name === "resize") window.resizeCount++;
                return add.call(this, name, ...args);
            };
            const { paintChart } = await import("/v/preview/js/tabs/chart/tab.js");
            // Rebuilding an emptied section must reuse the window listener.
            document.querySelector(".chart-screen").replaceChildren();
            paintChart();
            window.addEventListener = add;
        });
        if (await page.evaluate(() => window.resizeCount)) errors.push("chart remount added a resize handler");
        await coinDrawn(page);
        await page.click('.chart-screen [data-range="5m"]');
        await page.waitForFunction(() => window.coin.viewLive.candles.length > 0);
        await page.evaluate(() => window.coin.viewChart.zoomSpan(86400000, 0.5, true, null));
        await page.waitForFunction(() => !window.coin.viewLive.historyBusy && window.coin.viewLive.candles.some((bar) => bar[4] === 1));
        await page.waitForFunction((bucket) => window.coin.viewLive.candles.some((bar) => bar[0] === bucket && bar[4] === 2), pages[0] - 300000, { timeout: 6500 })
            .catch(() => errors.push("retried page failed to replace its provisional close"));
        await page.evaluate(() => {
            const chart = window.coin.viewChart;
            chart.canvas.dispatchEvent(new WheelEvent("wheel", { deltaX: -100000 }));
            window.beforeDetour = chart;
        });
        await page.waitForFunction(() => !window.coin.viewLive.historyBusy);
        if (pages.length !== 2 || pages[0] !== pages[1]) errors.push("history requested past the exhausted page " + pages);
        await nav(page, "deals");
        await nav(page, "chart");
        await coinDrawn(page);
        if (!await page.evaluate(() => window.coin.viewChart === window.beforeDetour && !window.coin.viewChart.follow))
            errors.push("tab switch discarded detached candle history");
        await nav(page, "deals");
        await page.evaluate(() => {
            // Simulate a detour beyond the host's whole 5m poll window.
            for (const bar of window.coin.viewLive.candles) bar[0] -= 86400000;
        });
        await nav(page, "chart");
        await page.waitForFunction(() => !window.coin.viewLive.inflight && window.coin.viewLive.candles.length);
        if (await page.evaluate(() => window.coin.viewLive.candles.some((bar, i, bars) => i && bar[0] - bars[i - 1][0] > 300000)))
            errors.push("a long detour left disjoint candle windows");
        if (!await page.evaluate(() => {
            const live = window.coin.viewLive;
            live.offset = 65000;
            window.Telegram.WebApp.isActive = false;
            window.coin.syncCoinView();
            return !window.coin.viewChart && live.offset === 0 && live.candles.length === 0;
        })) errors.push("suspension failed to clear the chart and its server clock");
        await page.evaluate(() => {
            window.Telegram.WebApp.isActive = true;
            window.coin.syncCoinView();
        });
        await coinDrawn(page);
        await page.click('.chart-screen [data-range="ticks"]');
        await page.waitForFunction(() => window.coin.viewLive.stream?.up());
        await openCores(page);
        const state = await page.evaluate(() => {
            const d = window.coin.viewLive.data;
            const raf = window.requestAnimationFrame;
            window.requestAnimationFrame = (fn) => { window.pendingPaint = fn; };
            d.state = "stale";
            d.last_tick_ms = d.now_ms - 9000;
            window.socket.onmessage({ data: JSON.stringify({ t: "ticks", state: "live", ticks: [[d.now_ms - 500, 1, 1, 1]],
                now_ms: d.now_ms - 250, last_tick_ms: d.now_ms - 500 }) });
            const advanced = d.state === "live";
            window.socket.onmessage({ data: JSON.stringify({ t: "ticks", state: "stale", ticks: [],
                now_ms: d.now_ms - 1000, last_tick_ms: d.last_tick_ms - 60000 }) });
            window.requestAnimationFrame = raf;
            return advanced ? d.state : "missed newer print";
        });
        if (state !== "live") errors.push("wrong socket freshness: " + state);
        if (!await page.isVisible(".trade-position") || !await page.isVisible(".trade-session"))
            errors.push("denial fixture needs a position and session before losing access");
        denied = true;
        await page.evaluate(() => window.coin.viewLive.poll());
        await page.waitForSelector("#coin-view .chart-state-title");
        const deniedText = await page.innerText("#coin-view .chart-state");
        if (await page.locator(".trade-position, .trade-session").evaluateAll(nodes => nodes.some(n => n.textContent)) ||
            await page.locator('.trade-btn:enabled:visible, .coin-modes button:disabled:not([aria-disabled="true"])').count() ||
            await page.evaluate(async () => (await import("/v/preview/js/trade/order.js")).tradeReady()))
            errors.push("denial retained account values or permission to trade");
        if (await page.isVisible(".coin-drawer") || await page.locator(".coin-drawer .coin-core-row").count() ||
            await page.locator(".cstack").evaluate(h => h.style.getPropertyValue("--chart-plot-width")))
            errors.push("denied chart retained account rows or the old plot width");
        await page.click(".chart-more");
        if (await page.locator('[data-shortcut="cores"], [data-shortcut="positions"]').count())
            errors.push("a denied drawer can be reopened");
        await page.keyboard.press("Escape");
        await page.evaluate(() => window.pendingPaint());
        if (await page.isVisible("#coin-view canvas")) errors.push("queued socket paint replaced the denial");
        await page.evaluate(() => document.querySelector('.chart-screen [data-range="1m"]').click());
        if (await page.isVisible(".chart-loading") || !await page.isVisible("#coin-view .chart-state") ||
            await page.innerText("#coin-view .chart-state") !== deniedText) errors.push("timeframe selection lost the denial");
    } finally {
        await context.close();
    }
    return errors.concat(log.errors.filter((msg) => !msg.includes("status of 403")));
}

/** Exercise the page's merge, scale and layout functions directly in Node. */
async function pureChecks() {
    const failures = [];
    const expect = (cond, what) => { if (!cond) failures.push(what); };
    // The label module reads the page's injected labels from `window` when it loads.
    if (typeof globalThis.window === "undefined") globalThis.window = {};
    const load = (rel) => import(pathToFileURL(path.join(WEB, "js", rel)).href);
    const [{ levelsMethods, liveScale }, { tickRadius, relaxLabels }, { mergeRing, mergeSnapshot }, { viewMethods }, { mergeCandles, seriesBounds }] = await Promise.all([
        load("chart/levels.js"), load("chart/marks.js"), load("chart/data.js"), load("chart/view.js"), load("chart/history.js"),
    ]);
    const fns = { liveScale, tickRadius, relaxLabels, mergeRing };
    const { yaml } = loadDeps();
    for (const locale of ["en", "es", "pt", "ru", "tr", "uk", "vi", "zh"]) {
        for (const [key, value] of Object.entries(labels(yaml, locale)).filter(([k]) => k.startsWith("mini_refusal_")))
            expect(value[0] === value[0].toLocaleLowerCase(locale), locale + " " + key + " must continue the refusal sentence");
    }
    // A poll that finds the dragged order in another phase ends the drag; a stop belongs to both.
    const drawn = (kind, phase) => ({ uid: "7", core: "1", kind, phase, movable: true });
    const held = (kind, was, now) => !!levelsMethods.currentLine.call({ levels: [drawn(kind, now)] }, drawn(kind, was));
    expect(held("buy", "BuySet", "BuySet") && !held("buy", "None", "BuySet") && !held("take", "BuySet", "SellSet") &&
        held("stop", "BuySet", "SellSet"), "a dragged entry or take must follow its own phase only");
    const poll = { now_ms: 9900, last_tick_ms: 9800, mark_price: 100, state: "live" };
    mergeSnapshot({ data: { now_ms: 10000, last_tick_ms: 1000, mark_price: 80, state: "stale" } }, poll, 10100);
    expect(poll.mark_price === 100 && poll.now_ms === 10000 && poll.last_tick_ms === 9800 && poll.state === "live",
        "late sample discarded a newer trade");
    const crowded = Array.from({ length: 12 }, (_, i) => ({ want: 90 + i }));
    const band = { top: 87, bottom: 103, movable: true };
    relaxLabels(crowded, 16, 0, 214, band);
    expect(crowded.every(({ y }, i) => y >= 8 && y <= 206 && (y + 8 <= band.top || y - 8 >= band.bottom) &&
        (!i || y - crowded[i - 1].y >= 16)), "active price caused axis labels to overlap");
    const { candlePager, receivePage, wantPage, historyMethods } = await load("chart/history.js");
    for (const status of [401, 403, 404, 0, 503, 504]) {
        const live = { page: candlePager(), data: {}, candles: [] };
        const mode = { tf: 60000 };
        const chart = { follow: true, view: { from: 600000 } };
        receivePage(live, mode, 300000, { ok: true, data: { tf_ms: mode.tf, pending: true } });
        receivePage(live, mode, 300000, { status });
        live.page.due = 0;
        expect(wantPage(live, chart, mode.tf, 600000) === null, "Live retried a failed pending page after " + status);
        chart.follow = false;
        chart.view.from = 0;
        if (status !== 401 && status !== 403) {
            expect(wantPage(live, chart, mode.tf, 600000) === 300000, "a first error must allow retry in history");
            receivePage(live, mode, 300000, { status });
            receivePage(live, mode, 300000, { status });
            live.page.due = 0;
        }
        expect(wantPage(live, chart, mode.tf, 600000) === null, "automatic paging must stop after " + status);
        const recoverable = status === 0 || status === 404 || status >= 500;
        expect(wantPage(live, chart, mode.tf, 600000, true) === (recoverable ? 300000 : null),
            "incorrect explicit history retry after " + status);
    }
    const detached = Object.assign({}, viewMethods, historyMethods, {
        follow: false, view: { from: 0, to: 60000 }, levels: [], marks: [],
        opts: { shortVolume: true, live: false, ticks: () => [], scale: () => 0, band: () => 100,
            candles: () => [[0, 80, 81, 79, 80, 1]] },
    });
    detached.fitY();
    expect(detached.watchScale === false, "detached candles must not advertise a fixed order range");
    detached.opts.candles = () => [];
    detached.fitY();
    expect(detached.watchScale && detached.view.lo === 95 && detached.view.hi === 105, "missing order range for a chart without history");
    detached.opts.candles = () => [[0, 80, 81, 79, 80, 1]];
    detached.fitY();
    expect(detached.view.lo <= 79 && detached.view.hi >= 81, "no-tape Auto hid the historical candle");
    // The tape merge counts like the live channel: two identical prints in one millisecond are
    // two trades; the inclusive cursor's repeat of a held print is dropped once.
    const tape = { ring: [], last: null };
    const now0 = Date.now();
    fns.mergeRing(tape, [[now0 - 2, 1, 1, 1], [now0 - 1, 2, 1, 1], [now0 - 1, 2, 1, 1]], false, now0);
    expect(tape.ring.length === 3, `two identical prints in one millisecond both stay: ${JSON.stringify(tape.ring)}`);
    fns.mergeRing(tape, [[now0 - 1, 2, 1, 1], [now0 - 1, 2, 1, 1], [now0 - 1, 2, 1, 1], [now0, 3, 1, 0]], false, now0);
    expect(tape.ring.length === 5 && tape.last === now0, `repeats of held prints are dropped one for one, a third identical one stays: ${JSON.stringify(tape.ring)}`);
    const edge = { ring: [], last: null };
    const batch = [];
    for (const price of [10, 11, 12, 12]) {
        batch.push([now0, price, 1, 0]);
        mergeRing(edge, batch, false, now0);
        mergeRing(edge, batch, false, now0);
        mergeRing(edge, [[now0 - 1, 9, 1, 0]], true, now0);
        expect(JSON.stringify(edge.ring) === JSON.stringify(batch), "repeated batches survive a truncated older snapshot without duplicating prints");
    }
    const book = { at_ms: now0 };
    edge.offset = 15;
    edge.data = { now_ms: now0, last_tick_ms: now0, book, mark_price: 12, state: "live", price_decimals: 2 };
    const old = { now_ms: now0 - 20, last_tick_ms: now0 - 25, truncated: true, book: null, mark_price: 8, state: "stale", price_decimals: 3 };
    mergeSnapshot(edge, old, now0 + 500);
    expect(old.price_decimals === 3, "a late poll still owns the latest price grid");
    mergeRing(edge, [[now0 - 25, 8, 1, 1]], old.truncated, now0);
    expect(edge.offset === 15 && old.now_ms === now0 && old.mark_price === 12 && old.state === "live"
        && old.book === book && !old.truncated && edge.last === now0 && edge.ring.length === 4, "a late truncated poll cannot rewind a push");
    const emptyBook = { now_ms: now0 + 50, last_tick_ms: now0, book: null };
    mergeSnapshot(edge, emptyBook, now0 + 35);
    expect(emptyBook.book === book, "a null poll book cannot erase socket depth");
    // A recorder behind the ring cannot replace its newer trade. Its sample can age that trade.
    for (const [age, state] of [[5000, "live"], [5100, "stale"]]) {
        const fallback = { now_ms: now0 + age, last_tick_ms: now0 - 1000, state: "stale", mark_price: 8 };
        mergeSnapshot(edge, fallback, now0 + age);
        expect(fallback.state === state && fallback.last_tick_ms === now0 && fallback.mark_price === 12,
            `recorder fallback must retain the print but report ${state} after ${age} ms`);
    }
    const candles = mergeCandles([[0, 1], [60000, 2]], [[60000, 3], [120000, 4]]);
    expect(JSON.stringify(candles) === "[[0,1],[60000,3],[120000,4]]", "poll replaces overlap and retains the older page");
    const chart = Object.assign({}, viewMethods, {
        view: { from: 60000, to: 180000 }, plotWidth: () => 300,
        opts: { seriesBounds: () => seriesBounds({ candles, ring: [] }, 60000) }
    });
    chart.panX(100000);
    expect(chart.view.from < 30000 && chart.view.to > 30000, "a left pan must keep the oldest candle on screen");
    chart.panX(-100000);
    expect(chart.view.from < 150000 && chart.view.to > 150000, "a right pan must keep the newest candle on screen");
    const r = (() => { let s = 5; return () => ((s = (s * 1664525 + 1013904223) >>> 0) / 4294967296); })();
    for (let round = 0; round < 200; round++) {
        const n = 1 + Math.floor(r() * 16);
        const h = 15;
        const maxY = 330;
        const items = Array.from({ length: n }, (_, i) => ({ id: i, want: r() * maxY }));
        const wants = items.map((it) => it.want);
        fns.relaxLabels(items, h, 0, maxY);
        const sorted = [...wants].sort((a, b) => a - b);
        for (let i = 0; i < n; i++) {
            expect(items[i].want === sorted[i], `relaxLabels round ${round} lost the order`);
            expect(items[i].y - h / 2 >= -1e-9 && items[i].y + h / 2 <= maxY + 1e-9, `relaxLabels round ${round} item ${i} at ${items[i].y} leaves 0..${maxY}`);
            if (i) expect(items[i].y - items[i - 1].y >= h - 1e-9, `relaxLabels round ${round} items ${i - 1},${i} overlap`);
        }
    }
    const single = fns.relaxLabels([{ want: 100 }], 15, 0, 330);
    expect(single[0].y === 100, "relaxLabels must leave a lone label where it wants to be");
    const scale = fns.liveScale(2.4, [2.4, 3.15, 2.39], 0.10);
    expect(scale.lo <= 2.39 && scale.hi >= 3.15, `liveScale must widen to the furthest level: ${JSON.stringify(scale)}`);
    const tight = fns.liveScale(2.4, [2.41], 0.10);
    expect(Math.abs(tight.hi - tight.lo - 0.24) < 1e-9, `liveScale must keep 10 % when levels are close: ${JSON.stringify(tight)}`);
    for (const q of [0, 0.25, 1]) expect(Math.abs(fns.tickRadius(q) - (0.4 + Math.sqrt(q) * 1.33)) < 1e-12, `tickRadius(${q})`);
    expect(fns.tickRadius(-1) === 0.4, "tickRadius must clamp a negative share");
    return failures;
}

/** Inject the host's labels before the shell binds its tabs. */
function previewHtml(texts) {
    return fs.readFileSync(path.join(WEB, "index.html"), "utf8")
        .replace("__MODULE_PRELOADS__", () => MODULE_PRELOADS)
        .replaceAll("__ASSET_BASE__", () => ASSET_BASE)
        .replace("__TELEGRAM_LABELS__", () => JSON.stringify(texts).replace(/</g, "\\u003c"));
}

/** A lost first market read used to strand the chart until the user asked for a refresh. */
async function checkMarketRecovery(browser, html, texts) {
    const log = { errors: [], sent: [], assets: new Set() };
    const api = Object.assign(defaultApi(), historyApi());
    const { page, context } = await openPage(browser, html, { width: 390, height: 844 }, "light", api, log, { clock: true });
    try {
        let reads = 0;
        await page.route("**/api/chart/market", (route) => {
            reads += 1;
            if (reads === 1) return route.abort();
            if (reads === 3) return route.fulfill({ status: 502, body: "{}" });
            if (reads === 4) return route.fulfill({ status: 200, body: "{}" });
            if (reads === 5 || reads === 7) return route.fulfill({ status: 503, body: "{}" });
            return route.fallback();
        });
        await page.waitForSelector("#app-nav:not([hidden])");
        await openChartTab(page, false);
        const long = page.locator('#coin-view [data-trade="long"]');
        if (reads !== 1 || !await long.isDisabled() || !(await page.locator(".chart-screen").innerText()).includes(texts.mini_trade_market_error))
            throw new Error("a dropped market read must report the error and keep trading disabled");
        await page.clock.runFor(5200);
        await page.waitForSelector('#coin-view [data-trade="long"]:not([disabled])', { timeout: 5000 })
            .catch(() => { throw new Error("the first market read must recover without a tap, got " + reads + " reads"); });
        await page.clock.runFor(5200);
        if (reads !== 2) throw new Error("the market retry must stop on success");
        // A bad response after a good one must also recover, even though the old data stays.
        await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
        await settle(page);
        for (const n of [4, 5, 6]) {
            if (n === 6) {
                const before = sentTo(log, "/api/coin/ticks").length;
                await page.clock.runFor(3200);
                await settle(page);
                if (reads !== 5 || sentTo(log, "/api/coin/ticks").length <= before)
                    throw new Error("a busy market blocked the tape or retried inside the queue");
            }
            await page.clock.runFor(n === 6 ? 2000 : 5200);
            await settle(page);
            if (reads !== n) throw new Error("the known market stopped recovering after read " + reads);
        }
        await page.clock.runFor(5200);
        if (reads !== 6 || sentTo(log, "/api/chart/order").length)
            throw new Error("a successful retry must stop polling and never place orders");
        await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
        await settle(page);
        await nav(page, "report");
        await page.clock.runFor(5200);
        await settle(page);
        if (reads !== 7) throw new Error("a hidden chart must not retry its market");
    } finally {
        await context.close();
    }
    for (const expected of ["ERR_FAILED", "status of 502", "status of 503", "status of 503"]) {
        const at = log.errors.findIndex((e) => e.includes(expected));
        if (at !== -1) log.errors.splice(at, 1);
    }
    return log.errors;
}

/** Check native replies independently of size changes. The host can exit without a button tap. */
async function checkFullscreen(browser, html, texts) {
    const log = { errors: [], sent: [], assets: new Set() };
    const viewport = { width: 405, height: 660 };
    for (const fullscreen of ["legacy", "missing", "active", "window"]) {
        // A wider plot can ask for history beyond the first batch of ticks.
        const api = Object.assign(defaultApi(), historyApi());
        const { page, context } = await openPage(browser, html, viewport, "light", api, log, { fullscreen, clock: true });
        try {
            await page.waitForSelector("#app-nav:not([hidden])");
            const button = page.locator("#app-fullscreen");
            if (await page.locator(".app-header button").count() !== 1 || await button.isVisible())
                throw new Error("fullscreen belongs only in More");
            await page.click("#app-more");
            await page.waitForSelector('#sheet [data-shortcut="settings"]');
            if (fullscreen === "legacy" || fullscreen === "missing") {
                if (await button.isVisible()) throw new Error("a client without both fullscreen methods cannot toggle");
                await nav(page, "settings");
                continue;
            }
            const check = async (active, calls, pending = false) => {
                const state = await button.evaluate((b) => ({
                    label: b.getAttribute("aria-label"), title: b.title,
                    enter: !!b.querySelector(".enter-fullscreen").getClientRects().length,
                    exit: !!b.querySelector(".exit-fullscreen").getClientRects().length,
                    busy: b.getAttribute("aria-disabled") === "true", calls: window.previewScreen.calls.join(),
                }));
                const label = active ? texts.mini_fullscreen_exit : texts.mini_fullscreen_enter;
                if (!label || state.label !== label || state.title !== label || state.enter === active ||
                    state.exit !== active || state.calls !== calls || state.busy !== pending)
                    throw new Error("wrong native fullscreen state " + JSON.stringify(state));
            };
            await check(fullscreen === "active", "");
            if (fullscreen === "active") {
                await button.press("Enter");
                await check(true, "exit", true);
                await page.evaluate(() => window.previewScreen.change(false));
                await check(false, "exit");
                // Silence and a thrown bridge error must both leave the action usable.
                await button.click();
                await page.clock.runFor(4500);
                await check(false, "exit,enter");
                const status = page.locator("#fullscreen-status");
                if (await status.textContent() !== texts.mini_fullscreen_failed) throw new Error("missing timeout feedback");
                await page.clock.runFor(4100);
                if (await status.textContent()) throw new Error("the timeout notice must expire independently");
                await page.evaluate(() => {
                    window.Telegram.WebApp.requestFullscreen = () => {
                        window.previewScreen.calls.push("throw");
                        throw new Error("bridge");
                    };
                });
                await button.click();
                await check(false, "exit,enter,throw");
                if (await page.locator("#fullscreen-status").textContent() !== texts.mini_fullscreen_failed)
                    throw new Error("missing localized fullscreen feedback");
                continue;
            }
            await page.keyboard.press("Escape");
            await openChartTab(page);
            await page.click(".chart-more");
            const market = page.locator(".market-tab.on");
            const before = await market.getAttribute("data-market-tab");
            await button.click();
            await button.evaluate((b) => b.click());
            await check(false, "enter", true);
            await page.evaluate(() => window.previewScreen.change(false));
            await check(false, "enter", true);
            await page.evaluate(() => {
                document.documentElement.style.setProperty("--tg-content-safe-area-inset-top", "40px");
                window.previewScreen.change(true);
            });
            await page.setViewportSize({ width: 1280, height: 800 });
            await settle(page);
            await check(true, "enter");
            await assertChartTargets(page, "#app-fullscreen");
            if (await button.evaluate((b) => b.getBoundingClientRect().top < 40))
                throw new Error("Telegram controls would cover the fullscreen action");
            if (!before || await market.getAttribute("data-market-tab") !== before)
                throw new Error("a fullscreen resize must keep the selected market");
            await page.evaluate(() => window.previewScreen.change(false));
            await check(false, "enter");
            await button.press("Enter");
            await page.evaluate((message) => {
                document.getElementById("cmd-status").textContent = message;
                window.previewScreen.fail("UNSUPPORTED");
            }, texts.mini_cmd_unknown);
            if (await button.isVisible() || await page.locator('#fullscreen-status[role="status"]').textContent() !== texts.mini_fullscreen_failed)
                throw new Error("an unsupported action must explain the failure and hide");
            if (await page.locator("#cmd-status").textContent() !== texts.mini_cmd_unknown)
                throw new Error("a late fullscreen error must preserve the trading outcome");
            if (!await page.locator('[data-shortcut="settings"]:focus').count())
                throw new Error("hiding the focused button must return focus to Settings");
        } finally {
            await context.close();
        }
    }
    return log.errors;
}

/** Exercise Auto on height-only changes and retain manual choices when Settings collapses to one column. */
async function checkAutoScale(browser, html, texts) {
    const log = { errors: [], sent: [], assets: new Set() };
    const api = Object.assign(defaultApi(), coinApi(coinFeed({ book: true, marks: true, session: 3.27 })),
        { "/api/coin/history": coinHistory() });
    const phone = { width: 405, height: 720 };
    const desktop = { width: 1736, height: 904 };
    const { page, context } = await openPage(browser, html, phone, "light", api, log,
        { scale: null, deviceScale: true, deviceScaleFactor: 1, beforeGoto: (p) => p.addInitScript(() => {
            // The selected market follows a full strip of chips. Their combined width
            // grows more than the strip does when Auto crosses the tablet breakpoint.
            const tabs = Array.from({ length: 12 }, (_, i) => {
                const n = "XALPHA" + String(i + 1).padStart(2, "0");
                return { c: 1001 + i, m: n + "USDT", n, f: false };
            });
            localStorage.setItem("mt_chart_tabs", JSON.stringify(tabs));
        }) });
    try {
        await page.waitForSelector("#app-nav:not([hidden])");
        await openChartTab(page);
        for (const viewport of [phone, { width: 760, height: 900 }, { width: 830, height: 900 },
            { width: 1150, height: 720 },
            { width: 1400, height: 530 }, { width: 1400, height: 760 }, desktop,
            { width: 2560, height: 1440 }, { width: 1736, height: 432 }, phone]) {
            await page.setViewportSize(viewport);
            await settle(page);
            const scale = scaleFor(page, "auto");
            // The canvas labels follow Auto up and never go below their Medium size.
            const canvasFont = Math.round(10 * Math.max(1, scale));
            const state = await page.evaluate(() => {
                const cv = document.querySelector("#coin-view canvas");
                const size = (sel) => parseFloat(getComputedStyle(document.querySelector(sel)).fontSize);
                const tags = cv.drawnBoxes.tags;
                const prices = cv.previewFrame.texts.filter((t) => t.x >= tags[0].x && /^\d+\.\d+$/.test(t.label));
                return {
                    mode: document.documentElement.dataset.uiScale, stored: localStorage.getItem("mt_ui_scale"),
                    writes: window.scaleWrites.length, title: size("#app-more"), preset: size(".trade-panel .preset-chip"),
                    nav: size(".nav-label"), tag: tags[0].h, prices: prices.map((t) => t.font),
                    clipped: prices.some((t) => t.x + t.width > tags[0].x + tags[0].w),
                    overflow: document.documentElement.scrollWidth > innerWidth,
                };
            });
            if (state.mode !== "auto" || state.stored !== null || state.writes || state.clipped || state.overflow ||
                Math.abs(state.title - 13 * scale) > 0.01 || Math.abs(state.preset - 11 * scale) > 0.01 ||
                Math.abs(state.nav - 11 * scale) > 0.01 || state.tag !== canvasFont + 6 ||
                !state.prices.length || state.prices.some((font) => !font.includes(canvasFont + "px")))
                throw new Error("Auto at " + JSON.stringify(viewport) + " " + JSON.stringify(state));
            await assertTopBar(page);
            await assertNoOverlays(page);
            await assertChartTargets(page, ".chart-more");
            await axisOverlaps(page, 4);
            await labelOverlaps(page, 3);
            if (!await page.isVisible(".chart-side") && !await page.evaluate(selectedMarketVisible))
                throw new Error("resizing hid the selected market at " + JSON.stringify(viewport));
        }
        // Scroll after the frame's scroll events but before ResizeObserver. The larger
        // inset also crosses the compact market-row breakpoint and shrinks the chips.
        await page.evaluate(async () => {
            const frame = () => new Promise((done) => requestAnimationFrame(done));
            const host = document.querySelector(".chart-screen");
            for (const [inset, offset] of [[8, 37], [64, 37], [64, 0]]) {
                const list = host.querySelector(".market-list");
                // Leave just a little overflow before manually returning to the first market.
                if (!offset) {
                    host.style.width = host.clientWidth + list.scrollWidth - list.clientWidth - 20 + "px";
                    await frame();
                }
                const width = list.clientWidth;
                list.scrollLeft = list.scrollWidth;
                await frame();
                if (list.scrollLeft <= offset) throw new Error("expected a scrollable market strip");
                list.scrollLeft = offset;
                host.style.removeProperty("width");
                host.style.right = inset + "px";
                await frame();
                const resized = host.querySelector(".market-list");
                if (resized.clientWidth >= width || resized.scrollLeft !== offset)
                    throw new Error(`resizing with inset ${inset} moved the market scroll from ${offset} to ${resized.scrollLeft}`);
                host.style.removeProperty("right");
                await frame();
            }
        });
        await page.evaluate(() => { document.querySelector(".market-list").scrollLeft = 0; });
        await settle(page);
        await page.setViewportSize({ width: 830, height: 900 });
        await settle(page);
        if (await page.evaluate(() => document.querySelector(".market-list").scrollLeft !== 0))
            throw new Error("resizing must respect a manual scroll to the first market");

        await nav(page, "settings");
        const auto = page.locator('[data-settings="ui-scale:auto"]');
        if (await auto.innerText() !== texts.mini_settings_scale_auto || await auto.getAttribute("aria-pressed") !== "true")
            throw new Error("Auto must be the initial, localized choice");
        const chosen = async (mode, factor) => {
            const state = await page.evaluate(() => ({
                selected: [...document.querySelectorAll('[data-settings-scale] .on[aria-pressed="true"]')].map((b) => b.dataset.settings),
                factor: parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--ui-scale")),
                stored: localStorage.getItem("mt_ui_scale"),
            }));
            if (state.selected.join() !== "ui-scale:" + mode || state.factor !== factor || state.stored !== mode)
                throw new Error("wrong scale after choosing " + mode + " " + JSON.stringify(state));
        };
        // A device value can arrive while Settings is already visible.
        await page.evaluate(() => window.scaleReply("medium"));
        await page.setViewportSize(desktop);
        await chosen("medium", 1);
        await auto.press("Enter");
        await chosen("auto", 1.3);
        if (!await auto.evaluate((b) => b === document.activeElement) ||
            await page.evaluate(() => window.scaleWrites.join()) !== "auto")
            throw new Error("keyboard selection must retain focus and save only the mode");
        await page.reload();
        await page.waitForSelector("#app-nav:not([hidden])");
        await nav(page, "settings");
        await chosen("auto", 1.3);
        await page.click('[data-settings="ui-scale:large"]');
        await page.evaluate(() => window.scaleReply("small"));
        await chosen("large", 1.15);
        await page.setViewportSize(phone);
        // The open detail survives rotation. Scale lives in the menu one Back away.
        await page.waitForSelector(".settings-menu", { state: "detached" });
        await page.waitForSelector('[data-settings-card="trades"]');
        await page.evaluate(() => window.previewBack());
        await assertSettingsRoot(page);
        await chosen("large", 1.15);
        await auto.click();
        await chosen("auto", 0.92);
    } finally {
        await context.close();
    }
    return log.errors;
}

/** Check every shipped translation at the smallest supported Large layout, then after a resize. */
async function checkNavLocales(browser, yaml) {
    const log = { errors: [], sent: [], assets: new Set() };
    for (const locale of fs.readdirSync(LOCALES).filter((code) => /^[a-z]{2}$/.test(code))) {
        const html = previewHtml(labels(yaml, locale));
        const { page, context } = await openPage(browser, html, { width: 360, height: 780 }, "light", defaultApi(), log, { scale: "large" });
        try {
            await page.waitForSelector('html[data-ui-scale="large"] #app-nav:not([hidden])');
            await assertNav(page);
            await assertNavFits(page);
            await page.setViewportSize({ width: 820, height: 1180 });
            await page.waitForFunction(() => [...document.querySelectorAll(".nav-label")].every((label) => getComputedStyle(label).fontSize === "11px"));
            await assertNavFits(page);
        } finally {
            await context.close();
        }
    }
    return log.errors;
}

/** Render and check the requested screens, returning a failing exit code for any broken interaction. */
async function main() {
    const opts = args();
    const { chromium, yaml } = loadDeps();
    const unknown = (opts.only || []).filter((name) => !SCREENS.some((s) => s.name === name));
    if (unknown.length) {
        console.error(`[FAIL] unknown screen ${unknown.join(", ")}; known: ${SCREENS.map((s) => s.name).join(", ")}`);
        process.exit(2);
    }
    fs.mkdirSync(opts.out, { recursive: true });
    SHOTS_OUT = opts.out;
    const texts = labels(yaml, opts.locale);
    const html = previewHtml(texts);
    // An interaction suite runs once, with any of its screens. --no-suites leaves the screens alone.
    const runs = (match) => opts.suites && (!opts.only || opts.only.some(match));
    const browser = await chromium.launch({ executablePath: chromePath() });
    try {
        const { shots, assets, errors } = await shoot(browser, html, opts, texts);
        console.log(`[OK] ${shots.length} screenshots -> ${opts.out}`);
        const failures = errors.map((e) => `page error: ${e}`);
        // Every served file is fetched (a stylesheet index.html stopped linking shows here; an
        // orphan module is the Rust test's: every module is preloaded), and nothing unserved is.
        const expected = new Set([...SERVED.keys(), "/theme.css"]);
        const unloaded = [...expected].filter((p) => !assets.has(p));
        if (shots.length && unloaded.length) failures.push(`served but never loaded: ${unloaded.join(", ")}`);
        if (runs((name) => name === "header-icons")) {
            failures.push(...(await checkNavLocales(browser, yaml)), ...(await checkFullscreen(browser, html, texts)));
        }
        if (runs((name) => name === "settings-scale")) failures.push(...(await checkAutoScale(browser, html, texts)));
        if (runs((name) => name.startsWith("settings-"))) failures.push(...(await interactions(browser, html, texts)));
        if (runs((name) => name === "chart-tab")) failures.push(...(await checkMarketRecovery(browser, html, texts)));
        if (runs((name) => name.startsWith("chart-"))) failures.push(...(await chartInteractions(browser, html, texts)));
        if (runs((name) => name.startsWith("coin-"))) failures.push(...(await coinInteractions(browser, html)), ...(await pureChecks()));
        if (runs((name) => name.startsWith("detects"))) failures.push(...(await gestureInteractions(browser, html, texts)));
        if (runs((name) => name.startsWith("chart-tab") || name.startsWith("trade"))) failures.push(...(await tradeInteractions(browser, html, texts)));
        if (runs((name) => name.startsWith("chart-tab") || name.startsWith("book"))) failures.push(...(await bookInteractions(browser, html, texts)));
        if (runs((name) => name.startsWith("live"))) failures.push(...(await liveInteractions(browser, html)));
        for (const failure of failures) console.error(`[FAIL] ${failure}`);
        if (failures.length) process.exitCode = 1;
        else console.log("[OK] interaction checks passed");
    } finally {
        await browser.close();
    }
}

main().catch((error) => {
    console.error(`[FAIL] ${error && error.stack ? error.stack : error}`);
    process.exit(1);
});
