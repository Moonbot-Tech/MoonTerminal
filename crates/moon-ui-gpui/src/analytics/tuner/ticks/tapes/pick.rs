//! Pointing at a row: with the mouse, with the keys, and what the chart under the list then shows.

use gpui::{Context, FocusHandle, KeyDownEvent, ScrollStrategy, Window};

use super::super::axis::TicksAxis;
use super::tree::{CoinKey, Pick, Picked, coin_of};
use crate::analytics::AnalyticsView;

impl AnalyticsView {
    /// The list's focus handle, made once.
    pub(super) fn tapes_focus(&mut self, cx: &mut Context<Self>) -> FocusHandle {
        let pane = &mut self.ticks[TicksAxis::Backtest].tapes.pane;
        pane.focus.get_or_insert_with(|| cx.focus_handle()).clone()
    }

    /// Highlight a row and show it in the pane: a coin's chart, brought to the stretch when the row
    /// is one.
    pub(super) fn pick_row(
        &mut self,
        picked: Picked,
        how: Pick,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tapes = &mut self.ticks[TicksAxis::Backtest].tapes;
        tapes.pick(picked, how);
        let last = tapes.tree.selection.last.clone();
        cx.notify();
        let Some(last) = last else { return };
        let (coin, stretch) = match last {
            Picked::Coin(coin) => (coin, None),
            Picked::Stretch(key) => (coin_of(&key), Some((key.from_ms, key.to_ms))),
        };
        self.choose_ticker(coin.0, coin.1, window, cx);
        if let Some((from_ms, to_ms)) = stretch {
            self.show_stretch(from_ms, to_ms, window, cx);
        }
    }

    /// Open a coin, or fold it.
    pub(super) fn toggle_coin(&mut self, coin: &CoinKey, cx: &mut Context<Self>) {
        let tapes = &mut self.ticks[TicksAxis::Backtest].tapes;
        let open = !tapes.tree.is_open(coin);
        tapes.set_open(coin, open);
        cx.notify();
    }

    /// Check or uncheck a row: a stretch, or a coin with all of its own.
    pub(super) fn check_row(&mut self, picked: &Picked, on: bool, cx: &mut Context<Self>) {
        let tapes = &mut self.ticks[TicksAxis::Backtest].tapes;
        match picked {
            Picked::Coin(coin) => tapes.check_coins(std::iter::once(coin), on),
            Picked::Stretch(key) => tapes.check(std::iter::once(key), on),
        }
        cx.notify();
    }

    /// The keys of the list: up and down walk the rows, right opens a coin and left folds it or goes
    /// back to it, Space checks what is highlighted.
    pub(super) fn tapes_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = ev.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        let tapes = &mut self.ticks[TicksAxis::Backtest].tapes;
        let selection = &tapes.tree.selection;
        let (Some(last), Some(listed)) = (selection.last.clone(), tapes.data().cloned()) else {
            return;
        };
        let mut go = None;
        match ev.keystroke.key.as_str() {
            "space" => {
                let on = match &last {
                    Picked::Stretch(key) => !tapes.is_checked(key),
                    Picked::Coin(coin) => {
                        let shown = tapes.shown();
                        let ticker = shown.tickers.iter().find(|ticker| ticker.key == *coin);
                        ticker.is_some_and(|ticker| ticker.checked < ticker.held)
                    }
                };
                let rows: Vec<Picked> = selection.rows.iter().cloned().collect();
                for picked in &rows {
                    self.check_row(picked, on, cx);
                }
            }
            "up" | "down" => {
                let step = if ev.keystroke.key == "up" { -1 } else { 1 };
                let shown = tapes.shown();
                let mut row = shown.place_of(&listed, &last);
                // The row that tells how many are hidden is walked over.
                while let Some(next) = row.and_then(|row| row.checked_add_signed(step)) {
                    if next >= shown.rows.len() {
                        break;
                    }
                    go = shown.picked_at(&listed, next).map(|picked| (next, picked));
                    if go.is_some() {
                        break;
                    }
                    row = Some(next);
                }
            }
            "right" => {
                if let Picked::Coin(coin) = &last {
                    tapes.set_open(coin, true);
                    cx.notify();
                }
            }
            "left" => match &last {
                Picked::Coin(coin) => {
                    tapes.set_open(coin, false);
                    cx.notify();
                }
                Picked::Stretch(key) => {
                    let coin = Picked::Coin(coin_of(key));
                    let shown = tapes.shown();
                    go = shown.place_of(&listed, &coin).map(|row| (row, coin));
                }
            },
            _ => return,
        }
        cx.stop_propagation();
        if let Some((row, picked)) = go {
            let how = if modifiers.shift {
                Pick::Range
            } else {
                Pick::One
            };
            let scroll = &self.ticks[TicksAxis::Backtest].tapes.tree.scroll;
            scroll.scroll_to_item(row, ScrollStrategy::Nearest);
            self.pick_row(picked, how, window, cx);
        }
    }
}
