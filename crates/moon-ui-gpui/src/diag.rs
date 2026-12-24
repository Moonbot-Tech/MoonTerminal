//! Persistent render-frequency diagnostics. Global atomic counters are bumped from render,
//! observe, and notify paths. About once per second, the startup drain loop snapshots and resets
//! them, converts each value to hertz, and writes one line to `logs/render_diag.log` and
//! `log::info`. Use the runtime log, rather than code inspection alone, to find excessive rendering.
//!
//! Important: the gate is `channels.render` in `cfg/diagnostics.toml` (equivalently
//! `MOON_RENDER_DIAG`) or an explicit [`force_enable`] call, not `#[cfg(debug_assertions)]`. This
//! project's `[profile.dev]` disables debug assertions in `Cargo.toml` to avoid the DX12 validation
//! layer, so a debug-assertion gate would remove the counters from normal development builds.
//! Without one of those switches, diagnostics are inert in both development and release builds and
//! do not create the log file.
//!
//! GPUI also counts actual view renders at its common dispatch point. Full Rust type names
//! accompany the manual counters, covering new/uncatalogued views without adding call sites.
//! Custom own-pass layers and non-render work retain their explicit counters below.

use std::sync::atomic::{AtomicBool, AtomicU64};

pub mod stall;

macro_rules! diag_counters {
    ($($name:ident => $label:literal),* $(,)?) => {
        $( pub static $name: AtomicU64 = AtomicU64::new(0); )*
        fn snapshot_and_reset() -> Vec<(&'static str, u64)> {
            use std::sync::atomic::Ordering;
            vec![ $( ($label, $name.swap(0, Ordering::Relaxed)) ),* ]
        }
    };
}

diag_counters!(
    // Dock-panel repaints, and what each panel's own element tree costs in microseconds per second.
    //
    // Every `*_render_us` in this file follows one rule, and it is the rule that makes them
    // comparable: the timer covers that view's `render` only. A child VIEW renders during the
    // parent's prepaint, a phase later, so these numbers are disjoint — they can be summed, and the
    // sum is the element-tree half of the frame. What they deliberately do NOT contain is layout,
    // text shaping, paint, and the rows of a VIRTUALIZED list, all of which run after `render`
    // returns. So a panel that reads cheap here is not proven cheap; it is proven cheap to BUILD.
    //
    // The question they were added for (2026-08) is the resize drag: dragging a dock splitter
    // changes the bounds of the panels beside it every frame, and GPUI reuses a cached view only
    // while its bounds, content mask and text style all match the previous frame
    // (`moon-gpui/src/view.rs`). A bounds change is a cache miss, and a miss re-renders the whole
    // subtree under it — the cache check has a `!window.refreshing` term that a re-rendering
    // ancestor sets. That is why a drag is measured per panel rather than as one number.
    ORDERS_RENDER     => "orders_render",
    ORDERS_RENDER_US  => "orders_render_us",
    // The News feed repaints on a news revision change — plus, while a just-arrived card's arrival
    // tint fades, at `crate::pulse::PULSE_TICK`. This counter is what tells the two apart; compare
    // it against `pulse_tick` to see which of the two is driving.
    NEWS_RENDER       => "news_render",
    NEWS_RENDER_US    => "news_render_us",
    // View repaints requested by `crate::pulse` to advance a decorative fade. Its only user is the
    // News arrival tint: a timer that re-renders the owning PANEL, so if it ever fails to stop it
    // looks exactly like a mysterious idle floor.
    //
    // Deliberately NOT shared with the chart arrival flash — that one costs presents rather than
    // view renders, and one counter answering for two mechanisms answers for neither. See
    // `chart_arrival_pulse`.
    PULSE_TICK        => "pulse_tick",
    // Presents requested by the chart's own pass to advance the new-chart border flash
    // (`chartdx::render_state`). Zero is the normal state; a run with no chart arrival says nothing
    // about the flash's cost, which is exactly why this is counted separately. A value that never
    // returns to zero means the flash failed to expire and this canvas is presenting forever.
    CHART_ARRIVAL_PULSE => "chart_arrival_pulse",
    // Order-line hover enter/leave inside the fast mouse-move branch. Each one is a `cx.notify()`
    // that dirties the view AND every ancestor, and a re-rendered root bypasses every descendant's
    // cache — so one of these repaints the entire window. `chart_input_notify` and
    // `chart_canvas_notify` do NOT cover this path, which is why storm-time window repaints have
    // gone unexplained: the gate watched counters blind to the branch that fires.
    CHART_HOVER_NOTIFY => "chart_hover_notify",
    SHELL_RENDER      => "shell_render",
    // Microseconds per second inside `Shell::render` — the group window's OWN element tree: the
    // header, the trading toolbar, the dock frame and the status bar. It does NOT include the dock
    // panels: GPUI calls a child view's `render` during the parent's PREPAINT, a phase later, so
    // each panel's own `*_render_us` below is disjoint from this one and from its siblings.
    //
    // Read it against `shell_render`: divided, it is the cost of one shell repaint. That is the
    // number a resize drag is about — a drag notifies once per mouse move, and this says what each
    // of those notifies buys.
    SHELL_RENDER_US   => "shell_render_us",
    // How the gaps BETWEEN consecutive shell repaints fall out: `slow` counts a gap of 20 to 50 ms,
    // `stall` counts one over 50 ms. Everything faster is the remainder against `shell_render`.
    //
    // This is the only counter here that measures the SYMPTOM rather than the work. A drag feels
    // smooth at a steady 60 Hz and jerky when the same average rate is made of bursts and gaps, and
    // a rate alone cannot tell those apart — `shell_render=70` reads identically either way. At
    // idle almost every gap is a stall and that is meaningless, since the window repaints about
    // once a second; the two are only worth reading while something is driving the window.
    //
    // The 20 ms boundary was chosen against a 120 Hz display, where a served frame lands every
    // 8.3 ms and anything past 20 is late. A path that PACES itself to 60 Hz — the dock's resize
    // does — has a nominal gap of 16.7 ms, so its ordinary frames sit right under the boundary
    // and its jitter reads as `slow`. Comparing `slow` across a change that altered the target
    // rate therefore says nothing; `stall` is the one that still means a visible hitch.
    SHELL_FRAME_SLOW  => "shell_frame_slow",
    SHELL_FRAME_STALL => "shell_frame_stall",
    // The main thread's non-rendering work, added 2026-08 to chase a stutter that survived halving
    // the cost of a frame. A repaint costing 0.7 ms cannot open a 50 ms gap, so the gaps are not a
    // throughput problem — something BLOCKS. These are the places where blocking work could be:
    //
    //   * `coord_tick_us` / `coord_tick_slow` — the 10 Hz coordination tick in `startup::boot`,
    //     and how many of its runs took over 20 ms. It is the largest block of main-thread work
    //     outside drawing: it samples process metrics, drains reconnects, ticks the warning and
    //     quiet engines, and dispatches persistence. Ten runs a second, so a single slow one is
    //     immediately visible as a gap in the frames around it.
    //   * `metrics_sample_us` — `Metrics::sample` inside that tick. Throttled to once a second and
    //     documented in `moon-core` as expensive: on Windows it refreshes CPU through PDH and
    //     re-reads the process table. One second is also roughly the rate the stutter appears at.
    //   * `persist_dispatch_us` — `dispatch_live_persistence`, the debounced write of dirty config
    //     and layout. It runs ON the main thread, and the files sit beside the executable — which
    //     may be a synchronised or network folder, where one write is a stall rather than a cost.
    //   * `chart_present_slow` — chart own-pass draws that took over 8 ms. A base-texture rebake
    //     paints a full-window texture per chart and has been seen at 9 ms; it happens on this
    //     same thread, so a rebake in one window is a gap in every other window's frames.
    // How late the coordination task actually resumed, past the 100 ms it asked to sleep, summed in
    // microseconds and counted whenever one wake-up was over 20 ms late.
    //
    // This is a DIRECT probe of main-thread responsiveness and the counter the others exist to be
    // read against. The timer is a background one, but the task runs on the foreground executor, so
    // the delay between "the timer fired" and "the task ran again" is time the main thread refused
    // to give it — and `coord_tick_us` cannot see any of that, because it only starts once the tick
    // is already running. Ten samples a second, all of them free.
    //
    // At rest it should be a couple of milliseconds a second. It was suspected during a splitter
    // drag because the diagnostic line's own interval stretched from 1050 ms to 1833 ms while the
    // window kept repainting 75 times a second — frames were being served and tasks were not.
    // The HALF OF THE FRAME the `*_render_us` family cannot see, taken from GPUI's own frame trace
    // rather than from a counter of ours. `Window::draw` covers layout, prepaint — which is where
    // text is actually SHAPED, as opposed to measured — and paint, none of which the terminal can
    // time from outside. Subtract the render counters from `frame_draw_us` and what remains is
    // exactly that work.
    //
    //   * `frame_draws` — window draws a second, over EVERY window, so a chart window's draw is in
    //     here beside the main one's. Divide `frame_draw_us` by it for the cost of one.
    //   * `frame_draw_slow` — draws over 20 ms, the ones a stutter is made of. `frame_draw_us`
    //     alone cannot show them: twenty 2 ms draws and one 40 ms draw print the same total.
    //
    // Their maxima ride the context line as `drawmax` and `dirtymax`, for the same reason `gapmax`
    // does. `dirtymax` is the interesting one: it measures from the first invalidation of a frame
    // to the end of its draw — the whole latency a user feels, including time the frame spent
    // WAITING to be drawn. A large `dirtymax` with a small `drawmax` means nothing was slow to
    // draw; something else held the thread before the draw could start.
    FRAME_DRAWS       => "frame_draws",
    FRAME_DRAW_US     => "frame_draw_us",
    FRAME_DRAW_SLOW   => "frame_draw_slow",
    SCHED_LATE_US     => "sched_late_us",
    SCHED_LATE_TICKS  => "sched_late_ticks",
    // The dock's own serialization, which no other counter here can see: it runs in an event
    // subscription, outside both `render` and `Window::draw`. `DockArea` emits `LayoutChanged` on
    // EVERY move of a resize drag, and the terminal answers each one with `dump`, a walk of the
    // whole dock tree that clones every panel's persisted view state — for Orders and Alerts that
    // is their sort, filters and column set.
    //
    // Read `dock_dump` against `shell_render`: equal rates mean one full serialization per repaint.
    DOCK_DUMP         => "dock_dump",
    DOCK_DUMP_US      => "dock_dump_us",
    COORD_TICK_US     => "coord_tick_us",
    COORD_TICK_SLOW   => "coord_tick_slow",
    METRICS_SAMPLE_US => "metrics_sample_us",
    PERSIST_DISPATCH_US => "persist_dispatch_us",
    CHART_PRESENT_SLOW => "chart_present_slow",
    // `shell_render_us` split four ways, because "the shell costs 1.4 ms" names nothing to fix.
    // Together these should account for nearly all of it; what is left over is the root flex, the
    // window frame and the input hooks.
    //
    //   * `shell_prelude_us` — everything BEFORE the tree: the connection and licence summaries
    //     over every core in the group, the order-book level count, the popup reconciles and the
    //     exchange limits. It reads Backend, so it is the half that grows with the number of cores
    //     rather than with what is on screen.
    //   * `shell_header_us` / `shell_toolbar_us` / `shell_status_us` — the three chrome rows.
    //   * `shell_dock_us` — `workspace_body`, i.e. the dock frame itself. The panels inside it are
    //     separate views and are NOT in this number; they have their own counters.
    //
    // What makes the split worth having: a resize drag cannot change any of the first four, yet
    // the root view is rebuilt on every draw — GPUI reuses only a view explicitly wrapped in
    // `.cached(..)`, and a window root never is. So whatever is large here is being rebuilt for
    // nothing, and the size of it decides whether pulling that row into its own cached view is
    // worth the refactor.
    // `shell_toolbar_us` split four ways. The row measured about 0.9 ms per repaint and is rebuilt
    // on every one of them, which made it the single most expensive thing in the window; these say
    // which part of it to attack.
    //
    //   * `toolbar_data_us` — the one Backend read: scope, sizes, exit settings, leverage.
    //   * `toolbar_fit_us` — everything that MEASURES before building: both `FittedCells::fit`
    //     calls, the localized launcher labels, and `row_fit`'s label ladder. Text measurement here
    //     goes through `ui_text_width`, which lays out one glyph PER CHARACTER, so this is the part
    //     that scales with how much text the row could show rather than with what it shows.
    //   * `toolbar_trade_us` — the trading half of the row: order size, leverage and the max-order
    //     readout, the stop, TP and the sell strip, and Live.
    //   * `toolbar_launch_us` — the trailing launcher cluster: Profit Monitor, Screener,
    //     Strategies, Analytics, Settings.
    TOOLBAR_DATA_US   => "toolbar_data_us",
    TOOLBAR_FIT_US    => "toolbar_fit_us",
    TOOLBAR_TRADE_US  => "toolbar_trade_us",
    TOOLBAR_LAUNCH_US => "toolbar_launch_us",
    // `design::ui_text_width` — calls, characters, and microseconds per second. It lays out one
    // glyph at a time through the text system with no cache of its own, and its own doc comment
    // says these run per frame; this is what turns that remark into a number.
    //
    // Read `ui_text_width_chars` against `ui_text_width_calls`: the per-call string length. And
    // read the microseconds against `shell_render` — divided, it is how much of one repaint goes
    // into measuring text nobody asked to change. It is process-wide, so it covers the header and
    // every other caller, not only the toolbar.
    // `ui_text_width_miss` is the glyph memo's miss rate — characters that actually reached the
    // platform shaper. In the steady state it belongs at zero, and every miss is one roughly 10 µs
    // call. It rising without a theme, font-size or language change means the key is churning, or
    // the cap is being hit and the whole memo thrown away every frame.
    UI_TEXT_WIDTH_CALLS => "ui_text_width_calls",
    UI_TEXT_WIDTH_CHARS => "ui_text_width_chars",
    UI_TEXT_WIDTH_MISS => "ui_text_width_miss",
    UI_TEXT_WIDTH_US  => "ui_text_width_us",
    SHELL_PRELUDE_US  => "shell_prelude_us",
    SHELL_HEADER_US   => "shell_header_us",
    SHELL_TOOLBAR_US  => "shell_toolbar_us",
    SHELL_DOCK_US     => "shell_dock_us",
    SHELL_STATUS_US   => "shell_status_us",
    CHART_RENDER      => "chart_render",
    CHART_RENDER_US   => "chart_render_us",
    DETACHED_RENDER   => "detached_render",
    DETACHED_RENDER_US => "detached_render_us",
    // The four views AROUND a chart pane, which `chart_render` does not cover: the tab strip, the
    // two stacks that lay panes out, and the root view of an AddToChart window. Each is a separate
    // GPUI view, so each is its own cache entry and its own miss — and a stack re-rendering while
    // its panes do not is a completely different verdict than the reverse.
    //
    // `chart_tabs_render` is the strip of tabs itself. It is the one a drag is most likely to
    // touch without anything else showing it: the strip sits at the edge of the container being
    // resized, so its bounds change on every mouse move even when nothing in it did.
    CHART_TABS_RENDER => "chart_tabs_render",
    CHART_TABS_RENDER_US => "chart_tabs_render_us",
    MAIN_STACK_RENDER => "main_stack_render",
    MAIN_STACK_RENDER_US => "main_stack_render_us",
    ADD_STACK_RENDER  => "add_stack_render",
    ADD_STACK_RENDER_US => "add_stack_render_us",
    CHART_HOST_RENDER => "chart_host_render",
    CHART_HOST_RENDER_US => "chart_host_render_us",
    BACKEND_NOTIFY    => "backend_notify",
    CHART_PREPARE     => "chart_prepare",
    CHART_FRAME       => "chart_frame",
    CHART_FRAME_REQUEST => "chart_frame_request",
    CHART_FRAME_SKIP_NOT_PRESENTABLE => "chart_frame_skip_not_presentable",
    CHART_FRAME_SKIP_IDLE => "chart_frame_skip_idle",
    CHART_GPU_PREPARE => "chart_gpu_prepare",
    // `CHART_PRESENT` counts actual gpu_canvas draw calls. `CHART_CAM_STEP` counts active-pane
    // camera advances that moved at least one pixel during frame decisions. Compare the rates to
    // assess pixel-threshold suppression, while accounting for multiple active panes per present;
    // finer zoom levels normally suppress more subpixel camera advances.
    CHART_PRESENT     => "chart_present",
    // Microseconds per second inside the own pass — every layer, bake and blit of `draw_gpu`, for
    // every chart in every window, summed. Unlike the `*_render_us` family this one is NOT part of
    // the GPUI element tree: it is the chart's own draw, and it runs on the same thread. So it is
    // the counter that says whether a window without a chart stutters because of the charts in the
    // OTHER windows. Divide by `chart_present` for the cost of one canvas draw.
    //
    // It measures the CPU side of the pass — the driver calls that record and submit the work, not
    // the GPU's own execution, which finishes later.
    CHART_PRESENT_US  => "chart_present_us",
    CHART_CAM_STEP    => "chart_cam_step",
    // Per-layer gpu_canvas counters required by the AGENTS.md UI Render Diagnostics contract.
    // The canvas runs outside GPUI view rendering, so each platform backend bumps these counters
    // manually. `*_DRAW` and `*_BLIT` count actual layer operations; `*_BAKE` counts texture-cache
    // rebuilds for cached layers such as combo and order book. Rebuilds should normally follow
    // data or view changes rather than every draw; similar BAKE and DRAW rates indicate poor reuse.
    CHART_BG_DRAW     => "bg_draw",
    CHART_GRID_DRAW   => "grid_draw",
    CHART_CURSOR_DRAW => "cursor_draw",
    CHART_BASE_BAKE   => "base_bake",
    CHART_BASE_BLIT   => "base_blit",
    CHART_COMBO_DRAW  => "combo_draw",
    CHART_COMBO_BAKE  => "combo_bake",
    // A dense full bake draws LOD-reduced rows; `BAKE_INSTANCES` sums the cross instances each
    // full cross bake drew, and `VOLUME_BAKE` counts full rebakes of the separate volume band.
    CHART_COMBO_BAKE_INSTANCES => "combo_bake_instances",
    CHART_COMBO_VOLUME_BAKE => "combo_volume_bake",
    // CPU time, in microseconds, of a frame that ran at least one full bake (volume-scale scan,
    // LOD reduce, upload, draw submit), including the other layer's incremental append in that
    // frame. `CHART_COMBO_LOD_US` is the LOD reduce alone.
    CHART_COMBO_BAKE_US => "combo_bake_us",
    CHART_COMBO_LOD_US => "combo_lod_us",
    // The candle layer draws during each base pass. `UPLOAD_LEN` counts the rows actually shipped
    // after a candle-series revision: a live-edge trade batch ships only the changed tail, a
    // rebuild the whole list. `DRAW_INSTANCES` counts the candle instances submitted, only the
    // ones in view.
    CHART_CANDLE_DRAW => "candle_draw",
    CHART_CANDLE_DRAW_INSTANCES => "candle_draw_instances",
    CHART_CANDLE_UPLOAD_LEN => "candle_upload_len",
    // The bottom volume band is a SECOND draw on the candle layer with its own on/off switch,
    // so it gets its own counter: folded into `candle_draw` a disabled band would be
    // indistinguishable from an enabled one and the reuse comparison would say nothing.
    CHART_CANDLE_VOLUME_DRAW => "candle_volume_draw",
    // The sides band (buy/sell columns) is its own layer with its own buffer: `SIDE_VOLUME_DRAW`
    // counts its base-pass draws and `SIDE_VOLUME_UPLOAD_LEN` the buckets re-shipped, which
    // happens on every history read the way the candle buffer does.
    CHART_SIDE_VOLUME_DRAW => "side_volume_draw",
    CHART_SIDE_VOLUME_UPLOAD_LEN => "side_volume_upload_len",
    // Buckets past the sides buffer's capacity, dropped from its left edge; see `candle_dropped`.
    CHART_SIDE_VOLUME_DROPPED => "side_volume_dropped",
    // Microseconds per second the sides band costs a sync, end to end: the series advance (a
    // seed on the first read: every retained mini-candle plus the ring tail), the rolling
    // resample, the compare against the resident samples and — when they differ — the upload
    // fill and hand-over to the layer. One number rather than the read/upload split the candles
    // keep, because the band's upload is a few thousand 16-byte rows and not worth its own line;
    // `side_volume_upload_len` says how many. Sits on the frame thread like `history_read_us`.
    CHART_SIDE_VOLUME_READ_US => "side_volume_read_us",
    // The horizontal volumes (turnover by price beside the plot) are their own layer too:
    // `HVOL_DRAW` counts its base-pass draws, `HVOL_UPLOAD_LEN` the rows re-shipped — which
    // happens only when the profile's revision moved, on the source's own slow clock (one to
    // five seconds), never per frame — and `HVOL_READ_US` the microseconds per second the read
    // costs a sync, revision compare included. `hvol_upload_len` moving every frame while the
    // chart sits still is the defect this counter exists to show.
    CHART_HVOL_DRAW => "hvol_draw",
    CHART_HVOL_UPLOAD_LEN => "hvol_upload_len",
    // The zone's two standing corner captions, drawn by the text pass: one bump per caption line
    // per present. Zero while `hvol_hide_captions` is on — the only way to see from a log that
    // the switch reached the text pass, since the captions have no layer of their own.
    CHART_HVOL_CAPTION_DRAW => "hvol_caption_draw",
    // Rows past the profile buffer's capacity, dropped from both ends of the price range.
    CHART_HVOL_DROPPED => "hvol_dropped",
    CHART_HVOL_READ_US => "hvol_read_us",
    CHART_HISTORY_RESET_ROWS => "history_reset_rows",
    CHART_HISTORY_RESET_MS => "history_reset_ms",
    // Microseconds per second inside `read_chart_history_into`, over EVERY call — the reset pair
    // above covers only the resetting subset. A non-resetting read still copies the visible window
    // into the automatic-Y price-scan buffer, so without this a change that removes resets reads
    // as free while that copy goes on unmeasured.
    CHART_HISTORY_READ_US => "history_read_us",
    // Microseconds per second spent re-shipping a moved candle series, over BOTH of its phases:
    // building the instance vector and walking it for the bottom volume band (`data_state/market.rs`),
    // and the map-and-copy into the GPU buffer a frame phase later (`chartdx/candles.rs`). Timing
    // only the first would have named the counter after work it never observed — `set` merely parks
    // the vector. Counted apart from `history_read_us`, which measures the moon-core side that
    // PRODUCED the series.
    //
    // Read it against `candle_upload_len`: that counter says how many rows were PRODUCED for
    // upload — it is bumped before the layer applies its capacity cap, so the two diverge by
    // `candle_dropped` exactly when that fires. This one says what they cost. A live trade batch advances the series revision, and the whole
    // composed series is re-shipped on each one — so both numbers scale with the VISIBLE range,
    // and zooming out multiplies them.
    //
    // Part of it is the instance vector's own allocation; see the note at the call site.
    //
    // Two caveats on reading it. Only the DX11 path records the GPU half — `chartdx/candles.rs` is
    // Windows-only — so on macOS and Linux this is the CPU half alone. And a revision superseded
    // before the next frame is counted once on the CPU side and never on the GPU side, because
    // `set` overwrites a vector that was never mapped.
    CHART_CANDLE_UPLOAD_US => "candle_upload_us",
    // Candle instances DROPPED because the series outgrew the layer's window, per second. The
    // layer keeps the newest `CANDLE_WINDOW_CAP` (its DX11 buffer grows toward that with the
    // rows); the chart's left then simply has no candles while the grid and the trades still draw
    // there.
    //
    // Zero in practice since the DX11 buffer grows; anything else means the series outran even
    // that ceiling. It is a RATE, and the whole buffer is
    // re-shipped on every revision, so it reads as "missing candles multiplied by uploads a
    // second": divide by `base_bake` for how many are actually absent from the left edge.
    CHART_CANDLE_DROPPED => "candle_dropped",
    // Durable CLOSED-TRADE history reads started per second — a different subject from the three
    // counters above, which measure the LIVE trade buffer. Each one is an SQLite connection to the
    // report replica, and every chart tile now owns a target, so this is what says whether a detect
    // burst or a report generation turned into a read storm. Read it against the number of open
    // charts: one read per newly shown market is expected, a multiple of that is not.
    CHART_TRADE_HISTORY_READS => "trade_history_reads",
    // Volume-caption reads started per second, and what they cost in microseconds. One read per
    // distinct PERIOD per charted market, throttled to the arbitrage column's clock — so a stack of
    // eight panes on one coin printing one volume block should show about four a second, not
    // thirty-two. `volume_read_us` is the answer to "is the block what made the chart hitch": a
    // period the protocol's own buckets serve costs a struct copy, one the track serves costs a
    // walk over its buckets, and anything longer is walked out of retained aggregates.
    CHART_VOLUME_READS => "volume_reads",
    CHART_VOLUME_READ_US => "volume_read_us",
    CHART_COMBO_UPLOAD_LEN => "combo_upload_len",
    CHART_PRICE_LINE_UPLOAD_LEN => "price_line_upload_len",
    CHART_PRICE_LINE_DRAW_SEGMENTS => "price_line_draw_segments",
    CHART_BOOK_DRAW   => "orderbook_draw",
    CHART_BOOK_BAKE   => "orderbook_bake",
    // Order-book instance rebuilds on the CPU; a pan inside the emitted margin should not count.
    CHART_BOOK_LEVEL_BUILD => "orderbook_level_build",
    // Overlay passes per pane, including empty passes; zones belong to base_bake on every backend.
    CHART_USER_DRAW   => "userdata_draw",
    ORDERS_OBS_FIRE   => "orders_obs_fire",
    ORDERS_OBS_NOTIFY => "orders_obs_notify",
    SHELL_OBS_FIRE    => "shell_obs_fire",
    SHELL_OBS_NOTIFY  => "shell_obs_notify",
    CHART_OBS_FIRE    => "chart_obs_fire",
    CHART_OBS_NOTIFY  => "chart_obs_notify",
    CHART_OPEN_NOTIFY => "chart_open_notify",
    CHART_TTL_NOTIFY  => "chart_ttl_notify",
    CHART_INPUT_NOTIFY => "chart_input_notify",
    // Drag moves whose notify the pacer dropped. Without it, "the drag was cheap" and "there was no
    // drag" print the same near-zero `chart_input_notify` and nothing tells them apart. The two are
    // NOT a partition: the move that ends a gesture is counted here when it is dropped and again in
    // `chart_input_notify` when the release settles it, so the sum runs one high per settled
    // gesture. Read `chart_input_notify` against `shell_render` — one notify repaints the whole
    // window, so those two moving in step is the cost this pacing exists to bound.
    CHART_INPUT_NOTIFY_PACED => "chart_input_notify_paced",
    CHART_CANVAS_NOTIFY => "chart_canvas_notify",
    CHART_MOUSE_MOVE => "chart_mouse_move",
    CHART_MOUSE_MOVE_FAST => "chart_mouse_move_fast",
    CHART_MOUSE_MOVE_ENTITY => "chart_mouse_move_entity",
    CHART_MOUSE_FAST_STOP => "chart_mouse_fast_stop",
    CHART_CURSOR_UPDATE => "chart_cursor_update",
    // Comparison-mode ghost crosshair updates: successful price changes written to sibling charts
    // per second. Each change requests a present, although multiple writes can coalesce before the
    // draw. Compare this with `chart_cursor_update` on the hovered chart.
    CHART_GHOST_UPDATE => "chart_ghost_update",
    // Configured chart captions actually DRAWN per second, summed over every pane, and how many of
    // those had to be re-formatted because their inputs moved.
    //
    // Read them against each other. `chart_caption_draw` divided by `chart_present` is how many
    // caption LINES each frame paints — a wrapped detect line counts once per line — where near
    // zero means the corner is empty, which the drawn picture
    // cannot tell apart from "the pane has nothing to say". `chart_caption_rebuild` is the
    // expensive half: it counts REVISIONS that changed a string, so it must stay orders of
    // magnitude below the draw count. The two moving together means a caption is being rebuilt on
    // every frame — a value formatted below its own printed precision, and a reshape of its
    // retained GPU run each time.
    //
    // One legitimate FLOOR was added in 2026-08: a chart carrying a countdown caption
    // ("До закрытия ТФ", funding) re-formats that pane once per clock step — once a second while a
    // countdown is inside its last hour, once a minute otherwise. Subtract `chart_countdown_tick`
    // before reading the rule above; what is left is the caption cost the rule is about.
    CHART_CAPTION_DRAW => "chart_caption_draw",
    CHART_CAPTION_REBUILD => "chart_caption_rebuild",
    // Panes whose captions were re-formatted by the COUNTDOWN clock rather than by a market
    // revision, per second. It is the floor `chart_caption_rebuild` carries on a chart that prints
    // a countdown, and the only way to tell that floor from a caption genuinely thrashing.
    //
    // Its ceiling is one per active pane per second, and it is reached whenever any drawn countdown
    // is inside its last hour — which for a 1м/5м/30м/1ч timeframe is always. Higher than that
    // means the clock quantum stopped working.
    CHART_COUNTDOWN_TICK => "chart_countdown_tick",
    // Panes whose order-line POSITION AGES (#1402) stepped on the caption clock and asked for a
    // present, per second. Zero on a chart that holds no position or has the switch off; at most
    // one per active pane per second however many of its orders hold one — more than that means
    // the step stopped being per pane. A pane whose aged captions are all off screen re-spells
    // them without counting here, because it raises no present.
    CHART_ORDER_AGE_TICK => "chart_order_age_tick",
    // Auto figures (`chartdx::auto_figures_sync`, driven by `panels::chart::auto_figures`).
    //
    //   * `autofigures_detect` — detector RUNS: a row whose recompute key moved (a candle of its
    //     timeframe closed, its parameters or timeframe changed, the pane switched market) AND that
    //     had bars to run on. A row with none — no source for its timeframe, a cache read that did
    //     not happen, a market with no cache — runs no detector and counts nothing. Summed over
    //     every chart. A Main chart with the four shipped rows legitimately prints 1 every five
    //     minutes (the M5 row), 2 every quarter hour, 3 every hour, 4 every four hours, a burst of 4
    //     on opening a coin and another when its candles arrive, plus at most one per 15 s per row
    //     while the 5-minute cache has not yet filled a just-closed bucket (capped at five minutes
    //     past the close). ANY reading during a mouse storm, a pan or a zoom of a Fixed-timeframe
    //     chart is a defect: nothing on those paths is in the key.
    //   * `autofigures_detect_us` — microseconds whole JOBS took on the background executor: the
    //     shared cache reads, the resample and every detector run of the job, recorded once per
    //     job. Off the UI thread by construction, so this is CPU (and cache-worker wait), not frame
    //     time. It can move while `autofigures_detect` stays 0 — a job whose rows all lacked bars
    //     still paid for its reads.
    //   * `autofigures_lines` — auto-figure lines emitted into the userdata buffers per second. It
    //     moves with every userdata REBUILD of a pane that shows auto figures (an order revision or
    //     an order-line hover rebuilds the whole layer, auto lines included) and with every redraw
    //     of the auto segment alone (the price pass, when a price change moved which lines are
    //     drawn, their side or their events), so it reads as "rebuilds × lines": a steady rate on a
    //     quiet chart means something rebuilds the layer without cause. It never moves on a frame
    //     that rebuilds nothing.
    //   * `autofigures_events` — lines whose events (approach, squeeze, breakout, false break,
    //     bounce) were derived: a publication, and the price pass on every PRICE CHANGE of a pane
    //     showing auto lines — kept lines × price changes. It must stay flat through a mouse
    //     storm, a pan or a zoom at an unchanged price: those reach the pass only as a camera sync,
    //     which its price gate turns away.
    AUTOFIGURES_DETECT => "autofigures_detect",
    AUTOFIGURES_DETECT_US => "autofigures_detect_us",
    AUTOFIGURES_LINES => "autofigures_lines",
    AUTOFIGURES_EVENTS => "autofigures_events",
    // The Screener's Levels grid (`screener::level`) and the mini charts it is made of. Every
    // `level_*` is legitimately 0 while the tab is hidden or the window closed, `level_topup` on a
    // grid that has been open for a while too.
    //
    //   * `level_scan` — rankings finished: one a minute while the tab is on screen, one in fifteen
    //     seconds while `level_pool_topup` brings history, one more per change of what it shows or of
    //     the connected exchanges, and one in five seconds while the exchanges offer nothing yet.
    //   * `level_scan_markets` — markets read and scanned for them, one per exchange and market
    //     that passed the volume floor: none for a sort that reads no level on a fixed timeframe,
    //     unless coins are picked by an event, which reads them all.
    //   * `level_scan_us` — microseconds of those slices on the background executor, the wait on
    //     the kline-cache worker included.
    //   * `level_cell_render` — cells that built their elements. One per cell and second at most
    //     from the live price, plus the pointer's own on the cell it is over; all cells at once
    //     every second means the page repaints instead of the cell.
    //   * `mini_chart_picture` — pictures a mini chart built, wherever it stands. Read it beside
    //     `level_cell_render`: a cell repainted without a change must build none.
    //   * `level_topup` — history requests queued for the grid's cells: a burst on opening, one per
    //     coin and timeframe that has a hole, and 0 from then on, but for a coin new to the grid, for
    //     a minute chart back on screen after its trades left memory, and for what the service had no
    //     room for or gave up on.
    //   * `level_pool_topup` — the same for the coins the grid chooses from: one a second at most,
    //     for some minutes after a first opening, and 0 from then on, but for a coin new among the
    //     most volatile ones and for the hours the terminal was closed. Always 0 when all coins are
    //     chosen from.
    //   * `level_minutes_us` — microseconds of putting one-minute bars together from the trades in
    //     memory, for the ranking and the cells: part of `level_scan_us` where it is the ranking's.
    //   * `backtest_strip_render` / `backtest_strip_picture` — the strip under the Backtest page's
    //     chart: how often it is repainted (with the page, by a drag, and when the pointer enters or
    //     leaves a notch), and how often its still picture is built (new content, size or theme
    //     alone). Both 0 while nothing is touched.
    //   * `backtest_hours_picture` — how often the profit strip under that page's list is built: new
    //     figures, size or theme alone, some four times a second while a count runs.
    BACKTEST_STRIP_RENDER => "backtest_strip_render",
    BACKTEST_STRIP_PICTURE => "backtest_strip_picture",
    BACKTEST_HOURS_PICTURE => "backtest_hours_picture",
    LEVEL_SCAN => "level_scan",
    LEVEL_SCAN_MARKETS => "level_scan_markets",
    LEVEL_SCAN_US => "level_scan_us",
    LEVEL_CELL_RENDER => "level_cell_render",
    MINI_CHART_PICTURE => "mini_chart_picture",
    LEVEL_TOPUP => "level_topup",
    LEVEL_POOL_TOPUP => "level_pool_topup",
    LEVEL_MINUTES_US => "level_minutes_us",
    FIRETEST_MOUSE_SENT => "firetest_mouse_sent",
    FIRETEST_MOUSE_POST_FAIL => "firetest_mouse_post_fail",
    FIRETEST_TEXT_DRAW => "firetest_text_draw",
    FIRETEST_TEXT_COLD => "firetest_text_cold",
    // Visible retained labels submitted successfully, including frames that reuse the text cache.
    FIRETEST_TEXT_VISIBLE => "firetest_text_visible",
    // Background CPU investigation counters added in 2026-07. Each rate shows which path wakes
    // without changed input; the diagnostic line also records CPU, window count, and chart count
    // so the log identifies what was open and ticking during a CPU increase.
    // The header clock has one roughly 1 Hz timer per Shell window, so its rate approximates the
    // number of open Shell windows.
    CLOCK_NOTIFY => "clock_notify",
    // Asset snapshots collected by feed threads, measured as the summed `assets_rev` delta across
    // all cores. A positive rate while the Assets window is closed indicates work without a UI
    // consumer.
    ASSETS_APPLY => "assets_apply",
    // Assets-window renders; a positive rate means the window is open and redrawing.
    ASSETS_RENDER => "assets_render",
    ASSETS_RENDER_US => "assets_render_us",
    // Full rebuilds of the Assets caches (every scoped core's rows, the sort, the footer, the
    // wallets and the idle marks) and their cost. A rate near the 4 Hz gate cap on a quiet account
    // means one core's balance publish rebuilds every core's rows.
    ASSETS_REBUILD => "assets_rebuild",
    ASSETS_REBUILD_US => "assets_rebuild_us",
    // The remaining home-strip dock panels — Report, Alerts, CoreStatus — plus Detects, which is
    // docked-only. Each had no counter at all until 2026-08, which meant a bottom strip carrying
    // them had a blind spot exactly where a resize drag does its work: the panel beside the
    // splitter is the one that re-renders, and until it had a counter it could not be named.
    REPORT_RENDER => "report_render",
    REPORT_RENDER_US => "report_render_us",
    ALERTS_RENDER => "alerts_render",
    ALERTS_RENDER_US => "alerts_render_us",
    CORE_STATUS_RENDER => "core_status_render",
    CORE_STATUS_RENDER_US => "core_status_render_us",
    DETECTS_RENDER => "detects_render",
    DETECTS_RENDER_US => "detects_render_us",
    // Screener rebuilds, each a full pass over all markets; a positive rate means it is open.
    SCREENER_REBUILD => "screener_rebuild",
    // Actual core-detect scans in `play_detect_sounds`, after its `detects_rev` gate. Counting before
    // that gate would show the feed-drain wake rate of roughly 250 Hz; this counts only revisions.
    DETECT_SCAN => "detect_scan",
    // `sync_orders_from_backend_notify` calls from chart-panel observers, multiplied by the number
    // of open charts observing each backend notification.
    CHART_ORDER_SYNC => "chart_order_sync",
    // Self-rearming roughly 1 Hz chart-stack compaction timers, one per non-empty Add/Custom stack.
    COMPACT_TICK => "compact_tick",
    // Log panel. An open Log tab used to re-read and re-parse its whole source on every backend
    // revision — whether or not a single row survived the errors-only filter — and nothing here
    // could see it: the panel works inside `render`, so it moved no counter and the cost surfaced
    // only as process CPU, mixed in with the charts.
    //
    // ALL of these are process-wide sums over every ACTIVE Log panel — the dock tab plus each
    // detached and group window — so three open panels triple the event rates. A panel behind
    // another dock tab is inactive and contributes nothing, which is the intended zero.
    //
    // None of them measures milliseconds except `log_ingest_us`; the rest are frequencies and
    // volumes. Read them as a set:
    //
    //   * `log_render` — panel renders, the same way `orders_render` and `news_render` read. Without
    //     it a per-frame cost inside the element tree is indistinguishable from a per-revision one.
    //   * `log_pull` — calls that reached the incremental read. NOT comparable to `backend_notify`:
    //     that one is a 250 ms-throttled whole-backend notify, while this fires only when the
    //     SELECTED source's signature moved, so a quiet source under a busy backend correctly prints
    //     `log_pull=0 backend_notify=4`.
    //   * `log_lines_parsed` — lines turned into rows. In the steady state this equals the rate the
    //     cores are writing at; a burst up to the 5000-row view limit is legitimate whenever
    //     `log_reload` moved in the same sample. A batch bigger than the buffer cap is truncated
    //     before parsing, so on a catch-up this reports rows KEPT, not lines the feed handed over.
    //   * `log_rows_filtered` — rows put through the filter predicate. Together with
    //     `log_lines_parsed` this is the pass/fail pair: an arrival filters the new rows plus, when a
    //     row landed out of order, the tail after it, so the two should stay the same order of
    //     magnitude. Thousands against tens is a whole-buffer pass — legitimate if `log_refilter`
    //     moved too (that is a keystroke), a regression if it did not.
    //   * `log_rows_evicted` — rows dropped past the cap. Tracks the arrival rate once the buffer is
    //     full, which is the ordinary state; it deliberately does NOT count the rows that stayed,
    //     because that number would sit at the cap forever and read as a fault in the correct state.
    //   * `log_refilter` — whole-buffer filter passes, one per keystroke in the search box or
    //     toggled filter, so typing legitimately prints several per sample. Any of these while
    //     nobody is touching the panel is a defect: no revision path reaches it.
    //   * `log_reload` — full source re-reads, which re-parse everything they read. Legitimate on
    //     the first load of a tab, a source or file change, an exchange losing a member, a selected
    //     core leaving the store, and a core added, removed or renamed — so a handful in a row while
    //     the user clicks around is normal. A steady rate with nobody clicking means something
    //     forces a reload per revision and the incremental path is dead.
    //   * `log_work_us` — microseconds per second spent on the panel's revision path: resolving the
    //     source list, reading the cursors, parsing, filtering and evicting, plus a full re-read when
    //     one happens. The direct answer to "what does an open Log tab cost", and the only one here
    //     a time regression cannot hide from. It excludes the element tree — that is `log_render`.
    LOG_RENDER => "log_render",
    LOG_RENDER_US => "log_render_us",
    LOG_PULL => "log_pull",
    LOG_LINES_PARSED => "log_lines_parsed",
    LOG_ROWS_FILTERED => "log_rows_filtered",
    LOG_ROWS_EVICTED => "log_rows_evicted",
    LOG_REFILTER => "log_refilter",
    LOG_RELOAD => "log_reload",
    LOG_WORK_US => "log_work_us",
    // Strategies window. Its cost is invisible from the outside for the same reason the Log panel's
    // was: everything happens inside `render`, so the only symptom is process CPU. Two different
    // repaints reach this window and they cost wildly different amounts, which is why they are
    // counted apart:
    //
    //   * `strat_render` — whole-window renders of `StrategiesView`. EVERY one of these rebuilds the
    //     tree adapter, the versions pane, the schema sections and the parameter model from scratch.
    //     A mouse press refreshes the window unconditionally (GPUI `div.rs` arms `window.refresh()`
    //     on mouse-down), and a backend revision notifies it, so a few per second while the user
    //     works is expected; a steady rate with nobody touching the window is not.
    //   * `strat_row_render` — individual tree ROW renders, driven by MoonTree's own repaint. Hover
    //     moves between rows notify the tree state only, so these can run hot while `strat_render`
    //     stays flat. Divide by the number of visible rows (roughly the tree's height in rows) to
    //     read it as a tree repaint rate. This is the counter that says whether moving the mouse
    //     costs the whole window or just the list.
    //   * `strat_tree_us` — microseconds per second on the tree adapter, covering BOTH the cache
    //     signature every frame pays and the rebuild only a miss does. Divide by `strat_render` for
    //     the per-frame cost, and read it together with `strat_tree_build` below.
    //   * `strat_tree_build` — actual rebuilds, i.e. cache MISSES. `strat_tree_build / strat_render`
    //     is the miss rate: near 1 means the cache never helps and some input churns every frame,
    //     which is a defect in the signature rather than in the tree. Data changes at most a few
    //     times a second, so a mouse sweep should show a handful of builds against ~85 renders.
    //   * `strat_tree_nodes` — nodes put into the side map per second, counted ONLY on a rebuild.
    //     Divided by `strat_tree_build` (not by `strat_render`) it gives the visible node count,
    //     which is what makes the rebuild cost interpretable: 400 µs over 3000 expanded rows is a
    //     different verdict than 400 µs over 12.
    //   * `strat_tree_push` — forest pushes actually handed to MoonTree, after the shape-signature
    //     gate. Each one deep-clones the item forest twice inside MoonTree, so this should stay near
    //     zero while only data changes; tracking `strat_render` means the gate is defeated.
    //
    // The remaining four split the element tree by pane, because the first measurement showed the
    // panes costing three times what the tree adapter does — and a single figure for "the panes"
    // cannot say which of them to fix. Together they account for everything after the adapter:
    //
    //   * `strat_sig_store` / `strat_sig_view` — which HALF of the tree signature moved on a miss:
    //     the cores (strategy snapshots, open-order counts) or the user (filter, expansion,
    //     selection, staging). They answer the only question a bare miss rate raises. `store`
    //     climbing while nobody touches the window means an input churns faster than the tree it
    //     describes actually changes — a signature defect, not a data one.
    //   * `strat_versions_us` — the versions pane plus the gated deleted/version cache checks that
    //     run just before it.
    //   * `strat_treepane_us` — the LEFT pane: its own element tree (search box, kind and direction
    //     combos, the create dropdown and the action bar) PLUS the cache lookup that now feeds it.
    //     Read it with `strat_pane_build` beside it, or a rise is unattributable — the two costs
    //     inside this one number move for opposite reasons.
    //   * `strat_pane_build` — left-pane derivations actually rebuilt, i.e. cache misses: the kinds
    //     list, the Start/Stop plan and the footer label measurement, so at most three per frame.
    //     Read against `strat_render`: a hover sweep should hold this near zero while renders run at
    //     monitor rate. The two climbing together means a key churns per frame, and the cost above
    //     is the old per-frame walk back under a new name.
    //   * `strat_sections_us` / `strat_params_us` — the schema-section list and the parameter rows.
    //   * `strat_dist_us` — the "WL distribution" tab, built instead of the three panes above
    //     while it is open. `strat_dist_build` counts its model REBUILDS: a hover sweep should
    //     hold it at zero, and it legitimately moves only when a selected strategy's list, the
    //     row order, a row's catalog revision or the quote its core trades in changes.
    //   * `strat_model_us` — the COMPUTED half of those two: dependency values and the parameter
    //     model, both of which are pure functions of the selection and could be cached the way the
    //     tree is. The two above are then the element trees, which cannot: GPUI only reuses a view
    //     it was told to cache, and these panes are functions returning elements, not views. So
    //     this split is the go/no-go for caching them — a large `strat_model_us` is worth a cache,
    //     a small one means the cost is in element construction and only a real view would help.
    // The Settings window's own render rate, and how much of the Connections tab each of those
    // renders pays for. A wheel notch over a scrolling GPUI div ends in `cx.notify(current_view)`,
    // so `settings_render` tracks the wheel rate rather than any data change -- it is the
    // MULTIPLIER, not the problem.
    //
    // The number to read is `settings_conn_row_build / settings_conn_tab_build`: CORE ROWS BUILT
    // PER TAB RENDER. Unvirtualized that equals the configured core count whatever is on screen,
    // so at 56 cores it reads 56 and grows with the account; virtualized it holds near the number
    // of rows the viewport can show and stops growing. A ratio that climbs back toward the core
    // count means the list stopped virtualizing.
    SETTINGS_RENDER => "settings_render",
    SETTINGS_CONN_TAB_BUILD => "settings_conn_tab_build",
    SETTINGS_CONN_ROW_BUILD => "settings_conn_row_build",
    STRAT_RENDER => "strat_render",
    STRAT_ROW_RENDER => "strat_row_render",
    STRAT_TREE_US => "strat_tree_us",
    STRAT_TREE_BUILD => "strat_tree_build",
    STRAT_TREE_NODES => "strat_tree_nodes",
    STRAT_TREE_PUSH => "strat_tree_push",
    STRAT_SIG_STORE => "strat_sig_store",
    STRAT_SIG_VIEW => "strat_sig_view",
    STRAT_VERSIONS_US => "strat_versions_us",
    STRAT_TREEPANE_US => "strat_treepane_us",
    STRAT_PANE_BUILD => "strat_pane_build",
    STRAT_SECTIONS_US => "strat_sections_us",
    STRAT_PARAMS_US => "strat_params_us",
    STRAT_DIST_US => "strat_dist_us",
    STRAT_DIST_BUILD => "strat_dist_build",
    STRAT_MODEL_US => "strat_model_us",
    // The "Triggers" tab. `strat_trigger_map_build` counts per-core trigger-key maps rebuilt: it
    // moves only when a core's strategies or schema revision moves, so a steady count while the
    // tab is merely repainted (hover, report commits) is the claim being checked.
    // `strat_triggers_us` is the tab's element tree, as `strat_dist_us` is the distribution's.
    STRAT_TRIGGER_MAP_BUILD => "strat_trigger_map_build",
    STRAT_TRIGGERS_US => "strat_triggers_us",
    // The crowd statistics on an empty Main. Six counters, because the surface makes six
    // different claims — three about its own cost, two about the wire, one about the rule — and
    // each has to be readable on its own:
    //
    //   * `crowd_tick` — the once-a-second drain of the feed and ageing of the rolling minute.
    //     It belongs to the shared service, so it sits at exactly 1 while ANYTHING is being read —
    //     a table shown, or the rule switched on. A two means a second chain outlived the one that
    //     started it. It does NOT stop the instant the last switch goes off: the service keeps
    //     ticking for a minute and a half afterwards with `crowd_trades` at zero, emptying the
    //     channel the stopping threads still write into (`crowd::service::DRAIN_AFTER`). A one that
    //     is still there after that is a lease nobody released.
    //   * `crowd_render` — actual repaints. The claim being checked is "a still board costs
    //     nothing": on a quiet market this must stay at or below `crowd_tick`, and it may rise to
    //     about twelve a second only while rows are sliding, fading or lit. A steady twelve with
    //     nothing moving is the defect this counter exists to expose.
    //   * `crowd_render_us` — microseconds per second building that element tree, comparable with
    //     every other `*_render_us` here.
    //   * `crowd_trades` — trades taken off the wire and counted into the minute, so a table that
    //     is empty because the market is quiet can be told apart from one that is empty because
    //     the socket died: the second reads zero here while `crowd_tick` keeps ticking.
    //   * `crowd_detect` — coins the rule announced. It is the ONE thing here that wakes the
    //     Detects panel, so a number far above a few an hour means the rule is flapping across its
    //     threshold rather than reporting crossings.
    //   * `crowd_boards` — day boards REPLACED by a fresh answer from the service. It is polled
    //     about once a minute, so this should read 1 roughly once a minute while either day table
    //     is shown, and it is the only way to tell a board that is frozen from a market that is
    //     quiet: the tables hold the last good answer on purpose, so a poller that died looks
    //     exactly like a service that has nothing new to say.
    CROWD_TICK => "crowd_tick",
    CROWD_TRADES => "crowd_trades",
    CROWD_DETECT => "crowd_detect",
    CROWD_BOARDS => "crowd_boards",
    CROWD_RENDER => "crowd_render",
    CROWD_RENDER_US => "crowd_render_us",
);

/// Starts a stopwatch, but only when diagnostics are on.
///
/// Lazy on purpose: an ordinary run pays one relaxed atomic load and never reads the clock.
pub fn timer() -> Option<std::time::Instant> {
    is_enabled().then(std::time::Instant::now)
}

/// Adds a stopwatch's elapsed time to a microsecond counter.
pub fn record_us(counter: &AtomicU64, timer: Option<std::time::Instant>) {
    if let Some(timer) = timer {
        bump_by(counter, timer.elapsed().as_micros() as u64);
    }
}

/// A stopwatch that records itself when it goes out of scope.
///
/// For a function whose body IS the measurement — a `render` that returns the element tree it
/// spent its time building. The tail expression is evaluated before locals are dropped, so a
/// `let _t = scope(...)` on the first line covers the whole body including the returned tree,
/// without the call having to find every `return` and `?` on the way out.
pub struct Scope(&'static AtomicU64, Option<std::time::Instant>);

impl Drop for Scope {
    fn drop(&mut self) {
        record_us(self.0, self.1);
    }
}

/// Starts a [`Scope`] stopwatch on `counter`. Inert, and reads no clock, while diagnostics are off.
pub fn scope(counter: &'static AtomicU64) -> Scope {
    Scope(counter, timer())
}

/// A [`Scope`] that also counts the runs which took longer than a threshold.
///
/// A sum answers "what does this cost per second" and hides the shape completely: ten runs of 2 ms
/// and one run of 20 ms print the same total, and only the second one is a visible stutter. This
/// counts the outliers so the two can be told apart.
pub struct ScopeSlow {
    total: &'static AtomicU64,
    slow: &'static AtomicU64,
    threshold_us: u64,
    started: Option<std::time::Instant>,
}

impl Drop for ScopeSlow {
    fn drop(&mut self) {
        if let Some(started) = self.started {
            let us = started.elapsed().as_micros() as u64;
            bump_by(self.total, us);
            if us >= self.threshold_us {
                bump(self.slow);
            }
        }
    }
}

/// Starts a [`ScopeSlow`] stopwatch. Inert, and reads no clock, while diagnostics are off.
pub fn scope_slow(
    total: &'static AtomicU64,
    slow: &'static AtomicU64,
    threshold_us: u64,
) -> ScopeSlow {
    ScopeSlow {
        total,
        slow,
        threshold_us,
        started: timer(),
    }
}

/// Worst gap between two consecutive window repaints seen since the last sample, in microseconds.
///
/// Kept out of the counter table on purpose: [`take_sample`] converts every counter to a rate by
/// dividing by the elapsed interval, which would turn a maximum into a meaningless number. It rides
/// the diagnostic line's context string instead, beside CPU and the window count.
static FRAME_GAP_MAX_US: AtomicU64 = AtomicU64::new(0);

/// Offer one repaint gap to the running maximum.
pub fn note_frame_gap_us(us: u64) {
    if enabled() {
        FRAME_GAP_MAX_US.fetch_max(us, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Worst single `Window::draw`, and worst first-invalidation-to-drawn latency, of the interval.
///
/// Out of the counter table for the same reason as [`FRAME_GAP_MAX_US`]: these are maxima, and
/// [`take_sample`] would divide them by the interval.
static FRAME_DRAW_MAX_US: AtomicU64 = AtomicU64::new(0);
static FRAME_LATENCY_MAX_US: AtomicU64 = AtomicU64::new(0);

/// Fold one window draw, as GPUI timed it, into the frame counters.
///
/// `dirty_to_draw` is `None` for a frame whose first invalidation happened before tracing was
/// switched on; such a frame still counts toward the draw figures, which do not depend on it.
pub fn note_frame_draw(draw: std::time::Duration, dirty_to_draw: Option<std::time::Duration>) {
    let us = draw.as_micros() as u64;
    bump(&FRAME_DRAWS);
    bump_by(&FRAME_DRAW_US, us);
    if us >= 20_000 {
        bump(&FRAME_DRAW_SLOW);
    }
    if enabled() {
        FRAME_DRAW_MAX_US.fetch_max(us, std::sync::atomic::Ordering::Relaxed);
        if let Some(latency) = dirty_to_draw {
            FRAME_LATENCY_MAX_US.fetch_max(
                latency.as_micros() as u64,
                std::sync::atomic::Ordering::Relaxed,
            );
        }
    }
}

/// Take and reset the worst single draw of the interval, in milliseconds.
pub fn take_frame_draw_max_ms() -> f64 {
    FRAME_DRAW_MAX_US.swap(0, std::sync::atomic::Ordering::Relaxed) as f64 / 1000.0
}

/// Take and reset the worst invalidation-to-drawn latency of the interval, in milliseconds.
pub fn take_frame_latency_max_ms() -> f64 {
    FRAME_LATENCY_MAX_US.swap(0, std::sync::atomic::Ordering::Relaxed) as f64 / 1000.0
}

/// Take and reset the worst repaint gap of the interval, in milliseconds.
///
/// Only means anything while something is DRIVING the window: an idle window repaints about once a
/// second, so at rest this reports roughly a thousand and says nothing. Read it against
/// `shell_render` — at fifty repaints a second, a maximum of eighty milliseconds is one visible
/// hitch and names its size, which `shell_frame_stall` can only count.
pub fn take_frame_gap_max_ms() -> f64 {
    FRAME_GAP_MAX_US.swap(0, std::sync::atomic::Ordering::Relaxed) as f64 / 1000.0
}

#[derive(Clone, Debug)]
pub struct DiagRate {
    pub label: &'static str,
    pub hz: f64,
}

static FORCE_ON: AtomicBool = AtomicBool::new(false);
static GPU_FRAME_US_SUM: AtomicU64 = AtomicU64::new(0);
static GPU_FRAME_COUNT: AtomicU64 = AtomicU64::new(0);

/// Return whether render diagnostics are on.
///
/// Two ways in: [`force_enable`], used by FireTest, which cannot be turned off again for the life
/// of the run; and `channels.render` in `cfg/diagnostics.toml` (or `MOON_RENDER_DIAG`), which is
/// live and can be flipped either way while the terminal runs. Without either, counters and
/// `logs/render_diag.log` stay inactive in every build profile. This cannot use
/// `cfg(debug_assertions)` because the development profile disables debug assertions to avoid the
/// DX12 validation layer.
fn enabled() -> bool {
    FORCE_ON.load(std::sync::atomic::Ordering::Relaxed) || moon_core::diagnostics::render()
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn is_enabled() -> bool {
    enabled()
}

pub fn force_enable() {
    FORCE_ON.store(true, std::sync::atomic::Ordering::Relaxed);
}

#[inline]
pub fn bump(c: &AtomicU64) {
    if enabled() {
        c.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

#[inline]
pub fn bump_by(c: &AtomicU64, n: u64) {
    if enabled() && n > 0 {
        c.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Snapshot manual counters and GPUI's actual view renders, returning their rates in hertz.
///
/// Returns `None` while render diagnostics are off — see [`enabled`].
pub fn take_sample(elapsed_ms: f64, cx: &mut gpui::App) -> Option<Vec<DiagRate>> {
    let enabled = enabled();
    cx.set_view_render_tracking(enabled);
    if !enabled {
        return None;
    }
    let mut snap = snapshot_and_reset();
    let mut views = cx.take_view_render_counts();
    views.sort_unstable_by_key(|(name, _)| *name);
    snap.extend(views);
    let hz = |c: u64| c as f64 * 1000.0 / elapsed_ms.max(1.0);
    Some(
        snap.into_iter()
            .map(|(label, count)| DiagRate {
                label,
                hz: hz(count),
            })
            .collect(),
    )
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn record_gpu_frame_ms(ms: f64) {
    if !enabled() || !ms.is_finite() || ms <= 0.0 {
        return;
    }
    let us = (ms * 1000.0).round().clamp(1.0, u64::MAX as f64) as u64;
    GPU_FRAME_US_SUM.fetch_add(us, std::sync::atomic::Ordering::Relaxed);
    GPU_FRAME_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

pub fn take_gpu_frame_ms() -> f64 {
    let sum = GPU_FRAME_US_SUM.swap(0, std::sync::atomic::Ordering::Relaxed);
    let count = GPU_FRAME_COUNT.swap(0, std::sync::atomic::Ordering::Relaxed);
    if count == 0 {
        0.0
    } else {
        sum as f64 / count as f64 / 1000.0
    }
}

pub fn format_sample(elapsed_ms: f64, sample: &[DiagRate]) -> String {
    let mut line = format!("[diag {:.0}ms]", elapsed_ms);
    for rate in sample {
        line.push_str(&format!(" {}={:.0}", rate.label, rate.hz));
    }
    line
}

/// Write a sample to the application log and append it to `logs/render_diag.log` when possible.
///
/// `ctx` describes the sampling moment, including process/system CPU and open window/chart counts.
/// It is inserted after the diagnostic prefix so the log shows what was open at the measured load.
pub fn write_sample(elapsed_ms: f64, sample: &[DiagRate], ctx: &str) {
    let mut line = format_sample(elapsed_ms, sample);
    if !ctx.is_empty() {
        let head_end = line.find(']').map(|i| i + 1).unwrap_or(0);
        line.insert_str(head_end, &format!(" {ctx}"));
    }
    log::info!("{line}");
    moon_core::diagnostics::channel_line("render_diag.log", &line);
}
