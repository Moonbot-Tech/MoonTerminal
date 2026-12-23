// What the page does when the world changes under it: a question Telegram refuses to open, a tap that
// turns out to be a double one, a position filled elsewhere, a phone in another zone or with a
// wrong clock, and a list repainted under a finger.

const PHONE = [{ width: 390, height: 844 }];
const CONFIRM_MAX = 256;
// 36 characters.
const LONG_CORE = "CORE_A ~ EX-XX / SUBACCOUNT UNIT_01X";
const MARKET = "XALPHAUSDT";
const HOUR_MS = 3600000;
const DOUBLE_TAP_MS = 320;

const check = (ok, what) => { if (!ok) throw new Error(what); };

/** Every body sent to `path` from now on, parsed. */
function sentBodies(p, path) {
    const out = [];
    p.on("request", (request) => {
        if (new URL(request.url()).pathname === path) out.push(request.postDataJSON());
    });
    return out;
}

/** `tools` are the stand's own helpers and fixtures. */
export function stateScreens(tools) {
    const { nav, settle, fixture, labelsOf, locales, openChartTab, openChartOrder, coinApi, coinFeed, coinHeld, liveFeed, chartOrders,
        CHART_ORDER, CHART_TRADE, detectsReply, shot } = tools;

    const openOrders = async (p) => {
        await nav(p, "deals");
        await p.click('[data-seg="orders"]');
        await p.waitForSelector(".order-row");
    };

    // ---- Panic

    const crowd = () => Array.from({ length: 12 }, (_, i) => ({ ...CHART_ORDER, core: 1001, core_name: LONG_CORE, coin: "XALPHA", market: MARKET,
        uid: String(9000 + i), side: i < 7 ? "buy" : "sell", entry_text: "0.0" + (712345 + i) }));

    async function panicQuestion(p) {
        const panics = sentBodies(p, "/api/panic");
        const cancels = sentBodies(p, "/api/order/cancel");
        await openOrders(p);
        await p.click(".order-row .order-figures");
        await p.waitForSelector("#sheet .cmd-danger");
        const tap = (cmd) => p.evaluate((cmd) => document.querySelector("#sheet .cmd-" + cmd).click(), cmd);
        const asked = () => p.evaluate(() => window.previewConfirm.asked);
        const free = async (when) => check(await p.evaluate(() => [...document.querySelectorAll("#sheet .order-actions .cmd")].every((b) => !b.disabled)),
            `${when} left the commands locked`);
        await p.evaluate(() => { window.previewConfirm.reply = false; });
        for (const locale of locales) {
            const t = labelsOf(locale);
            await p.evaluate((t) => { Object.assign(window.telegramLabels, t); window.previewConfirm.asked = []; }, t);
            await tap("danger");
            await free(locale + ": a refused Panic");
            await tap("cancel");
            await free(locale + ": a refused Cancel");
            const [panic, cancel] = await asked();
            check(panic && cancel, `${locale}: Panic or Cancel opened no dialog`);
            const fill = (key, more) => Object.entries({ coin: "XALPHA", core: LONG_CORE, ...more }).reduce((s, [k, v]) => s.replaceAll(`{${k}}`, v), t[key]);
            for (const part of [fill("mini_panic_confirm"), fill("mini_panic_scope"), fill("mini_panic_other_cores"), fill("mini_panic_orders", { list: "LONG 7, SHORT 5" })])
                check(panic.includes(part), `${locale}: Panic's question lost "${part}": ${panic}`);
            // The other questions have one wording each, so their longest form must fit as it is.
            for (const key of Object.keys(t).filter((key) => key.startsWith("mini_") && key.endsWith("_confirm"))) {
                const text = fill(key, { n: "999", coin: "1000XALPHA 0.07123456 SHORT (E)" });
                check(text.length <= CONFIRM_MAX, `${locale}: ${key} is ${text.length} characters long`);
            }
        }
        // Neither dialog of Telegram's opens: the browser asks, and its No is a No.
        await p.evaluate(() => {
            window.browserAsked = [];
            window.browserReply = false;
            window.confirm = (text) => { window.browserAsked.push(text); return window.browserReply; };
            window.previewConfirm.broken = true;
        });
        await tap("danger");
        await free("a dialog that does not open");
        await tap("cancel");
        await free("a dialog that does not open");
        check(await p.evaluate(() => window.browserAsked.length) === 2, "the browser must ask what Telegram could not");
        check(!panics.length && !cancels.length, "a command left without a yes");
        await p.evaluate(() => { window.browserReply = true; });
        const answered = p.waitForResponse("**/api/panic");
        await tap("danger");
        await answered;
        await settle(p);
        check(panics.length === 1 && panics[0].on === true && panics[0].market === MARKET, "one yes must send one Panic: " + JSON.stringify(panics));
        await free("a sent Panic");
    }

    // ---- Chips

    async function chipDoubleTap(p) {
        const orders = sentBodies(p, "/api/chart/order");
        await openChartTab(p);
        /** The next chart order's own body, as a tap with the Long button held builds it. */
        const order = async () => {
            const done = p.waitForResponse("**/api/chart/order");
            await p.evaluate(async () => (await import("/v/preview/js/tabs/chart/stage.js")).onTradeTap(0.0712, "long", "0.071200"));
            await done;
            await p.waitForSelector('#coin-view [data-trade="long"]:not([disabled])');
            return orders.at(-1);
        };
        const set = async (size, take, fine) => {
            await p.waitForTimeout(DOUBLE_TAP_MS + 60);
            await p.evaluate(async ({ size, take, fine }) => {
                const prefs = await import("/v/preview/js/trade/prefs.js");
                prefs.setChartSizeSel(size);
                prefs.setChartTakeSel(take);
                prefs.setChartTakeFine({ on: fine, pct: 0.42 });
                (await import("/v/preview/js/trade/bar.js")).paintTradePanel();
            }, { size, take, fine });
        };
        const state = () => p.evaluate(async () => {
            const { chartSizeSel, chartTakeSel, chartTakeFine } = await import("/v/preview/js/trade/prefs.js");
            return [chartSizeSel, chartTakeSel, chartTakeFine.on].join();
        });
        const edit = async (kind) => {
            await p.dblclick(`.trade-panel [data-trade="${kind}"] .preset-chip:not([hidden])`);
            await p.click("[data-preset-save]");
            await settle(p);
            check(await p.locator(`.trade-panel [data-trade="${kind}"] .preset-chip.on`).count() === 1, `${kind}: the edited chip is not lit`);
        };
        await set(1, 2, false);
        const before = await order();
        check(before.take_pct > 0 && before.usd > 0, "no take or size to keep: " + JSON.stringify(before));
        for (const kind of ["takes", "sizes"]) for (const fine of [false, true]) {
            await set(1, 2, fine);
            await edit(kind);
            check(await state() === `1,2,${fine}`, `${kind}: a double tap on the picked chip left ${await state()}`);
            const after = await order();
            check(after.take_pct === before.take_pct && after.usd === before.usd, `${kind}: the next order changed: ${JSON.stringify([before, after])}`);
        }
        // A chip that was not picked ends picked, and a picked take replaces the fine one.
        await set(1, -1, true);
        await edit("takes");
        check(/^1,\d,false$/.test(await state()), "a double tap must pick an unpicked take: " + await state());
        await set(-1, 2, false);
        await edit("sizes");
        check(/^\d,2,false$/.test(await state()), "a double tap must pick an unpicked size: " + await state());
        check((await order()).take_pct === before.take_pct, "editing a size touched the take");
        // The complete list draws its own chips.
        await set(1, 2, false);
        await p.click('[data-trade="presets"]');
        await p.dblclick('#sheet [data-trade="takes"] .preset-chip.on');
        await p.click("[data-preset-save]");
        check(await state() === "1,2,false", "a double tap in the list left " + await state());
        // A hold edits and picks nothing; one tap still clears.
        await p.waitForTimeout(DOUBLE_TAP_MS + 60);
        await p.hover('.trade-panel [data-trade="takes"] .preset-chip.on');
        await p.mouse.down();
        await p.waitForSelector("[data-preset-save]");
        await p.mouse.up();
        await p.click("[data-preset-save]");
        check(await state() === "1,2,false", "a hold left " + await state());
        await settle(p);
        await p.click('.trade-panel [data-trade="takes"] .preset-chip.on');
        check(await state() === "1,-1,false", "one tap must clear the take");
    }

    // ---- Position

    const market = { held: null, reads: 0 };
    const positionApi = () => {
        market.held = null;
        market.reads = 0;
        const feed = coinFeed();
        return {
            ...coinApi((raw) => {
                const reply = feed(raw);
                const others = reply.body.positions.filter((row) => row.core !== "2001");
                reply.body.positions = market.held ? [{ ...coinHeld, is_short: market.held.side === "short", qty: Number(market.held.qty), entry: Number(market.held.entry) }, ...others] : others;
                return reply;
            }),
            "/api/chart/market": (raw) => {
                market.reads += 1;
                return { body: { ...fixture("chart_market_futures"), core: String(JSON.parse(raw).core), position: market.held } };
            },
        };
    };

    async function followPosition(p) {
        await openChartTab(p);
        await p.waitForTimeout(1500);
        const caption = () => p.evaluate(() => {
            const box = document.querySelector(".trade-position");
            return { text: box.hidden ? "" : box.textContent, join: !document.querySelector('[data-trade="join"]').hidden, split: !document.querySelector('[data-trade="split"]').hidden };
        });
        check(!(await caption()).text, "a position before the fill");
        for (const [name, held, words] of [
            ["fill", { side: "long", qty: "2100", entry: "0.07098" }, ["LONG", "2100", "0.07098"]],
            ["partial close", { side: "long", qty: "900", entry: "0.07098" }, ["LONG", "900"]],
            ["reversal", { side: "short", qty: "500", entry: "0.07130" }, ["SHORT", "500", "0.07130"]],
            ["close", null, []],
        ]) {
            const reads = market.reads;
            market.held = held;
            await p.waitForTimeout(2600);
            const now = await caption();
            check(words.every((word) => now.text.includes(word)) && !!now.text === !!held && now.join === !!held && now.split === !!held,
                `${name}: the chart shows ${JSON.stringify(now)}`);
            check(market.reads === reads + 1, `${name}: ${market.reads - reads} market reads for one change`);
        }
        // The bar is rebuilt by that read: a press on it keeps its button and its click.
        const mode = '.trade-panel [data-trade="mode"]';
        await p.evaluate((mode) => { document.querySelector(mode).pressMark = true; }, mode);
        await p.hover(mode);
        await p.mouse.down();
        const reads = market.reads;
        market.held = { side: "long", qty: "300", entry: "0.07098" };
        await p.waitForTimeout(2600);
        check(market.reads === reads + 1 && await p.evaluate((mode) => !!document.querySelector(mode).pressMark, mode), "the bar was rebuilt under the press");
        await p.mouse.up();
        await p.waitForSelector("#sheet .mode-choices", { timeout: 1500 }).catch(() => { throw new Error("the bar's click was lost"); });
        await p.waitForFunction(() => document.querySelector(".trade-position").textContent.includes("300"));
    }

    // ---- Clocks

    const today = { ...CHART_TRADE, opened_clock_text: "09:14:19", closed_clock_text: "09:15:07", closed_short_text: "09:15" };
    const earlier = { ...CHART_TRADE, rec_id: 990003, opened_clock_text: "20.12 23:59:10", closed_clock_text: "21.12 00:00:03", closed_short_text: "21.12 00:00" };

    async function dealClock(p, t) {
        await nav(p, "deals");
        const rows = async () => {
            const all = await p.locator("#sheet .chart-details .row").allTextContents();
            return [all.find((row) => row.startsWith(t.mini_trade_entry)), all.find((row) => row.startsWith(t.mini_trade_exit))];
        };
        for (const [n, trade] of [today, earlier].entries()) {
            await p.locator(".trade-row .trade-time").nth(n).click();
            await p.waitForSelector("#sheet .chart-wrap[data-ticks]");
            const [entry, exit] = await rows();
            check(entry.endsWith(" · " + trade.opened_clock_text) && exit.endsWith(" · " + trade.closed_clock_text),
                `the sheet reads ${entry} / ${exit}, the report ${trade.opened_clock_text} / ${trade.closed_clock_text}`);
            await p.keyboard.press("Escape");
            await settle(p);
        }
        await openChartOrder(p);
        await p.waitForSelector("#sheet .chart-wrap[data-ticks]");
        const [entry] = await rows();
        check(entry.endsWith(" · 20.12 09:14:19"), "the open order's entry time is not the report's: " + entry);
    }

    const clockedFeed = () => {
        const feed = liveFeed();
        return (raw) => {
            const reply = feed(raw);
            reply.body.entry_clock_text = "20.12 09:14:19";
            return reply;
        };
    };

    // ---- Press

    let rowsReply = null;

    /** The list's next poll brings a changed row while the finger is down. */
    async function pressRepaint(p) {
        const mark = (selector) => p.evaluate((selector) => { document.querySelector(selector).pressMark = true; }, selector);
        const kept = (selector) => p.evaluate((selector) => !!document.querySelector(selector).pressMark, selector);
        const shows = (text) => p.waitForFunction((text) => document.querySelector(".order-row .order-mark")?.textContent === text, text, { timeout: 5000 });
        const change = async (text) => {
            rowsReply.mark = text;
            await p.waitForResponse("**/api/orders");
            await p.waitForResponse("**/api/orders");
            await settle(p);
        };
        const middle = async (selector) => {
            const box = await p.locator(selector).first().boundingBox();
            return [box.x + box.width / 2, box.y + box.height / 2];
        };
        await openOrders(p);
        const finger = await p.context().newCDPSession(p);
        const touch = (type, at) => finger.send("Input.dispatchTouchEvent", { type, touchPoints: at ? [{ x: at[0], y: at[1] }] : [] });
        const target = ".order-row .order-figures";
        // A finger, then a mouse: the row lives until the click, which opens it.
        for (const hand of ["touch", "mouse"]) {
            const at = await middle(target);
            await mark(".order-row");
            if (hand === "touch") await touch("touchStart", at);
            else {
                await p.mouse.move(...at);
                await p.mouse.down();
            }
            await change(hand + "-1");
            check(await kept(".order-row"), hand + ": the list was rebuilt under the press");
            if (hand === "touch") await touch("touchEnd");
            else await p.mouse.up();
            await p.waitForSelector("#sheet .chart-area", { timeout: 1500 }).catch(() => { throw new Error(hand + ": the click was lost"); });
            await shows(hand + "-1");
            check(!await kept(".order-row"), hand + ": the held repaint never came");
            await p.keyboard.press("Escape");
            await settle(p);
        }
        // A cancelled press repaints at once, and a press elsewhere holds nothing.
        const pointer = (type, selector) => p.evaluate(({ type, selector }) => document.querySelector(selector)
            .dispatchEvent(new PointerEvent(type, { bubbles: true, isPrimary: true, pointerId: 7, pointerType: "touch", buttons: type === "pointerdown" ? 1 : 0 })), { type, selector });
        await pointer("pointerdown", ".order-row");
        await change("cancelled");
        await pointer("pointercancel", ".order-row");
        check(await p.textContent(".order-row .order-mark") === "cancelled", "a cancelled press must repaint at once");
        await pointer("pointerdown", "#app-nav");
        rowsReply.mark = "elsewhere";
        await shows("elsewhere");
        await pointer("pointerup", "#app-nav");
        // The press leaves the tab: what waited is painted on the way back.
        const coin = await middle(".order-row .coin-btn");
        await p.mouse.move(...coin);
        await p.mouse.down();
        await change("left");
        await p.mouse.up();
        await p.waitForSelector("#coin-view");
        await openOrders(p);
        await shows("left");

        await nav(p, "cores");
        await p.waitForSelector(".group-head");
        await p.click(".group-head");
        await p.waitForSelector(".core-row");
        await mark(".core-row");
        await p.mouse.move(...await middle(".core-row"));
        await p.mouse.down();
        rowsReply.ping = 77;
        await p.waitForResponse("**/api/cores");
        await p.waitForResponse("**/api/cores");
        await settle(p);
        check(await kept(".core-row"), "the cores were rebuilt under the press");
        await p.mouse.up();
        await p.waitForSelector(".core-detail", { timeout: 1500 }).catch(() => { throw new Error("the core's click was lost"); });
        await p.waitForFunction(() => document.querySelector(".core-detail").textContent.includes("77"));
    }

    const pressApi = () => {
        rowsReply = { mark: "2.4210", ping: 25 };
        return {
            ...chartOrders(liveFeed()),
            "/api/orders": () => ({ body: { orders: [{ ...CHART_ORDER, mark_text: rowsReply.mark }], can_control: true } }),
            "/api/cores": () => {
                const body = fixture("cores");
                for (const core of body.cores) core.ping_ms = rowsReply.ping;
                return { body };
            },
        };
    };

    // ---- Detects beside the chart

    /** The device runs an hour ahead of the host that dates the cards. */
    const hourAhead = (p) => p.addInitScript((ahead) => {
        const real = Date.now;
        Date.now = () => real() + ahead;
    }, HOUR_MS);

    async function detectsClock(p) {
        await openChartTab(p);
        await p.waitForSelector(".chart-detects[data-count]");
        await p.waitForFunction(() => Number(document.querySelector(".chart-detects").dataset.count) > 0, null, { timeout: 4000 })
            .catch(() => { throw new Error("a fast device clock hid every live detect"); });
        const left = await p.locator(".chart-detect-left").allTextContents();
        check(left.every((text) => { const s = Number(/\d+/.exec(text)[0]); return s > 0 && s <= 120; }), "wrong time left: " + left);
        // The column is rebuilt by every poll, but not under a press. The first card is the open market.
        await p.evaluate(() => { document.querySelector(".chart-detect:nth-of-type(2)").pressMark = true; });
        const shown = () => p.getAttribute(".market-tab.on", "data-market-tab");
        const before = await shown();
        await p.hover(".chart-detect:nth-of-type(2)");
        await p.mouse.down();
        await p.waitForResponse("**/api/detects");
        await p.waitForResponse("**/api/detects");
        await settle(p);
        check(await p.evaluate(() => !!document.querySelector(".chart-detect:nth-of-type(2)").pressMark), "the detects were rebuilt under the press");
        await p.mouse.up();
        await settle(p);
        check(await shown() !== before, "the detect's click was lost");
        await nav(p, "detects");
        await p.waitForSelector(".detect-card");
        await shot(p, "detects-tab");
    }

    return [
        { name: "state-panic", viewports: PHONE, api: () => ({ "/api/orders": { orders: crowd(), can_control: true }, "/api/order/ticks": liveFeed() }), run: panicQuestion },
        { name: "state-chips", viewports: PHONE, api: () => coinApi(coinFeed()), run: chipDoubleTap },
        { name: "state-position", viewports: PHONE, api: positionApi, run: followPosition },
        ...["America/New_York", "Asia/Tokyo"].map((timezoneId) => ({ name: "state-clock-" + timezoneId.split("/")[1].toLowerCase(), viewports: PHONE, timezoneId,
            api: () => ({ ...chartOrders(clockedFeed()), "/api/trades": { trades: [today, earlier], limit: 50 } }), run: dealClock })),
        { name: "state-press", viewports: PHONE, hasTouch: true, api: pressApi, run: pressRepaint },
        { name: "state-detects-clock", viewports: [{ width: 1024, height: 1180 }], before: hourAhead, api: () => {
            const start = Date.now();
            return { ...coinApi(coinFeed()), "/api/detects": (raw) => ({ body: detectsReply(raw, start) }) };
        }, run: detectsClock },
    ];
}
