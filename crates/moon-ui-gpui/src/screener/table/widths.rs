//! How narrow the Screener window draws each column of its coin table.
//!
//! A column is never drawn narrower than the longest value it usually shows, so a number is read whole
//! or not at all; one minimum for every column would leave `16…` of a volume in a narrow window. When
//! the window has no room for the minimums together, the table scrolls sideways. A longer value than the
//! samples here ends in an ellipsis with the whole of it on hover, as names do.
//!
//! The Coins panel draws the same columns by its own widths: it is a narrow dock, not a window.

use gpui::{App, Entity, SharedString};
use moon_core::util::fmt;
use moon_ui::{MoonDataTableColumn, MoonDataTableState};

use super::{
    ALERT_BELL, COIN_KEY, ColDef, DAY_MOVE_CHARS, DAY_MOVE_KEY, EXCHANGE_KEY, EXCHANGE_LOGO,
    LISTED_KEY, TYPE_KEY, lev_text, short_kind_captions, short_listed_captions, table_column,
};
use crate::design;
use crate::screener::grouped::{LevSummary, Mode};
use crate::screener::view::MIN_COLUMN_W;

/// The size and the weight MoonUI's table draws a cell in when the cell asks for none.
const CELL_FONT: f32 = 10.5;
const CELL_WEIGHT: f32 = 400.0;
/// What MoonUI's table keeps free beside the content of a cell, in pixels.
const CELL_PAD_X: f32 = 12.0 + 8.0;
/// Characters of a name that are always seen: a coin's ticker, a core's and an exchange's name. The
/// rest of a longer one is behind the ellipsis.
const NAME_CHARS: usize = 6;
/// How much longer than its floors the widths the trader set make a table that scrolls, as a share of
/// its room.
const SET_WIDTHS_SHARE: f32 = 0.5;

/// The columns of the window's table, none narrower than its minimum.
///
/// A stored width under it is raised for this draw alone. MoonUI holds a column to its minimum only where
/// it shrinks the table, and takes the width itself from `state` alone, which is also what the layout file
/// is written from: so the minimum stands there while the table is drawn, and the stored width is back
/// before anything else reads it. It is the trader's, and only his own drag of that column writes another.
///
/// Args:
///     cols: The visible columns.
///     state: The table's retained state, with the widths he set.
pub(in crate::screener) fn window_columns(
    cols: &[&ColDef],
    state: &Entity<MoonDataTableState>,
    cx: &mut App,
) -> Vec<MoonDataTableColumn> {
    let floors: Vec<f32> = cols.iter().map(|def| column_floor(def.0, cx)).collect();
    let mut under = Vec::new();
    let (set, room) = state.update(cx, |state, _| {
        let mut set = Vec::with_capacity(cols.len());
        for (def, &floor) in cols.iter().zip(&floors) {
            set.push(state.column_widths.get_mut(def.0).map(|width| {
                if *width < floor {
                    under.push((def.0, *width));
                    *width = floor;
                }
                *width
            }));
        }
        (set, state.viewport_width())
    });
    if !under.is_empty() {
        let state = state.clone();
        // After the draw, and before the observers of anything it notifies: effects run in turn.
        cx.defer(move |cx| {
            state.update(cx, |state, _| {
                let stored = under.into_iter().map(|(key, width)| (key.into(), width));
                state.column_widths.extend(stored);
            })
        });
    }
    let leasts = least_widths(&floors, &set, room);
    cols.iter()
        .zip(floors.iter().zip(leasts))
        .map(|(def, (floor, least))| {
            let mut column = table_column(def, SharedString::from(def.1)).min_width(least);
            column.width = column.width.max(*floor);
            column
        })
        .collect()
}

/// The width of `cols` together as they are declared, in pixels: what the table takes until the trader
/// sets widths of his own.
pub(in crate::screener) fn declared_width<'a>(
    cols: impl Iterator<Item = &'a ColDef>,
    cx: &App,
) -> f32 {
    cols.map(|def| def.2.max(column_floor(def.0, cx))).sum()
}

/// The least width each column is drawn at in a table `room` wide.
///
/// That is its floor while the floors fit. MoonUI draws every column of a table that scrolls at its
/// least, and a divider would be dead under the hand there: so in such a table it is the stored width,
/// and a divider goes with the pointer. Widths stored in a much wider window would leave two columns in
/// sight: they are scaled down to about [`SET_WIDTHS_SHARE`] of the room over the floors, and a divider
/// lags behind the pointer until they fit in that.
///
/// Args:
///     floors: The columns' floors, in pixels.
///     set: The stored widths, each raised to its floor. MoonUI stores all of them at the first drag, as
///         they are drawn; `None` before that, and for a column shown since.
///     room: The table's own width, `0.0` before it is known.
fn least_widths(floors: &[f32], set: &[Option<f32>], room: f32) -> Vec<f32> {
    let least: f32 = floors.iter().sum();
    if room <= 0.0 || room >= least {
        return floors.to_vec();
    }
    let widths = || floors.iter().zip(set).map(|(f, set)| set.unwrap_or(*f));
    let share = ((least + room * SET_WIDTHS_SHARE) / widths().sum::<f32>()).min(1.0);
    let scaled = widths().map(|width| width * share);
    floors.iter().zip(scaled).map(|(f, w)| f.max(w)).collect()
}

/// The narrowest a column is drawn, in pixels: its [`sample`], what stands beside the text in the cell
/// and the cell's own padding, and never under what MoonUI's table allows.
fn column_floor(key: &str, cx: &App) -> f32 {
    let widest = sample(key)
        .iter()
        .map(|text| design::ui_text_width(cx, text, CELL_FONT, CELL_WEIGHT, true))
        .fold(0.0, f32::max);
    let beside = match key {
        "market" => ALERT_BELL,
        EXCHANGE_KEY => EXCHANGE_LOGO,
        _ => (0.0, 0.0),
    };
    // A fraction of a pixel short is an ellipsis already.
    (widest + design::ui_value(cx, beside.0 + beside.1) + CELL_PAD_X)
        .ceil()
        .max(MIN_COLUMN_W)
}

/// The longest texts a column usually shows, written by what writes them in the cells.
fn sample(key: &str) -> Vec<String> {
    // Three digits, their point and the unit. Only a fraction of a coin is longer.
    let volume = || vec![fmt::short(12_345.0, fmt::Form::Label)];
    let delta = || vec!["100.0%".to_string()];
    let price = || vec!["0.00001234".to_string()];
    match key {
        "market" | COIN_KEY | "core" | EXCHANGE_KEY => vec!["0".repeat(NAME_CHARS)],
        TYPE_KEY => short_kind_captions().map(String::from).to_vec(),
        LISTED_KEY => short_listed_captions().map(String::from).to_vec(),
        "vol24" | "hvol" | "vol1m" | "vol3m" | "vol5m" | "maxord" => volume(),
        "d24h" | "d3h" | "d1h" | "d15m" | "d1m" | "d72h" => delta(),
        DAY_MOVE_KEY => vec!["0".repeat(DAY_MOVE_CHARS)],
        "ask" | "high1h" => price(),
        "funding" | "markd" => vec!["-0.05%".to_string()],
        "lev" => vec![lev_text(LevSummary::Same {
            x: 20,
            max: 125,
            mode: Mode::I,
        })],
        "step" => vec!["0.01% / 0.0001".to_string()],
        "orders" => vec!["99".to_string()],
        "pnl" | "session_profit" => vec!["-1234.56$".to_string()],
        "pos" => vec!["-12345.6".to_string()],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests;
