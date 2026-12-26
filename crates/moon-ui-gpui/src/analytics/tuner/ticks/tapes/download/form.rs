//! A new download as it is put together: the exchange, the coins, the days, what to keep, and the set
//! it goes into. Every change of it asks anew what the order would take ([`super::weigh`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use gpui::prelude::FluentBuilder;
use gpui::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use moon_core::db::backtest_downloads::Order;
use moon_core::market::cut::Conditions;
use moon_core::market::tape_download::Reach;
use moon_ui::{
    MoonButton, MoonButtonSize, MoonButtonVariant, MoonDatePicker, MoonDatePickerEvent,
    MoonDatePickerState, MoonDateRangePreset, MoonDropdown, MoonInput, MoonInputEvent,
    MoonInputState, MoonMenuItem, MoonPalette, MoonRadio, MoonSize, h_flex, v_flex,
};
use rust_i18n::t;

use super::super::conditions::{self, ConditionsChanged, ConditionsForm};
use super::coins::{self, Coins};
use super::period::{self, Days};
use super::weigh::Weigh;
use super::{DownloadWindow, Page, words};
use crate::Backend;
use crate::backend::tape_download::reach;
use crate::backend::tape_download::words::exchange_name;
use crate::design::{self, moon};

/// The width of the names of the fields, font-scaled px.
const LABEL_W: f32 = 72.0;

/// The width of the field of the days, font-scaled px.
const DAYS_W: f32 = 200.0;

/// The narrowest the field of the name stands beside the choice of the set; below it, under it.
const NAME_W: f32 = 260.0;

/// The exchange that stands in the form when no connected core names another: Binance futures.
const USUAL: &str = "4:00000000";

/// What is asked for.
pub(super) struct Asked {
    pub(super) order: Order,
    pub(super) markets: Vec<String>,
}

pub(super) struct Form {
    pub(super) exchange: String,
    /// Every exchange there is, those with a connected core first.
    exchanges: Vec<String>,
    pub(super) coins: Coins,
    days: Entity<MoonDatePickerState>,
    /// The days the chosen exchange gives: the calendar takes no others.
    given: Arc<Mutex<Option<Days>>>,
    /// Whether everything is kept, or what the conditions find.
    keeps_all: bool,
    conditions: Entity<ConditionsForm>,
    /// The collection it goes into; `None` makes a new one.
    into: Option<i64>,
    name: Entity<MoonInputState>,
    /// The name the choice makes, which stands in the field until the user types one.
    suggested: String,
    is_named: bool,
    pub(super) weigh: Weigh,
    is_ordering: bool,
}

/// Every exchange of the directory, by key: with a connected core first, then those that give the
/// past at all, each group by name.
fn exchanges(backend: &Backend) -> Vec<String> {
    let source = backend.session.market_source();
    let connected: Vec<String> = (backend.config.servers.iter())
        .filter_map(|server| Some(source.replay_address(server.id).ok()?.exchange_key))
        .collect();
    let known = (0..=u8::MAX).filter(|&code| moon_core::venue::venue(code).is_some());
    let mut keys: Vec<String> = known.map(|code| format!("{code}:{:08x}", 0)).collect();
    keys.sort_by_cached_key(|key| {
        let is_given = reach(key, None).is_ok();
        (!is_given, !connected.contains(key), exchange_name(key))
    });
    keys
}

fn today() -> jiff::civil::Date {
    Timestamp::now().to_zoned(TimeZone::UTC).date()
}

impl Form {
    pub(super) fn new(
        backend: &Entity<Backend>,
        window: &mut Window,
        cx: &mut Context<DownloadWindow>,
    ) -> Self {
        let exchanges = exchanges(backend.read(cx));
        let first = exchanges.first().filter(|first| {
            let backend = backend.read(cx);
            let source = backend.session.market_source();
            let mut servers = backend.config.servers.iter();
            let is_its = |id| {
                let address = source.replay_address(id);
                address.is_ok_and(|address| address.exchange_key == **first)
            };
            reach(first, None).is_ok() && servers.any(|server| is_its(server.id))
        });
        let exchange = first.cloned().unwrap_or_else(|| USUAL.to_string());
        let given: Arc<Mutex<Option<Days>>> = Arc::default();
        let of_calendar = Arc::clone(&given);
        let days = cx.new(|cx| {
            MoonDatePickerState::range(window, cx)
                .date_format("%d.%m.%Y")
                .disabled_matcher(move |day: &jiff::civil::Date| {
                    let given = of_calendar.lock().unwrap_or_else(PoisonError::into_inner);
                    given.is_none_or(|given| !period::is_within((*day, *day), given))
                })
        });
        cx.subscribe_in(
            &days,
            window,
            |this, _, _: &MoonDatePickerEvent, window, cx| {
                this.form_changed(window, cx);
            },
        )
        .detach();
        let conditions = cx.new(|cx| ConditionsForm::new(&ConditionsForm::usual(), window, cx));
        cx.subscribe_in(
            &conditions,
            window,
            |this, _, _: &ConditionsChanged, window, cx| {
                this.form_changed(window, cx);
            },
        )
        .detach();
        let name = cx.new(|cx| MoonInputState::new(window, cx));
        cx.subscribe(
            &name,
            |this, name, event: &MoonInputEvent, cx| match event {
                MoonInputEvent::Change => {
                    let typed = name.read(cx).value();
                    // An emptied field takes the name the choice makes again.
                    this.form.is_named =
                        !typed.trim().is_empty() && typed.as_ref() != this.form.suggested;
                    cx.notify();
                }
                MoonInputEvent::PressEnter { .. } => this.give_order(cx),
                _ => {}
            },
        )
        .detach();
        let mut form = Self {
            exchange,
            exchanges,
            coins: Coins::new(window, cx),
            days,
            given,
            keeps_all: true,
            conditions,
            into: None,
            name,
            suggested: String::new(),
            is_named: false,
            weigh: Weigh::default(),
            is_ordering: false,
        };
        form.take_reach();
        if let Ok(reach) = reach(&form.exchange, None) {
            let month = period::month_before(today());
            form.lay_days(period::cut(month, period::within(&reach)), window, cx);
        }
        form.suggest(window, cx);
        form
    }

    /// Look again which exchanges have a connected core, for those stand first, and which days there
    /// are by now.
    pub(super) fn look_again(&mut self, backend: &Entity<Backend>, cx: &App) {
        self.exchanges = exchanges(backend.read(cx));
        self.take_reach();
    }

    fn reach(&self) -> Option<Reach> {
        reach(&self.exchange, None).ok()
    }

    /// Let the calendar take the days the exchange gives, and no others.
    fn take_reach(&self) {
        let given = self.reach().map(|reach| period::within(&reach));
        *self.given.lock().unwrap_or_else(PoisonError::into_inner) = given;
    }

    fn lay_days(&self, days: Option<Days>, window: &mut Window, cx: &mut Context<DownloadWindow>) {
        if let Some(days) = days {
            self.days
                .update(cx, |state, cx| state.set_date(days, window, cx));
        }
    }

    fn picked_days(&self, cx: &App) -> Option<Days> {
        let date = self.days.read(cx).date();
        Some((date.start()?, date.end()?))
    }

    /// What to keep.
    fn by(&self, cx: &App) -> Result<Conditions, String> {
        match self.keeps_all {
            true => Ok(Conditions::default()),
            false => (self.conditions.read(cx).read(cx)).map_err(|wrong| wrong.words()),
        }
    }

    /// Why the days cannot be had; `None` where they can, or where none are chosen.
    fn beyond(&self, cx: &App) -> Option<String> {
        let (from, to) = period::within(&self.reach()?);
        let is_beyond = !period::is_within(self.picked_days(cx)?, (from, to));
        is_beyond.then(|| {
            t!(
                "backtest_download.period.beyond",
                exchange = exchange_name(&self.exchange),
                from = from.strftime("%d.%m.%Y"),
                to = to.strftime("%d.%m.%Y")
            )
            .to_string()
        })
    }

    /// The order as it stands.
    ///
    /// Errors:
    ///     What is still to be said or put right, in words.
    pub(super) fn ask(&self, cx: &App) -> Result<Asked, String> {
        let Some(reach) = self.reach() else {
            return Err(t!("backtest_download.missing.exchange").to_string());
        };
        let markets = self.coins.markets(&self.exchange, cx);
        if markets.is_empty() {
            return Err(t!("backtest_download.missing.coins").to_string());
        }
        let Some(days) = self.picked_days(cx) else {
            return Err(t!("backtest_download.missing.period").to_string());
        };
        if let Some(beyond) = self.beyond(cx) {
            return Err(beyond);
        }
        let (from_ms, to_ms) = period::span(days, &reach);
        Ok(Asked {
            order: Order {
                exchange: self.exchange.clone(),
                from_ms,
                to_ms,
                conditions: self.by(cx)?,
            },
            markets,
        })
    }

    /// The name the choice makes.
    fn suggestion(&self, cx: &App) -> String {
        let markets = self.coins.markets(&self.exchange, cx);
        let coins = match markets.len() {
            0 => String::new(),
            1..=coins::NAMED => coins::names_text(&markets, &self.coins.list, &self.exchange),
            many => t!("backtest_download.coins.count", n = many).to_string(),
        };
        let days = self.picked_days(cx).map(period::text);
        let by = self.by(cx).map(|by| conditions::name(&by));
        let parts = [
            exchange_name(&self.exchange),
            coins,
            days.unwrap_or_default(),
            by.unwrap_or_default(),
        ];
        let parts: Vec<String> = parts.into_iter().filter(|part| !part.is_empty()).collect();
        parts.join(" · ")
    }

    /// Put the name the choice makes into its field, unless the user has typed one.
    fn suggest(&mut self, window: &mut Window, cx: &mut Context<DownloadWindow>) {
        self.suggested = self.suggestion(cx);
        if !self.is_named {
            let name = self.suggested.clone();
            (self.name).update(cx, |input, cx| input.set_value(name, window, cx));
        }
    }

    /// The name the set gets.
    fn name(&self, cx: &App) -> String {
        let typed = self.name.read(cx).value().trim().to_string();
        match typed.is_empty() {
            true => self.suggested.clone(),
            false => typed,
        }
    }

    /// A set that is there no more takes nothing.
    pub(super) fn forget_gone(&mut self, there: &HashMap<i64, String>) {
        self.into.take_if(|id| !there.contains_key(id));
    }
}

/// Which of the answers of the order's task to wait for.
enum Given {
    New(Task<anyhow::Result<(i64, i64)>>),
    Into(Task<anyhow::Result<Option<i64>>>),
}

impl DownloadWindow {
    /// Something of the form is another.
    pub(super) fn form_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form.suggest(window, cx);
        self.said = None;
        self.weigh(cx);
        cx.notify();
    }

    fn choose_exchange(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.exchange == key {
            return;
        }
        self.form.exchange = key;
        self.form.coins.forget(window, cx);
        self.form.take_reach();
        self.look_for_coins(cx);
        self.form_changed(window, cx);
    }

    /// Give the order. The task outlives the window: what was pressed is done.
    pub(super) fn give_order(&mut self, cx: &mut Context<Self>) {
        let Ok(asked) = self.form.ask(cx) else {
            return;
        };
        if self.form.is_ordering || self.held_back(&asked).is_some() {
            return;
        }
        self.form.is_ordering = true;
        self.said = None;
        let (name, into) = (self.form.name(cx), self.form.into);
        let Asked { order, markets } = asked;
        let given = self.downloads.update(cx, |downloads, cx| match into {
            None => Given::New(downloads.create(name, order, markets, cx)),
            Some(set) => Given::Into(downloads.add_to(set, order, markets, cx)),
        });
        cx.spawn(async move |this, cx| {
            let given = match given {
                Given::New(task) => task.await.map(|_| true),
                Given::Into(task) => task.await.map(|job| job.is_some()),
            };
            if let Err(error) = &given {
                log::warn!("[x] tapes: a download was not begun: {error:#}");
            }
            let _ = this.update(cx, |this, cx| {
                this.form.is_ordering = false;
                match given {
                    Ok(true) => this.show(Page::Jobs, cx),
                    Ok(false) => {
                        this.form.into = None;
                        this.said = Some(t!("backtest_download.set_gone").to_string());
                    }
                    Err(error) => {
                        let error = format!("{error:#}");
                        let text = t!("backtest_download.not_begun", error = error);
                        this.said = Some(text.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The page of a new download.
    pub(super) fn order_page(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let form = &self.form;
        let row = |label: String, field: AnyElement| {
            h_flex()
                .w_full()
                .items_start()
                .gap(design::ui_px(cx, 10.0))
                .child(
                    h_flex()
                        .flex_none()
                        .w(design::font_w_px(cx, LABEL_W))
                        .min_h(design::fit_h_px(cx, 24.0, 12.0, 6.0))
                        .items_center()
                        .text_color(moon(p.text_soft))
                        .child(label),
                )
                .child(div().flex_1().min_w_0().child(field))
        };
        let rows = v_flex()
            .id("tape-download-form")
            .debug_selector(|| "tape-download-form".into())
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(design::ui_px(cx, 12.0))
            .gap(design::ui_px(cx, 10.0))
            .child(row(
                t!("backtest_download.exchange").to_string(),
                self.exchange_field(p, cx),
            ))
            .child(row(
                t!("backtest_download.coins").to_string(),
                self.coins_field(p, cx),
            ))
            .child(row(
                t!("backtest_download.period").to_string(),
                self.days_field(p, cx),
            ))
            .child(row(
                t!("backtest_download.keep").to_string(),
                self.keep_field(cx),
            ))
            .child(row(
                t!("backtest_download.set").to_string(),
                self.set_field(cx),
            ));
        let asked = form.ask(cx);
        let held_back = match &asked {
            Ok(asked) => self.held_back(asked),
            Err(why) => Some(why.clone()),
        };
        let go = MoonButton::new("tape-download-go")
            .label(t!("backtest_download.go").to_string())
            .size(MoonButtonSize::density(cx))
            .variant(MoonButtonVariant::Blue)
            .mono(false)
            .disabled(held_back.is_some() || form.is_ordering)
            .when_some(held_back, |button, why| button.tooltip(why))
            .on_click(cx.listener(|this, _, _, cx| this.give_order(cx)))
            .render();
        let told = match (&self.said, asked) {
            (Some(said), _) => words::line(said.clone(), None, true, p).into_any_element(),
            (None, Err(why)) => words::line(why, None, false, p).into_any_element(),
            (None, Ok(asked)) => self.weighed(&asked, p, cx),
        };
        v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .child(rows)
            .child(
                h_flex()
                    .w_full()
                    .flex_none()
                    .items_center()
                    .gap(design::ui_px(cx, 12.0))
                    .px(design::ui_px(cx, 12.0))
                    .py(design::ui_px(cx, 8.0))
                    .border_t_1()
                    .border_color(moon(p.border))
                    .child(div().flex_1().min_w_0().child(told))
                    .child(div().flex_none().child(go)),
            )
            .into_any_element()
    }

    fn exchange_field(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let form = &self.form;
        let view = cx.entity();
        let items = form.exchanges.iter().map(|key| {
            let (view, chosen) = (view.clone(), key.clone());
            let item = MoonMenuItem::with_key(key.clone(), exchange_name(key))
                .checked(*key == form.exchange)
                .on_click(move |_, window, app| {
                    view.update(app, |this, cx| {
                        this.choose_exchange(chosen.clone(), window, cx)
                    });
                });
            match reach(key, None) {
                Ok(_) => item,
                Err(_) => item
                    .disabled(true)
                    .right_label(t!("backtest_download.exchange.none").to_string()),
            }
        });
        let menu = MoonDropdown::new("tape-download-exchange")
            .label(exchange_name(&form.exchange))
            .trigger_caret(true)
            .trigger_variant(MoonButtonVariant::Soft)
            .trigger_size(MoonButtonSize::density(cx))
            .fit_menu_width(180.0, 420.0)
            .items(items);
        h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(design::ui_px(cx, 10.0))
            .child(menu)
            .children(form.reach().map(|reach| {
                div()
                    .min_w_0()
                    .text_size(design::t_caption(cx))
                    .text_color(moon(p.text_muted))
                    .child(words::reach(&reach))
            }))
            .into_any_element()
    }

    fn days_field(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let form = &self.form;
        let presets = form.reach().map(|reach| {
            let all = period::within(&reach);
            // What is in files comes at once; the days after them are asked for page by page.
            let last = period::last_filed(&reach).unwrap_or(all.1);
            let ways = [
                (
                    "backtest_download.period.month",
                    period::month_before(today()),
                ),
                ("backtest_download.period.week", period::days_to(last, 7)),
                ("backtest_download.period.thirty", period::days_to(last, 30)),
            ];
            let ways = ways.into_iter().filter_map(|(key, days)| {
                let (from, to) = period::cut(days, all)?;
                Some(MoonDateRangePreset::range(t!(key).to_string(), from, to))
            });
            ways.collect::<Vec<_>>()
        });
        let picker = MoonDatePicker::new(&form.days)
            .placeholder(t!("backtest_download.period.pick").to_string())
            .presets(presets.unwrap_or_default());
        let about = MoonButton::new("tape-download-days-about")
            .label("?")
            .size(MoonSize::Xs)
            .variant(MoonButtonVariant::Ghost)
            .tooltip(t!("backtest_download.period.tip").to_string())
            .render();
        v_flex()
            .w_full()
            .min_w_0()
            .gap(design::ui_px(cx, 3.0))
            .child(
                h_flex()
                    .items_center()
                    .gap(design::ui_px(cx, 6.0))
                    .child(
                        div()
                            .flex_none()
                            .w(design::font_w_px(cx, DAYS_W))
                            .child(picker),
                    )
                    .child(about),
            )
            .children(form.beyond(cx).map(|why| {
                div()
                    .w_full()
                    .text_size(design::t_caption(cx))
                    .text_color(moon(p.amber))
                    .child(why)
            }))
            .into_any_element()
    }

    fn keep_field(&self, cx: &Context<Self>) -> AnyElement {
        let way = |id: &'static str, key: &'static str, keeps_all: bool| {
            let view = cx.entity();
            MoonRadio::new(id)
                .label(t!(key).to_string())
                .checked(self.form.keeps_all == keeps_all)
                .on_change(move |_, window, app| {
                    view.update(app, |this, cx| {
                        if this.form.keeps_all != keeps_all {
                            this.form.keeps_all = keeps_all;
                            this.form_changed(window, cx);
                        }
                    });
                })
        };
        v_flex()
            .w_full()
            .min_w_0()
            .gap(design::ui_px(cx, 8.0))
            .child(
                h_flex()
                    .w_full()
                    .min_h(design::fit_h_px(cx, 24.0, 12.0, 6.0))
                    .flex_wrap()
                    .items_center()
                    .gap_x(design::ui_px(cx, 16.0))
                    .gap_y(design::ui_px(cx, 4.0))
                    .child(way("tape-download-all", "backtest_download.keep.all", true))
                    .child(way(
                        "tape-download-pieces",
                        "backtest_download.keep.pieces",
                        false,
                    )),
            )
            .children((!self.form.keeps_all).then(|| self.form.conditions.clone()))
            .into_any_element()
    }

    /// Where the tapes go: a new set with its name, or one there is.
    fn set_field(&self, cx: &Context<Self>) -> AnyElement {
        let form = &self.form;
        let names = &self.collections.names;
        let menu = (!names.is_empty()).then(|| {
            let new = t!("backtest_download.set.new").to_string();
            let mut there: Vec<(&i64, &String)> = names.iter().collect();
            // The newest first: it is the one more tapes are likely for.
            there.sort_by_key(|(id, _)| std::cmp::Reverse(**id));
            let label = form.into.and_then(|id| names.get(&id));
            let choices = std::iter::once((None, new.clone())).chain(
                there
                    .into_iter()
                    .map(|(id, name)| (Some(*id), name.clone())),
            );
            let view = cx.entity();
            let items = choices.map(|(id, name)| {
                let view = view.clone();
                let key = format!("into-{}", id.unwrap_or_default());
                MoonMenuItem::with_key(key, name)
                    .checked(id == form.into)
                    .on_click(move |_, _, app| {
                        view.update(app, |this, cx| {
                            this.form.into = id;
                            this.said = None;
                            cx.notify();
                        });
                    })
            });
            MoonDropdown::new("tape-download-into")
                .label(label.cloned().unwrap_or(new))
                .trigger_caret(true)
                .trigger_variant(MoonButtonVariant::Soft)
                .trigger_size(MoonButtonSize::density(cx))
                .fit_trigger_width(80.0, 260.0)
                .fit_menu_width(160.0, 420.0)
                .menu_max_height_ui(280.0)
                .items(items)
        });
        h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(design::ui_px(cx, 8.0))
            .children(menu.map(|menu| div().flex_none().child(menu)))
            .children(form.into.is_none().then(|| {
                div().flex_1().min_w(design::font_w_px(cx, NAME_W)).child(
                    MoonInput::new("tape-download-name")
                        .state(&form.name)
                        .size(design::INPUT_SIZE),
                )
            }))
            .into_any_element()
    }
}
