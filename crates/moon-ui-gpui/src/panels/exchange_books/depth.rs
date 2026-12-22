//! Paint the chart's own normalized glass instances in an exchange column.

use std::rc::Rc;

use gpui::*;
use moon_chart::price_level::PriceRows;
use moon_core::config::ChartTheme;
use moon_core::data::{LevelInstance, OrderBookModel};

use super::adapter::Grid;

/// One coherent sample of both the spread and all cumulative walls and level strokes.
#[derive(Default)]
pub(super) struct Depth {
    edges: (f32, f32),
    levels: Rc<Vec<LevelInstance>>,
    /// Expose the actual paint transform to the headless layout probe.
    #[cfg(test)]
    pub(super) painted_axis: Rc<std::cell::Cell<Option<PriceRows>>>,
}

impl Depth {
    /// Delegate normalization, cumulative quantities and side ordering to the chart model.
    pub(super) fn sample(&mut self, book: &OrderBookModel, edges: (f32, f32), grid: Grid) {
        self.edges = edges;
        let (lo, hi) = grid.band.map(|b| b.range()).unwrap_or_else(|| {
            let rows = grid.rows();
            (
                (*rows.start() as f64 - 0.5) * grid.tick,
                (*rows.end() as f64 + 0.5) * grid.tick,
            )
        });
        book.build_instances(lo as f32, hi as f32, Rc::make_mut(&mut self.levels));
    }

    /// Without a chart the canvas shares the hit targets' scaled row height and centered origin.
    pub(super) fn canvas(
        &self,
        grid: Grid,
        theme: &ChartTheme,
        row_h: f32,
    ) -> impl IntoElement + use<> {
        let levels = self.levels.clone();
        #[cfg(test)]
        let painted_axis = self.painted_axis.clone();
        let (bid, ask) = self.edges;
        let color = |[r, g, b]: [u8; 3]| rgb(u32::from_be_bytes([0, r, g, b]));
        let fills = [color(theme.book_bid), color(theme.book_ask)];
        let zones = [
            color(theme.book_bg_bid),
            color(theme.book_bg_ask),
            color(theme.book_bg),
        ];
        let strokes = [true, false].map(|side| {
            let [r, g, b, _] = theme.resolved_book_level(side);
            Rgba {
                r,
                g,
                b,
                a: theme.book_level_alpha.clamp(0., 1.),
            }
        });
        let stroke = theme.book_level_width.max(1.);
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let height = f32::from(bounds.size.height);
                let scale = grid.band.map_or(1., |b| b.scale);
                let axis = grid.band.map(|b| b.axis).unwrap_or_else(|| {
                    let rows = grid.rows();
                    let center = i64::midpoint(*rows.start(), *rows.end()) as f64;
                    PriceRows {
                        top: 0.,
                        bottom: height,
                        view_price0: ((center - f64::from(height / (2. * row_h))) * grid.tick)
                            as f32,
                        price_to_px: row_h / grid.tick as f32,
                    }
                });
                #[cfg(test)]
                painted_axis.set(Some(axis));
                let y = |price| (axis.row(price, stroke) - axis.top) / scale;
                let mut paint = |top: f32, bottom: f32, fraction: f32, tint: Rgba| {
                    let top = top.max(0.);
                    let bottom = bottom.min(height);
                    if bottom <= top {
                        return;
                    }
                    let width = (bounds.size.width * fraction).max(px(1. / scale));
                    window.paint_quad(fill(
                        Bounds::new(
                            point(bounds.right() - width, bounds.top() + px(top)),
                            size(width, px(bottom - top)),
                        ),
                        tint,
                    ));
                };
                paint(0., height, 1., zones[2]);
                paint(0., y(ask), 1., zones[1]);
                paint(y(bid), height, 1., zones[0]);
                for level in levels.iter() {
                    let side = level.kind as usize % 2;
                    let row = y(level.price);
                    if level.kind < 2. {
                        let end = y(level.price + level.span);
                        let top = row.min(end);
                        paint(
                            top,
                            row.max(end).max(top + 1. / scale),
                            level.len_norm,
                            fills[side],
                        );
                    } else {
                        let half = stroke * 0.5 / scale;
                        paint(row - half, row + half, level.len_norm, strokes[side]);
                    }
                }
            },
        )
        .absolute()
        .inset_0()
        .size_full()
    }
}
