//! One visible tile owns one subscription and a short live history. The dock, scene and
//! editor use the same reader and paint rules, with separate element lifetimes.

use std::time::{Duration, Instant};

use gpui::{prelude::FluentBuilder, *};
use moon_core::config::presets::library::{Figure, Tile, TileView};
use moon_ui::{MoonPalette, v_flex};
use rust_i18n::t;

use super::{
    Gap, Number, Unit,
    cache::{Demand, ReportRead},
    labels,
    live::{self, Reading, Source},
    plot,
    samples::Samples,
};
use crate::{
    Backend, design,
    load_state::LoadState,
    panels::{common::LiveTip, instance::PanelSubscription},
    problem_report::covers,
};

/// A key belongs to a place, not to the underlying (possibly shared) definition.
#[derive(Clone, IntoElement, PartialEq)]
pub(crate) struct Face {
    pub id: SharedString,
    pub backend: Entity<Backend>,
    pub group: String,
    pub tile: Tile,
    /// Picker thumbnails sample only on the shared clock, never on a market event.
    pub card: Option<f32>,
}

/// The application holds only a weak reference. Removing the last face stops the timer.
struct Ticks(WeakEntity<Clock>);
impl Global for Ticks {}

/// One interval supplies samples to the dock, detached windows and all editor previews.
struct Clock {
    _timer: Task<()>,
}

impl Clock {
    /// A quiet market still needs midnight rollover and stale-account checks.
    fn shared(cx: &mut App) -> Entity<Self> {
        if let Some(clock) = cx.try_global::<Ticks>().and_then(|ticks| ticks.0.upgrade()) {
            return clock;
        }
        let clock = cx.new(|cx: &mut Context<Self>| {
            let executor = cx.background_executor().clone();
            Self {
                _timer: cx.spawn(async move |clock, cx| {
                    loop {
                        executor.timer(Duration::from_secs(1)).await;
                        if clock.update(cx, |_, cx| cx.notify()).is_err() {
                            break;
                        }
                    }
                }),
            }
        });
        cx.set_global(Ticks(clock.downgrade()));
        clock
    }
}

/// Only a scope change needs to invalidate a read between samples.
#[derive(PartialEq)]
struct Scope {
    mode: moon_core::config::WorkspaceMode,
    active: Option<u64>,
    rail: Option<u64>,
    orders: Vec<(u64, u64)>,
}

impl Face {
    /// Read selection identities without opening a report or traversing orders.
    fn scope(&self, cx: &App) -> Scope {
        let b = self.backend.read(cx);
        Scope {
            mode: b.workspace_mode(&self.group),
            active: b.active_trade_core(&self.group),
            rail: b.valid_auto_workspace_core(&self.group),
            orders: live::order_revisions(b, &self.group, &self.tile),
        }
    }
}

/// Drop the last query handle as soon as the tile leaves the visible tree.
struct Reader {
    face: Face,
    host: Option<AnyWindowHandle>,
    suspended: bool,
    scope: Scope,
    display: Display,
    report: Option<ReportBinding>,
    samples: Samples,
    _clock: Entity<Clock>,
}

/// A report is shared, but visibility and line demand belong to a particular face.
struct ReportBinding {
    read: Entity<ReportRead>,
    _subscription: Option<Subscription>,
    demand: std::rc::Rc<Demand>,
}

/// The reason or warning goes first on the detail line, even in a very narrow dock.
#[derive(Clone, Default, PartialEq)]
struct Display {
    number: Option<Number>,
    detail: String,
    points: Option<Vec<Option<f64>>>,
}

impl Reader {
    /// Only visible, full-sized tiles need to react immediately to a scope switch.
    fn new(face: Face, window: Option<&mut Window>, cx: &mut Context<Self>) -> Self {
        let clock = Clock::shared(cx);
        let host = window.as_deref().map(Window::window_handle);
        if let Some(window) = window {
            cx.observe_window_bounds(window, Self::visibility_changed)
                .until_release(cx);
            cx.observe_window_activation(window, Self::visibility_changed)
                .until_release(cx);
            cx.observe_in(&clock, window, |this, _, window, cx| {
                this.set_visibility(super::hidden(window, this.face.backend.read(cx), cx), cx);
            })
            .until_release(cx);
        } else {
            cx.observe(&clock, |this, _, cx| this.refresh(cx))
                .until_release(cx);
        }
        if face.card.is_none() {
            let revision = face.backend.read(cx).workspace_revision();
            cx.observe(&revision, |this, _, cx| this.refresh(cx))
                .until_release(cx);
            cx.observe(&face.backend, |this, _, cx| {
                if this.retired(cx) {
                    this.set_visibility(true, cx);
                } else if !this.suspended && this.scope != this.face.scope(cx) {
                    this.refresh(cx);
                }
            })
            .until_release(cx);
        }
        let mut reader = Self {
            scope: face.scope(cx),
            face,
            host,
            suspended: false,
            display: Display::default(),
            report: None,
            samples: Samples::default(),
            _clock: clock,
        };
        reader.display = reader.read(cx);
        reader
    }

    /// Bounds and activation changes can arrive even if the host stops receiving frames.
    fn visibility_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hidden = super::hidden(window, self.face.backend.read(cx), cx);
        if self.suspended != hidden {
            self.set_visibility(hidden, cx);
        }
    }

    /// A workspace can change before the platform closes the old surface.
    fn retired(&self, cx: &App) -> bool {
        self.host.is_some_and(|host| {
            crate::window::preset_window::retired(self.face.backend.read(cx), host)
        })
    }

    /// Release retries, daily demand and the last query handle while the host is hidden.
    fn set_visibility(&mut self, hidden: bool, cx: &mut Context<Self>) {
        self.suspended = hidden;
        if hidden {
            self.report = None;
        } else {
            self.refresh(cx);
        }
    }

    /// Equal numbers with different coverage, reasons or line samples still need a paint.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.retired(cx) {
            self.set_visibility(true, cx);
        }
        if self.suspended {
            return;
        }
        self.scope = self.face.scope(cx);
        let next = self.read(cx);
        if self.display != next {
            self.display = next;
            cx.notify();
        }
    }

    /// Keep a ready response only for the current period and scope. On a new request the old
    /// amount disappears immediately, including while the replacement report is still loading.
    fn read(&mut self, cx: &mut Context<Self>) -> Display {
        let face = &self.face;
        let b = face.backend.read(cx);
        let tile = &face.tile;
        let now = moon_core::util::time::now_unix_secs() as i64;
        #[cfg(test)]
        if let Some(host) = self.host {
            super::tests::sampled(host);
        }
        let reading = live::resolve(b, &face.group, tile, now);
        let mut detail = labels::scope(b, &face.group, tile, &reading);
        let mut warning = None;
        let mut points = None;
        if !matches!(reading, Ok(Reading::Report(..))) {
            self.report = None;
        }
        let live = if let Ok(Reading::Live(value)) = &reading {
            Some((tile, value))
        } else {
            None
        };
        self.samples.update(Instant::now(), live);
        let number = match reading {
            Ok(Reading::Live(value)) => {
                if let Some(Source::Market { core, market, .. }) = &value.source
                    && let Figure::CoinChange { period, .. } = tile.figure
                {
                    detail = format!(
                        "{market} · {} · {}",
                        labels::interval(period),
                        labels::core(b, *core)
                    );
                }
                points = self
                    .samples
                    .line()
                    .map(|line| line.iter().copied().map(Some).collect());
                Ok(value.number)
            }
            Ok(Reading::Report(key, metric)) => {
                let read = ReportRead::request(&key, cx);
                let daily = tile.view == TileView::NumberAndLine && key.can_draw_days();
                if self
                    .report
                    .as_ref()
                    .is_none_or(|old| old.read != read || old.demand.daily != daily)
                {
                    let sub = face
                        .card
                        .is_none()
                        .then(|| cx.observe(&read, |this, _, cx| this.refresh(cx)));
                    let host = self.host.map(|window| (window, face.backend.downgrade()));
                    let demand = read.update(cx, |state, cx| state.watch(host, daily, cx));
                    self.report = Some(ReportBinding {
                        read: read.clone(),
                        _subscription: sub,
                        demand,
                    });
                }
                let state = read.read(cx);
                let publication = state.result(&key);
                if let Some(result) = publication
                    && let Some(data) = result.data.data()
                {
                    if result.refresh_error.is_some() {
                        warning = Some(t!("editor.tile.refresh").to_string());
                    } else if state.delayed(cx.background_executor().now()) {
                        warning = Some(t!("core_update.summary.updating").to_string());
                    }
                    if tile.view == TileView::NumberAndLine {
                        points = data.line(metric);
                    }
                    data.number(metric)
                } else if publication.is_some_and(|p| matches!(p.data, LoadState::Failed(_))) {
                    return Display {
                        detail: format!("{} · {detail}", t!("editor.tile.failed")),
                        ..Display::default()
                    };
                } else {
                    Err(Gap::Awaiting)
                }
            }
            Err(gap) => Err(gap),
        };
        let number = match number {
            Err(why) => {
                return Display {
                    detail: labels::gap(why, face.backend.read(cx), &face.group, tile, &detail),
                    ..Display::default()
                };
            }
            Ok(number) => number,
        };
        if number.excluded_orders != 0 {
            detail = format!(
                "{} · {detail}",
                t!("editor.tile.skipped", n = number.excluded_orders)
            );
        }
        if let Some(warning) = warning {
            detail = format!("{warning} · {detail}");
        }
        Display {
            number: Some(number),
            detail,
            points,
        }
    }
}

impl Number {
    /// Full text, including the native unit, always remains available in the tooltip.
    fn text(self, figure: &Figure) -> String {
        let digits = self.digits(figure);
        let value = self.value;
        let sign = if value > 0.
            && (self.signed_money(figure) || matches!(figure, Figure::CoinChange { .. }))
        {
            "+"
        } else {
            ""
        };
        let suffix = match self.unit {
            Unit::Money(quote) => format!(" {}", quote.ticker()),
            Unit::Count | Unit::Ratio => String::new(),
            Unit::Percent => "%".into(),
            Unit::Milliseconds => format!(" {}", t!("core_status.ms")),
        };
        format!("{sign}{value:.digits$}{suffix}")
    }

    /// The coin's signed percentage colours the number only. Neutral lines stay grey.
    fn colors(self, figure: &Figure, p: MoonPalette) -> (u32, u32) {
        let signed = self.signed_money(figure);
        let color = if !signed && !matches!(figure, Figure::CoinChange { .. }) || self.value == 0. {
            p.text
        } else if self.value < 0. {
            p.red
        } else {
            p.green
        };
        (
            color,
            if signed && self.value != 0. {
                color
            } else {
                p.text_muted
            },
        )
    }
}

impl RenderOnce for Face {
    /// A frame-local reader allows a covered tab or a dismissed inspector to release its query.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if super::hidden(window, self.backend.read(cx), cx) {
            return Display::default().draw(self.id, &self.tile, self.card, cx);
        }
        let key = SharedString::from(format!("{}:reader:{:?}", self.id, self.backend.entity_id()));
        if self.card.is_some() {
            // A scroll container lays out every child. Only prepaint has the final clip.
            let slot =
                window.use_keyed_state(key, cx, |_, _| None::<(Entity<Reader>, Subscription)>);
            let display = slot
                .read(cx)
                .as_ref()
                .filter(|(reader, _)| reader.read(cx).face == self)
                .map(|(reader, _)| reader.read(cx).display.clone())
                .unwrap_or_default();
            let mut card = display.draw(self.id.clone(), &self.tile, self.card, cx);
            card.root = card.root.relative().child(
                canvas(
                    move |bounds, w, cx| {
                        if bounds.intersect(&w.content_mask().bounds).is_empty() {
                            if slot.read(cx).is_some() {
                                slot.update(cx, |entry, _| *entry = None);
                            }
                        } else if slot.read(cx).as_ref().is_none_or(|(reader, _)| {
                            reader.read(cx).face != self || reader.read(cx).suspended
                        }) {
                            slot.update(cx, |entry, cx| {
                                let reader = cx.new(|cx| Reader::new(self, Some(w), cx));
                                let changed = cx.observe(&reader, |_, _, cx| cx.notify());
                                *entry = Some((reader, changed));
                                cx.notify();
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
            return card;
        }
        let reader =
            window.use_keyed_state(key, cx, |w, cx| Reader::new(self.clone(), Some(w), cx));
        if reader.read(cx).face != self || reader.read(cx).suspended {
            reader.update(cx, |reader, cx| {
                reader.face = self.clone();
                reader.suspended = false;
                reader.scope = self.scope(cx);
                reader.display = reader.read(cx);
            });
        }
        let display = reader.read(cx).display.clone();
        display.draw(self.id, &self.tile, self.card, cx)
    }
}

impl Display {
    /// Keep the first three baselines fixed. The line uses only the height left below them.
    fn draw(self, id: SharedString, tile: &Tile, card: Option<f32>, cx: &App) -> LiveTip {
        let p = MoonPalette::active(cx);
        let label = labels::title(tile);
        let text = self
            .number
            .map_or_else(|| "—".to_string(), |n| n.text(&tile.figure));
        let (ink, line) = self
            .number
            .map_or((p.text_muted, p.text_muted), |n| n.colors(&tile.figure, p));
        let money = self
            .number
            .is_some_and(|n| matches!(n.unit, Unit::Money(_)));
        // A market change shares the win rate's unit but is public. Keep currency fitting
        // independent of privacy in both the picker and the full tile.
        let private = money
            || self.number.is_some_and(|n| {
                matches!(tile.figure, Figure::Report { .. })
                    && matches!(n.unit, Unit::Percent | Unit::Ratio)
            });
        let tip = format!("{label} · {text} · {}", self.detail);
        if let Some(width) = card {
            let (value, detail) =
                plot::amount_rows(text, money, ink, self.detail, p.text_muted, None, cx);
            let picture = v_flex()
                .w_full()
                .h(px(52.))
                .flex_none()
                .justify_center()
                .items_center()
                .px(px(6.))
                .gap(px(5.))
                .bg(rgb(p.chart_bg))
                .child(covers::covered_if(private, value))
                .when_some(self.points, |row, points| {
                    row.child(
                        div()
                            .w(px(64.))
                            .h(px(10.))
                            .child(covers::covered_if(private, plot::sparkline(points, line))),
                    )
                });
            let caption = crate::panels::instance::own::caption::Caption {
                id: format!("{id}-lines").into(),
                text: label,
                width: width - 16.,
                ink: p.text,
            };
            let root = v_flex()
                .id(id.clone())
                .w_full()
                .flex_none()
                .bg(rgb(p.surface))
                .font_family(design::ui_font())
                .child(picture)
                .child(
                    v_flex()
                        .w_full()
                        .px(px(8.))
                        .py(px(6.))
                        .gap(px(2.))
                        .child(covers::covered_if(tile.title.is_some(), caption))
                        .child(covers::covered_whole(detail)),
                );
            return LiveTip {
                id,
                text: tip,
                root,
            };
        }
        let titled = tile.title.is_some();
        let body = crate::panels::common::fitted_content(move |slot, cx| {
            let roomy = slot.height >= px(80.);
            let x = if roomy { 12. } else { 6. };
            let y = if roomy {
                10.
            } else if slot.height >= px(66.) {
                7.
            } else {
                3.
            };
            let width = (slot.height > px(73.)).then_some(slot.width.as_f32() - x * 2.);
            let (value, detail) =
                plot::amount_rows(text, money, ink, self.detail, p.text_muted, width, cx);
            let height = design::t_caption(cx) + px(3.);
            v_flex()
                .size_full()
                .overflow_hidden()
                .px(px(x))
                .py(px(y))
                .font_family(design::ui_font())
                .child(covers::covered_if(
                    titled,
                    div()
                        .w_full()
                        .flex_none()
                        .h(height)
                        .text_size(design::t_caption(cx))
                        .line_height(height)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(p.text_soft))
                        .truncate()
                        .debug_selector(|| "tile-title".into())
                        .child(label),
                ))
                .child(covers::covered_if(private, value))
                .child(covers::covered_whole(detail))
                .when_some(self.points, |root, points| {
                    root.child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .max_h(px(34.))
                            .mt(px(5.))
                            .w_full()
                            .overflow_hidden()
                            .debug_selector(|| "tile-plot".into())
                            .child(covers::covered_if(private, plot::sparkline(points, line))),
                    )
                })
                .into_any_element()
        });
        let root = div()
            .id(id.clone())
            .size_full()
            .overflow_hidden()
            .child(body);
        LiveTip {
            id,
            text: tip,
            root,
        }
    }
}

#[cfg(test)]
mod tests;
