//! The conditions tapes are cut by, as a block of fields: what "Pick out…" of a set asks
//! ([`super::manage`]), and what a download asks before it begins. The block is a view of its own and
//! knows nothing of either; its owner reads it with [`ConditionsForm::read`] and hears of a change by
//! [`ConditionsChanged`].
//!
//! A condition counts while its box is checked. An empty field is no bound; a checked condition
//! without any is a mistake and is told as one, for it would else be dropped without a word.

mod compare;
mod draft;
mod words;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::market::cut::{Bounds, Conditions, RangeWindow, TurnoverWindow};
use moon_ui::{
    MoonButton, MoonButtonSize, MoonButtonVariant, MoonCheckbox, MoonDropdown, MoonInput,
    MoonInputEvent, MoonInputState, MoonPalette, MoonSize, MoonTone, h_flex, v_flex,
};
use rust_i18n::t;

use crate::design::{self, moon};
use crate::panels::{RadioMark, radio_items};

pub(crate) use compare::is_within;
pub(crate) use draft::Wrong;
use draft::{Draft, Field, Row};
pub(crate) use words::{lines, name};

/// The widths of a field of a small number, and of one of money, font-scaled px.
const NUMBER_W: f32 = 46.0;
const MONEY_W: f32 = 84.0;

/// The least width of a condition's name, so that the fields of all four begin at one edge,
/// font-scaled px.
const LABEL_W: f32 = 128.0;

const RANGE_WINDOWS: [RangeWindow; 4] = [
    RangeWindow::Min1,
    RangeWindow::Min5,
    RangeWindow::Min15,
    RangeWindow::Hour1,
];

const TURNOVER_WINDOWS: [TurnoverWindow; 4] = [
    TurnoverWindow::Min1,
    TurnoverWindow::Min5,
    TurnoverWindow::Hour1,
    TurnoverWindow::Day1,
];

/// Something in the block was changed by hand.
pub(crate) struct ConditionsChanged;

/// The block.
pub(crate) struct ConditionsForm {
    /// By [`Field`], in the order of [`Field::ALL`].
    inputs: [Entity<MoonInputState>; Field::ALL.len()],
    /// Which conditions are checked, in the order of [`Row::ALL`].
    on: [bool; Row::ALL.len()],
    range_over: RangeWindow,
    turnover_over: TurnoverWindow,
}

impl EventEmitter<ConditionsChanged> for ConditionsForm {}

impl ConditionsForm {
    /// What stands in the block before anything is typed: shots from 1.5 %, the threshold the check
    /// against MoonShot was made at.
    pub(crate) fn usual() -> Conditions {
        let mut usual = Conditions::default();
        usual.shot.down = Bounds::at_least(1.5);
        usual.shot.up = Bounds::at_least(1.5);
        usual
    }

    pub(crate) fn new(of: &Conditions, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let draft = Draft::of(of);
        let inputs = Field::ALL.map(|field| {
            let text = draft.text(field).to_string();
            let input = cx.new(|cx| MoonInputState::new(window, cx).default_value(text));
            cx.subscribe(&input, move |this, input, ev: &MoonInputEvent, cx| {
                if !matches!(ev, MoonInputEvent::Change) {
                    return;
                }
                // Who types a bound means the condition.
                if let Some(row) = field.row()
                    && !input.read(cx).value().trim().is_empty()
                {
                    this.on[row as usize] = true;
                }
                this.changed(cx);
            })
            .detach();
            input
        });
        Self {
            inputs,
            on: draft.on,
            range_over: draft.range_over,
            turnover_over: draft.turnover_over,
        }
    }

    /// The conditions as they stand.
    ///
    /// Errors:
    ///     What is to be put right first; [`Wrong::words`] tells it to the user.
    pub(crate) fn read(&self, cx: &App) -> Result<Conditions, Wrong> {
        Draft {
            texts: Field::ALL.map(|field| self.input(field).read(cx).value().to_string()),
            on: self.on,
            range_over: self.range_over,
            turnover_over: self.turnover_over,
        }
        .read()
    }

    fn input(&self, field: Field) -> &Entity<MoonInputState> {
        &self.inputs[field as usize]
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(ConditionsChanged);
        cx.notify();
    }

    fn field(&self, field: Field, wrong: Option<Field>, cx: &App) -> AnyElement {
        let is_money = matches!(field, Field::TradedFrom | Field::TradedTo);
        let width = if is_money { MONEY_W } else { NUMBER_W };
        let is_wrong = wrong == Some(field);
        div()
            .flex_none()
            .w(design::font_w_px(cx, width))
            .child(crate::analytics::tuner::number_input(
                self.input(field),
                MoonInput::new(field.id())
                    .state(self.input(field))
                    .mono(true)
                    .size(design::INPUT_SIZE)
                    .when(is_wrong, |input| {
                        input.tone(MoonTone::Danger).selected(true)
                    }),
                cx,
            ))
            .into_any_element()
    }

    /// "from [ ] to [ ] unit".
    fn bounds(
        &self,
        (from, to): (Field, Field),
        unit: &'static str,
        wrong: Option<Field>,
        cx: &App,
    ) -> AnyElement {
        group(cx)
            .child(t!("backtest_conditions.from").to_string())
            .child(self.field(from, wrong, cx))
            .child(t!("backtest_conditions.to").to_string())
            .child(self.field(to, wrong, cx))
            .child(unit)
            .into_any_element()
    }

    /// The drop-down of a window.
    fn window_menu<T: Copy + PartialEq + 'static>(
        &self,
        id: &'static str,
        (options, chosen): ([T; 4], T),
        seconds: impl Fn(T) -> i64,
        take: impl Fn(&mut Self, T) + Clone + 'static,
        cx: &Context<Self>,
    ) -> AnyElement {
        let view = cx.entity();
        let options = options.map(|of| {
            let seconds = seconds(of);
            let key = SharedString::from(format!("{id}-{seconds}"));
            (of, key, SharedString::from(words::window(seconds)))
        });
        let label = words::window(seconds(chosen));
        let items = radio_items(options, chosen, RadioMark::Check, move |app, of| {
            view.update(app, |this, cx| {
                take(this, of);
                this.changed(cx);
            });
        });
        MoonDropdown::new(id)
            .label(label)
            .trigger_caret(true)
            .trigger_variant(MoonButtonVariant::Soft)
            .trigger_size(MoonButtonSize::density(cx))
            .fit_menu_width(90.0, 240.0)
            .items(items)
            .into_any_element()
    }

    /// One condition: its box, its fields, and what is to be known of it behind «?».
    fn row(
        &self,
        row: Row,
        fields: Vec<AnyElement>,
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let is_on = self.on[row as usize];
        let view = cx.entity();
        let check = MoonCheckbox::new(row.id())
            .label(row.label())
            .checked(is_on)
            .on_change(move |on: &bool, _, app| {
                let on = *on;
                view.update(app, |this, cx| {
                    this.on[row as usize] = on;
                    this.changed(cx);
                });
            });
        let about = MoonButton::new(SharedString::from(format!("{}-about", row.id())))
            .label("?")
            .size(MoonSize::Xs)
            .variant(MoonButtonVariant::Ghost)
            .tooltip(row.tip())
            .render();
        line(cx)
            .child(
                h_flex()
                    .flex_none()
                    .min_w(design::font_w_px(cx, LABEL_W))
                    .child(check)
                    .child(about),
            )
            .child(
                line(cx)
                    .flex_1()
                    .min_w(design::font_w_px(cx, 200.0))
                    .when(!is_on, |el| el.opacity(0.5))
                    .text_color(moon(p.text_soft))
                    .children(fields),
            )
            .into_any_element()
    }
}

/// Words and fields that stay in one line together.
fn group(cx: &App) -> Div {
    h_flex()
        .flex_none()
        .items_center()
        .gap(design::ui_px(cx, 5.0))
}

/// A line that wraps where the block is narrow.
fn line(cx: &App) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .items_center()
        .gap_x(design::ui_px(cx, 12.0))
        .gap_y(design::ui_px(cx, 4.0))
}

impl Render for ConditionsForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let wrong = self.read(cx).err().and_then(|wrong| wrong.field());
        let bounds = |of, unit| self.bounds(of, unit, wrong, cx);
        let shot = vec![
            group(cx)
                .child(t!("backtest_conditions.down").to_string())
                .child(bounds((Field::DownFrom, Field::DownTo), "%"))
                .into_any_element(),
            group(cx)
                .child(t!("backtest_conditions.up").to_string())
                .child(bounds((Field::UpFrom, Field::UpTo), "%"))
                .into_any_element(),
            group(cx)
                .child(t!("backtest_conditions.within").to_string())
                .child(self.field(Field::Within, wrong, cx))
                .child(t!("backtest_conditions.seconds").to_string())
                .into_any_element(),
        ];
        let over = |menu: AnyElement| {
            group(cx)
                .child(t!("backtest_conditions.within").to_string())
                .child(menu)
                .into_any_element()
        };
        let range = vec![
            bounds((Field::MovedFrom, Field::MovedTo), "%"),
            over(self.window_menu(
                "conditions-range-over",
                (RANGE_WINDOWS, self.range_over),
                RangeWindow::seconds,
                |this, of| this.range_over = of,
                cx,
            )),
        ];
        let turnover = vec![
            bounds((Field::TradedFrom, Field::TradedTo), "$"),
            over(self.window_menu(
                "conditions-turnover-over",
                (TURNOVER_WINDOWS, self.turnover_over),
                TurnoverWindow::seconds,
                |this, of| this.turnover_over = of,
                cx,
            )),
        ];
        let burst = vec![
            group(cx)
                .child(t!("backtest_conditions.from").to_string())
                .child(self.field(Field::Burst, wrong, cx))
                .child(t!("backtest_conditions.burst_unit").to_string())
                .into_any_element(),
        ];
        let around = |before: String, field, after: String| {
            group(cx)
                .child(before)
                .child(self.field(field, wrong, cx))
                .child(after)
        };
        let rows = [
            (Row::Shot, shot),
            (Row::Range, range),
            (Row::Turnover, turnover),
            (Row::Burst, burst),
        ];
        v_flex()
            .debug_selector(|| "conditions".into())
            .w_full()
            .min_w_0()
            .gap(design::ui_px(cx, 5.0))
            .font_family(design::ui_font())
            .text_size(design::t_body(cx))
            .children(rows.map(|(row, fields)| self.row(row, fields, p, cx)))
            .child(
                line(cx)
                    .text_color(moon(p.text_soft))
                    .child(around(
                        t!("backtest_conditions.around").to_string(),
                        Field::Before,
                        t!("backtest_conditions.before").to_string(),
                    ))
                    .child(around(
                        String::new(),
                        Field::After,
                        t!("backtest_conditions.after").to_string(),
                    ))
                    .child(around(
                        t!("backtest_conditions.shortest").to_string(),
                        Field::Shortest,
                        t!("backtest_conditions.shortest_unit").to_string(),
                    )),
            )
    }
}

#[cfg(test)]
mod tests;
