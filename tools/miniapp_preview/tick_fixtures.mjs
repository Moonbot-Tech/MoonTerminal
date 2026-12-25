// Synthetic, seeded payloads for the tick-chart endpoints (/api/trade/ticks, /api/order/ticks),
// shaped as the frozen contract: ticks are [t_ms, price, qty, side] with side 1 a buy.
// Every name and figure is invented (CORE_A, XALPHA); nothing comes from a real core.

/** Linear congruential generator: the same seed always draws the same sequence in [0, 1). */
function rng(seed) {
    let state = seed >>> 0;
    return () => {
        state = (state * 1664525 + 1013904223) >>> 0;
        return state / 4294967296;
    };
}

// Closed trade: XALPHA long, entry 12:38:14.420 local-agnostic UTC, exit 48.5 s later on the take.
const T0 = Date.UTC(2026, 9, 16, 9, 38, 14, 420);
const T1 = Date.UTC(2026, 9, 16, 9, 39, 2, 910);
const ENTRY = 0.07124;
const TAKE = 0.07181;
const STOP = 0.07038;
const WINDOW_MS = 300000;
const VOLUME_BUCKET_MS = 2000;

/** A moment as the host prints it in the report zone, UTC here: dated unless it is today. */
function reportClock(ms) {
    const [day, clock] = [new Date(ms).toISOString().slice(0, 10), new Date(ms).toISOString().slice(11, 19)];
    return day === new Date().toISOString().slice(0, 10) ? clock : `${day.slice(8)}.${day.slice(5, 7)} ${clock}`;
}

export const CHART_TRADE = {
    core: 1001,
    core_name: "CORE_A",
    exchange: "Binance Futures",
    rec_id: 990001,
    new_rec_id: 770001,
    coin: "XALPHA",
    side: "buy",
    profit: 2.4,
    profit_text: "+2.40$",
    profit_pct: 0.8,
    profit_pct_text: "+0.80%",
    closed_at: Math.floor(T1 / 1000),
    closed_text: "16.10.2026 12:39",
    closed_short_text: "12:39",
    opened_clock_text: reportClock(T0),
    closed_clock_text: reportClock(T1),
    entry_text: "0.071240",
    exit_text: "0.071810",
    qty_text: "4210",
    duration_secs: 48,
    strategy: "DROPS_01",
    manual: false,
    volume_text: "300.0$",
};

// A slide into the buy order, a dip under it, a climb into the take, then drift after the exit.
function tradePath(t) {
    if (t < T0 - 45000) return 0.07158 + Math.sin((t - T0) / 37000) * 0.00016;
    if (t < T0 - 6000) return 0.07158 - (t - (T0 - 45000)) / 39000 * 0.0003;
    if (t < T0) return 0.07128 - (t - (T0 - 6000)) / 6000 * 0.0001;
    if (t < T0 + 4000) return ENTRY - 0.00008 + (t - T0) / 4000 * 0.00005;
    if (t < T1) return ENTRY - 0.00003 + (t - T0 - 4000) / (T1 - T0 - 4000) * (TAKE - ENTRY + 0.00003);
    if (t < T1 + 40000) return TAKE - (t - T1) / 40000 * 0.00012;
    return TAKE - 0.00012 + Math.sin((t - T1) / 29000) * 0.00014;
}

function buildTradeTicks() {
    const r = rng(7);
    const out = [];
    let t = T0 - WINDOW_MS;
    while (t < T1 + WINDOW_MS) {
        t += 40 + r() * 420;
        let p = tradePath(t) + (r() - 0.5) * 0.00007;
        if (t >= T0 && t < T1 && p > TAKE - 0.000005) p = TAKE - 0.000005 - r() * 0.00002;
        if (Math.abs(t - T1) < 250) p = TAKE;
        const rising = t >= T0 && t < T1;
        out.push([Math.round(t), +p.toFixed(6), Math.round(200 + Math.pow(r(), 3) * 9000), r() < (rising ? 0.62 : 0.4) ? 1 : 0]);
    }
    return out;
}

// Raw side volume per bucket, as the server computes it before any thinning.
function volumeOf(ticks, width) {
    const map = new Map();
    for (const [t, , q, side] of ticks) {
        const start = Math.floor(t / width) * width;
        const cell = map.get(start) || [start, 0, 0];
        if (side === 1) cell[1] += q;
        else cell[2] += q;
        map.set(start, cell);
    }
    return [...map.values()].sort((a, b) => a[0] - b[0]);
}

const TRADE_TICKS = buildTradeTicks();

/** Body of a /api/trade/ticks reply in `state` (ok, loading, no_tape, archive_pending). */
export function tradeTicks(state) {
    const base = { state, open_ms: T0, close_ms: T1 };
    if (state === "loading") return { ...base, retry_in_ms: 1500 };
    if (state === "catching_up") return { ...base, retry_in_ms: 10000 };
    if (state === "archive_pending") return { ...base, retry_at_ms: Date.UTC(2026, 9, 17, 20, 0, 0) };
    const levels = [
        { kind: "buy", price: ENTRY },
        { kind: "take", price: TAKE },
        { kind: "stop", price: STOP },
    ];
    if (state === "no_tape") return { ...base, levels };
    return {
        ...base,
        from_ms: T0 - WINDOW_MS,
        to_ms: T1 + WINDOW_MS,
        entry_price: ENTRY,
        exit_price: TAKE,
        levels,
        ticks: TRADE_TICKS,
        thinned_ms: 0,
        source: "recorder",
        exchange: "Binance Futures",
        price_decimals: 6,
        volume_bucket_ms: VOLUME_BUCKET_MS,
        volume: volumeOf(TRADE_TICKS, VOLUME_BUCKET_MS),
        exit_reason: "Sell Price",
    };
}

export const TRADE_TICK_COUNT = TRADE_TICKS.length;

// Live position: XBETA long; the take sits above, the stop below.
const LIVE_ENTRY = 2.4185;
const LIVE_TAKE = 2.439;
const LIVE_STOP = 2.392;
const LIVE_SPAN_MS = 900000;
const MAX_LIVE_TICKS = 4000;

export const CHART_ORDER = {
    core: 1002,
    core_name: "CORE_B",
    exchange: "Bybit Futures",
    uid: "18446744073709551001",
    phase: "SellSet",
    coin: "XBETA",
    market: "XBETAUSDT",
    side: "buy",
    entry_text: "2.4185",
    mark_text: "2.4210",
    pnl: 0.31,
    pnl_text: "+0.31$",
    pnl_sign: 1,
    pnl_usd: 0.31,
    emulator: false,
    change_pct: 0.1,
    change_text: "+0.10%",
    to_entry_pct: null,
    to_entry_text: null,
    panic_armed: false,
    volume_text: "300.0$",
};

function closedTrade(closeMs) {
    return {
        core: CHART_ORDER.core,
        core_name: CHART_ORDER.core_name,
        exchange: CHART_ORDER.exchange,
        rec_id: 990002,
        coin: CHART_ORDER.coin,
        side: "buy",
        profit: 2.55,
        profit_text: "+2.55$",
        profit_pct: 0.85,
        profit_pct_text: "+0.85%",
        closed_at: Math.floor(closeMs / 1000),
        closed_text: "16.10.2026 12:43",
        closed_short_text: "12:43",
        opened_clock_text: reportClock(closeMs - 130000),
        closed_clock_text: reportClock(closeMs),
        entry_text: "2.4185",
        exit_text: "2.4390",
        qty_text: "124",
        duration_secs: 130,
        strategy: "DROPS_01",
        manual: false,
        volume_text: "300.0$",
    };
}

/**
 * A stateful /api/order/ticks handler: the first call seeds 15 minutes of prints, every later
 * call adds `perPoll` new ones and answers only prints after `since_ms`.
 * `mode`: live | stale (the newest print 18 s old, nothing new) | no_tape | closing | closed |
 *   quiet (the feed is live but has not printed this market yet: no ticks).
 * `closeAfter`: after that many live calls, two closing replies, then closed with the trade.
 * `seedCount`: seed exactly this many prints instead of the random-walk cadence.
 * `delayFirst`: milliseconds the first reply is held back.
 */
export function liveFeed({ mode = "live", perPoll = 3, seedCount = null, closeAfter = null, delayFirst = 0, pending = false, trail = null } = {}) {
    const r = rng(11);
    const ring = [];
    let price = 2.414;
    let calls = 0;
    let openedAt = 0;
    const step = () => {
        price += (r() - 0.5) * 0.0011 + (2.4215 - price) * 0.02;
        price = Math.min(LIVE_TAKE - 0.0025, Math.max(LIVE_STOP + 0.009, price));
        return +price.toFixed(4);
    };
    const print = (t, buyBias) => [Math.round(t), step(), Math.round(5 + Math.pow(r(), 3) * 900), r() < buyBias ? 1 : 0];
    function seed(now, until) {
        openedAt = now - 130000;
        if (seedCount != null) {
            for (let i = 0; i < seedCount; i++) ring.push(print(until - LIVE_SPAN_MS + 1000 + (i + 1) * ((LIVE_SPAN_MS - 2000) / seedCount), 0.52));
            return;
        }
        let t = now - LIVE_SPAN_MS;
        while (t < until) {
            t += 80 + r() * 700;
            if (t < until) ring.push(print(t, 0.52));
        }
    }
    return (raw) => {
        calls += 1;
        const now = Date.now();
        let body = {};
        try { body = JSON.parse(raw || "{}"); } catch { body = {}; }
        const stale = mode === "stale";
        const silent = mode === "no_tape" || mode === "quiet";
        if (!ring.length && !silent) seed(now, stale ? now - 18000 : now);
        else if (!stale && !silent) {
            const last = ring.length ? ring[ring.length - 1][0] : now - 1000;
            for (let i = 1; i <= perPoll; i++) ring.push(print(last + (now - last) * i / perPoll, 0.55));
        }
        const since = typeof body.since_ms === "number" ? body.since_ms : now - LIVE_SPAN_MS;
        let ticks = ring.filter((t) => t[0] > since);
        const truncated = ticks.length > MAX_LIVE_TICKS;
        if (truncated) ticks = ticks.slice(ticks.length - MAX_LIVE_TICKS);
        let state = mode === "closed" || mode === "closing" || mode === "no_tape" ? mode : (stale ? "stale" : "live");
        let trade;
        if (closeAfter != null && calls > closeAfter) state = calls > closeAfter + 2 ? "closed" : "closing";
        if (state === "closed") trade = closedTrade(now - 20000);
        const mark = ring.length ? ring[ring.length - 1][1] : LIVE_ENTRY;
        const pnl = (mark - LIVE_ENTRY) * 124;
        const reply = {
            state,
            now_ms: now,
            last_tick_ms: ring.length ? ring[ring.length - 1][0] : mode === "quiet" ? now - 1000 : null,
            entry_ms: openedAt || now - 130000,
            entry_clock_text: reportClock(openedAt || now - 130000),
            entry_price: LIVE_ENTRY,
            mark_price: mark,
            // A resting buy order: its entry alone, as the pending `buy` kind (no exit, no stop yet).
            levels: pending ? [{ kind: "buy", price: LIVE_ENTRY }] : [
                { kind: "take", price: LIVE_TAKE },
                { kind: "entry", price: LIVE_ENTRY },
                { kind: "stop", price: LIVE_STOP },
                // The price the order's own trailing waits for, when the fixture asks for one.
                ...(trail != null ? [{ kind: "trail_take", price: trail }] : []),
            ],
            ticks,
            truncated,
            pnl_text: `${pnl >= 0 ? "+" : "-"}${Math.abs(pnl).toFixed(2)}$`,
            pnl_sign: pnl > 0 ? 1 : pnl < 0 ? -1 : 0,
            change_text: `${pnl >= 0 ? "+" : "-"}${Math.abs((mark / LIVE_ENTRY - 1) * 100).toFixed(2)}%`,
            take_dist_text: `+${((LIVE_TAKE / mark - 1) * 100).toFixed(2)}%`,
            stop_dist_text: `-${((1 - LIVE_STOP / mark) * 100).toFixed(2)}%`,
            price_decimals: 4,
        };
        if (trade) reply.trade = trade;
        return { body: reply, delay: calls === 1 ? delayFirst : 0 };
    };
}

// Coin chart: XALPHA on every core at once. Six synthetic cores, fourteen order lines bunched
// around the price so the labels have to be spread apart. Ids and names are invented.
export const COIN = { coin: "XALPHA", market: "XALPHAUSDT", core: 2001 };
export const COIN_PRICE = 0.07124;
const COIN_CORES = ["CORE_A", "CORE_B", "CORE_C", "CORE_D", "CORE_E", "CORE_F"];
const coinPos = (n, isShort, pending, entry, take, stop, pnl) => ({
    core: String(2001 + n), core_name: COIN_CORES[n], is_short: isShort, pending,
    qty: pending ? null : 2100, entry, take, stop, strategy: `DROPS_0${n + 1}`, volume_usd: 150 + n * 25, pnl_pct: pnl,
});
const COIN_POSITIONS = [
    coinPos(0, false, false, 0.07098, 0.07165, 0.07012, 0.37),
    coinPos(1, true, false, 0.07151, 0.07088, 0.07230, 0.38),
    // A plain limit buy: no buy condition, nothing filled — the solid unfilled entry line.
    { ...coinPos(2, false, false, 0.07071, null, null, null), placed: true, qty: null },
    coinPos(3, false, false, 0.07110, 0.07158, 0.07040, 0.20),
    // A pending entry the host sends with a stop: the chart must not draw that stop.
    coinPos(4, false, true, 0.07060, null, 0.06990, null),
    { ...coinPos(5, true, false, 0.07140, 0.07095, 0.07210, 0.22), trail: 0.07080 },
];
/** The chart core's own filled order, for a check that moves its position. */
export const COIN_HELD = COIN_POSITIONS[0];
function coinLevelsOf(positions) {
    const out = [];
    for (const p of positions) {
        const phase = p.placed ? "BuySet" : p.pending ? "None" : "SellSet";
        const base = { core: p.core, core_name: p.core_name, is_short: p.is_short, pending: p.pending, phase };
        // Each line names its order (decimal uid), as a chat that may manage it receives it.
        const uid = String(70000 + Number(p.core) % 100 * 10);
        // `movable`: the host offers the line for dragging; this fixture's stops are not. An
        // unfilled entry is `buy` while a condition holds it, `buy_placed` as a plain limit.
        const unfilled = !!p.pending || !!p.placed;
        out.push({ ...base, uid, kind: p.placed ? "buy_placed" : p.pending ? "buy" : "entry", price: p.entry, movable: unfilled });
        if (p.take != null) out.push({ ...base, uid, kind: "take", price: p.take, movable: true });
        if (p.stop != null) out.push({ ...base, uid, kind: "stop", price: p.stop, movable: false });
        // A filled order with trailing on: its target, never movable; then a kind no page knows.
        if (p.trail != null) {
            out.push({ ...base, uid, kind: "trail_take", price: p.trail, movable: false });
            out.push({ ...base, uid, kind: "future_kind", price: p.trail, movable: false });
        }
    }
    return out;
}
// The lines of one core, the only ones the chart draws once that core is picked.
export const coinCoreLevelPrices = (core) => coinLevelsOf(COIN_POSITIONS.filter((p) => p.core === String(core))).map((l) => l.price);

// The order book around `price`: 60 levels a side, best first, prices as decimal text and sizes
// in the coin, as the host sends `book`.
export const COIN_BOOK_STEP = 0.000015;
export function coinBook(price, age = 0) {
    const r = rng(41);
    // 60 levels a side: what a core typically stores (36-66 measured), as the host now sends it.
    const side = (sign) => Array.from({ length: 60 }, (_, i) => [
        (price + sign * (i + 1) * COIN_BOOK_STEP).toFixed(6),
        Math.round(800 + r() * 9000 + (i === 6 ? 40000 : 0)),
    ]);
    return { bids: side(-1), asks: side(1), at_ms: Date.now() - age };
}

/**
 * A stateful /api/coin/ticks handler. Ticks mode seeds five minutes of prints and then answers
 * only prints after `since_ms`; a candle mode answers the whole series for its timeframe.
 * `mode`: live | no_tape (the station has not watched the coin: no prints, levels only) | empty
 * (no core holds an order on the coin). `book`: send an order book (else `book: null`, the
 * fallback where any spot on the chart picks the price); `marks`: the mark price line and a few
 * liquidations; `session`: the «Сес:» figure for a request that names its start; `seedMs`: how
 * far back the first ticks reply reaches (a pair the host only just began to record: a short tape);
 * `stream`: offer the live push channel (`"stream": true`), as a host that serves `GET /api/live`
 * does.
 */
export function coinFeed({ mode = "live", perPoll = 3, book = false, marks = false, session = null, bookAge = 0, seedMs = 600000, stream = false } = {}) {
    const r = rng(23);
    const ring = [];
    let price = COIN_PRICE;
    const step = () => {
        price += (r() - 0.5) * 0.000035 + (COIN_PRICE - price) * 0.03;
        return +price.toFixed(6);
    };
    const print = (t) => [Math.round(t), step(), Math.round(200 + Math.pow(r(), 3) * 9000), r() < 0.52 ? 1 : 0];
    const positions = mode === "empty" ? [] : COIN_POSITIONS;
    return (raw) => {
        const now = Date.now();
        let body = {};
        try { body = JSON.parse(raw || "{}"); } catch { body = {}; }
        const silent = mode === "no_tape";
        if (!silent) {
            if (!ring.length) {
                let t = now - seedMs;
                while (t < now) { t += 120 + r() * 600; if (t < now) ring.push(print(t)); }
            } else {
                const last = ring[ring.length - 1][0];
                for (let i = 1; i <= perPoll; i++) ring.push(print(last + (now - last) * i / perPoll));
            }
        }
        const reply = {
            state: silent ? "no_tape" : "live",
            now_ms: now,
            last_tick_ms: ring.length ? ring[ring.length - 1][0] : null,
            mark_price: ring.length ? ring[ring.length - 1][1] : null,
            price_decimals: 6,
            ticks: [],
            truncated: false,
            exchange: "Binance Futures",
            market_display: "XALPHA/USDT",
            open_price: 0.07090,
            candles: [],
            levels: coinLevelsOf(positions),
            positions,
            deals: mode === "empty" ? [] : [
                { core_name: "CORE_A", is_short: false, profit_usd: 1.2, profit_pct: 0.6, open_ms: now - 240000, close_ms: now - 150000, open_price: 0.07101, close_price: 0.07144 },
                { core_name: "CORE_B", is_short: true, profit_usd: -0.4, profit_pct: -0.3, open_ms: now - 200000, close_ms: now - 90000, open_price: 0.07120, close_price: 0.07141 },
            ],
        };
        const tf = { "1m": 60000, "5m": 300000, "15m": 900000 }[body.tf];
        if (tf && !silent) {
            const count = 90;
            let close = COIN_PRICE - 0.0004;
            for (let i = count - 1; i >= 0; i--) {
                const t = Math.floor((now - i * tf) / tf) * tf;
                const open = close;
                close = +(open + (r() - 0.48) * 0.00012).toFixed(6);
                const high = +(Math.max(open, close) + r() * 0.00005).toFixed(6);
                const low = +(Math.min(open, close) - r() * 0.00005).toFixed(6);
                reply.candles.push([t, open, high, low, close, Math.round(20000 + r() * 90000)]);
            }
            reply.mark_price = close;
        } else if (!silent) {
            const since = typeof body.since_ms === "number" ? body.since_ms : now - 300000;
            reply.ticks = ring.filter((t) => t[0] > since);
        }
        const last = reply.mark_price;
        reply.book = book && !silent && last ? coinBook(last, bookAge) : null;
        // As the host windows them: a ticks read with `since_ms` gets only what came after it,
        // and an empty window is null (crates/moon-core/src/market/source/replay.rs).
        const after = !tf && typeof body.since_ms === "number" ? body.since_ms : -Infinity;
        const orNull = (list) => (list.length ? list : null);
        reply.mark = marks ? orNull(ring.filter((t, i) => i % 4 === 0 && t[0] > after).map((t) => [t[0], (t[1] * 1.0004).toFixed(6)])) : null;
        reply.liquidations = marks ? orNull(ring.filter((t, i) => i % 37 === 5 && t[0] > after).map((t) => ({ t_ms: t[0], price: (t[1] * 0.9997).toFixed(6), qty: 1200, side: "long" }))) : null;
        reply.session_usd = session != null && typeof body.session_from_ms === "number" ? session : null;
        // The chart's core with its balance, as the Cores tab shows it.
        reply.chart_core = { name: "BinF1", balance: { state: "live", free: 1234.5, total: 2000, free_text: "1 234.50$", total_text: "2 000.00$" } };
        // A host with the live push channel offers it in every chart read; an older one never does.
        if (stream) reply.stream = true;
        return { body: reply };
    };
}

// Price the minute history stands at before `HISTORY_FAR_MIN` minutes ago: far from the tape, so a
// fit to the whole history (not to what is in view) shows at once.
export const HISTORY_FAR_PRICE = +(COIN_PRICE * 1.15).toFixed(6);
export const HISTORY_FAR_MIN = 90;
export const HISTORY_BARS = 120;

/**
 * A /api/coin/history handler: 120 one-minute candles up to the forming minute, as the host
 * answers them ([t_open, open, high, low, close, volume in the coin]). The oldest 30 stand at
 * HISTORY_FAR_PRICE, the rest walk to the tape's price. `pendingFirst`: the first answer carries
 * only the newest 20 minutes and `pending: true`, as a host still fetching the rest from the
 * venue does. A body with any field but `core` and `market` is refused (400), as the host's
 * deny_unknown_fields does. `calls` counts the reads. `staleMs`: the answers end that long before
 * now — the first one only, or every one with `staleAlways` — as a host whose history lags a busy
 * pair's tape does.
 */
export function coinHistory({ pendingFirst = false, staleMs = 0, staleAlways = false } = {}) {
    const handler = (raw) => {
        handler.calls += 1;
        let body = {};
        try { body = JSON.parse(raw || "{}"); } catch { body = null; }
        const keys = body ? Object.keys(body).sort().join(",") : "";
        if (keys !== "core,market" || typeof body.market !== "string" || typeof body.core !== "number") return { status: 400, body: {} };
        const r = rng(57);
        const now = Date.now();
        const lag = staleAlways || handler.calls === 1 ? staleMs : 0;
        const forming = Math.floor((now - lag) / 60000) * 60000;
        const candles = [];
        let close = HISTORY_FAR_PRICE;
        for (let i = HISTORY_BARS - 1; i >= 0; i--) {
            const t = forming - i * 60000;
            const open = close;
            const target = i >= HISTORY_FAR_MIN ? HISTORY_FAR_PRICE : COIN_PRICE;
            close = +(open + (target - open) * (i >= HISTORY_FAR_MIN ? 0 : 0.25) + (r() - 0.5) * 0.00006).toFixed(6);
            const high = +(Math.max(open, close) + r() * 0.00003).toFixed(6);
            const low = +(Math.min(open, close) - r() * 0.00003).toFixed(6);
            candles.push([t, open, high, low, close, Math.round(150000 + r() * 150000)]);
        }
        const pending = pendingFirst && handler.calls === 1;
        return { body: { now_ms: now, tf_ms: 60000, candles: pending ? candles.slice(-20) : candles, pending } };
    };
    handler.calls = 0;
    return handler;
}
