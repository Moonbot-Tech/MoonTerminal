//! Per-panel click counting, derived from the window-global native click count.
//!
//! The platform counts double clicks per WINDOW, from timing and cursor distance alone — see
//! `ClickState::update` in the GPUI fork's `moon-gpui-windows/src/window.rs`, which compares each
//! press against `GetDoubleClickTime` and `SM_CXDOUBLECLK` and never looks at which element was
//! hit. So a press landing on a chart can carry `click_count == 2` even though the FIRST press of
//! that pair went somewhere else entirely: the × that closed a chart, a sibling chart the stack
//! reflow has since moved away, or this slot before it took a new coin. Trading reads that count —
//! `LeftDouble` places an order by default — which turns closing charts one after another on the
//! same spot into an unrequested order on whatever slid under the cursor.
//!
//! This tracks the series one panel actually witnessed. A press extends the panel's own count only
//! when it continues the press this panel saw last: same button, native count exactly one higher,
//! and within the platform's own double-click time and distance. The last two are what make the
//! previous observation identifiable as the pair's first press — a panel clicked once minutes ago
//! also sits at native 1, and the native count alone would let a stranger's press chain onto it.

use gpui::{
    DispatchPhase, Entity, IntoElement, MouseButton, MouseDownEvent, Pixels, Point, Window,
};

use crate::Backend;

/// Cursor travel still counted as the same spot, in the screen-space logical pixels every position
/// here is expressed in — see [`screen_pos`], the only producer of them.
///
/// Known limit: those pixels come from each window's own scale factor, so across monitors of
/// DIFFERENT DPI the spaces do not line up. The cost is bounded and one-sided — two chart windows
/// on mixed-DPI screens can have one gesture read as another's residue for [`CLOSE_RESIDUE_MS`] —
/// so it is not worth threading a physical-pixel conversion through for.
///
/// Deliberately wider than the platform's own `SM_CXDOUBLECLK` tolerance (4 physical pixels by
/// default, which is 4 logical at 100% scaling and fewer above it): the native count has already
/// applied the exact test, so this only has to reject a press that plainly happened ELSEWHERE, and
/// a tolerance narrower than the platform's would drop double clicks the user really made.
const SAME_SPOT_PX: f32 = 8.0;

/// The system double-click interval in milliseconds.
///
/// Read per press rather than cached: it changes from Control Panel at any time, and the call is a
/// user32 lookup, not a computation.
#[cfg(windows)]
pub(crate) fn double_click_ms() -> f64 {
    f64::from(unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() })
}

/// Windows' own default, used where the platform's value is not readable.
#[cfg(not(windows))]
pub(crate) fn double_click_ms() -> f64 {
    500.0
}

/// How long presses on the very spot a chart was closed from still count as part of that closing.
///
/// Only presses that never moved off that spot are affected, so this is not a trading blackout —
/// anywhere else on the chart, and this same spot after the interval, trade immediately.
const CLOSE_RESIDUE_MS: f64 = 3_000.0;

/// Screen position of a point in `window`, the space the close mark and every press share.
///
/// `bounds()`, not `window_bounds()`: the latter is the RESTORE rectangle, which for a maximized
/// window names a position it is not at. The point is content space, so it takes the window's zoom
/// before the screen origin is added.
pub(crate) fn screen_pos(window: &Window, position: Point<Pixels>) -> (f32, f32) {
    let origin = window.bounds().origin;
    let zoom = window.content_zoom();
    (
        f32::from(origin.x) + f32::from(position.x) * zoom,
        f32::from(origin.y) + f32::from(position.y) * zoom,
    )
}

/// Where and when a press last closed a chart, and where and when one last closed a coin list.
///
/// Two marks and not one: a list closed over the spot of a × must not shorten what the × holds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct CloseMarks {
    chart: Option<(f64, (f32, f32))>,
    list: Option<(f64, (f32, f32))>,
}

impl CloseMarks {
    /// A click at `pos` closed a chart.
    pub(crate) fn chart_closed(&mut self, now_ms: f64, pos: (f32, f32)) {
        self.chart = Some((now_ms, pos));
    }

    /// A press at `pos` closed a coin list.
    pub(crate) fn list_closed(&mut self, now_ms: f64, pos: (f32, f32)) {
        self.list = Some((now_ms, pos));
    }

    /// Whether a press belongs to a closing, so that no gesture may trade on it.
    ///
    /// A mark follows the presses it refuses: a hand stabbing one button drifts a few pixels per
    /// press, and an anchor left behind would let the chain walk out of range and trade.
    ///
    /// The clock of a × stays: refreshing it would make one stubborn spot unreachable for as long
    /// as the user keeps trying. The mark of a list is only as long as the platform's double click,
    /// so there each press of the chain renews it ([`watch_presses`]), and the chain ends with the
    /// first pause. Two calls for one press are as good as one.
    ///
    /// Known limit: MoonUI stamps a press when it is handled, so clicks queued during a stall longer
    /// than a double click in any frame after the one that took the list away outlive the mark.
    ///
    /// Args:
    ///     now_ms: Unix-millisecond time of the press.
    ///     pos: Press position in screen logical pixels.
    ///
    /// Returns:
    ///     Whether a trading gesture must refuse this press.
    pub(crate) fn refuse(&mut self, now_ms: f64, pos: (f32, f32)) -> bool {
        let by_chart = press_is_close_residue(self.chart, CLOSE_RESIDUE_MS, now_ms, pos);
        if by_chart && let Some((_, at)) = &mut self.chart {
            *at = pos;
        }
        let by_list = press_is_close_residue(self.list, double_click_ms(), now_ms, pos);
        if by_list {
            self.list_closed(now_ms, pos);
        }
        by_chart || by_list
    }
}

/// An invisible element that shows every press of its window to the marks of the last closings.
///
/// Every window with charts or book rows carries one at its root. A surface asks the marks only about
/// the presses it receives, while a button over a chart, or a book row that waits for fresh data,
/// keeps a press to itself. Unseen, such a press breaks the chain, and the next one trades.
///
/// Args:
///     backend: Shared state that holds the marks.
///
/// Returns:
///     An element to add as a child of the window's root view.
pub(crate) fn watch_presses(backend: &Entity<Backend>) -> impl IntoElement + use<> {
    let backend = backend.clone();
    crate::window::input_hook::window_mouse_hook(
        move |event: &MouseDownEvent, phase, window: &mut Window, cx| {
            if phase == DispatchPhase::Capture {
                let now = moon_chart::paint::now_unix_ms();
                let pos = screen_pos(window, event.position);
                backend.update(cx, |b, _| b.close_marks.refuse(now, pos));
            }
        },
    )
}

/// Whether this press is left over from a closing rather than aimed at the chart under it.
///
/// Per-panel counting rejects the press that lands right after a close — the panel the reflow moved
/// under the cursor never saw press one. It cannot reject the press AFTER that: two presses on one
/// spot are a real pair as far as that panel can tell, even while the user is still stabbing at a ×
/// that has moved. What identifies the whole chain is that it never leaves the pixel the closing
/// was aimed at, which no single panel can know — hence the mark on the shared backend.
///
/// Args:
///     close: Time and screen position of the closing, if a press caused one.
///     lasts_ms: How long that closing holds its spot.
///     now_ms: Unix-millisecond time of this press.
///     pos: This press's position in screen logical pixels.
///
/// Returns:
///     Whether a trading gesture must refuse this press.
fn press_is_close_residue(
    close: Option<(f64, (f32, f32))>,
    lasts_ms: f64,
    now_ms: f64,
    pos: (f32, f32),
) -> bool {
    let Some((at_ms, close_pos)) = close else {
        return false;
    };
    // A range test, not `< lasts_ms`: both stamps are wall clock, and a backwards step
    // (NTP, a resume from sleep) would otherwise latch this on until the clock caught up.
    (0.0..lasts_ms).contains(&(now_ms - at_ms)) && same_spot(pos, close_pos)
}

/// Whether two window positions are close enough to count as the same spot.
fn same_spot(a: (f32, f32), b: (f32, f32)) -> bool {
    (a.0 - b.0).abs() <= SAME_SPOT_PX && (a.1 - b.1).abs() <= SAME_SPOT_PX
}

/// One press this panel saw, as the platform counted it and as this panel counted it.
#[derive(Clone, Copy)]
struct Seen {
    button: MouseButton,
    native: usize,
    own: usize,
    navigation: bool,
    at_ms: f64,
    pos: (f32, f32),
}

/// Click-series state for one chart panel.
#[derive(Default)]
pub(in crate::panels) struct ClickSeries {
    last: Option<Seen>,
    /// Whether the series in progress was claimed by a gesture that owns the whole of it.
    claimed: bool,
}

impl ClickSeries {
    /// Count one press for the trading gestures, on a chart and on a book row alike.
    ///
    /// Args:
    ///     button: Mouse button of the press.
    ///     native: Click count the platform reported, counted per window.
    ///     at_ms: Unix-millisecond time of the press.
    ///     pos: Press position in screen logical pixels.
    ///     closed: The marks of the last closings.
    ///
    /// Returns:
    ///     The count of [`Self::observe`], or `None` when the press is left over from closing a
    ///     chart or a coin list and must not trade at all. Such a press is not a half of a pair
    ///     either: the next one starts the series over.
    pub(in crate::panels) fn count(
        &mut self,
        button: MouseButton,
        native: usize,
        at_ms: f64,
        pos: (f32, f32),
        closed: &mut CloseMarks,
    ) -> Option<usize> {
        let own = self.observe(button, native, at_ms, pos);
        if !closed.refuse(at_ms, pos) {
            return Some(own);
        }
        // Not `reset`: a × under this press still reads its position (`fresh_press_pos`).
        if let Some(last) = &mut self.last {
            last.own = 0;
        }
        None
    }

    /// Record a press and return the click count that belongs to THIS panel.
    ///
    /// Args:
    ///     button: Mouse button of the press.
    ///     native: Click count the platform reported, counted per window.
    ///     at_ms: Unix-millisecond time of the press.
    ///     pos: Press position in screen logical pixels.
    ///
    /// Returns:
    ///     1 for a press that starts a series here, or one more than the previous press this panel
    ///     saw when this press continues that same series.
    fn observe(
        &mut self,
        button: MouseButton,
        native: usize,
        at_ms: f64,
        pos: (f32, f32),
    ) -> usize {
        let own = match self.last {
            Some(prev) if prev.continues_into(button, native, at_ms, pos) => prev.own + 1,
            _ => 1,
        };
        // A press that OPENS a series opens it unclaimed, whoever owned the last one. Set here
        // rather than at a call site so it also clears for the two presses no gesture ever sees:
        // one rejected as close residue ([`Self::count`] judges it after this) and one arriving
        // in a panel whose slot was vacated.
        if own == 1 {
            self.claimed = false;
        }
        self.last = Some(Seen {
            button,
            native,
            own,
            navigation: false,
            at_ms,
            pos,
        });
        own
    }

    /// The previous left press, only if it reached chart navigation.
    pub(super) fn main_press(&self) -> Option<(f64, (f32, f32))> {
        self.last.filter(|p| p.navigation).map(|p| (p.at_ms, p.pos))
    }

    /// Navigation has a fixed 400 ms interval, independent of the trading click count.
    pub(super) fn opens_main(&mut self, first: Option<(f64, (f32, f32))>) -> bool {
        let Some(last) = &mut self.last else {
            return false;
        };
        last.navigation = true;
        first.is_some_and(|(at, pos)| {
            (0.0..400.0).contains(&(last.at_ms - at)) && same_spot(pos, last.pos)
        })
    }

    /// Where the last press landed, if it is recent enough to be the one being handled now.
    ///
    /// Used to place the close mark at the pixel the × was clicked at: a close that no press
    /// explains — Escape, a TTL expiry, a window teardown — must leave no mark at all, and a stale
    /// position would put one at a pixel the user has long left.
    ///
    /// The window matches the mark's own lifetime rather than the double-click interval, because a
    /// button fires on mouse UP: a × held down longer than that interval would otherwise be treated
    /// as a close no press explains and leave the following presses unguarded.
    ///
    /// Args:
    ///     now_ms: Unix-millisecond time being handled.
    ///
    /// Returns:
    ///     The press position, or `None` when the last press is too old or none was seen.
    pub(super) fn fresh_press_pos(&self, now_ms: f64) -> Option<(f32, f32)> {
        let last = self.last?;
        (0.0..=CLOSE_RESIDUE_MS)
            .contains(&(now_ms - last.at_ms))
            .then_some(last.pos)
    }

    /// Forget the current series because this panel no longer shows what was clicked.
    ///
    /// A vacated stack slot keeps its panel and takes the next coin, so without this the press that
    /// landed on the previous market could chain into a double click that trades the new one.
    pub(in crate::panels) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Claim the series in progress: every remaining press of it belongs to the same gesture.
    ///
    /// A gesture that CONSUMES what it acted on needs this, or the rest of the series acts on
    /// whatever is left behind: the figure-delete gesture takes the figure on press one, and press
    /// two of a double click would find bare chart under the cursor and reach the trading gestures
    /// with count 2.
    pub(super) fn claim(&mut self) {
        self.claimed = true;
    }

    /// Whether [`Self::claim`] took the series this press belongs to.
    pub(super) fn claimed(&self) -> bool {
        self.claimed
    }
}

impl Seen {
    /// Whether a press is the next one in the series this observation belongs to.
    fn continues_into(
        &self,
        button: MouseButton,
        native: usize,
        at_ms: f64,
        pos: (f32, f32),
    ) -> bool {
        button == self.button
            && native == self.native + 1
            // Range rather than `<=`, so a backwards clock step cannot make an ancient press look
            // like this one's immediate predecessor.
            && (0.0..=double_click_ms()).contains(&(at_ms - self.at_ms))
            && same_spot(pos, self.pos)
    }
}

#[cfg(test)]
mod tests;
