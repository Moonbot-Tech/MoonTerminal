//! The Levels tab's share of Main's list: the rows marked [`AutoFigureRow::picks_coins`].
//!
//! There is ONE list. The Screener's Levels tab looks for coins by the rows that carry the mark and
//! draws them in its cells; the chart draws the rows that are [`AutoFigureRow::visible`]; a row may
//! be either, both or neither. What acts on the whole list from one of the two places вЂ” a reset, a
//! set copied over from another kind of chart вЂ” goes through here, because it must leave the other
//! place's rows alone.

use super::{
    AF_ROWS_MAX, AutoFigureRow, AutoFigureSet, AutoFiguresCfg, DetectorParams, RowDetector, presets,
};
use crate::config::chart_defaults::ChartTabKind;

impl AutoFigureSet {
    /// Whether the rows edited there are Main's, whose every row also says whether the Levels tab
    /// picks coins by it. The other kinds of chart have rows of their own and no such mark.
    pub fn picks_coins(self) -> bool {
        matches!(self, Self::Chart(ChartTabKind::Main) | Self::LevelGrid)
    }

    /// `row` as it is added from there: used in that place and not in the other.
    pub fn added(self, row: AutoFigureRow) -> AutoFigureRow {
        let picks_coins = self == Self::LevelGrid;
        AutoFigureRow {
            visible: !picks_coins,
            picks_coins,
            ..row
        }
    }
}

impl AutoFiguresCfg {
    /// Main's list as shipped: the chart's rows, and the ones the Levels tab picks coins by.
    pub(super) fn shipped_main() -> Self {
        let mut cfg = Self::shipped();
        cfg.add_level_rows();
        cfg
    }

    /// Put the Levels tab's shipped rows into the list.
    pub(super) fn add_level_rows(&mut self) {
        self.pick_by(presets::level_rows());
    }

    /// Pick coins by `rows`: a row the list already has is marked where it stands, any other is
    /// added at the end, off the chart.
    fn pick_by(&mut self, rows: impl IntoIterator<Item = AutoFigureRow>) {
        for row in rows {
            let full = self.rows.len() >= AF_ROWS_MAX;
            let held = self
                .rows
                .iter_mut()
                .find(|held| !held.picks_coins && is_same(held, &row));
            match held {
                Some(held) => {
                    *held = AutoFigureRow {
                        visible: held.visible,
                        picks_coins: true,
                        ..row
                    }
                }
                None if !full => self.rows.push(AutoFigureRow {
                    visible: false,
                    picks_coins: true,
                    ..row
                }),
                None => {}
            }
        }
    }

    /// Main's list as another kind of chart takes it: without the rows only the Levels tab uses,
    /// and without its mark on the rest.
    pub(in crate::config) fn for_another_chart(mut self) -> Self {
        self.drop_picking();
        self
    }

    /// Draw `other`'s rows on Main's chart, with its switch, opacity and mouse rule, and go on
    /// picking coins by the rows that do now.
    pub(in crate::config) fn take_chart_set(&mut self, other: Self) {
        let list = std::mem::replace(self, other.for_another_chart());
        self.pick_by(list.rows.into_iter().filter(|row| row.picks_coins));
    }

    /// Pick coins by the shipped rows again. The rows the chart draws stay as they are; the ones
    /// that did nothing but pick coins go.
    pub(in crate::config) fn reset_picking(&mut self) {
        self.drop_picking();
        self.add_level_rows();
    }

    fn drop_picking(&mut self) {
        self.rows.retain(|row| row.visible || !row.picks_coins);
        for row in &mut self.rows {
            row.picks_coins = false;
        }
    }
}

/// Whether `held` is `row`, wherever either is used.
///
/// An older build knows neither the mark nor [`SwingParams::keep_spikes`](super::SwingParams)
/// and drops both when it saves the file. The row it leaves behind, off the chart, is still the one
/// the Levels tab came with, and must not be joined by a second. One the chart draws is taken as it
/// reads: giving it the spikes back would add lines to the chart.
fn is_same(held: &AutoFigureRow, row: &AutoFigureRow) -> bool {
    let bare = |row: &AutoFigureRow| AutoFigureRow {
        visible: true,
        picks_coins: false,
        ..row.clone()
    };
    let mut old = bare(row);
    if let RowDetector::Known(DetectorParams::Swing(params)) = &mut old.detector {
        params.keep_spikes = false;
    }
    let held_bare = bare(held);
    held_bare == bare(row) || (!held.visible && held_bare == old)
}

#[cfg(test)]
mod tests;
