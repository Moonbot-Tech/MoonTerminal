// Every timing, size and threshold of the chart engine, in one place.
//
// Owns: the constants.
// Exports: the constants.
// Must not: hold anything mutable.

// ---------- Tick charts: a closed trade's tape and an open position's live stream ----------

export const CHART_POLL_MS = 500;

export const CHART_SLOW_POLL_MS = 1000;

// The Chart tab's live push channel (GET /api/live, see liveStream): while it is up the
// prints come over it as the host gets them, and the poll only refreshes the slower fields
// (order lines, positions, deals, the session) this often.
export const STREAM_POLL_MS = 2000;

// A dropped socket is opened again after these waits, the last one repeated.
export const STREAM_RETRY_MS = [1000, 2000, 4000, 8000, 15000, 30000];

// An open socket the host has not admitted by then is given up and tried again.
export const STREAM_READY_MS = 10000;

// Nothing heard for this long (the host sends a heartbeat every 20 s) means a dead socket.
export const STREAM_SILENCE_MS = 50000;

// Close codes the host means for good: a malformed hello, a launch that is no credential, a
// refused chat, a market it may not read. The poll then shows the same refusal.
export const STREAM_FINAL_CODES = { 4400: true, 4401: true, 4403: true, 4404: true };

// A following tape moves its live edge at least this rarely apart, one pixel per step.
export const STREAM_GLIDE_MIN_MS = 100;

export const CHART_CLOSING_TRIES = 30;

export const CHART_LOAD_TRIES = 20;

export const CHART_LOAD_WAIT_MS = 1500;

// A source catching up is asked again this rarely, for as long as the sheet stays open.
export const CHART_CATCHUP_MS = 10000;

// Busy, timeout and network answers retried on the sheet's cadence before the error box.
export const CHART_TRANSIENT_TRIES = 3;

// The live ring: at most this many prints, none older than 15 minutes.
export const LIVE_RING = 4000;

export const LIVE_KEEP_MS = 900000;

export const LIVE_MAX_SPAN_MS = 960000;

// The tick chart's minute history (`/api/coin/history`): asked again this often, sooner while
// the host still fetches minutes from the venue, once at once when the tape outruns it
// (historyOutrun), and after a failed read; while it is held the tape may be zoomed out over
// the two hours it spans.
export const HISTORY_REFRESH_MS = 60000;

export const HISTORY_PENDING_MS = 3000;

export const HISTORY_RETRY_MS = 30000;

export const HISTORY_MAX_SPAN_MS = 7200000;

export const CHART_MIN_SPAN_MS = 3000;

// A finger held this long without panning becomes a crosshair that follows it.
export const CHART_HOLD_MS = 380;

// A held finger this close to one of the chat's own lines picks the line up.
export const CHART_LINE_REACH_PX = 16;

// A picked-up line follows the finger only after it has travelled this far vertically.
export const CHART_DRAG_START_PX = 8;

// Two taps this close in time and place are a double tap (view home).
export const CHART_DOUBLE_TAP_MS = 320;

export const CHART_DOUBLE_TAP_PX = 28;

// The live chart's default price window, as the terminal chart opens: 10 % of the price.
export const LIVE_SCALE_SHARE = 0.10;

export const CHART_AXIS_W = 58;

export const CHART_VOL_H = 44;

// A Chart tab canvas (`shortVolume`) shorter than this draws no volume band, giving its 44 px
// to the price: below it the five side buttons (5 x 32 px), the time axis and the band would
// leave the prices under 60 % of the canvas (a phone held sideways, Telegram's half-height
// sheet). The sheets' charts have no side buttons and keep their band at their fixed 300 px.
export const CHART_VOL_MIN_CANVAS_H = 340;

// The order book column at the chart's right edge, as moon-mobile sizes it: 13 % of the
// width within 60-150 px, never more than 30 %.
export const BOOK_W_SHARE = 0.13;

export const BOOK_W_MIN = 60;

export const BOOK_W_MAX = 150;

export const BOOK_W_CAP = 0.3;

// A finger this close to a book level's row picks that level's own price.
export const BOOK_SNAP_PX = 5;

// A book the host last saw change longer ago than this is drawn dimmed, and an order picked
// on it gets the price under the finger rather than a level's.
export const BOOK_STALE_MS = 10000;

// Two fingers further apart than this along an axis stretch that axis (moon-mobile's 40 dp).
export const PINCH_MIN_PX = 40;

// Two fingers that land and lift within this and barely move are a two-finger tap.
export const TWO_TAP_MS = 400;

// A fixed price scale stays within these percentages of the price.
export const SCALE_MIN_PCT = 0.05;

export const SCALE_MAX_PCT = 2000;

// The dynamic grid's lines are about this far apart (moon-mobile's 46 dp rows).
export const GRID_ROW_PX = 46;

// The static grid is the terminal's (`GRID_N_VERT` / `GRID_N_HORIZ` in
// crates/moon-ui-gpui/src/chartdx/hits.rs): the plot cut into 60 columns and 10 rows that stay
// where they are on the screen while the chart pans and zooms under them.
export const GRID_COLS = 60;

export const GRID_ROWS = 10;

// Brightness levels (dim, normal, bright, contrast). The static grid takes them as multiples
// of the terminal's own grid brightness, `--grid-share` in css/tokens.css (from /theme.css), so "normal" is the
// terminal's grid; the dynamic grid keeps moon-mobile's shares of the way from the background
// to the text colour, as a user who chose it has always seen it.
export const GRID_GAIN = [0.5, 1, 5 / 3, 2.5];

export const GRID_SHARE = [0.06, 0.12, 0.20, 0.30];

// A price moved by a finger returns to the centre this long after the finger lifts.
export const CENTER_HOLD_MS = 5000;

// The terminal chart's own view rules (crates/moon-chart/src/view.rs, chartdx/input.rs), with
// its logical pixels read as CSS pixels. The live edge (now) stands this share of the window in
// from the plot's right edge (DEFAULT_RIGHT_MARGIN_FRAC).
export const LIVE_RIGHT_MARGIN = 0.10;

// A pan or zoom whose live edge lands this close to now rejoins live: a share of the plot's
// width, never under the floor (LIVE_REJOIN_FRAC, LIVE_REJOIN_MIN_PX).
export const LIVE_REJOIN_FRAC = 0.05;

export const LIVE_REJOIN_MIN_PX = 40;

// A drag on a live chart lets go of the live edge only as a flick toward history: this fast
// (px per ms) over a window never shorter than LIVE_BREAK_WINDOW_MS, and carried this far past
// the rejoin radius. A slower drag moves the price and leaves time on the live edge.
export const LIVE_BREAK_SPEED = 1.9;

export const LIVE_BREAK_WINDOW_MS = 50;

export const LIVE_BREAK_HYSTERESIS_PX = 16;

// A chart a pan or zoom took off the live edge returns to it after this long with no other
// pan, zoom or price drag (AUTO_RESUME_LIVE_MS).
export const LIVE_IDLE_RETURN_MS = 180000;

// One wheel notch doubles or halves the time window; a trackpad's pixels do it per this many.
// A notch is 3 lines, or a `wheelDeltaY` step of 120; at most 8 count per event. Shift or
// Alt pans this many px per notch instead.
export const WHEEL_PX_PER_2X = 300;

export const WHEEL_LINES_PER_NOTCH = 3;

export const WHEEL_DELTA_PER_NOTCH = 120;

export const WHEEL_MAX_NOTCHES = 8;

export const WHEEL_PAN_PX_PER_NOTCH = 60;

// A desktop trackpad pinch arrives as a ctrl wheel with small pixel deltas: this many double it.
export const WHEEL_PINCH_PX_PER_2X = 50;

// Live price fit (ChartView::update_y): the price may wander this share of the window off the
// centre before the centre follows it, and the centre moves only once that is more than
// LIVE_CENTER_SNAP_PX; "A" holds the farthest print in view at this padding around the price,
// and keeps its window until the fit moves past LIVE_RANGE_HYST either way.
export const LIVE_CENTER_BUFFER = 0.10;

export const LIVE_CENTER_SNAP_PX = 8;

export const LIVE_FIT_PAD = 1.20;

export const LIVE_RANGE_HYST = 1.15;

export const LIVE_MIN_HALF_SHARE = 0.0005;

// "A" off the live edge pads what the window holds by this share of it on each side (×1.20).
export const FIT_PAD_SHARE = 0.10;

// An order line stretches the auto fit at most this share of the prints' span past them, and
// never less than this share of their price (ORDER_FIT_SLACK, ORDER_FIT_MIN_FRAC).
export const ORDER_FIT_SLACK = 0.5;

export const ORDER_FIT_MIN_SHARE = 0.005;

// The right mouse button dragged this far doubles (or halves) the price scale.
export const SCALE_DRAG_PX = 160;

// Deal marks in the terminal's sizes (crates/moon-chart/src/trade_marks.rs), in CSS px: the
// arrow's half height and half width, and the entry-to-exit connector's alpha, width and the
// length below which it is skipped.
export const DEAL_ARROW_HALF_H = 6;

export const DEAL_ARROW_HALF_W = 4.5;

export const DEAL_CONNECTOR_ALPHA = 0.85;

export const DEAL_CONNECTOR_W = 3;

export const DEAL_CONNECTOR_MIN = 6;

export const TRADE_RANGES = [["deal", "mini_chart_range_deal"], ["30", "mini_chart_range_30"], ["300", "mini_chart_range_300"]];

export const LIVE_SPANS = [["120", "mini_chart_span_2"], ["300", "mini_chart_span_5"], ["900", "mini_chart_span_15"]];

// The scale menu, moon-mobile's: 0 is "A", the range fitted to what the window holds.
export const SCALE_CHOICES = [0, 2, 5, 10, 20, 30, 50, 100, 200, 500, 1000];

// A chosen take flashes where it would sit this long.
export const TAKE_FLASH_MS = 500;
