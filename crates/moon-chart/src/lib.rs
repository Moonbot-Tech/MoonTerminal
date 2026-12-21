//! Chart math and geometry, wgpu-free. Provides the shared UI shell with:
//! layout constants for the axes, axis tick math (`axes`), the view (`view::ChartView`
//! — zoom/pan/Y), order-line instance types (`layers`), and `build_order_geometry`
//! (logical time_rel/price → primitives).
//!
//! The data itself is rendered by our own-pass DX11 (`chartdx` in moon-ui-gpui), not by a wgpu engine:
//! the old wgpu renderer (Chart/canvas/layers/style) was removed with the egui binary.

// The UI shell draws the axis labels (as a GPUI overlay). Only layout constants live here.
pub const PRICE_AXIS_W: f32 = 56.0;
pub const TIME_AXIS_H: f32 = 16.0;

pub mod auto_figures;
pub mod axes;
pub mod clusters;
pub mod container;
mod counting_sort;
pub mod cursor_labels;
// `data` / market-source models live in moon-core. Re-export them under the previous path.
pub use moon_core::data;
pub mod drawing_snap;
pub mod entry_range;
pub mod figures;
pub use figures::build_figure_geometry;
pub mod frozen_overlay;
pub mod layers;
pub mod news_marks;
pub mod open_candle_path;
pub use news_marks::build_news_geometry;
pub mod order_geometry;
pub use order_geometry::build_order_geometry;
pub mod paint;
pub mod price_level;
pub mod trade_marks;
pub use trade_marks::{build_trade_geometry, normalize_chart_graphics};
pub mod hvol;
pub mod ladder;
pub mod live_clock;
pub mod mini_chart;
pub mod side_volume;
pub mod tick_volume;
pub mod view;
pub mod volume_bars;
pub use volume_bars::{VolumeSample, VolumeStats, collect_samples, extend_samples};
