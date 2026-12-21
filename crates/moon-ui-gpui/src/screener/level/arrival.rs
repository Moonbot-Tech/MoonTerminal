//! The blink of a cell another coin has just come into: which cells, and the timer that drives one.
//!
//! It is the charts' arrival frame — their colour, length and rhythm
//! (`chartdx::render_state::arrival_alpha`) — drawn by the cell, which has no pass of its own.
//! While nothing blinks there is no timer and no repaint, and one cell's blink repaints no other.

use std::time::Instant;

use gpui::{Context, Div, Styled, div, px};
use moon_core::config::WindowLayout;
use moon_ui::MoonPalette;

use super::LevelView;
use super::cell::LevelCell;
use super::select::MarketId;
use crate::chartdx::{ARRIVAL_BORDER_PX, arrival_alpha, arrival_flash_enabled};
use crate::{design, pulse};

/// The blink of one cell; the default is a still one.
#[derive(Default)]
pub(super) struct Arrival {
    at: Option<Instant>,
    /// The timer runs ([`pulse::arm`]).
    armed: bool,
}

impl Arrival {
    /// The strength of the frame now, `None` when it is not drawn.
    fn alpha(&self) -> Option<f32> {
        arrival_alpha(self.at.map(|at| at.elapsed()), false)
    }

    /// Stop at once; a running timer ends with its next tick.
    pub(super) fn stop(&mut self) {
        self.at = None;
    }

    /// The frame over a cell, or nothing while it is still.
    pub(super) fn frame(&self, p: MoonPalette, radius: gpui::Pixels) -> Option<Div> {
        self.alpha().map(|alpha| {
            div()
                .absolute()
                .inset_0()
                .rounded(radius)
                .border(px(ARRIVAL_BORDER_PX))
                .border_color(design::moon_alpha(p.accent, alpha))
        })
    }
}

impl LevelCell {
    /// Blink: the coin in the cell has just come into the grid.
    pub(super) fn arrive(&mut self, cx: &mut Context<Self>) {
        if !arrival_flash_enabled() {
            return;
        }
        self.arrival.at = Some(Instant::now());
        pulse::arm(
            self,
            cx,
            |cell| &mut cell.arrival.armed,
            |cell| cell.arrival.alpha().is_some(),
        );
        cx.notify();
    }
}

impl LevelView {
    /// The coins on the grid, cell by cell.
    pub(super) fn coins(&self, cx: &gpui::App) -> Vec<Option<MarketId>> {
        self.cells
            .iter()
            .map(|cell| Some(cell.read(cx).holds()?.0.clone()))
            .collect()
    }

    /// Blink the cells whose coin was nowhere on the grid when it held `before`.
    pub(super) fn announce(&self, before: &[Option<MarketId>], cx: &mut Context<Self>) {
        if !blinks(&self.backend.read(cx).layout) {
            return;
        }
        for cell in newcomers(before, &self.coins(cx)) {
            self.cells[cell].update(cx, |cell, cx| cell.arrive(cx));
        }
    }
}

/// Whether a coin that has come into the grid blinks: the switch in the Screener's gear, on until it
/// is turned off.
pub(in crate::screener) fn blinks(layout: &WindowLayout) -> bool {
    let levels = layout.screener_levels.as_deref();
    levels
        .and_then(|levels| levels.arrival_flash)
        .unwrap_or(true)
}

/// The cells of `after` that hold a coin `before` had in none.
fn newcomers(before: &[Option<MarketId>], after: &[Option<MarketId>]) -> Vec<usize> {
    (0..after.len())
        .filter(|cell| after[*cell].is_some() && !before.contains(&after[*cell]))
        .collect()
}

#[cfg(test)]
mod tests;
