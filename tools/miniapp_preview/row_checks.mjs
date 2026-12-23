// How dense the lists are and what a finger still hits: the screens that measure the closed deal
// row, the open order row, the group heads, the strategy kinds and the loading placeholders.
// Every size is stated here, in CSS px of the Medium page, never read back from the page's CSS.

/** One line of figures, the small line under it, and the padding above and below. */
const LINE = 26;
const SUB = 16;
const PAD = 5;
const HEAD_PAD = 8;

const VIEWPORTS = [{ width: 360, height: 780 }, { width: 403, height: 630 }, { width: 390, height: 844 },
    { width: 844, height: 390 }, { width: 1100, height: 700 }];
const LONG_CORE = "FUND_ALPHA ~ EX-XX / SUBACCOUNT UNIT_01 LONG NAME WITH MORE THAN ONE LINE OF TEXT";

/** Runs in the page. Boxes of every line of text under `root`, with the text they belong to. */
function installReaders() {
    window.textLines = (root) => {
        const lines = [];
        const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
        while (walk.nextNode()) {
            const node = walk.currentNode;
            if (!node.textContent.trim() || !node.parentElement.getClientRects().length) continue;
            const range = document.createRange();
            range.selectNodeContents(node);
            for (const box of range.getClientRects()) if (box.width > 0.5) lines.push({ text: node.textContent, node, box });
        }
        return lines;
    };
    window.overlaps = (lines) => {
        const found = [];
        for (let i = 0; i < lines.length; i++) for (let j = i + 1; j < lines.length; j++) {
            const a = lines[i];
            const b = lines[j];
            // The line boxes of one wrapped text may touch by a rounding step.
            const x = Math.min(a.box.right, b.box.right) - Math.max(a.box.left, b.box.left);
            const y = Math.min(a.box.bottom, b.box.bottom) - Math.max(a.box.top, b.box.top);
            if (a.node !== b.node && x > 0.5 && y > 3) found.push(`"${a.text}" over "${b.text}" by ${x.toFixed(1)}x${y.toFixed(1)}`);
        }
        return found;
    };
    /** The ticker's real target: hit along its height, inside its own row. */
    window.tickerProblems = (row, tap) => {
        const button = row.querySelector(".coin-btn");
        const area = window.previewTarget(button);
        const own = row.getBoundingClientRect();
        const bad = [];
        if (area.height < tap - 0.1 || area.width < tap - 0.1) bad.push(`target ${area.width}x${area.height}, not ${tap}`);
        if (area.top < own.top - 0.1 || area.bottom > own.bottom + 0.1) bad.push(`target ${area.top}..${area.bottom} leaves the row ${own.top}..${own.bottom}`);
        for (const y of [area.top + 1, area.top + area.height / 2, area.bottom - 1])
            for (const x of [area.left + 1, area.left + area.width / 2, area.right - 1])
                if (!button.contains(document.elementFromPoint(x, y))) bad.push(`a tap at ${x},${y} misses the ticker`);
        return bad;
    };
}

/** `tools` are the stand's own helpers, so both files navigate and size a page the same way. */
export function denseScreens({ nav, settle, fixture, openFirstGroup, tapOf, scaleFor }) {
    const tapPx = (p) => tapOf(p) * Math.max(1, scaleFor(p));
    // As the current host sends them: every deal carries its day, so the list opens with a heading.
    const dated = () => fixture("trades").trades.map((trade) => ({ ...trade, market: trade.coin + "USDT",
        closed_day: "2026-09-28", closed_time_text: trade.closed_short_text }));
    const linked = () => dated().map((trade, i) => ({ ...trade, core_name: i === 1 ? LONG_CORE : trade.core_name }));
    const fail = (issues) => { if (issues.length) throw new Error([...new Set(issues)].slice(0, 6).join("; ")); };
    const openClosed = async (p) => { await nav(p, "deals"); await p.click('[data-seg="trades"]'); await settle(p); };
    const openOrders = async (p) => { await nav(p, "deals"); await p.click('[data-seg="orders"]'); await settle(p); };

    /** Every closed deal: one figures line, the whole core name below it, nothing over anything. */
    async function closedRows(p) {
        await p.evaluate(installReaders);
        await openClosed(p);
        fail(await p.evaluate(({ line, pad, sub, long, tap }) => {
            const bad = [];
            const near = (a, b, by = 1) => Math.abs(a - b) <= by;
            const aside = document.body.classList.contains("side-nav");
            const rows = [...document.querySelectorAll(".trade-row")].slice(0, 5);
            for (const row of rows) {
                row.scrollIntoView({ block: "center" });
                const own = row.getBoundingClientRect();
                const box = (selector) => row.querySelector(selector).getBoundingClientRect();
                const first = [".order-coin", ".order-side", ".trade-profit", ".trade-time", ...(aside ? [] : [".trade-percent"])];
                for (const selector of first) {
                    const b = box(selector);
                    if (b.top < own.top + pad - 1 || b.bottom > own.top + pad + line + 1) bad.push(`${selector} ${b.top - own.top}..${b.bottom - own.top} leaves the first line`);
                }
                const name = row.querySelector(".trade-row-meta");
                const n = name.getBoundingClientRect();
                if (!near(n.top, own.top + pad + line, 1.5)) bad.push(`the core name starts at ${n.top - own.top}`);
                if (name.scrollWidth > name.clientWidth + 1 || name.scrollHeight > name.clientHeight + 1 || getComputedStyle(name).textOverflow === "ellipsis")
                    bad.push("the core name is cut");
                if (!near(n.left, box(".order-coin").left)) bad.push("the core name is not under the ticker");
                const percent = box(".trade-percent");
                if (aside ? !near(percent.top, n.top, 1.5) || !near(percent.right, box(".trade-profit").right) || n.right > percent.left + 0.5
                    : !near(n.right, box(".trade-time").right)) bad.push("the core name or the percent is out of place");
                if (n.height < sub * 1.5 && !near(own.height, line + sub + 2 * pad + 1, 1)) bad.push(`a row of one-line names is ${own.height} high`);
                bad.push(...overlaps(textLines(row)), ...tickerProblems(row, tap));
            }
            if (!rows[1].textContent.replace(/\s+/g, " ").includes(long)) bad.push("the long name is not whole");
            return bad;
        }, { line: LINE * scaleFor(p), pad: PAD * scaleFor(p), sub: SUB * scaleFor(p), long: LONG_CORE, tap: tapPx(p) }));
    }

    /** The ticker opens its market over its whole target. The rest of the row opens the deal. */
    async function tapsSplit(p) {
        const row = p.locator(".trade-row").first();
        await row.scrollIntoViewIfNeeded();
        const own = await row.boundingBox();
        const area = await row.locator(".coin-btn").evaluate(n => { const r = previewTarget(n); return { x: r.left + r.width / 2, end: r.bottom, right: r.right }; });
        const press = (x, y) => tapOf(p) === 44 ? p.touchscreen.tap(x, y) : p.mouse.click(x, y);
        await press(area.right + 24, own.y + own.height - 4);
        await p.waitForSelector(".closed-detail:visible");
        await p.keyboard.press("Escape");
        await settle(p);
        await press(area.x, area.end - 2);
        await p.waitForSelector('section[data-tab="chart"]:not([hidden])');
        await openClosed(p);
    }

    /** Drag both ways: the figures keep their columns and the ticker its readable minimum. */
    async function splitDrags(p) {
        await openClosed(p);
        const grip = p.locator(".trade-panes .report-grip");
        if (!await grip.isVisible()) throw new Error("a sideways screen has no divider");
        const value = async (name) => Number(await grip.getAttribute("aria-value" + name));
        const [min, max] = [await value("min"), await value("max")];
        const figures = await p.locator(".trade-row").first().evaluate(row => row.getBoundingClientRect().width - row.querySelector(".order-top").getBoundingClientRect().width);
        if (Math.abs(min - Math.max(200, 108 * scaleFor(p) + figures)) > 1.5) throw new Error(`the narrowest list is ${min}, its figures take ${figures}`);
        for (const [by, want] of [[-600, min], [600, max]]) {
            const box = await grip.boundingBox();
            const x = box.x + box.width / 2;
            const y = box.y + box.height / 2;
            await p.mouse.move(x, y);
            await p.mouse.down();
            await p.mouse.move(x + by / 2, y, { steps: 4 });
            await p.mouse.move(x + by, y, { steps: 4 });
            await p.mouse.up();
            await settle(p);
            const list = (await p.locator(".trade-list").boundingBox()).width;
            if (await value("now") !== want || Math.abs(list - want) > 1) throw new Error(`a drag by ${by} left the list at ${list}, not ${want}`);
            await closedRows(p);
        }
    }

    /** Every open order keeps its first line and its ticker's target. */
    async function orderRows(p) {
        await p.evaluate(installReaders);
        await openOrders(p);
        fail(await p.evaluate(({ line, pad, tap }) => {
            const bad = [];
            for (const row of [...document.querySelectorAll(".order-row")].slice(0, 6)) {
                row.scrollIntoView({ block: "center" });
                const main = row.querySelector(".order-main").getBoundingClientRect();
                const coin = row.querySelector(".order-coin").getBoundingClientRect();
                const flow = row.querySelector(".order-flow").getBoundingClientRect();
                const side = row.querySelector(".order-side").getBoundingClientRect();
                if (Math.abs(coin.height - line) > 1 || coin.top > main.top + 1) bad.push(`the ticker's line is ${coin.height} high`);
                if (side.top < coin.top - 1) bad.push("the side badge climbs over the ticker's line");
                if (row.querySelectorAll(".order-top > *").length === 2 && side.top < coin.bottom && Math.abs(flow.top - main.top - line) > 1.5)
                    bad.push(`the prices start at ${flow.top - main.top}`);
                if (main.top < row.getBoundingClientRect().top + pad - 1) bad.push("the row lost its padding");
                bad.push(...overlaps(textLines(row)), ...tickerProblems(row, tap));
            }
            return bad;
        }, { line: LINE * scaleFor(p), pad: PAD * scaleFor(p), tap: tapPx(p) }));
    }

    /** A head is its text or one target high, and its counters stand against the name's middle. */
    async function groupHeads(p) {
        for (const [tab, open] of [["orders", openOrders], ["strategies", (page) => nav(page, "strategies")]]) {
            await open(p);
            await settle(p);
            await p.evaluate(installReaders);
            fail((await p.evaluate(({ tab, tap, pad }) => {
                const bad = [];
                for (const head of [...document.querySelectorAll(`section[data-tab="${tab}"] .group-head`)].slice(0, 4)) {
                    const own = head.getBoundingClientRect();
                    const name = head.querySelector(".name").getBoundingClientRect();
                    const count = head.querySelector(".group-meta, .strategy-sum").getBoundingClientRect();
                    const beside = count.top < name.bottom - 1 && count.bottom > name.top + 1;
                    const text = Math.max(name.bottom, count.bottom) - Math.min(name.top, count.top);
                    if (own.height > Math.max(tap, text + 2 * pad) + 1.5 || own.height < tap - 0.1) bad.push(`a head of ${text} px of text is ${own.height} high`);
                    if (beside && Math.abs(count.top + count.height / 2 - name.top - name.height / 2) > 1.5)
                        bad.push(`the counters are ${count.top + count.height / 2 - name.top - name.height / 2} off the name's middle`);
                    bad.push(...overlaps(textLines(head)));
                }
                return bad;
            }, { tab, tap: tapPx(p), pad: HEAD_PAD * scaleFor(p) })).map((issue) => tab + ": " + issue));
        }
    }

    /** No kind breaks inside a word, whatever the name beside it takes. */
    async function wholeKinds(p) {
        await p.evaluate(installReaders);
        await nav(p, "strategies");
        await openFirstGroup(p, "strategies");
        fail(await p.evaluate(() => {
            const bad = [];
            const kinds = [...document.querySelectorAll(".strategy-kind")];
            if (kinds.length < 3) bad.push("no strategy kinds to read");
            for (const kind of kinds) {
                const text = kind.firstChild;
                for (const word of text.textContent.matchAll(/\S+/g)) {
                    const range = document.createRange();
                    range.setStart(text, word.index);
                    range.setEnd(text, word.index + word[0].length);
                    if (new Set([...range.getClientRects()].map((r) => Math.round(r.top))).size !== 1) bad.push(`"${word[0]}" is broken`);
                }
                const name = kind.parentElement.querySelector(".strategy-details").getBoundingClientRect();
                const middle = (node) => { const r = textLines(node)[0].box; return r.top + r.height / 2; };
                const title = kind.parentElement.querySelector(".strategy-open");
                if (Math.abs(middle(title) - middle(kind)) > 2) bad.push(`"${kind.textContent}" is off its name's line`);
                if (name.right > kind.getBoundingClientRect().left + 0.5 || kind.getBoundingClientRect().right > innerWidth + 0.5 || name.width < 60)
                    bad.push(`"${kind.textContent}" squeezes its row`);
            }
            return bad;
        }));
    }

    /** The placeholders stand exactly where the rows that replace them will. */
    async function steadyRows(p) {
        const tops = (selector) => p.locator(selector).evaluateAll((rows) => rows.slice(0, 4).map((r) => r.getBoundingClientRect()).map((r) => [r.top, r.height]));
        const aside = await p.evaluate(() => document.body.classList.contains("side-nav"));
        for (const [seg, route, row] of [["trades", "/api/trades", ".trade-row"], ["orders", "/api/orders", ".order-row"]]) {
            const body = seg === "trades" ? { trades: linked().map((trade) => ({ ...trade, core_name: "CORE_A" })), limit: 50 }
                : { orders: fixture("orders").orders.slice(0, 2).map((order, i) => ({ ...order, core: 1001 + i, core_name: "CORE_" + i,
                    volume_text: aside ? order.volume_text : null })), can_control: true };
            let reply;
            await p.route("**" + route, (r) => { reply = r; }, { times: 1 });
            await nav(p, "deals");
            await p.click(`[data-seg="${seg}"]`);
            await p.waitForSelector(`section[data-tab="${seg}"] .skel-row`);
            const before = await tops(`section[data-tab="${seg}"] .skel-row`);
            const hero = seg === "orders" && !aside ? (await p.locator('section[data-tab="orders"] .skel-hero').boundingBox()) : null;
            await reply.fulfill({ json: body });
            await p.waitForSelector(`section[data-tab="${seg}"] ${row}`);
            await settle(p);
            const after = await tops(`section[data-tab="${seg}"] ${row}`);
            // The total's card takes the big bar's place. Core heads follow it, so the rows
            // themselves start lower and only their height is comparable.
            if (hero) {
                const total = await p.locator(".order-summary").boundingBox();
                // At Large on the narrowest phone the note under the sum wraps; the bar stands for one line.
                const extra = await p.locator(".order-summary small").evaluate((note) => note.getBoundingClientRect().height - parseFloat(getComputedStyle(note).lineHeight));
                if (Math.abs(total.y - hero.y) > 1 || Math.abs(total.height - extra - hero.height) > 3) throw new Error("the orders' total jumps: " + JSON.stringify({ hero, total, extra }));
            }
            // In the narrow sideways list the prices wrap by their own length, and the bar
            // stands for the usual three lines: only such rows are comparable. Small fits them in
            // two and Large may need four; Auto and Medium must have a row to compare.
            const lines = seg === "orders" && aside ? await p.locator(".order-flow").evaluateAll((flows) => flows.map((flow) => Math.round(flow.getBoundingClientRect().height / parseFloat(getComputedStyle(flow).lineHeight)))) : null;
            const same = after.map((row, i) => [row, before[i], i]).filter(([, , i]) => !lines || lines[i] === 3);
            if (!same.length && scaleFor(p) >= 0.92 && scaleFor(p) <= 1) throw new Error("no order row of the usual height to compare: " + lines);
            const moved = same.some(([[top, height], bar]) => Math.abs(height - bar[1]) > 2 || seg === "trades" && Math.abs(top - bar[0]) > 1);
            if (moved) throw new Error(`${seg} jump when they arrive: ${JSON.stringify({ before, after })}`);
        }
    }

    /** A mouse at the size of Telegram Desktop's window reads nine whole deals. */
    async function nineDeals(p) {
        await openClosed(p);
        const whole = await p.evaluate(() => {
            const list = document.querySelector(".trade-list").getBoundingClientRect();
            const end = Math.min(list.bottom, document.getElementById("app-nav").getBoundingClientRect().top);
            return [...document.querySelectorAll(".trade-row")].map((r) => r.getBoundingClientRect())
                .filter((r) => r.top >= list.top - 0.5 && r.bottom <= end + 0.5).length;
        });
        const want = tapOf(p) === 44 ? 8 : 9;
        if (scaleFor(p) < 1 && whole < want) throw new Error(`only ${whole} whole deals on the screen, not ${want}`);
    }

    const api = () => ({ "/api/trades": { trades: linked(), limit: 50 } });
    return [
        { name: "dense-count", viewports: [{ width: 403, height: 630 }], api: () => ({ "/api/trades": { trades: dated(), limit: 50 } }), run: nineDeals },
        { name: "dense-deals", viewports: VIEWPORTS, api, run: async (p) => { await closedRows(p); await tapsSplit(p); } },
        { name: "dense-split", viewports: [{ width: 844, height: 390 }, { width: 1000, height: 440 }], api, run: splitDrags },
        { name: "dense-orders", viewports: VIEWPORTS, run: orderRows },
        { name: "dense-heads", viewports: VIEWPORTS, run: groupHeads },
        { name: "dense-kinds", viewports: VIEWPORTS, run: wholeKinds },
        { name: "dense-placeholders", viewports: VIEWPORTS, api, run: steadyRows },
    ];
}
