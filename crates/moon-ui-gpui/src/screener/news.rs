//! The news of the coin chosen in the coin table, under the table: the newest few, in the card the
//! chart reads its news marks out on (`panels::news`).
//!
//! The table tells it the coin with each of its publications ([`CoinNews::follow`]); the news are
//! collected again only when the coin, the news or the tag settings moved, and it repaints only when
//! the coin or what it shows did: a coin with no news is an answer the table waits for too. With
//! nothing to show it is its header. The bar's News switch shows and hides it.
//!
//! The box opens and closes with the coin, and the table over it gives the height. So another coin's
//! news come only after the time of a double click: opened at once, the box would slide under the
//! pointer between the two clicks on a low row, and the coin would not open.

use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_chart::news_marks::NewsMark;
use moon_core::feed::NewsItem;
use moon_core::util::now_unix_ms_i64;
use moon_ui::{MoonPalette, MoonScrollableElement as _, h_flex, v_flex};
use rust_i18n::t;

use crate::panels::{coin_news, coin_news_sig, news_row};
use crate::{Backend, design};

/// The most items shown.
const NEWEST: usize = 5;

/// How long another coin has to stay chosen before its news take the place of the last one's: the
/// time of a double click, as Windows ships it.
const COIN_PAUSE: Duration = Duration::from_millis(500);

/// Height of the header, which is the whole box while it has nothing to show.
pub(super) fn header_h(cx: &App) -> Pixels {
    design::fit_h_px(cx, 22.0, 14.0, 4.0)
}

/// The news box of the coin table.
pub(super) struct CoinNews {
    backend: Entity<Backend>,
    market: String,
    /// The coin that is to come after [`COIN_PAUSE`], and the wait for it.
    next: Option<(String, Task<()>)>,
    /// What the items were collected under ([`coin_news_sig`]).
    sig: u64,
    /// Newest first.
    items: Vec<(NewsItem, NewsMark)>,
}

impl CoinNews {
    pub(super) fn new(backend: Entity<Backend>) -> Self {
        Self {
            backend,
            market: String::new(),
            next: None,
            sig: 0,
            items: Vec::new(),
        }
    }

    /// Show the news of `market`'s coin as they are now, or after [`COIN_PAUSE`] when another coin's
    /// are shown.
    pub(super) fn follow(&mut self, market: &str, cx: &mut Context<Self>) {
        if self.market == market {
            // Back on it before the other one's came: an answer too.
            if self.next.take().is_some() {
                cx.notify();
            }
            let sig = coin_news_sig(self.backend.read(cx), MoonPalette::active(cx));
            if self.sig != sig {
                self.collect(cx);
            }
        } else if self.market.is_empty() {
            self.market = market.to_string();
            self.collect(cx);
            cx.notify();
        } else if self.next.as_ref().is_none_or(|(next, _)| next != market) {
            let wait = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(COIN_PAUSE).await;
                let _ = this.update(cx, |this, cx| {
                    if let Some((market, _)) = this.next.take() {
                        this.market = market;
                        this.collect(cx);
                        cx.notify();
                    }
                });
            });
            self.next = Some((market.to_string(), wait));
        }
    }

    /// Switched off: forget the coin, so that the one chosen meanwhile comes at once.
    pub(super) fn rest(&mut self) {
        self.market.clear();
        self.next = None;
        self.items.clear();
    }

    /// Read the coin's news anew.
    fn collect(&mut self, cx: &mut Context<Self>) {
        let p = MoonPalette::active(cx);
        let b = self.backend.read(cx);
        self.sig = coin_news_sig(b, p);
        let mut items = coin_news(b, &self.market, p);
        items.reverse();
        items.truncate(NEWEST);
        if self.items != items {
            self.items = items;
            cx.notify();
        }
    }

    /// Whether there are items, and the box wants more than its header.
    pub(super) fn is_open(&self) -> bool {
        !self.items.is_empty()
    }

    fn header(&self, p: MoonPalette, cx: &Context<Self>) -> impl IntoElement {
        let title = match self.is_open() {
            true => t!("screener.news.title"),
            false => t!("screener.news.none"),
        };
        h_flex()
            .flex_none()
            .w_full()
            .h(header_h(cx))
            .px(design::ui_px(cx, 8.0))
            .items_center()
            .border_t(px(1.0))
            .border_color(design::moon(p.border))
            .text_color(design::moon(p.text_muted))
            .child(div().min_w_0().truncate().child(title.to_string()))
    }
}

impl Render for CoinNews {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let now_ms = now_unix_ms_i64();
        v_flex()
            .size_full()
            .overflow_hidden()
            .font_family(design::ui_font())
            .text_size(design::t_body(cx))
            .child(self.header(p, cx))
            .when(self.is_open(), |page| {
                let items = self.items.iter();
                page.child(
                    div()
                        .id("screener-news-list")
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_y_scrollbar()
                        .child(
                            v_flex()
                                .w_full()
                                .gap(design::ui_px(cx, 8.0))
                                .px(design::ui_px(cx, 8.0))
                                .pb(design::ui_px(cx, 8.0))
                                .children(
                                    items.map(|(item, mark)| news_row(item, mark, now_ms, p, cx)),
                                ),
                        ),
                )
            })
    }
}
