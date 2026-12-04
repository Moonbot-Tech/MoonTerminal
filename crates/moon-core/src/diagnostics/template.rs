//! The documented content of `diagnostics.toml`, as data.
//!
//! Every switch is described ONCE, in [`KEYS`], and that single description is used for two jobs:
//! [`render`] builds the whole file for a first launch, and [`super::upgrade`] inserts individual
//! keys into an existing file when a new release adds one. Were the file a hand-written string and
//! the upgrade a separate list, the two would drift the first time somebody added a switch to one
//! and not the other — and the symptom would be a key documented in a file nobody has.
//!
//! The file is never round-tripped through serde. `toml::to_string` emits values only, so
//! serializing [`super::config::DiagCfg`] would produce a file with every key and not one word of
//! explanation — and the explanation is the entire reason the file exists. `storage.toml` is
//! written that way and is duly comment-free.

/// One `[section]`, with the prose that introduces it.
pub(super) struct SectionDoc {
    pub name: &'static str,
    /// Comment block placed above the `[section]` line, without leading `#`.
    pub doc: &'static str,
}

/// One switch: where it lives, what it defaults to, and why anybody would touch it.
pub(super) struct KeyDoc {
    pub section: &'static str,
    pub key: &'static str,
    /// The default rendered as TOML (`false`, `""`, `5000`). Must equal the `Default` impl in
    /// [`super::config`]; a test compares the rendered template against those defaults.
    pub default: &'static str,
    /// Comment block placed above the key, without leading `#`.
    pub doc: &'static str,
}

/// Preamble above the first section.
const HEADER: &str = "\
MoonTerminal — diagnostics

Developer switches for tracing what the terminal is doing at runtime. EVERYTHING HERE IS OFF BY
DEFAULT and nothing in this file is needed for normal use: the terminal behaves identically
whether this file exists or not. It is written once, on first launch, so the switches are
discoverable without reading the source.

HOW TO APPLY A CHANGE
  Save the file. The running terminal notices within a few seconds and applies it — no restart.
  Turning something off is the same edit in reverse. While anything here is on, the log carries a
  warning line naming the active switches, so a forgotten switch announces itself.

WHAT IT COSTS
  Every switch buys detail with work: extra log lines, extra files on disk, and on the busiest
  channels a measurable amount of CPU. Two of them can produce tens of thousands of lines per day.
  Turn on what answers your question, not everything at once — a log that records everything
  records nothing you can find.

ENVIRONMENT VARIABLES WIN
  Every SWITCH has a matching MOON_* environment variable, named in its comment below. When the
  variable is set it overrides this file and the file cannot turn that switch off — the override is
  one-way, on only. That keeps a scripted run — FireTest, CI, a headless capture — reproducible
  regardless of what this file says. The [limits] at the bottom are numbers rather than switches and
  have no variables; they always come from here.

WHEN AN UPDATE ADDS A SWITCH
  A new release appends the new key, with its comment, to the end of its section. Your existing
  settings, your edits and your own comments are left exactly as they are — nothing is reordered,
  reformatted or removed. A key you deleted on purpose comes back, since \"absent\" and \"unwanted\"
  look the same in a file; set it to its default instead if you want it gone from view.

IF THIS FILE IS BROKEN
  A syntax error is reported once in the log and every switch falls back to its default (off).
  The broken file is left exactly as you wrote it — never repaired, never overwritten, and never
  upgraded, because a file we cannot parse is one we must not edit. Fix the error, or delete the
  file to get a fresh documented copy on the next launch.";

/// Sections in file order.
pub(super) const SECTIONS: &[SectionDoc] = &[
    SectionDoc {
        name: "log",
        doc: "\
── Log detail ──────────────────────────────────────────────────────────────────────────────────

These admit debug-level tracing from one area into the ordinary log — the log files under `logs/`
and the Log panel in the terminal. Each area is a set of modules, so turning one on does not raise
the level for anything else.

Both areas below were deliberately silenced in August 2026: together they were 94% of a full day's
log, which left the Log panel's in-memory buffer holding under ten minutes of history. The tracing
was kept, not deleted, precisely so it could be switched back on from here.",
    },
    SectionDoc {
        name: "channels",
        doc: "\
── Dedicated channels ──────────────────────────────────────────────────────────────────────────

These do not go into the ordinary log. Each writes its own file in the `logs/` folder beside the
application's own log files, so a channel can run for a long stretch without burying the log — and
so its file can be read on its own.

These files are NOT swept by the log retention setting, which ages files by the date in their name.
They grow until you delete them, so do not leave a channel on and forget it.",
    },
    SectionDoc {
        name: "limits",
        doc: "\
── Limits ──────────────────────────────────────────────────────────────────────────────────────

Numbers that shape how much is kept and how tightly repeated lines are collapsed. These apply
whether or not anything above is on.",
    },
];

/// Every switch, in file order. Adding one here is the whole of adding it to the file: a first
/// launch renders it and an existing installation has it appended on the next start.
pub(super) const KEYS: &[KeyDoc] = &[
    KeyDoc {
        section: "log",
        key: "balances",
        default: "false",
        doc: "\
Balance repair on the live feed: each refresh request and the snapshot that answers it.
Answers \"did the core ever answer our request for this coin's balance\". Repeated requests inside
`balance_repeat_window_sec` collapse into one line.
COST: high — on a busy account this was ~271000 lines a day, 84% of the entire log.
ENV: MOON_DIAG_BALANCES=1",
    },
    KeyDoc {
        section: "log",
        key: "kline_cache",
        default: "false",
        doc: "\
Candle cache writes: which market/kind/day chunk was merged into `klines.sqlite`, first time each.
Answers \"is the chart empty because nothing was cached, or because the cache was not read\".
COST: moderate — ~33000 lines a day, in bursts of about five thousand as markets are swept.
ENV: MOON_DIAG_KLINE_CACHE=1",
    },
    KeyDoc {
        section: "log",
        key: "market_sources",
        default: "false",
        doc: "\
Market data sources: which source served a request, the cache prefix it read, the one-time
native backfill for a coarse timeframe, and the ARBITRAGE read — the core's own watch mask, the
venue codes that actually reported, and the Hyperliquid deployer names.
Answers \"why is this chart showing old prices\", \"did anything come out of the cache at all\" and
\"which platform byte is the venue the reference terminal calls OkxF\".
COST: moderate — rises with cursor movement, since a hovering cursor re-reads sources.
ENV: MOON_DIAG_MARKET_SOURCES=1",
    },
    KeyDoc {
        section: "log",
        key: "chart_input",
        default: "false",
        doc: "\
Chart hit-testing: where a press landed and which rectangles it was tested against, plus the
reason a manual order was refused.
Answers \"why did clicking this label do something else\" — the chart draws in its own pass, in
its own units, and a hit test that disagrees with the drawing cannot be seen by reading either —
and \"why did my New Long hotkey do nothing\", which the terminal otherwise answers with silence.
Press the key once per attempt: a HELD key's repeats are dropped before the trace runs, on
purpose, so that a stuck key cannot queue an order per repeat.
COST: one line per tested press and per refused order; nothing while the pointer only moves.
ENV: MOON_DIAG_CHART_INPUT=1",
    },
    KeyDoc {
        section: "log",
        key: "hotkeys",
        default: "false",
        doc: "\
Hotkey dispatch: every key the window root sees, and the action the bindings made of it.
Answers \"my shortcut does nothing\", which otherwise has no symptom at all. The three outcomes
read differently: NO line for a press means the key never reached the terminal — something with
focus, or a control that binds it, consumed it first; a line saying it matched nothing means the
key arrived and no binding claims it; a named action means dispatch worked and the failure is
further down, in whatever that action does.
COST: one line per key press. Typing in any field logs every character.
ENV: MOON_DIAG_HOTKEYS=1",
    },
    KeyDoc {
        section: "log",
        key: "filter",
        default: "\"\"",
        doc: "\
Escape hatch for an area with no switch of its own: a filter in `RUST_LOG` syntax, appended after
everything above. `moon_core::db=debug` raises one module; `moon_core=debug` raises a whole crate
and will be very loud. Empty means no extra filter.

This field is validated ON ITS OWN and ignored WHOLE, with the reason in the log, if it either
fails to parse or contains a `/`. Both would otherwise take everything down with them: the parser
abandons the entire filter on any error — the base and every area switch above — and leaves the
terminal at errors only. A slash is refused even though it parses, because in this syntax it
introduces a match on the message TEXT applying to the whole filter rather than to the directive it
follows, which would make every record in the application conditional on your text.

ENV: RUST_LOG replaces the BASE filter (the default `warn,…=info` set). The area switches above are
still appended after it, so a variable cannot turn an area off.",
    },
    KeyDoc {
        section: "channels",
        key: "render",
        default: "false",
        doc: "\
Render counters -> `logs/render_diag.log`, one line per second: how often each panel, chart layer
and window actually repainted, next to process CPU and the number of open windows and charts.
This is the only honest answer to \"where are the frames going\" — render frequency cannot be read
out of the source, and reasoning about it without these counters has been wrong every time.
COST: low. The counters are plain atomic increments and the line is written once a second.
ENV: MOON_RENDER_DIAG=1",
    },
    KeyDoc {
        section: "channels",
        key: "ui_stall",
        default: "false",
        doc: "\
UI stall probe -> `logs/ui_stall.log`: every UI-thread frame, window open, panel switch or
handler that took longer than `limits.ui_stall_ms`, with the panel/window/action it was doing.
Chart-frame contributors are matched by time and are not bound to a window.
Answers \"the terminal hitched when I opened X\".
COST: low. One relaxed atomic load per probed site while off; when on, a clock read per site and
one write per second.
ENV: MOON_UI_STALL_DIAG=1",
    },
    KeyDoc {
        section: "channels",
        key: "detect",
        default: "false",
        doc: "\
Detect pipeline -> `logs/detect_diag.log`: a detect traced from the core's feed through the store
to the chart tab that shows it, including the sound and the detached window.
Answers \"the core fired a detect and nothing appeared\".
COST: low, and proportional to how many detects actually arrive.
ENV: MOON_DETECT_DIAG=1",
    },
    KeyDoc {
        section: "channels",
        key: "orders",
        default: "\"\"",
        doc: "\
Order pipeline -> `logs/order_diag.log`: every order the core reports, with its status and whether
the market it belongs to is known yet. Answers \"the core says the order exists, so where is it in
the interface\" — the protocol client silently parks an order whose market it has not learned, and
this channel is the only place that becomes visible.

This one is a SELECTOR, not a flag, because a busy account churns hundreds of orders and the one
being watched would be buried:
  \"\"            off
  \"1\"           every order on every core
  \"BTC\"         every core, markets whose name contains BTC
  \"GateF/BTC\"   only markets containing BTC on cores whose name contains GateF
Both halves match as case-insensitive substrings, so \"BTC\" finds BTCUSDT.
COST: low when narrowed to one market; high at \"1\" on a busy account.
ENV: MOON_ORDER_DIAG=GateF/BTC",
    },
    KeyDoc {
        section: "channels",
        key: "auto_figures",
        default: "\"\"",
        doc: "\
Chart auto figures -> `logs/auto_figures_diag.log`: every detector run of a chart's auto-figure
rows on the followed markets. Per row: its timeframe and recompute key, where its bars came from
(ChartSeries — the chart's own series; ChartResampled — that series resampled; Cache5m — the local
5-minute cache with the core's ring; CacheDaily and Cache1m — the cache's daily and 1-minute rows;
Unavailable — none), the chart series it was chosen against, how many bars it read and which
(time, high, low, close of
each — a ring bar without a close prints `-`), the exchange tick, what the detector found (price,
touches, break) and which lines the row keeps against the last close.
Answers \"the chart drew a level the detector does not find on the recorded candles\" — the two
read different bars more often than not, and only the chart knows which it used.

A SELECTOR, like `orders`:
  \"\"      off
  \"1\"     every market (one block per row on every bar close of every open chart)
  \"AKE\"   markets whose name contains AKE, case-insensitive
COST: every input bar is printed, about 45 bytes each, so a row writes from a couple of kilobytes
(40 hour bars) through tens of them (289 five-minute bars of a day) to 100-200 KB (a week's or the
previous week's 2 000-4 000 five-minute bars), several rows per chart, on every bar close of every
row. The file is never rotated: narrow it to one market and switch it off when the question is
answered.
ENV: MOON_AUTO_FIGURES_DIAG=AKE",
    },
    KeyDoc {
        section: "channels",
        key: "coin_naming",
        default: "\"\"",
        doc: "Coin spellings -> `logs/coin_naming.log`: how each core's catalog names one coin — its market name,
`market_currency`, `market_currency_canonic`, the long name, the quote currency, and the two fields
nothing else reads, `leading1000` and `k1000`.

Answers \"is `1kBONK` on one exchange the same coin as `1000BONK` on another, and by how much do
their prices differ in scale\" — the question the arbitrage column and the comparison tab both have
to settle, and the one thing no rule over a market NAME can answer, because `1000SATS` is a real
ticker while `1kBONKPERP` is BONK with a multiplier.

A SELECTOR, and a list: the interesting coins are few and named up front.
  \"\"                        off
  \"BONK\"                    every core, markets whose spellings contain BONK
  \"BONK,PEPE,1000SATS,BTC\"  several at once
Entries match as case-insensitive substrings against the market name and every catalog spelling, so
\"BONK\" finds both `1000BONKUSDT` and `1kBONKPERP`.
Each market is written ONCE per selector — this is a property of the catalog, not an event — so the
file stays a short table. Editing the selector starts a fresh sweep.
COST: negligible; a catalog search per core on the reconciliation tick, and nothing once written.
ENV: MOON_COIN_NAMING=BONK,PEPE",
    },
    KeyDoc {
        section: "channels",
        key: "arb_coverage",
        default: "false",
        doc: "\
Arbitrage coverage -> `logs/arb_coverage.log`: for every connected core, how many of its markets
hold a price from another venue, how many of those prices are fresh, a count per venue, and the
catalog's `futures_type` histogram — the core's own \"does this coin have futures\" flag.
Answers \"does the arbitrage stream quote every market a core lists, or only the charted ones\" and
\"how long after a connection does it fill\" — the chart reads one market at a time, so nothing else
ever sees the stream across a whole catalog.

One summary line per core every 30 seconds; a core's lines read top to bottom are its fill curve,
provided the terminal was STARTED with this on — `seen_s` counts from the channel's first read of
a core, not from its connection. A second line with sample market names follows only when the
sample changes. The coverage figures count trading markets only. `mask=0` is a core with no
arbitrage venues ticked, which stores nothing whatever the server sends; `mask=pending` is one
whose settings have not arrived yet; `licence=false` is one whose arbitrage licence is not in force.

Written by the graphical terminal only: the sweep rides its market reconciliation tick, which the
server station does not run, so the key does nothing there.
COST: moderate while on — every market of every core is read once per watched venue each sweep, on
a thread of its own. On disk, about half a kilobyte per core per sweep: some 40 MB a day for thirty
cores, in a file nothing rotates. Nothing while off.
ENV: MOON_ARB_COVERAGE_DIAG=1",
    },
    KeyDoc {
        section: "channels",
        key: "candles_5m",
        default: "false",
        doc: "\
Core 5-minute candle ring depth -> `logs/candles_5m_diag.log`: for every elected market-data
provider (one core per exchange), how many sealed 5-minute candles its retained ring actually holds
per market. Answers \"how much 5-minute history does a core really hand over, for which markets\" —
the ring's capacity (`cap`, 500 = about 41.6 hours) is only an upper bound, and what the core's
snapshot fills it with is visible nowhere else.

One line per provider on every kline-recorder pass (about a minute apart; the first pass after
start backfills and can take longer), read from memory only — nothing is requested from the core:
  markets / ring / nonempty   catalog size, markets that have a ring, rings holding any candle (an
                              empty ring can also be one the client cleared because its snapshot
                              was too old to trust, moonproto STALE_CANDLES_SNAPSHOT_MS)
  count[min/med/p90/max]      candles per non-empty ring
  span_h[...]                 newest minus oldest candle stamp, hours
  age_min[med/max]            minutes since the newest candle; sealed candles are stamped at the
                              period END, so a live market reads 0-5. Negative = core clock ahead.
  honest_oc                   share of candles with open != high or close != low. Near 0% means
                              the snapshot carries only high and low, with open/close copied
                              from them (the shape measured on 2026-07-12).
  vol>0                       share of candles with a positive volume
  || deepest / median / shallowest   three example markets with the same figures each
Percentiles are nearest-rank: every printed figure is a value some market actually has.

One more line per pass, `ring->cache markets= rows= stored=`, accounts for the rings the recorder
copies into the candle cache under a kind of their own (read only by auto figures and the Screener):
  markets                     markets whose ring held a snapshot not stored yet
  rows                        rows those snapshots offered in all
  stored                      markets the cache confirmed written
A steady pass reads `markets=0`: only a connect, a reconnect or a new snapshot brings rows.
`stored` below `markets` is a failed write; those markets are taken whole again on the next pass.

The first line appears up to a minute after switching on. Written by the graphical terminal only:
the sweep runs on its kline recorder's background thread, which the server station does not start.
COST: low — one pass over every ring of every provider per minute, on a background thread. On
disk, about half a kilobyte per provider per minute, in a file nothing rotates. Nothing while off.
ENV: MOON_CANDLES_5M_DIAG=1",
    },
    KeyDoc {
        section: "channels",
        key: "assets",
        default: "false",
        doc: "\
Assets: the raw balance rows each core reports, before the dust filter hides any of them.
Answers \"this coin is in the exchange's interface but not in the Assets panel\" — it separates a
row that was filtered out from a row that never arrived.
COST: moderate — one block per core per rebuild of the panel.
ENV: MOON_ASSETS_DIAG=1",
    },
    KeyDoc {
        section: "channels",
        key: "markets",
        default: "false",
        doc: "\
Markets: which market is followed by which core, the order-book pull, and archive reach.
Answers \"why does this market have no data\" and \"which core is serving it\".
COST: moderate, throttled by `market_trace_min_interval_ms` below.
ENV: MOON_MARKET_DIAG=1",
    },
    KeyDoc {
        section: "channels",
        key: "hl_limit",
        default: "false",
        doc: "HyperLiquid request quota -> `logs/hl_limit_diag.log`: the number each HyperLiquid core sends in
`THLRequestLimitStateCommand`, with the core's name, its exchange code and a wall-clock stamp.
Answers \"is the quota the terminal receives the same number the core shows in its own Info window\"
— nothing in the terminal reads this value, so this channel is the only place it is visible.

Switching this on writes one line per connected core straight away, reporting the value each core's
snapshot already holds; after that only a change or a fresh command writes another. The core sends
that command rarely, so a channel that waited for one could stay empty for hours.

`requests_left=none` is not the same as zero: the protocol decodes the field as an unsigned number,
and both its \"no value yet\" sentinel and ANY negative value collapse to none.
COST: negligible — HyperLiquid cores send this rarely, and other exchanges never send it.
ENV: MOON_HL_LIMIT_DIAG=1",
    },
    KeyDoc {
        section: "channels",
        key: "settings",
        default: "false",
        doc: "\
Core settings snapshot -> `logs/settings_diag.log`: the global coin blacklist flag and text, and
every temporary-blacklist (TempBL) row the core holds, each with the remaining time as the wire
carries it. Answers the two questions the source cannot: in WHAT SPELLING a core stores a temporary
ban — the bare coin or the full market — and whether the remaining time ticks down between snapshots.

Switching this on writes one line per connected core straight away, from the snapshot each core
already holds; after that a line is written only when the blacklist state actually changes, so a
ticking remainder alone does not fill the file.
COST: low — one comparison per ClientSettings event, plus a copy of the blacklist text on the
events that report a change. Nothing at all while the switch is off.
ENV: MOON_SETTINGS_DIAG=1",
    },
    KeyDoc {
        section: "channels",
        key: "tape_recorder",
        default: "false",
        doc: "\
Tape recorder -> `logs/tape_recorder.log` and its own `tape_recorder.sqlite`: records the tape
around every trade the way the server station does — the pair subscribed from the entry to the end
of the exit's trail, seeded once with the core's chart archive for the run-up, its live rows saved
as they come — so it can be compared with what the terminal captured from its live feed into
`trades.sqlite`.
Answers \"is the station's tape good enough for the tuner, and where does it lose prints\".

UNLIKE every other key here, this one CHANGES what the terminal does: on, it opens EXTRA
CONNECTIONS to the cores (each with that core's own key) and subscribes them to the pairs of the
trades in progress: one core per exchange, or, on an exchange served only by Compact cores, each
pair from a Compact core that loads it, over as few of those cores as cover the pairs. It sends no trading command. Off, those
connections close; the database stays until you delete it.
COST: per exchange with trades, one client that receives the exchange's whole trade stream while
any pair is subscribed (tens to hundreds of KB/s, depending on the exchange) — one per Compact core
in use, when the exchange has only those — plus one multi-megabyte archive per entry and per exit
of a long position.
ENV: none — a switch that opens connections is not taken from the environment.",
    },
    KeyDoc {
        section: "limits",
        key: "log_ring_lines",
        default: "5000",
        doc: "\
Lines held in the in-memory ring the Log panel reads from. Older lines are dropped; this does not
affect the log FILES, which keep everything for `log_retention_days` in the main settings.

This is a BUFFER, not the panel's window. The panel itself shows at most 5000 rows while it follows
the tail (20000 while scrolling is paused), so raising this past those numbers does not put more on
screen. What it buys is lines not being LOST: with a noisy switch on, a burst can push more entries
between two panel reads than the ring holds, and whatever overflowed is gone before it is ever
shown. That is the reason to raise it.

Roughly 150 bytes per line, so 20000 lines is about 3 MB. Clamped to 100..=1000000.",
    },
    KeyDoc {
        section: "limits",
        key: "balance_repeat_window_sec",
        default: "5",
        doc: "\
Balance-repair requests for the same core inside this many seconds collapse into a single line.
Only meaningful while `balances` is on. Set to 0 to log every request, which is genuinely loud:
on a busy account the requests arrive several times a second.",
    },
    KeyDoc {
        section: "limits",
        key: "market_trace_min_interval_ms",
        default: "1000",
        doc: "\
Minimum gap between two market-trace lines about the same subject, in milliseconds. Only
meaningful while `markets` is on. The order-book pull runs five times a second, so without this
floor the channel would emit at that rate per market.",
    },
    KeyDoc {
        section: "limits",
        key: "ui_stall_ms",
        default: "8",
        doc: "UI stall threshold in milliseconds. Defaults to 8 ms, approximately one frame at 120 Hz. Clamped to 4..=1000.",
    },
];

/// Prefix every line of `block` with `# `, leaving blank lines as a bare `#`.
pub(super) fn comment(block: &str) -> String {
    block
        .lines()
        .map(|l| {
            if l.is_empty() {
                "#".to_string()
            } else {
                format!("# {l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The complete file, for a first launch.
pub(super) fn render() -> String {
    let mut out = comment(HEADER);
    out.push('\n');
    for section in SECTIONS {
        out.push_str("\n\n");
        out.push_str(&comment(section.doc));
        out.push_str(&format!("\n[{}]\n", section.name));
        for key in KEYS.iter().filter(|k| k.section == section.name) {
            out.push('\n');
            out.push_str(&comment(key.doc));
            out.push_str(&format!("\n{} = {}\n", key.key, key.default));
        }
    }
    out
}
