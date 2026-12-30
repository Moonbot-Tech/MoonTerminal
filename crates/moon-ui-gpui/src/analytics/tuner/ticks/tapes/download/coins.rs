//! The coins of an order. With a core of the exchange connected they are ticked off its list, which
//! comes with what each turned over in a day; without one they are typed by name.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::*;
use moon_core::automation::candles::venue_of_key;
use moon_core::market::MarketDataSource;
use moon_core::session::CoreId;
use moon_core::symbol::{Exchange, coin_match_key, coin_of_market_on, is_usd_stable, parse};
use moon_core::util::fmt::{Form, short};
use moon_core::venue::MarketKind;
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonVariant, MoonCheckbox, MoonDisclosureDirection,
    MoonInput, MoonInputEvent, MoonInputState, MoonPalette, MoonPopover, MoonPopoverPlacement,
    MoonScrollbarVisibility, MoonSize, MoonVirtualList, MoonVirtualListScrollHandle, h_flex,
    v_flex,
};
use rust_i18n::t;

use super::DownloadWindow;
use crate::Backend;
use crate::backend::tape_download::reach;
use crate::design::{self, moon};

/// Of the list under the button: its width, font-scaled px, and how many rows are seen at once.
const LIST_W: f32 = 340.0;
const ROWS: usize = 10;

/// How many coins are named before the rest are counted.
pub(super) const NAMED: usize = 3;

/// How many the most traded ones are until the user says otherwise.
const TOP: &str = "50";

/// How names are typed in a row: coins, which are not translated.
const EXAMPLE: &str = "BNT, RLC, SUSHI";

/// A coin the exchange lists.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Listed {
    pub(super) market: String,
    pub(super) coin: String,
    /// The coin itself, whatever the exchange calls its token (`BONK` for `1000BONK`); empty for a
    /// row the list does not have.
    pub(super) identity: String,
    /// Over the last day, in dollars; `None` where the quote cannot be told in them.
    pub(super) turnover: Option<f64>,
}

/// The exchange's list as far as it is known.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum List {
    /// No core of the exchange is connected.
    #[default]
    NoCore,
    /// One is, and its list has not come yet.
    Coming,
    /// The most traded first.
    Known(Arc<[Listed]>),
}

/// What a list was last looked for by: the cores of the exchange, and what each had of it.
type LookedBy = Vec<(CoreId, Option<(CoreId, u64, u64)>)>;

pub(super) struct Coins {
    pub(super) list: List,
    looked_by: Option<LookedBy>,
    reading: Option<Task<()>>,
    /// The ticked ones, by their markets.
    picked: BTreeSet<String>,
    is_open: bool,
    search: Entity<MoonInputState>,
    top: Entity<MoonInputState>,
    /// The names typed where there is no list.
    typed: Entity<MoonInputState>,
    scroll: MoonVirtualListScrollHandle,
}

/// The connected cores of an exchange, in the order of the list of servers.
fn cores_of(backend: &Backend, exchange: &str) -> Vec<CoreId> {
    let source = backend.session.market_source();
    let ids = backend.config.servers.iter().map(|server| server.id);
    let is_there = |core: &CoreId| {
        let address = source.replay_address(*core);
        address.is_ok_and(|address| address.exchange_key == exchange)
    };
    ids.filter(is_there).collect()
}

/// The coins an exchange lists in the quotes its cores trade in, the most traded first. Off the UI
/// thread: it goes over every market there is.
fn read(source: &MarketDataSource, exchange: &str, cores: &[CoreId]) -> Vec<Listed> {
    let quotes: HashSet<String> = (cores.iter())
        .filter_map(|&core| source.traded_quote(core))
        .collect();
    let mut seen: HashSet<CoreId> = HashSet::new();
    let mut listed: Vec<(String, Listed)> = Vec::new();
    for &core in cores {
        let Some(provider) = source.provider_of(core).filter(|of| seen.insert(*of)) else {
            continue;
        };
        let rows = source.screener_market_rows(provider);
        let names: Vec<&str> = rows.iter().map(|row| row.market.as_str()).collect();
        let labels = source.market_labels(provider, &names);
        let mut rates: HashMap<String, Option<f64>> = HashMap::new();
        for (row, label) in rows.iter().zip(labels) {
            if reach(exchange, Some(&row.market)).is_err() {
                continue;
            }
            let quote = label.quote.to_uppercase();
            let rate = *(rates.entry(quote.clone()))
                .or_insert_with(|| source.quote_usd_rate(provider, &row.market));
            let turnover = rate.map(|rate| rate * row.vol_24h);
            listed.push((
                quote,
                Listed {
                    market: row.market.clone(),
                    coin: label.display_coin().to_string(),
                    identity: label.identity(),
                    turnover: turnover.filter(|of| of.is_finite()),
                },
            ));
        }
    }
    // What the cores do not trade in is there to be typed: a list with every coin twice is of no use.
    let is_traded = |(quote, _): &(String, Listed)| quotes.contains(quote);
    if listed.iter().any(is_traded) {
        listed.retain(is_traded);
    }
    in_order(listed.into_iter().map(|(_, of)| of).collect())
}

/// The most traded first, each market once.
fn in_order(mut listed: Vec<Listed>) -> Vec<Listed> {
    listed.sort_by(|a, b| {
        let turnover = |of: &Listed| of.turnover.unwrap_or(-1.0);
        (turnover(b).total_cmp(&turnover(a))).then_with(|| a.market.cmp(&b.market))
    });
    let mut seen = HashSet::new();
    listed.retain(|of| seen.insert(of.market.clone()));
    listed
}

/// The markets meant by names typed in a row: a market's own name is taken as it is, a coin's is
/// spelled as the exchange spells it against the dollar.
pub(super) fn markets_of(text: &str, exchange: &str) -> Vec<String> {
    let code = exchange
        .split_once(':')
        .and_then(|(code, _)| code.parse().ok());
    let family = code.map_or(Exchange::Unknown, Exchange::from_code);
    let is_spot = venue_of_key(exchange).is_some_and(|venue| venue.kind == MarketKind::Spot);
    let mut out: Vec<String> = Vec::new();
    for word in words_of(text) {
        let word = word.to_uppercase();
        let market = if is_market(&word, family) {
            word
        } else {
            // Of the two ways of OKX the perpetual comes first.
            let spelled: Vec<String> = parse::market_names_for(&word, "USDT", family).collect();
            let market = if is_spot {
                spelled.last()
            } else {
                spelled.first()
            };
            market.cloned().unwrap_or(word)
        };
        if !out.contains(&market) {
            out.push(market);
        }
    }
    out
}

/// The names typed in a row.
fn words_of(text: &str) -> impl Iterator<Item = &str> {
    let words = text.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';'));
    words.filter(|word| !word.is_empty())
}

/// Whether a word names a market and not a coin. Not by any quote it may end with: `WBTC` and `PYUSD`
/// are coins.
fn is_market(word: &str, family: Exchange) -> bool {
    let parts = parse::split_market(word, family);
    let is_dollar = is_usd_stable(parts.quote) && parts.quote != "USD";
    let by_quote = is_dollar && !parts.base.is_empty();
    let is_perp = family == Exchange::Bybit && word.len() > 4 && word.ends_with("PERP");
    by_quote || is_perp || (word.contains(['_', '-']) && !parts.quote.is_empty())
}

/// The markets of a row of names in the search: more than one market is a list, one word is a search.
/// A coin the exchange's list carries under another market (`BONK` as `1000BONKUSDT`, `BTC` as the
/// USDC one) is that market, the exchange's own token first; a market typed whole is kept as typed.
fn list_of(search: &str, exchange: &str, listed: &[Listed]) -> Option<Vec<String>> {
    let markets = markets_of(search, exchange);
    if markets.len() < 2 {
        return None;
    }
    let typed = search.to_uppercase();
    let mut out: Vec<String> = Vec::new();
    for market in markets {
        let as_is = words_of(&typed).any(|word| word == market)
            || listed.iter().any(|of| of.market == market);
        let key = coin_match_key(&coin_name(&market, &List::NoCore, exchange));
        let by_token = || listed.iter().find(|of| coin_match_key(&of.coin) == key);
        let by_coin = || listed.iter().find(|of| coin_match_key(&of.identity) == key);
        let same_coin = (!as_is).then(|| by_token().or_else(by_coin)).flatten();
        let market = same_coin.map_or(market, |of| of.market.clone());
        if !out.contains(&market) {
            out.push(market);
        }
    }
    Some(out)
}

/// A row for a market the exchange's list does not have.
fn unlisted(market: String, exchange: &str) -> Listed {
    Listed {
        coin: coin_name(&market, &List::NoCore, exchange),
        identity: String::new(),
        market,
        turnover: None,
    }
}

/// The rows under the search: the coins of a typed list, or what the search finds with, above it,
/// what is ticked or typed and is not on the exchange's list.
fn shown(
    listed: &[Listed],
    picked: &BTreeSet<String>,
    search: &str,
    exchange: &str,
) -> Vec<Listed> {
    if let Some(list) = list_of(search, exchange, listed) {
        let row = |market: String| {
            let of = listed.iter().find(|of| of.market == market);
            of.cloned().unwrap_or_else(|| unlisted(market, exchange))
        };
        return list.into_iter().map(row).collect();
    }
    let mut rows: Vec<Listed> = found(listed, search).into_iter().cloned().collect();
    // One the exchange lists no more is not in the list, and may be had all the same.
    let known = |market: &str| listed.iter().any(|of| of.market == market);
    let added = picked.iter().filter(|of| !known(of.as_str())).cloned();
    let typed = markets_of(search, exchange).into_iter();
    let typed = typed.filter(|of| rows.is_empty() && !known(of));
    let beside: BTreeSet<String> = added.chain(typed).collect();
    rows.splice(0..0, beside.into_iter().map(|of| unlisted(of, exchange)));
    rows
}

/// Tick the coins of a typed list, beside the ones already ticked. Whether there was a list.
fn tick_list(
    picked: &mut BTreeSet<String>,
    search: &str,
    exchange: &str,
    listed: &[Listed],
) -> bool {
    let list = list_of(search, exchange, listed);
    let is_list = list.is_some();
    picked.extend(list.into_iter().flatten());
    is_list
}

/// A pasted text of several lines as one line; `None` where there is one line and the input may take
/// it itself. The single-line input drops line feeds, which glues the names on their two sides.
fn one_line(text: &str) -> Option<String> {
    let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    text.contains('\n')
        .then(|| lines.collect::<Vec<_>>().join(" "))
}

/// What a market is called in a sentence.
fn coin_name(market: &str, list: &List, exchange: &str) -> String {
    if let List::Known(listed) = list
        && let Some(of) = listed.iter().find(|of| of.market == market)
    {
        return of.coin.clone();
    }
    let code = exchange
        .split_once(':')
        .and_then(|(code, _)| code.parse().ok());
    let family = code.map_or(Exchange::Unknown, Exchange::from_code);
    let coin = coin_of_market_on(market, family);
    if coin.is_empty() { market } else { coin }.to_string()
}

/// "ACE, FET, MEME and 47 more".
pub(super) fn names_text(markets: &[String], list: &List, exchange: &str) -> String {
    let named = markets.iter().take(NAMED);
    let named: Vec<String> = named.map(|of| coin_name(of, list, exchange)).collect();
    let named = named.join(", ");
    match markets.len().saturating_sub(NAMED) {
        0 => named,
        more => t!("backtest_download.coins.more", names = named, n = more).to_string(),
    }
}

/// The listed coins a search leaves.
fn found<'a>(listed: &'a [Listed], search: &str) -> Vec<&'a Listed> {
    let search = search.trim();
    let (key, name) = (coin_match_key(search), search.to_uppercase());
    let is_found = |of: &&Listed| {
        search.is_empty() || coin_match_key(&of.coin).contains(&key) || of.market.contains(&name)
    };
    listed.iter().filter(is_found).collect()
}

impl Coins {
    pub(super) fn new(window: &mut Window, cx: &mut Context<DownloadWindow>) -> Self {
        let input = |text: &'static str, window: &mut Window, cx: &mut Context<DownloadWindow>| {
            cx.new(|cx| MoonInputState::new(window, cx).default_value(text))
        };
        let (search, top) = (input("", window, cx), input(TOP, window, cx));
        let typed = input("", window, cx);
        // A list typed into the search is ticked when it is finished, not by the keystroke: `ET` of
        // a coming `ETH` would be ticked and stay.
        cx.subscribe_in(
            &search,
            window,
            |this, _, event: &MoonInputEvent, window, cx| match event {
                MoonInputEvent::Change => cx.notify(),
                MoonInputEvent::PressEnter { .. } | MoonInputEvent::Blur => {
                    this.finish_list(window, cx)
                }
                _ => {}
            },
        )
        .detach();
        cx.subscribe_in(
            &top,
            window,
            |this, _, event: &MoonInputEvent, window, cx| match event {
                MoonInputEvent::PressEnter { .. } => this.tick_top(window, cx),
                MoonInputEvent::Change => cx.notify(),
                _ => {}
            },
        )
        .detach();
        cx.subscribe_in(
            &typed,
            window,
            |this, _, event: &MoonInputEvent, window, cx| match event {
                MoonInputEvent::Change => this.form_changed(window, cx),
                MoonInputEvent::PressEnter { .. } => this.give_order(cx),
                _ => {}
            },
        )
        .detach();
        Self {
            list: List::NoCore,
            looked_by: None,
            reading: None,
            picked: BTreeSet::new(),
            is_open: false,
            search,
            top,
            typed,
            scroll: MoonVirtualListScrollHandle::new(),
        }
    }

    /// Another exchange: its coins have other names. What was typed for want of a list is asked for
    /// there too, unless a list has taken it since.
    pub(super) fn forget(&mut self, window: &mut Window, cx: &mut Context<DownloadWindow>) {
        if matches!(self.list, List::Known(_)) {
            (self.typed).update(cx, |typed, cx| typed.set_value("", window, cx));
        }
        (self.list, self.looked_by) = (List::NoCore, None);
        self.reading = None;
        self.picked.clear();
        self.is_open = false;
    }

    /// The markets asked for, in the order they are told in.
    pub(super) fn markets(&self, exchange: &str, cx: &App) -> Vec<String> {
        let List::Known(listed) = &self.list else {
            return markets_of(&self.typed.read(cx).value(), exchange);
        };
        let is_listed: HashSet<&str> = listed.iter().map(|of| of.market.as_str()).collect();
        let listed = listed.iter().map(|of| &of.market);
        let listed = listed.filter(|of| self.picked.contains(*of));
        let rest = self
            .picked
            .iter()
            .filter(|of| !is_listed.contains(of.as_str()));
        listed.chain(rest).cloned().collect()
    }

    fn top(&self, cx: &App) -> Option<usize> {
        let typed = self.top.read(cx).value();
        typed.trim().parse().ok().filter(|top| *top > 0)
    }
}

impl DownloadWindow {
    /// Look for the exchange's list where there is none yet and something has moved since it was last
    /// looked for. Asked with every word of the backend, so without news it reads nothing.
    pub(super) fn look_for_coins(&mut self, cx: &mut Context<Self>) {
        let coins = &self.form.coins;
        if matches!(coins.list, List::Known(_)) || coins.reading.is_some() {
            return;
        }
        let backend = self.backend.read(cx);
        let source = backend.session.market_source();
        let cores = cores_of(backend, &self.form.exchange);
        let by: LookedBy = (cores.iter())
            .map(|&core| (core, source.catalog_revision(core)))
            .collect();
        if coins.looked_by.as_ref() == Some(&by) {
            return;
        }
        self.form.coins.looked_by = Some(by);
        self.form.look_again(&self.backend, cx);
        let list = match cores.is_empty() {
            true => List::NoCore,
            false => List::Coming,
        };
        if self.form.coins.list != list {
            self.form.coins.list = list;
            cx.notify();
        }
        if cores.is_empty() {
            return;
        }
        self.read_coins(cores, cx);
    }

    /// Read the exchange's list; the one there is stands until the new one is here.
    fn read_coins(&mut self, cores: Vec<CoreId>, cx: &mut Context<Self>) {
        let source = self.backend.read(cx).session.market_source();
        let exchange = self.form.exchange.clone();
        self.form.coins.reading = Some(cx.spawn(async move |this, cx| {
            let read = cx.background_spawn(async move { read(&source, &exchange, &cores) });
            let listed = read.await;
            let _ = this.update(cx, |this, cx| {
                let coins = &mut this.form.coins;
                coins.reading = None;
                if listed.is_empty() {
                    return;
                }
                if !matches!(coins.list, List::Known(_)) {
                    // What was typed while there was no list is asked for as before.
                    let typed = markets_of(&coins.typed.read(cx).value(), &this.form.exchange);
                    coins.picked = typed.into_iter().collect();
                }
                coins.list = List::Known(listed.into());
                cx.notify();
            });
        }));
    }

    /// Open or close the list. The turnover is of the last day, and the window may have been open for
    /// longer: the list is read again as it opens.
    fn show_coins(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.form.coins.is_open = open;
        if open {
            self.form.coins.search.update(cx, |search, cx| {
                search.set_value("", window, cx);
                search.focus(window, cx);
            });
            let cores = cores_of(self.backend.read(cx), &self.form.exchange);
            if !cores.is_empty() {
                self.read_coins(cores, cx);
            }
        }
        // Closing leaves the box: a typed list is not lost with the popover.
        if !open {
            self.finish_list(window, cx);
        }
        cx.notify();
    }

    /// The list typed into the search is finished: tick it and count the order anew.
    fn finish_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.take_list(window, cx) {
            self.form_changed(window, cx);
        }
    }

    /// Tick the list typed into the search and clear the box; whether there was one. Whatever acts
    /// on the ticks from inside the popover takes it first: its buttons do not move the focus.
    fn take_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let coins = &mut self.form.coins;
        let List::Known(listed) = &coins.list else {
            return false;
        };
        let search = coins.search.read(cx).value();
        if !tick_list(&mut coins.picked, &search, &self.form.exchange, listed) {
            return false;
        }
        (coins.search).update(cx, |search, cx| search.set_value("", window, cx));
        true
    }

    fn tick(&mut self, market: String, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.take_list(window, cx);
        match on {
            true => self.form.coins.picked.insert(market),
            false => self.form.coins.picked.remove(&market),
        };
        self.form_changed(window, cx);
    }

    /// Tick the most traded ones, and no others.
    fn tick_top(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.take_list(window, cx);
        let coins = &self.form.coins;
        let (List::Known(listed), Some(top)) = (&coins.list, coins.top(cx)) else {
            return;
        };
        self.form.coins.picked = listed
            .iter()
            .take(top)
            .map(|of| of.market.clone())
            .collect();
        self.form_changed(window, cx);
    }

    /// The field of the coins.
    pub(super) fn coins_field(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let coins = &self.form.coins;
        let note = |text: String| {
            div()
                .w_full()
                .text_size(design::t_caption(cx))
                .text_color(moon(p.text_muted))
                .child(text)
        };
        let listed = match &coins.list {
            List::Known(listed) => listed,
            list => {
                let why = match list {
                    List::Coming => t!("backtest_download.coins.coming"),
                    _ => t!("backtest_download.coins.no_core"),
                };
                return v_flex()
                    .w_full()
                    .min_w_0()
                    .gap(design::ui_px(cx, 3.0))
                    .child(one_line_paste(
                        &coins.typed,
                        MoonInput::new("tape-download-coins")
                            .state(&coins.typed)
                            .placeholder(EXAMPLE)
                            .size(design::INPUT_SIZE),
                    ))
                    .child(note(why.to_string()))
                    .into_any_element();
            }
        };
        let markets = coins.markets(&self.form.exchange, cx);
        let label = match markets.is_empty() {
            true => t!("backtest_download.coins.pick").to_string(),
            false => names_text(&markets, &coins.list, &self.form.exchange),
        };
        let trigger = MoonButton::new("tape-download-coins-open")
            .label(label)
            .variant(MoonButtonVariant::Soft)
            .mono(false)
            .trailing_icon(MoonButtonIconSlot::caret(
                MoonDisclosureDirection::DownUp,
                coins.is_open,
            ))
            .render();
        let view = cx.entity();
        let popover = MoonPopover::new("tape-download-coins-list")
            .placement(MoonPopoverPlacement::BottomStart)
            .content_width_font(LIST_W)
            .close_on_content_click(false)
            .open(coins.is_open)
            .on_open_change(move |open, window, app| {
                view.update(app, |this, cx| this.show_coins(open, window, cx));
            })
            .trigger(trigger);
        // A popover takes its content whether it is open or not.
        let popover = match coins.is_open {
            true => popover.content(self.coins_list(listed, p, cx)),
            false => popover,
        };
        // As wide as its words, and the list hangs from its left edge.
        h_flex().w_full().child(popover).into_any_element()
    }

    /// What is behind the button: a search, the ways to tick many at once, and the coins.
    fn coins_list(&self, listed: &Arc<[Listed]>, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let coins = &self.form.coins;
        let button = |id: &'static str, label: String| {
            MoonButton::new(id)
                .label(label)
                .variant(MoonButtonVariant::Soft)
                .mono(false)
        };
        let search = coins.search.read(cx).value().to_string();
        let is_list = list_of(&search, &self.form.exchange, listed).is_some();
        let rows = shown(listed, &coins.picked, &search, &self.form.exchange);
        let picked: Rc<HashSet<String>> = Rc::new(coins.picked.iter().cloned().collect());
        let row_h = f32::from(design::fit_h_px(cx, 24.0, 12.0, 6.0));
        let height = row_h * rows.len().clamp(1, ROWS) as f32;
        let weak = cx.entity().downgrade();
        let count = rows.len();
        let list = MoonVirtualList::new("tape-download-coins-rows", count, row_h, {
            move |ix, _, app| match rows.get(ix) {
                Some(of) => coin_row(of, picked.contains(&of.market), weak.clone(), p, app),
                None => div().into_any_element(),
            }
        })
        .track_scroll(&coins.scroll)
        .surface(false)
        .border(false)
        .radius(0.0)
        .scrollbar_visibility(MoonScrollbarVisibility::Hover);
        let markets: Arc<[Listed]> = Arc::clone(listed);
        let ways = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(design::ui_px(cx, 6.0))
            .child(
                button(
                    "tape-download-coins-top",
                    t!("backtest_download.coins.top").to_string(),
                )
                .disabled(coins.top(cx).is_none())
                .on_click(cx.listener(|this, _, window, cx| this.tick_top(window, cx)))
                .render(),
            )
            .child(
                div().flex_none().w(design::font_w_px(cx, 46.0)).child(
                    MoonInput::new("tape-download-coins-top-n")
                        .state(&coins.top)
                        .mono(true)
                        .size(design::INPUT_SIZE),
                ),
            )
            .child(t!("backtest_download.coins.top_by").to_string())
            .child(
                MoonButton::new("tape-download-coins-about")
                    .label("?")
                    .size(MoonSize::Xs)
                    .variant(MoonButtonVariant::Ghost)
                    .tooltip(t!("backtest_download.coins.top_tip").to_string())
                    .render(),
            )
            .child(div().flex_1())
            .child(
                button(
                    "tape-download-coins-all",
                    t!("backtest_download.coins.all", n = listed.len()).to_string(),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.take_list(window, cx);
                    let all = markets.iter().map(|of| of.market.clone());
                    this.form.coins.picked.extend(all);
                    this.form_changed(window, cx);
                }))
                .render(),
            )
            .child(
                button(
                    "tape-download-coins-none",
                    t!("backtest_download.coins.none").to_string(),
                )
                .disabled(coins.picked.is_empty())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.take_list(window, cx);
                    this.form.coins.picked.clear();
                    this.form_changed(window, cx);
                }))
                .render(),
            );
        v_flex()
            .id("tape-download-coins-body")
            .w_full()
            .gap(design::ui_px(cx, 6.0))
            .font_family(design::ui_font())
            .text_size(design::t_body(cx))
            .text_color(moon(p.text_soft))
            .child(one_line_paste(
                &coins.search,
                MoonInput::new("tape-download-coins-search")
                    .state(&coins.search)
                    .placeholder(t!("backtest_download.coins.search").to_string())
                    .size(design::INPUT_SIZE),
            ))
            .child(ways)
            .child(match count {
                0 => crate::load_state::muted(
                    t!("backtest_download.coins.found_none").to_string(),
                    4.0,
                    p,
                    cx,
                ),
                _ => div()
                    .w_full()
                    .h(px(height))
                    // A press on the rows would take the focus off the box and tick the list before
                    // the press lands, on rows that have moved by then.
                    .when(is_list, |rows| {
                        rows.capture_any_mouse_down(|_, window, _| window.prevent_default())
                    })
                    .child(list)
                    .into_any_element(),
            })
            .when(is_list, |body| {
                body.child(
                    div()
                        .text_size(design::t_caption(cx))
                        .text_color(moon(p.text_muted))
                        .child(t!("backtest_download.coins.list_hint").to_string()),
                )
            })
            .child(
                div()
                    .text_size(design::t_caption(cx))
                    .text_color(moon(p.text_muted))
                    .child(
                        t!("backtest_download.coins.picked", n = coins.picked.len()).to_string(),
                    ),
            )
            .into_any_element()
    }
}

/// A field of coin names that keeps the lines of a pasted text apart: the paste is taken before
/// the input drops the line feeds.
fn one_line_paste(state: &Entity<MoonInputState>, input: impl IntoElement) -> Div {
    let state = state.clone();
    div()
        .w_full()
        .capture_action(move |_: &gpui_component::input::Paste, window, cx| {
            let pasted = cx.read_from_clipboard().and_then(|of| of.text());
            let Some(line) = pasted.as_deref().and_then(one_line) else {
                return;
            };
            cx.stop_propagation();
            state.update(cx, |state, cx| {
                state.replace(line, window, cx);
            });
        })
        .child(input)
}

/// One coin of the list.
fn coin_row(
    of: &Listed,
    is_on: bool,
    view: WeakEntity<DownloadWindow>,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let market = of.market.clone();
    let check = MoonCheckbox::new(SharedString::from(format!("tape-download-coin-{market}")))
        .label(of.coin.clone())
        .checked(is_on)
        .on_change(move |on: &bool, window, app| {
            let (on, market) = (*on, market.clone());
            let _ = view.update(app, |this, cx| this.tick(market, on, window, cx));
        });
    h_flex()
        .w_full()
        .h_full()
        .items_center()
        .gap(design::ui_px(cx, 8.0))
        .pr(design::ui_px(cx, 10.0))
        .child(div().flex_none().child(check))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(design::t_caption(cx))
                .text_color(moon(p.text_muted))
                .child(of.market.clone()),
        )
        .children(of.turnover.map(|turnover| {
            div()
                .flex_none()
                .font_family(design::mono())
                .text_color(moon(p.text_soft))
                .child(format!("{} $", short(turnover, Form::Label)))
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests;
