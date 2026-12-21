//! Mini charts: the arithmetic of a small candle chart drawn as plain rectangles.
//!
//! The terminal's full chart is a GPU surface with its own pass, panes and input. A grid of small
//! charts, a preview beside a table or inside a dialog needs none of that — only which bars are on
//! screen ([`viewport`], opened on a level by [`focus`]), how a price and a time map to pixels
//! ([`scale`]) and the rectangles the visible bars turn into ([`geometry`]). All of it is pure: no
//! gpui, no clock, no I/O. The painter that puts them on a canvas is `mini_chart` in `moon-ui-gpui`.
//!
//! The horizontal axis is TIME, not the bar's index: a bucket nobody traded in leaves its slot
//! empty, and a sloped line between two instants is straight whatever holes lie under it.
//!
//! Input contract, the detectors' own (`crate::auto_figures`): bars of ONE timeframe, ascending by
//! open time. A bar whose high or low cannot be read is skipped. A bar whose open or close is `NaN`
//! has only a range — the core's 5-minute ring knows no more — and comes out of [`geometry`]
//! without a body, never with a guessed direction.

pub mod focus;
pub mod geometry;
pub mod scale;
pub mod viewport;

#[cfg(test)]
mod test_bars;

pub use focus::{FocusLevel, focus_bars};
pub use geometry::{Column, Direction, Geometry, build};
pub use scale::{PlotRect, Scale, Span, price_range, visible};
pub use viewport::{Viewport, series_slots};
