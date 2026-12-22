//! What stands around the coin table: the chart of the coin chosen in it, and that coin's news under
//! the table.
//!
//! # The chosen coin
//!
//! The bar has a switch for each of the two. One coin of the table is marked with the selected-row tint.
//! With both off only opening a coin moves the mark, as it always was. With either on it is the coin
//! they show, and more gestures choose it: a click anywhere on a row, the arrow keys, the preview's own
//! back and next.
//! It is kept by market and core, never by line: the list is built anew about once a second. When its
//! core leaves the list and another one of the exchange still lists the coin, the choice goes to that
//! one. A coin that drops out altogether stays in the preview with no line marked, and stepping goes on
//! from where its line was.
//!
//! What the trader chose is stored, and a new window opens on it as soon as a row lists it; until then,
//! and when none does, on the first row.
//!
//! # Room
//!
//! The table comes first: it keeps a least of its own ([`columns_floor`]) and scrolls sideways once its
//! columns need more. A window with no room for that and the preview goes without the preview, and
//! what is not shown runs nothing. Until the trader drags the splitter, the preview takes no more than its
//! own least and what the columns leave at their declared widths.
//!
//! The preview's width and the news' height are the trader's from then on: the window made larger,
//! smaller or opened again gives them back as he left them, as far as it has the room ([`Split`]).

use gpui::*;
use moon_core::config::ScreenerCoin;
use moon_core::config::trade_sounds::exchange_key;
use moon_core::session::CoreId;
use moon_ui::{
    MoonPalette, MoonResizableState, moon_h_resizable, moon_resizable_panel, moon_v_resizable,
    v_flex,
};

use super::super::keys::{scroll_by_key, step_of};
use super::super::level::{CoinPreview, PreviewCoin, Step};
use super::super::news::{CoinNews, header_h};
use super::super::open::name_by_double;
use super::super::table::{COLS, declared_width};
use super::floor::columns_floor;
use super::{ScreenerView, is_chosen};
use crate::{Backend, design};

/// Design-unit widths the table and the preview are never narrowed under, however few the columns.
const TABLE_MIN_W: f32 = 300.0;
const PREVIEW_MIN_W: f32 = 320.0;
/// The most of the window the preview takes until the trader drags the splitter.
const PREVIEW_SHARE: f32 = 0.3;
/// Design-unit heights the table and the open news are never lowered under.
const TABLE_MIN_H: f32 = 120.0;
const NEWS_MIN_H: f32 = 70.0;
/// Design-unit height of the open news until the trader drags the splitter.
const NEWS_H: f32 = 150.0;

/// The state of a splitter, and the room and the size it was made for. A splitter keeps the size it is
/// first given and spreads a change of the window over both of its sides, so the one the trader left
/// would drift with the window: it is made anew whenever either changes. That stores nothing: only his
/// own hand does.
struct Split {
    state: Entity<MoonResizableState>,
    made_for: (f32, f32),
}

impl Split {
    /// A splitter nothing was drawn with yet.
    fn new(cx: &mut App) -> Self {
        Self {
            state: cx.new(|_| MoonResizableState::default()),
            made_for: (0.0, 0.0),
        }
    }

    /// The state to draw a panel `size` long with, in a window with `room` for both, in pixels.
    fn at(&mut self, room: f32, size: f32, cx: &mut App) -> &Entity<MoonResizableState> {
        if self.made_for != (room, size) {
            self.made_for = (room, size);
            self.state = cx.new(|_| MoonResizableState::default());
        }
        &self.state
    }
}

/// The preview, the news, and what the table keeps for them.
pub(super) struct Companion {
    preview: Entity<CoinPreview>,
    news: Entity<CoinNews>,
    /// Another coin was chosen, or the news switched on, and they have not answered since.
    news_due: bool,
    /// The bar's switches, the preview's and the news'.
    pub(super) on: bool,
    pub(super) news_on: bool,
    /// Whether the window has room for the preview beside the table, as of the last draw.
    pub(super) fits: bool,
    /// The chosen coin by its exchange, which another core may list it on too. At first the one stored
    /// by the last window. `None` when the exchange of its core is not known.
    place: Option<ScreenerCoin>,
    /// The stored coin has not been listed yet and the trader has not chosen another: what is shown
    /// meanwhile is not [`Self::place`].
    awaited: bool,
    /// The line of the chosen coin, or the one it was last on.
    line: usize,
    /// The splitters of the preview and of the news.
    side: Split,
    under: Split,
}

impl Companion {
    pub(super) fn new(
        backend: &Entity<Backend>,
        page: FocusHandle,
        cx: &mut Context<ScreenerView>,
    ) -> Self {
        let preview = cx.new(|cx| CoinPreview::new(backend.clone(), page, cx));
        cx.subscribe(&preview, |this, _, step: &Step, cx| this.step(step.0, cx))
            .detach();
        let news = cx.new(|_| CoinNews::new(backend.clone()));
        // Its first item and its last change how much of the column it takes.
        cx.observe(&news, |this, _, cx| {
            // The table may be shorter for the news of the coin just chosen, and its row under them.
            // News that come later do not move a table the trader has scrolled away.
            if std::mem::take(&mut this.companion.news_due)
                && let Some(line) = this.chosen_line()
            {
                let nearest = ScrollStrategy::Nearest;
                this.rows_scroll.scroll_to_item(line, nearest);
            }
            cx.notify();
        })
        .detach();
        let coins = backend.read(cx).layout.screener_coins.as_deref();
        Self {
            on: coins.and_then(|coins| coins.preview).unwrap_or(true),
            news_on: coins.and_then(|coins| coins.news).unwrap_or(true),
            awaited: coins.is_some_and(|coins| coins.coin.is_some()),
            place: coins.and_then(|coins| coins.coin.clone()),
            preview,
            news,
            news_due: false,
            // The first draw knows.
            fits: false,
            line: 0,
            side: Split::new(cx),
            under: Split::new(cx),
        }
    }

    /// The preview's header may draw the exchange logos.
    pub(super) fn logos_ready(&self, cx: &mut App) {
        self.preview
            .update(cx, |preview, cx| preview.logos_ready(cx));
    }
}

/// The least width of the table with `columns` columns, in pixels.
///
/// Args:
///     scale: Pixels per design unit.
fn table_floor(columns: usize, scale: f32) -> f32 {
    columns_floor(columns).max(TABLE_MIN_W * scale)
}

/// Width the preview opens with in a window `room` wide: the stored one, or what the columns leave of
/// it, up to its share. The table always keeps its least. `None` when there is no room for both.
///
/// Args:
///     stored: What the trader dragged it to, in design units.
///     table: The table's least width ([`table_floor`]).
///     columns: The columns' own widths together, in pixels.
///     scale: Pixels per design unit.
fn preview_width(
    stored: Option<f32>,
    room: f32,
    table: f32,
    columns: f32,
    scale: f32,
) -> Option<f32> {
    let least = PREVIEW_MIN_W * scale;
    let most = room - table;
    let wanted = match stored.filter(|width| width.is_finite()) {
        Some(width) => width * scale,
        None => (room * PREVIEW_SHARE).min(room - columns),
    };
    (most >= least).then(|| wanted.clamp(least, most))
}

/// The line `by` lines from the chosen coin, if the list has one.
///
/// Args:
///     line: The coin's own line, `None` when the list does not hold it.
///     was: The line it was last on. The coin that took its place is the next one.
///     len: Lines listed.
fn line_from(line: Option<usize>, was: usize, by: isize, len: usize) -> Option<usize> {
    let to = match line {
        Some(line) => line.checked_add_signed(by)?,
        None if by > 0 => was,
        None => was.min(len).checked_sub(1)?,
    };
    (to < len).then_some(to)
}

impl ScreenerView {
    /// Whether the preview is beside the table: switched on, with room for it.
    pub(super) fn previewing(&self) -> bool {
        self.companion.on && self.companion.fits
    }

    /// Whether anything shows the chosen coin, so that there is a coin to choose.
    fn choosing(&self) -> bool {
        self.previewing() || self.companion.news_on
    }

    /// Whether one click on a coin's name only chooses the coin, and it takes two to open it: the trader
    /// asked for that, and there is something to show the coin in. With nothing, the one click would do
    /// nothing at all.
    pub(super) fn name_waits(&self, cx: &App) -> bool {
        self.choosing() && name_by_double(&self.backend.read(cx).layout)
    }

    /// Start or stop the preview when what decides it changed, and hand out the chosen coin.
    pub(super) fn sync_preview(&mut self, cx: &mut Context<Self>) {
        let shown = self.shown_on_screen && self.previewing();
        if self.shown_on_screen {
            self.follow_rows(cx);
        }
        self.companion
            .preview
            .update(cx, |preview, cx| preview.set_shown(shown, cx));
    }

    /// The bar's Preview switch was pressed.
    pub(super) fn set_preview(&mut self, on: bool, cx: &mut Context<Self>) {
        self.companion.on = on;
        self.store_coins(cx, |coins| coins.preview = Some(on));
        self.sync_preview(cx);
        cx.notify();
    }

    /// The bar's News switch was pressed.
    pub(super) fn set_news(&mut self, on: bool, cx: &mut Context<Self>) {
        self.companion.news_on = on;
        // They open over the last lines of the table, the chosen one's too.
        self.companion.news_due = on;
        self.store_coins(cx, |coins| coins.news = Some(on));
        if !on {
            self.companion.news.update(cx, |news, _| news.rest());
        }
        self.follow_rows(cx);
        cx.notify();
    }

    /// Change what the layout keeps about the preview and the news.
    fn store_coins(
        &self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut moon_core::config::ScreenerCoins),
    ) {
        self.backend.update(cx, |b, _| {
            change(b.layout.screener_coins.get_or_insert_default());
            b.layout_dirty = true;
        });
    }

    /// The coin of a line, on the core its chart is opened on.
    fn coin_at(&self, line: usize) -> Option<(CoreId, String)> {
        let row = &self.rows.get(line)?.chart_entry(&self.prepared.entries).row;
        Some((row.core, row.market.clone()))
    }

    /// The line of the chosen coin.
    fn chosen_line(&self) -> Option<usize> {
        let chosen = self.chosen.as_ref()?;
        let entries = &self.prepared.entries;
        self.rows
            .iter()
            .position(|row| is_chosen(Some(chosen), row, entries))
    }

    /// The line of a stored coin, on whichever core lists it.
    fn stored_line(&self, coin: &ScreenerCoin) -> Option<usize> {
        self.rows.iter().position(|row| {
            let lead = &self.prepared.entries[row.lead];
            lead.row.market == coin.market
                && lead.venue.id.map(exchange_key).as_ref() == Some(&coin.exchange)
        })
    }

    /// The line the choice has to move to without the trader's hand: the coin the last window was left
    /// on, once it is listed; the chosen coin's line on another core, once its own is gone.
    fn moved_line(&self, chosen: Option<usize>) -> Option<usize> {
        if chosen.is_some() && !self.companion.awaited {
            return None;
        }
        self.stored_line(self.companion.place.as_ref()?)
    }

    /// A coin of a core by the core's exchange.
    fn place_of(&self, (core, market): &(CoreId, String), cx: &App) -> Option<ScreenerCoin> {
        let venue = self.backend.read(cx).session.core_venues().get(core)?;
        Some(ScreenerCoin {
            exchange: exchange_key(venue.id),
            market: market.clone(),
        })
    }

    /// The trader clicked a line. With nothing to show the coin in, a click chooses nothing.
    pub(super) fn choose_line(&mut self, line: usize, cx: &mut Context<Self>) {
        if self.choosing()
            && let Some(coin) = self.coin_at(line)
        {
            self.choose(coin, cx);
        }
    }

    /// Make `coin` the chosen one, and remember it for the next window.
    pub(super) fn choose(&mut self, coin: (CoreId, String), cx: &mut Context<Self>) {
        let place = self.place_of(&coin, cx);
        self.companion.awaited = false;
        // The first row is shown without being stored: a click on it is still a choice.
        let coins = self.backend.read(cx).layout.screener_coins.as_deref();
        if place.is_some() && coins.and_then(|coins| coins.coin.as_ref()) != place.as_ref() {
            let stored = place.clone();
            self.store_coins(cx, |coins| coins.coin = stored);
        }
        self.companion.place = place;
        if self.chosen.as_ref() == Some(&coin) {
            return;
        }
        // The same coin of another core has the same news: nothing will answer.
        if self.chosen.as_ref().is_none_or(|was| was.1 != coin.1) {
            self.companion.news_due = self.companion.news_on;
        }
        self.chosen = Some(coin);
        self.follow_rows(cx);
        cx.notify();
    }

    /// Choose the coin `by` lines further and bring its line into view.
    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let to = line_from(self.chosen_line(), self.companion.line, by, self.rows.len());
        if let Some((to, coin)) = to.and_then(|to| Some((to, self.coin_at(to)?))) {
            self.rows_scroll.scroll_to_item(to, ScrollStrategy::Nearest);
            self.choose(coin, cx);
        }
    }

    /// The list was built anew, or another coin chosen: find the coin's line, and hand the coin as the
    /// row has it to the preview and the news. For a row whose numbers moved neither does anything but
    /// the preview, which prints the turnover of its last minute.
    pub(super) fn follow_rows(&mut self, cx: &mut Context<Self>) {
        if !self.choosing() {
            return;
        }
        let mut line = self.chosen_line();
        if let Some(to) = self.moved_line(line) {
            self.companion.awaited = false;
            (self.chosen, line) = (self.coin_at(to), Some(to));
        } else if self.chosen.is_none() {
            self.chosen = self.coin_at(0);
            line = self.chosen.as_ref().map(|_| 0);
            if !self.companion.awaited {
                let first = self.chosen.as_ref();
                self.companion.place = first.and_then(|coin| self.place_of(coin, cx));
            }
        }
        self.companion.line = line.unwrap_or(self.companion.line);
        let way = |by| line_from(line, self.companion.line, by, self.rows.len()).is_some();
        let ways = (way(-1), way(1));
        let coin = line.map(|line| {
            let entry = self.rows[line].chart_entry(&self.prepared.entries);
            let volume = entry.row.vol_1m;
            (PreviewCoin::of(entry), entry.row.market.clone(), volume)
        });
        let (preview, news) = (self.companion.preview.clone(), self.companion.news.clone());
        preview.update(cx, |preview, cx| preview.set_ways(ways, cx));
        // A coin that left the list keeps its chart; its news go on by its market.
        let market = match coin {
            Some((coin, market, volume)) => {
                preview.update(cx, |preview, cx| {
                    preview.show(coin, cx);
                    preview.set_volume(Some(volume), cx);
                });
                Some(market)
            }
            None => {
                preview.update(cx, |preview, cx| preview.set_volume(None, cx));
                self.chosen.as_ref().map(|(_, market)| market.clone())
            }
        };
        if let Some(market) = market.filter(|_| self.companion.news_on) {
            news.update(cx, |news, cx| news.follow(&market, cx));
        }
    }

    /// A key pressed anywhere on the tab but in the control bar: Esc puts down an armed tool, the arrows
    /// step through the rows while something is there to show them, and the rest scroll the table
    /// (`super::super::keys`).
    fn key_pressed(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if self.previewing() && key == "escape" && !modifiers.modified() {
            let preview = self.companion.preview.clone();
            if preview.update(cx, |preview, cx| preview.disarm(cx)) {
                cx.stop_propagation();
            }
            return;
        }
        if self.choosing()
            && let Some(by) = step_of(key, modifiers)
        {
            self.step(by, cx);
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if scroll_by_key(&self.rows_scroll, self.rows.len(), event, window, cx) {
            cx.notify();
        }
    }

    /// The modifier that points at a line of a chart was pressed or let go.
    pub(super) fn modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.previewing() {
            return;
        }
        // A pointer that left the window straight from a chart still rests there for it.
        let held = event.modifiers.secondary() && window.is_window_hovered();
        self.companion
            .preview
            .update(cx, |preview, cx| preview.modifier(held, cx));
    }

    /// Everything under the control bar: the table, and beside it the preview. It takes the keyboard for
    /// the tab, so the arrows reach the rows from the charts too.
    pub(super) fn content(
        &mut self,
        window: &mut Window,
        p: MoonPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let room = f32::from(window.viewport_size().width);
        let scale = design::ui_value(cx, 1.0);
        let table = table_floor(self.visible_cols.len(), scale);
        let coins = self.backend.read(cx).layout.screener_coins.as_deref();
        let stored = coins.and_then(|coins| coins.preview_width);
        // Asked only of a splitter the trader has not dragged.
        let columns = stored.map_or_else(
            || {
                let shown = COLS.iter().filter(|def| self.visible_cols.contains(def.0));
                declared_width(shown, cx)
            },
            |_| 0.0,
        );
        let width = preview_width(stored, room, table, columns, scale);
        let fits = width.is_some();
        if fits != self.companion.fits {
            cx.defer_in(window, move |this, _, cx| {
                this.companion.fits = fits;
                this.sync_preview(cx);
                cx.notify();
            });
        }
        let content = v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .track_focus(&self.focus)
            // A press lands on the table's own focus handle, which lives only as long as the elements
            // over it stay the same: the news of the next coin open, and the arrows would be dead.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)),
            )
            .on_key_down(cx.listener(Self::key_pressed));
        let coins = self.table_over_news(window, cx);
        let Some(width) = width.filter(|_| self.companion.on) else {
            return content.child(coins);
        };
        let side = self.companion.side.at(room, width, cx);
        let view = cx.entity().downgrade();
        content.child(
            moon_h_resizable("screener-preview-split")
                .with_state(side)
                .on_resize(move |state, _, cx| {
                    let scale = design::ui_value(cx, 1.0);
                    let Some(width) = state.read(cx).sizes().get(1).map(|w| w.as_f32() / scale)
                    else {
                        return;
                    };
                    let _ = view.update(cx, |this, cx| {
                        this.store_coins(cx, |coins| coins.preview_width = Some(width));
                        // The splitter follows the pointer until the next draw.
                        cx.notify();
                    });
                })
                .child(
                    moon_resizable_panel()
                        .size_range(px(table)..Pixels::MAX)
                        .child(coins),
                )
                .child(
                    moon_resizable_panel()
                        .size(px(width))
                        .size_range(px(PREVIEW_MIN_W * scale)..Pixels::MAX)
                        .child(
                            div()
                                .size_full()
                                .border_l(px(1.0))
                                .border_color(design::moon(p.border))
                                .child(
                                    AnyView::from(self.companion.preview.clone())
                                        .cached(StyleRefinement::default().size_full()),
                                ),
                        ),
                ),
        )
    }

    /// The table with the news of the chosen coin under it: at the height the trader gave them while
    /// there are any, and only their header otherwise. Switched off, the table alone.
    fn table_over_news(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let news = AnyView::from(self.companion.news.clone());
        let table = v_flex().size_full().child(self.table(cx));
        if !self.companion.news_on {
            return table.into_any_element();
        }
        if !self.companion.news.read(cx).is_open() {
            return v_flex()
                .size_full()
                .child(div().flex_1().min_h_0().w_full().child(table))
                // The height is the wrapper's: a cached view loses its own while the inspector picks,
                // and the news would take the whole column.
                .child(
                    div()
                        .flex_none()
                        .w_full()
                        .h(header_h(cx))
                        .child(news.cached(StyleRefinement::default().size_full())),
                )
                .into_any_element();
        }
        let coins = self.backend.read(cx).layout.screener_coins.as_deref();
        let height = coins
            .and_then(|coins| coins.news_height)
            .filter(|height| height.is_finite())
            .unwrap_or(NEWS_H)
            .max(NEWS_MIN_H);
        let height = design::ui_px(cx, height);
        let room = f32::from(window.viewport_size().height);
        let under = self.companion.under.at(room, f32::from(height), cx);
        let view = cx.entity().downgrade();
        moon_v_resizable("screener-news-split")
            .with_state(under)
            .on_resize(move |state, _, cx| {
                let scale = design::ui_value(cx, 1.0);
                let Some(height) = state.read(cx).sizes().get(1).map(|h| h.as_f32() / scale) else {
                    return;
                };
                let _ = view.update(cx, |this, cx| {
                    this.store_coins(cx, |coins| coins.news_height = Some(height));
                    cx.notify();
                });
            })
            .child(
                moon_resizable_panel()
                    .size_range(design::ui_px(cx, TABLE_MIN_H)..Pixels::MAX)
                    .child(table),
            )
            .child(
                moon_resizable_panel()
                    .size(height)
                    .size_range(design::ui_px(cx, NEWS_MIN_H)..Pixels::MAX)
                    .child(news.cached(StyleRefinement::default().size_full())),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
