//! The dialog files are put in through: what is inside them, what they do not say, and whether they
//! fit. It is a view of its own, since its answers are weighed anew as they are given, and it ends
//! when the user presses the button: from there on the page does the work.

use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::market::share::{
    self, Better, Hints, Look, Outcome, PutError, Stores, Weighed, Why,
};
use moon_ui::{
    MoonButton, MoonButtonSize, MoonButtonVariant, MoonDropdown, MoonMenuItem, MoonPalette,
    MoonWindowExt as _, h_flex, v_flex,
};
use rust_i18n::t;

use super::super::super::axis::TicksAxis;
use super::super::card::{exchange_label, moment};
use super::groups::{Group, Pick, answers, groups, take};
use super::{Gauge, words, zone_at};
use crate::analytics::AnalyticsView;
use crate::design::{self, moon};

/// How many coins and files are named before the rest is a number.
const NAMED: usize = 4;

/// The clocks that are offered, minutes east of UTC: whole hours, and the ones between them that
/// people live by.
const CLOCKS: [i32; 36] = [
    -720, -660, -600, -570, -540, -480, -420, -360, -300, -240, -210, -180, -120, -60, 0, 60, 120,
    180, 210, 240, 270, 300, 330, 345, 360, 390, 420, 480, 540, 570, 600, 630, 660, 720, 780, 840,
];

/// Where the dialog is.
enum Stage {
    Looking,
    /// The answers are weighed, or have been: `None` until then.
    Asking(Option<Result<Weighed, PutError>>),
}

/// The dialog.
pub(super) struct Insert {
    page: WeakEntity<AnalyticsView>,
    stores: Stores,
    exchanges: Arc<[String]>,
    /// The collection on the page, which the tapes may go into.
    into: Option<(i64, String)>,
    /// What a new one is called.
    name: String,
    stage: Stage,
    gauge: Arc<Gauge>,
    look: Option<Arc<Look>>,
    groups: Vec<Group>,
    /// Moves with every weighing.
    seq: u64,
}

impl Drop for Insert {
    /// A closed dialog has nobody to look or weigh for.
    fn drop(&mut self) {
        self.gauge.stop();
    }
}

/// The name of the files for a collection: of the one there is, or the day's.
fn name_of(paths: &[std::path::PathBuf]) -> String {
    match paths {
        [one] => one
            .file_stem()
            .map(|stem| stem.to_string_lossy().trim().to_string())
            .filter(|stem| !stem.is_empty()),
        _ => None,
    }
    .unwrap_or_else(super::super::sets_panel::collection_name)
}

/// The coins of some tapes, each once.
fn coins_of(found: &[&share::Found]) -> Vec<String> {
    let mut coins: Vec<String> = Vec::new();
    for of in found {
        if !coins.contains(&of.coin) {
            coins.push(of.coin.clone());
        }
    }
    coins
}

/// Some names, and how many more there are.
fn named(names: Vec<String>) -> String {
    let more = names.len().saturating_sub(NAMED);
    let mut text = names[..names.len() - more].join(", ");
    if more > 0 {
        text.push_str(&format!(" +{more}"));
    }
    text
}

impl AnalyticsView {
    /// Look inside files and ask what is to be done with them.
    pub(super) fn open_files(
        &mut self,
        paths: Vec<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() || self.is_busy_with_files(cx) {
            return;
        }
        let Some(stores) = self.share_stores(cx) else {
            self.tell_files(t!("backtest_files.no_store").to_string(), cx);
            return;
        };
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let into = (tapes.set().filter(|head| head.rule.is_none()))
            .map(|head| (head.id, head.name.clone()));
        let exchanges: Arc<[String]> = self.known_exchanges(cx).into();
        let page = cx.entity().downgrade();
        let insert = cx.new(|cx| {
            let mut insert = Insert {
                page,
                stores,
                exchanges,
                into,
                name: name_of(&paths),
                stage: Stage::Looking,
                gauge: Arc::default(),
                look: None,
                groups: Vec::new(),
                seq: 0,
            };
            insert.look_inside(paths, cx);
            insert
        });
        window.open_unique_moon_dialog("an-tapes-insert", cx, move |dialog, _window, cx| {
            let p = MoonPalette::active(cx);
            let facet = design::is_facet(cx);
            let insert = insert.clone();
            dialog
                .w(design::font_w_px(cx, 560.0))
                .close_button(true)
                .overlay(true)
                .overlay_closable(false)
                .when(!facet, |dialog| {
                    dialog.bg(moon(p.shell_high)).border_color(moon(p.border))
                })
                .rounded(design::r_container(cx))
                .text_color(moon(p.text))
                .header(
                    div()
                        .w_full()
                        .py_2()
                        .border_b_1()
                        .border_color(moon(p.border))
                        .when(facet, |el| {
                            design::facet_bottom_rule(
                                el,
                                design::facet_ink(p, design::FACET_PANEL_RULE),
                            )
                        })
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t!("backtest_files.title").to_string()),
                )
                .content(move |content, _window, _| content.child(insert.clone()))
        });
    }
}

impl Insert {
    /// Look inside the files.
    fn look_inside(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        let (gauge, stores) = (Arc::clone(&self.gauge), self.stores.clone());
        let exchanges = Arc::clone(&self.exchanges);
        gauge.follow(cx);
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let look = executor
                .spawn(async move {
                    let hints = Hints {
                        exchanges: &exchanges,
                        zone: &zone_at,
                    };
                    let look = share::look(&paths, &hints, &stores, &|step| gauge.step(step));
                    gauge.over.store(true, std::sync::atomic::Ordering::Relaxed);
                    look
                })
                .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    let Some(look) = look else { return };
                    if let Some(name) = look.name.clone().filter(|name| !name.trim().is_empty()) {
                        this.name = name;
                    }
                    this.groups = groups(readable(&look));
                    this.look = Some(Arc::new(look));
                    this.weigh(cx);
                });
            });
        })
        .detach();
    }

    /// Weigh the files with the answers as they stand; what is being weighed is of no use any more.
    fn weigh(&mut self, cx: &mut Context<Self>) {
        let Some(look) = self.look.clone() else {
            return;
        };
        self.gauge.stop();
        self.gauge = Arc::default();
        self.stage = Stage::Asking(None);
        self.seq = self.seq.wrapping_add(1);
        let (seq, gauge, stores) = (self.seq, Arc::clone(&self.gauge), self.stores.clone());
        let exchanges = Arc::clone(&self.exchanges);
        let answers = answers(readable(&look).map(|(item, _)| item), &self.groups);
        gauge.follow(cx);
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let weighed = executor
                .spawn(async move {
                    let hints = Hints {
                        exchanges: &exchanges,
                        zone: &zone_at,
                    };
                    let weighed =
                        share::weigh(&look, &answers, &hints, &stores, &|step| gauge.step(step));
                    gauge.over.store(true, std::sync::atomic::Ordering::Relaxed);
                    weighed
                })
                .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.seq == seq {
                        this.stage = Stage::Asking(Some(weighed));
                        cx.notify();
                    }
                });
            });
        })
        .detach();
        cx.notify();
    }

    /// Hand the files over to the page.
    fn put(&mut self, into: Option<(i64, String)>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(look) = self.look.clone() else {
            return;
        };
        let answers = answers(readable(&look).map(|(item, _)| item), &self.groups);
        let into = into.ok_or_else(|| self.name.clone());
        let _ = self
            .page
            .update(cx, |page, cx| page.put_files(look, answers, into, cx));
        window.close_dialog(cx);
    }

    /// How many of the files would go in, once they are weighed.
    fn fitting(&self) -> Option<usize> {
        let Stage::Asking(Some(Ok(weighed))) = &self.stage else {
            return None;
        };
        let goes = |of: &&share::Placed| !matches!(of.outcome, Outcome::Refused(_));
        let fits = weighed.adds_bytes <= weighed.room_bytes.max(0);
        fits.then(|| weighed.placed.iter().filter(goes).count())
    }

    /// What there is in the files altogether, a line each.
    fn summary(&self, look: &Look) -> Vec<String> {
        let found: Vec<_> = readable(look).map(|(_, found)| found).collect();
        let coins = coins_of(&found);
        let mut lines = vec![
            t!(
                "backtest_files.inside",
                n = found.len(),
                coins = coins.len(),
                names = named(coins)
            )
            .to_string(),
        ];
        let bare = found.iter().filter(|of| !of.candles).count();
        if let Stage::Asking(Some(Ok(weighed))) = &self.stage {
            let there = |of: &&share::Placed| of.outcome == Outcome::AlreadyThere;
            let there = weighed.placed.iter().filter(there).count();
            if there > 0 {
                lines.push(t!("backtest_files.there", n = there).to_string());
            }
        }
        if bare > 0 {
            lines.push(t!("backtest_files.bare", n = bare).to_string());
        }
        lines
    }

    /// The refusals of some items: what each says, how many say it, and what would fit instead.
    fn refusals(&self, of: impl Fn(usize) -> bool) -> Vec<(String, Vec<usize>, Option<Better>)> {
        let Stage::Asking(Some(Ok(weighed))) = &self.stage else {
            return Vec::new();
        };
        let mut out: Vec<(String, Vec<usize>, Option<Better>)> = Vec::new();
        for placed in weighed.placed.iter().filter(|placed| of(placed.item)) {
            let Outcome::Refused(cause) = &placed.outcome else {
                continue;
            };
            let better = match cause {
                // Only what was asked can be answered otherwise: a file's own word stands.
                Why::Differs(better) => better.clone().filter(|better| {
                    let group = self
                        .groups
                        .iter()
                        .find(|of| of.items.contains(&placed.item));
                    group.is_some_and(|group| match better {
                        Better::Clock(_) => group.clock.is_some(),
                        Better::Exchange(_) => group.exchange.is_some(),
                    })
                }),
                _ => None,
            };
            let text = words::why(cause);
            match out.iter_mut().find(|(known, _, _)| *known == text) {
                Some((_, items, _)) => items.push(placed.item),
                None => out.push((text, vec![placed.item], better)),
            }
        }
        out
    }

    /// How many of some items would go in with nothing in the terminal to hold their prices against.
    fn unproved(&self, items: &[usize]) -> usize {
        let Stage::Asking(Some(Ok(weighed))) = &self.stage else {
            return 0;
        };
        let adds =
            |of: &share::Placed| matches!(of.outcome, Outcome::New | Outcome::Completed { .. });
        (weighed.placed.iter())
            .filter(|of| items.contains(&of.item) && adds(of) && !of.checked)
            .count()
    }

    /// One question: the files it is about, their exchange and clock, and what does not fit.
    fn group(
        &self,
        at: usize,
        group: &Group,
        look: &Look,
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let of: Vec<_> = (group.items.iter())
            .filter_map(|&item| look.items[item].found.as_ref().ok())
            .collect();
        let coins = coins_of(&of);
        let clock = group.clock.as_ref().and_then(|clock| clock.is).or_else(|| {
            let known = of.first().and_then(|found| found.clock.known().copied());
            known.filter(|_| group.clock.is_none())
        });
        // The first of them in the page's own time: the surest way to see a clock that is wrong.
        let when = (clock.zip(of.first())).map(|(minutes, found)| {
            let (from, to) = found.utc(minutes);
            format!("{} – {}", moment(from), moment(to))
        });
        let what = t!("backtest_files.group", n = of.len(), names = named(coins));
        let muted = |text: String| {
            div()
                .flex_none()
                .text_size(design::t_caption(cx))
                .text_color(moon(p.text_muted))
                .child(text)
        };
        let guess = |is: bool| is.then(|| muted(t!("backtest_files.guess").to_string()));
        let exchange = group.exchange.as_ref().map(|pick| {
            (h_flex().flex_none().items_center())
                .gap(design::ui_px(cx, 5.0))
                .child(self.exchange_menu(at, pick, cx))
                .children(guess(pick.is_guess()))
        });
        let clock = group.clock.as_ref().map(|pick| {
            (h_flex().flex_none().items_center())
                .gap(design::ui_px(cx, 5.0))
                .child(muted(t!("backtest_files.clock").to_string()))
                .child(self.clock_menu(at, pick, cx))
                .children(guess(pick.is_guess()))
        });
        // Said of the files that were asked about: here the user's word is all there is.
        let unproved = self.unproved(&group.items);
        let unproved = (unproved > 0).then(|| {
            div()
                .w_full()
                .min_w_0()
                .text_color(moon(p.amber))
                .child(t!("backtest_files.unproved", n = unproved).to_string())
        });
        let refusals = self.refusals(|item| group.items.contains(&item));
        let refusals = refusals
            .into_iter()
            .enumerate()
            .map(|(nth, (text, items, better))| {
                let text = t!("backtest_files.will_miss", n = items.len(), why = text);
                let offer = better.map(|better| {
                    let label = t!("backtest_files.take", fits = words::better_label(&better));
                    MoonButton::new(("an-tapes-better", at * 100 + nth))
                        .variant(MoonButtonVariant::Soft)
                        .size(MoonButtonSize::density(cx))
                        .mono(false)
                        .label(label.to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            take(&mut this.groups, at, &items, &better);
                            this.weigh(cx);
                        }))
                        .render()
                });
                (h_flex().w_full().flex_wrap().items_center())
                    .gap(design::ui_px(cx, 8.0))
                    .child(
                        div()
                            .min_w_0()
                            .text_color(moon(p.amber))
                            .child(text.to_string()),
                    )
                    .children(offer)
            });
        v_flex()
            .w_full()
            .flex_none()
            .gap(design::ui_px(cx, 5.0))
            .py(design::ui_px(cx, 6.0))
            .border_t_1()
            .border_color(moon(p.border))
            .child(
                (h_flex().w_full().flex_wrap().items_center())
                    .gap(design::ui_px(cx, 8.0))
                    .child(div().min_w_0().child(what.to_string()))
                    .children(when.map(muted)),
            )
            .child(
                (h_flex().w_full().flex_wrap().items_center())
                    .gap(design::ui_px(cx, 12.0))
                    .children(exchange)
                    .children(clock),
            )
            .children(refusals)
            .children(unproved)
            .into_any_element()
    }

    fn exchange_menu(
        &self,
        at: usize,
        pick: &Pick<String>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let label = (pick.is.as_deref()).map_or_else(
            || t!("backtest_files.pick_exchange").to_string(),
            exchange_label,
        );
        // Those the terminal knows first, then every other one there is.
        let others = (0..=u8::MAX)
            .filter(|&code| moon_core::venue::venue(code).is_some())
            .map(|code| format!("{code}:{:08x}", 0))
            .filter(|key| !self.exchanges.contains(key));
        let view = cx.entity().downgrade();
        let items = (self.exchanges.iter().cloned().chain(others)).map(|key| {
            let (view, chosen) = (view.clone(), pick.is.as_ref() == Some(&key));
            MoonMenuItem::with_key(key.clone(), exchange_label(&key))
                .checked(chosen)
                .on_click(move |_, _, app| {
                    let key = key.clone();
                    let _ = view.update(app, |this, cx| {
                        let pick = this.groups.get_mut(at).and_then(|of| of.exchange.as_mut());
                        if let Some(pick) = pick {
                            pick.is = Some(key);
                            this.weigh(cx);
                        }
                    });
                })
        });
        MoonDropdown::new(format!("an-tapes-insert-exchange-{at}"))
            .label(label)
            .trigger_caret(true)
            .trigger_variant(MoonButtonVariant::Soft)
            .trigger_size(MoonButtonSize::density(cx))
            .fit_menu_width(180.0, 560.0)
            .items(items)
    }

    fn clock_menu(
        &self,
        at: usize,
        pick: &Pick<i32>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let label = pick.is.map_or_else(
            || t!("backtest_files.pick_clock").to_string(),
            words::clock_label,
        );
        let mut clocks = CLOCKS.to_vec();
        clocks.extend(pick.is.into_iter().chain(pick.guess));
        clocks.sort_unstable();
        clocks.dedup();
        let view = cx.entity().downgrade();
        let items = clocks.into_iter().map(|minutes| {
            let view = view.clone();
            MoonMenuItem::with_key(format!("clock-{minutes}"), words::clock_label(minutes))
                .checked(pick.is == Some(minutes))
                .on_click(move |_, _, app| {
                    let _ = view.update(app, |this, cx| {
                        let pick = this.groups.get_mut(at).and_then(|of| of.clock.as_mut());
                        if let Some(pick) = pick {
                            pick.is = Some(minutes);
                            this.weigh(cx);
                        }
                    });
                })
        });
        MoonDropdown::new(format!("an-tapes-insert-clock-{at}"))
            .label(label)
            .trigger_caret(true)
            .trigger_variant(MoonButtonVariant::Soft)
            .trigger_size(MoonButtonSize::density(cx))
            .fit_menu_width(110.0, 260.0)
            .items(items)
    }

    /// The files nobody could read, with the reason, and the refusals nothing can be done about.
    fn hopeless(&self, look: &Look) -> Vec<String> {
        let mut lines: Vec<String> = (look.items.iter())
            .filter_map(|item| {
                let why = item.found.as_ref().err()?;
                Some(format!("{}: {}", item.name, words::bad_file(why)))
            })
            .collect();
        let more = lines.len().saturating_sub(NAMED * 2);
        lines.truncate(NAMED * 2);
        if more > 0 {
            lines.push(format!("+{more}"));
        }
        let asked = |item: usize| self.groups.iter().any(|group| group.items.contains(&item));
        let refused = self.refusals(|item| !asked(item)).into_iter();
        lines.extend(refused.map(|(text, items, _)| {
            t!("backtest_files.will_miss", n = items.len(), why = text).to_string()
        }));
        lines
    }

    fn footer(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let goes = self.fitting().filter(|&n| n > 0);
        let button = |id: &'static str, variant: MoonButtonVariant, label: String| {
            MoonButton::new(id)
                .variant(variant)
                .mono(false)
                .label(label)
        };
        let new = |variant: MoonButtonVariant, label: String| {
            button("an-tapes-insert-new", variant, label)
                .disabled(goes.is_none())
                .on_click(cx.listener(|this, _, window, cx| this.put(None, window, cx)))
                .render()
        };
        let buttons: Vec<AnyElement> = match &self.into {
            None => {
                let label = match goes {
                    Some(n) => t!("backtest_files.put", n = n),
                    None => t!("backtest_files.put_none"),
                };
                vec![new(MoonButtonVariant::Blue, label.to_string()).into_any_element()]
            }
            Some(into) => {
                let yes = t!("analytics.backtest.sets.into_yes").to_string();
                let into = into.clone();
                let no = t!("analytics.backtest.sets.into_new").to_string();
                vec![
                    new(MoonButtonVariant::Soft, no).into_any_element(),
                    button("an-tapes-insert-into", MoonButtonVariant::Blue, yes)
                        .disabled(goes.is_none())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.put(Some(into.clone()), window, cx)
                        }))
                        .render()
                        .into_any_element(),
                ]
            }
        };
        let asked = self.into.as_ref().map(|(_, name)| {
            let title = t!("analytics.backtest.sets.into_title", name = name).to_string();
            div()
                .flex_1()
                .min_w_0()
                .text_color(moon(p.text))
                .child(title)
        });
        (h_flex().w_full().flex_wrap().items_center().justify_end())
            .gap(design::ui_px(cx, 8.0))
            .pt(design::ui_px(cx, 8.0))
            .border_t_1()
            .border_color(moon(p.border))
            .children(asked)
            .child(
                button(
                    "an-tapes-insert-cancel",
                    MoonButtonVariant::Ghost,
                    t!("dialogs.cancel").to_string(),
                )
                .on_click(|_, window, cx| window.close_dialog(cx))
                .render(),
            )
            .children(buttons)
            .into_any_element()
    }
}

/// The files that can be read, by their places.
fn readable(look: &Look) -> impl Iterator<Item = (usize, &share::Found)> {
    let items = look.items.iter().enumerate();
    items.filter_map(|(at, item)| Some((at, item.found.as_ref().ok()?)))
}

impl Render for Insert {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let line = |text: String| div().w_full().min_w_0().child(text);
        let body = v_flex()
            .w_full()
            .gap(design::ui_px(cx, 6.0))
            .font_family(design::ui_font())
            .text_size(design::t_body(cx));
        let (n, m) = self.gauge.progress();
        let Some(look) = self.look.clone() else {
            let text = t!("backtest_files.looking", n = n, m = m).to_string();
            return body
                .child(line(text).text_color(moon(p.text_muted)))
                .child(self.footer(p, cx));
        };
        let checking = matches!(self.stage, Stage::Asking(None)).then(|| {
            let text = t!("backtest_files.checking", n = n, m = m).to_string();
            line(text).text_color(moon(p.text_muted))
        });
        let failed = match &self.stage {
            Stage::Asking(Some(Err(cause))) => Some(words::not_put(*cause)),
            Stage::Asking(Some(Ok(weighed))) if self.fitting().is_none() => {
                Some(words::no_room(weighed.adds_bytes, weighed.room_bytes))
            }
            _ => None,
        };
        let groups: Vec<AnyElement> = (self.groups.iter().enumerate())
            .map(|(at, group)| self.group(at, group, &look, p, cx))
            .collect();
        let amber = |text: String| line(text).text_color(moon(p.amber));
        body.children(self.summary(&look).into_iter().map(line))
            .children(checking)
            .children(failed.map(amber))
            .children(self.hopeless(&look).into_iter().map(amber))
            .child(
                v_flex()
                    .id("an-tapes-insert-groups")
                    .w_full()
                    .max_h(design::ui_px(cx, 320.0))
                    .overflow_y_scroll()
                    .children(groups),
            )
            .child(self.footer(p, cx))
    }
}
