// moon-core's db/trade_meta/tests.rs uses include! with a relative path to this file.
// Update that path if this file moves or is renamed.

/// The comment shape the core actually writes: one detect line, then its own health.
///
/// Transcribed from a live replica (a `Hook` strategy, 2026-08), CRLF included, because the tail is
/// what this module exists to drop and a hand-written approximation would not have it.
const REAL_COMMENT: &str = concat!(
    " <HookTest1>Hook Short Depth: 2.47% R: 120% d: 2.35%  (High: 0.019788  Min: 0.020276",
    "  Max: 0.019692  [AbsHigh: 0.019687 Drop: 20.80%] VolK: 19.47) InitialPrice: 0.020301\r\n",
    " CPU: Bot 3 (Avg: 2) Sys: 6  AppLatency: 0.0 sec  API Req: 3 / 600   API Orders: 0 / 5000\r\n",
    "Latency: 46 / 57  Ping: 404 / 113",
);
