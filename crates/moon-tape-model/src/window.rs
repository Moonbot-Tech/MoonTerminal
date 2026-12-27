//! Time bounds and tick neighbourhoods for replaying trades.

use crate::coverage::Coverage;

/// Milliseconds in one minute, the only timeframe a replay is fetched at.
#[doc(hidden)]
pub const MINUTE_MS: i64 = 60_000;

/// Minimum history before entry, so the setup can be read in its broader market context.
///
/// This is a floor against proportional padding, not additional padding for long positions.
const LEAD_FLOOR_MS: i64 = 6 * 60 * MINUTE_MS;

/// Minimum history after exit, so the continuation or reversal remains available when zooming out.
///
/// The future portion is naturally unavailable for a recently closed trade.
const TRAIL_FLOOR_MS: i64 = 2 * 60 * MINUTE_MS;

/// Budget on the CONTEXT a replay pays for, in milliseconds — not a ceiling on the window.
///
/// A position held for weeks would otherwise page thousands of one-minute bars through a public,
/// rate-limited endpoint to draw a picture no denser than the pixels available. Seven days is the
/// point past which the request cost stops buying visible detail.
///
/// Past it the proportional padding is
/// trimmed back toward [`LEAD_FLOOR_MS`] and [`TRAIL_FLOOR_MS`] and no further: a position long
/// enough that its floors alone outrun this budget keeps them, and the window is marked
/// [`ReplayWindow::over_budget`]. It used to CENTRE the window here instead, which on a long
/// enough position pushed the entry and the exit outside their own picture — the defect this
/// module exists to remove, not one it may reintroduce at the top of its range.
const MAX_SPAN_MS: i64 = 7 * 24 * 60 * MINUTE_MS;

/// Fraction of the trade's own duration added on each side as market context.
///
/// The goal is a picture of the trade IN CONTEXT — what price did BEFORE the entry and AFTER the
/// exit — so a window clipped exactly to the position would answer the wrong question.
const CONTEXT_FRACTION: f64 = 0.5;

/// How far before the entry and past the exit a MODEL's request treats the tape as part of the
/// trade itself (walked under the trade budget, never cut short by the normal page ceiling):
/// the run-up the entry model reads and the tail the exit is judged on —
/// `db::tuner::ticks::{RUN_UP_MS, TAIL_MS}` are this constant. Without it the model's lead was
/// an ordinary margin tile: on a pumped coin the normal budget ran out inside the ten-minute
/// tile before it reached the thirty seconds before the entry, and the row stayed missing.
pub const MODEL_PAD_MS: i64 = 30_000;

/// How far around the entry and the exit a thinned replay still keeps every print.
///
/// The stretch a reader zooms into to see how the trade itself printed — Moonbot's own trade
/// chart shows about this much around the fill, at full density. When the budget forces
/// thinning, `fit_ticks_around` spends the margins beyond it first (#938): before, one bucket
/// width ran over the whole series, and a pump in the margins thinned the entry it surrounded.
#[doc(hidden)]
pub const KEEP_RAW_MS: i64 = 30_000;

/// Ceiling in seconds for the configured replay margin.
///
/// This is the last of the terminal's configured margin steps (`TRADE_MARGIN_STEPS_S`).
pub const MAX_TRADE_MARGIN_S: u32 = 7200;

/// The inclusive millisecond window a replay covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayWindow {
    /// First millisecond the replay covers.
    pub from_ms: i64,
    /// Last millisecond the replay covers.
    pub to_ms: i64,
    /// The trade's own open, in milliseconds — the position's real entry stamp, not [`Self::from_ms`].
    ///
    /// Millisecond-exact when the core supplied a millisecond column, whole seconds otherwise.
    pub open_ms: i64,
    /// The trade's own close, in milliseconds — the position's real exit stamp, not [`Self::to_ms`].
    ///
    /// Millisecond-exact when the core supplied a millisecond column, whole seconds otherwise.
    pub close_ms: i64,
    /// How many milliseconds of prints are asked for around the position, per end — the
    /// `[trade_replay] margin_s` setting at the moment the window was built (`margin_ms`).
    /// A short position gets this much before the entry and after the exit ([`Self::focus`]);
    /// a long one gets it on both sides of each end ([`Self::focus_spans`]). Zero is the position
    /// alone — a value the setting no longer offers, but one a hand-built window may still carry.
    pub margin_ms: i64,
    /// How long a position must be held to be walked as its two ends — the `[trade_replay]
    /// long_position_min` setting at the moment the window was built (`long_position_ms`),
    /// in milliseconds. Captured like [`Self::margin_ms`], for the same reason: one request is
    /// clustered, walked, judged complete and drawn at different moments, and every one of
    /// them must read the same position as long or short whatever the Storage tab did
    /// meanwhile.
    pub long_position_ms: i64,
    /// Whether this window exceeds the context budget described by [`replay_window_with`].
    ///
    /// Renamed from `clipped`, and the rename is the point: the field used to mean "half the
    /// position was thrown away to fit the budget", which is no longer a thing that can happen —
    /// The lead and trail floors are honoured whatever the budget says. What is
    /// worth telling a caller now is the opposite fact: this fetch is expensive and may come back
    /// as a retryable failure rather than a chart.
    ///
    /// Stated plainly: NOTHING reads this yet. It is carried because the outcome it names is real
    /// and the caller is the only layer that can word it.
    pub over_budget: bool,
}

impl ReplayWindow {
    /// Extend both ends by the same margin when the caller already owns the span and budget.
    pub fn symmetric(open_ms: i64, close_ms: i64, margin_ms: i64, long_position_ms: i64) -> Self {
        Self {
            from_ms: open_ms.saturating_sub(margin_ms),
            to_ms: close_ms.saturating_add(margin_ms),
            open_ms,
            close_ms,
            margin_ms,
            long_position_ms,
            over_budget: false,
        }
    }

    /// Span of the window in milliseconds, always at least one.
    ///
    /// Returns:
    ///     Inclusive width.
    pub const fn span_ms(self) -> i64 {
        match self.to_ms - self.from_ms {
            n if n < 1 => 1,
            n => n,
        }
    }

    /// The hull of what is requested as ticks: the position plus [`Self::margin_ms`] on each side.
    ///
    /// Native archive reads bracket this interval whole; public REST walks
    /// [`Self::focus_spans`], which is this interval on a short position and only its two ends
    /// on a long one. Wider history remains candles either way.
    ///
    /// Returns:
    ///     `(left, right)` inclusive, clamped into `[Self::from_ms, Self::to_ms]` on both ends —
    ///     independently. Every constructor of this type preserves `open_ms <= close_ms`; a
    ///     hand-built window that violates it is out of this function's contract and can yield an
    ///     inverted `(left, right)` rather than a usable focus (no guard here — that state is
    ///     unreachable today, per house style).
    #[doc(hidden)]
    pub fn focus(self) -> (i64, i64) {
        let margin = self.margin_ms.max(0);
        let left = self
            .open_ms
            .saturating_sub(margin)
            .max(self.from_ms)
            .min(self.to_ms);
        let right = self
            .close_ms
            .saturating_add(margin)
            .min(self.to_ms)
            .max(self.from_ms);
        (left, right)
    }
    /// The stretches actually requested as ticks: the whole [`Self::focus`] on a position held up
    /// to [`Self::long_position_ms`]; on a longer one, [`Self::margin_ms`] on both sides of the
    /// entry and of the exit — two spans with the middle left to bars. Both sides, not half the
    /// margin each: the stretch before the entry and past the exit is what the tuner's run-up
    /// and exit horizon are, and a long position must get the same margin there as a short one
    /// (the developer's call, 2026-09-23; the margin was centred on each end before).
    ///
    /// Returns:
    ///     One or two spans, each clamped into `[Self::from_ms, Self::to_ms]`. The two of a long
    ///     position coalesce into one when twice the margin reaches the position's own length,
    ///     which is then the whole focus again — the same picture a short position gets.
    pub fn focus_spans(self) -> Coverage {
        let (left, right) = self.focus();
        if self.close_ms.saturating_sub(self.open_ms) <= self.long_position_ms {
            return Coverage::one((left, right));
        }
        let margin = self.margin_ms.max(0);
        let clamp = |from: i64, to: i64| (from.max(left).min(right), to.min(right).max(left));
        let mut spans = Coverage::one(clamp(
            self.open_ms.saturating_sub(margin),
            self.open_ms.saturating_add(margin),
        ));
        spans.add(clamp(
            self.close_ms.saturating_sub(margin),
            self.close_ms.saturating_add(margin),
        ));
        spans
    }

    /// The stretches a thinned replay keeps whole (`fit_ticks_around`): [`Self::focus_spans`]
    /// with the margin cut to [`KEEP_RAW_MS`] — the position plus that much on each side on a
    /// short trade, each end plus or minus that much on a long one.
    #[doc(hidden)]
    pub fn raw_spans(self) -> Coverage {
        Self {
            margin_ms: self.margin_ms.clamp(0, KEEP_RAW_MS),
            ..self
        }
        .focus_spans()
    }

    /// Detailed points cover only [`Self::focus`]; context stays bars.
    #[doc(hidden)]
    pub fn tick_window(self) -> Self {
        let (from_ms, to_ms) = self.focus();
        Self {
            from_ms,
            to_ms,
            ..self
        }
    }
}

/// Compute the window to fetch around one trade from millisecond bounds.
///
/// The window adds half the position's duration on each side, with at least six hours before
/// entry and two hours after exit. Even a forty-second scalp gets enough history to show the
/// surrounding market. When the result exceeds the seven-day context budget, the proportional
/// padding is trimmed toward those floors. Every position keeps post-exit context, and
/// sub-second timestamps are valid.
///
/// Args:
///     open_ms: Position open, in Unix milliseconds.
///     close_ms: Position close, in Unix milliseconds.
///     margin_ms: Prints asked for around the position, per end — `margin_ms` for a live
///         window; see [`ReplayWindow::margin_ms`].
///     long_position_ms: Holding time above which the replay asks for ticks at each end.
///
/// Returns:
///     The window to fetch, or `None` when the stamps cannot describe one.
pub fn replay_window_with(
    open_ms: i64,
    close_ms: i64,
    margin_ms: i64,
    long_position_ms: i64,
) -> Option<ReplayWindow> {
    // A close at the SAME INSTANT as the open is a real trade: a scalp that filled and closed
    // inside one millisecond. Only a close BEFORE the open, or a non-positive stamp, is
    // unusable. A zero-length position needs no special handling downstream: its proportional
    // context is zero, so the floors below decide the whole window, which is what they exist for.
    if open_ms <= 0 || close_ms <= 0 || close_ms < open_ms {
        return None;
    }
    let held_ms = close_ms - open_ms;
    let pad_ms = (held_ms as f64 * CONTEXT_FRACTION).round() as i64;
    // The floors are a MAXIMUM against the proportional context, never a sum with it: a long trade
    // keeps its own, wider margin, and a short one is lifted to the floor. Adding them instead
    // would double the fetch for every long position to buy context it already had.
    let mut from_ms = open_ms.saturating_sub(pad_ms.max(LEAD_FLOOR_MS));
    let mut to_ms = close_ms.saturating_add(pad_ms.max(TRAIL_FLOOR_MS));
    // The budget trims CONTEXT and never the floors. The centred clip this replaces trimmed both
    // ends inwards until, on a long enough position, the entry and the exit fell OUTSIDE the
    // window — a picture of a trade with no trade in it, which is the defect this module exists
    // to remove rather than one it may reintroduce at the top of its range.
    if to_ms - from_ms > MAX_SPAN_MS {
        from_ms = from_ms.max(open_ms.saturating_sub(LEAD_FLOOR_MS));
        to_ms = to_ms.min(close_ms.saturating_add(TRAIL_FLOOR_MS));
    }
    // A position held so long that its FLOORS alone outrun the budget keeps them anyway. The
    // floors are the requirement; the budget is this module's own judgement call, and it is not
    // the only one in force — `worker::JOB_DEADLINE` bounds the fetch in TIME and answers an
    // over-long job with a retryable failure. So the worst case here is an honest "could not
    // fetch it, retry", never a chart quietly missing its own entry and exit.
    let over_budget = to_ms - from_ms > MAX_SPAN_MS;
    // A pre-epoch left edge is meaningless to every venue and would be sent as a negative
    // `startTime`; pull it forward instead of asking for it. `open_ms`/`close_ms` are left alone
    // by this shift: they are the trade's own REAL stamps, not a fetch bound, and a pre-epoch
    // trade is already rejected above by the `close_date_s < buy_date_s` / non-positive guard
    // long before this shift ever runs, so nothing here has reason to move them.
    if from_ms < 0 {
        to_ms = to_ms.saturating_add(-from_ms);
        from_ms = 0;
    }
    Some(ReplayWindow {
        from_ms,
        to_ms,
        open_ms,
        close_ms,
        margin_ms: margin_ms.max(0),
        long_position_ms,
        over_budget,
    })
}

#[cfg(test)]
mod tests;
