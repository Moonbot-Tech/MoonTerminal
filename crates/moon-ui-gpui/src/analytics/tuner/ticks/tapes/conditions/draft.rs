//! What is typed into the block of conditions, and how it is read.

use gpui::SharedString;
use moon_core::market::cut::{
    Bounds, Conditions, Range, RangeWindow, Shot, Turnover, TurnoverWindow,
};
use moon_core::util::fmt::{DecimalPolicy, parse_decimal};
use rust_i18n::t;

use super::words::number;

/// The longest a shot may take, seconds, and the most that is kept around a moment, minutes: a week.
const WITHIN_MAX_S: u32 = 3_600;
const AROUND_MAX_MIN: u32 = 7 * 24 * 60;

/// One condition: a row of the block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Row {
    Shot,
    Range,
    Turnover,
    Burst,
}

impl Row {
    /// In the order of the discriminants, by which their boxes are kept.
    pub(super) const ALL: [Self; 4] = [Self::Shot, Self::Range, Self::Turnover, Self::Burst];

    pub(super) fn label(self) -> String {
        match self {
            Self::Shot => t!("backtest_conditions.shot"),
            Self::Range => t!("backtest_conditions.range"),
            Self::Turnover => t!("backtest_conditions.turnover"),
            Self::Burst => t!("backtest_conditions.burst"),
        }
        .to_string()
    }

    pub(super) fn tip(self) -> String {
        match self {
            Self::Shot => t!("backtest_conditions.shot_tip"),
            Self::Range => t!("backtest_conditions.range_tip"),
            Self::Turnover => t!("backtest_conditions.turnover_tip"),
            Self::Burst => t!("backtest_conditions.burst_tip"),
        }
        .to_string()
    }

    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Shot => "conditions-shot",
            Self::Range => "conditions-range",
            Self::Turnover => "conditions-turnover",
            Self::Burst => "conditions-burst",
        }
    }
}

/// One field to type in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    DownFrom,
    DownTo,
    UpFrom,
    UpTo,
    Within,
    MovedFrom,
    MovedTo,
    TradedFrom,
    TradedTo,
    Burst,
    Before,
    After,
    Shortest,
}

impl Field {
    /// In the order of the discriminants, by which their texts are kept.
    pub(super) const ALL: [Self; 13] = [
        Self::DownFrom,
        Self::DownTo,
        Self::UpFrom,
        Self::UpTo,
        Self::Within,
        Self::MovedFrom,
        Self::MovedTo,
        Self::TradedFrom,
        Self::TradedTo,
        Self::Burst,
        Self::Before,
        Self::After,
        Self::Shortest,
    ];

    /// The condition it is of; `None` for what is kept around a moment, which no box turns off.
    pub(super) fn row(self) -> Option<Row> {
        match self {
            Self::DownFrom | Self::DownTo | Self::UpFrom | Self::UpTo | Self::Within => {
                Some(Row::Shot)
            }
            Self::MovedFrom | Self::MovedTo => Some(Row::Range),
            Self::TradedFrom | Self::TradedTo => Some(Row::Turnover),
            Self::Burst => Some(Row::Burst),
            Self::Before | Self::After | Self::Shortest => None,
        }
    }

    pub(super) fn id(self) -> SharedString {
        SharedString::from(format!("conditions-{self:?}"))
    }
}

/// Why the block cannot be read as conditions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Wrong(pub(super) Cause);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cause {
    /// No condition is checked.
    NothingAsked,
    /// One is checked and has no bound.
    Unbounded(Row),
    /// What is typed is no number, or none the field takes.
    Number(Field),
    /// "From" is above this "to".
    Order(Field),
}

impl Wrong {
    /// The field to look at.
    pub(super) fn field(&self) -> Option<Field> {
        match self.0 {
            Cause::Number(field) | Cause::Order(field) => Some(field),
            Cause::NothingAsked | Cause::Unbounded(_) => None,
        }
    }

    /// The same for the user.
    pub(crate) fn words(&self) -> String {
        match self.0 {
            Cause::NothingAsked => t!("backtest_conditions.wrong.nothing"),
            Cause::Unbounded(row) => {
                t!("backtest_conditions.wrong.unbounded", what = row.label())
            }
            Cause::Number(field) => match field.row() {
                Some(row) => t!("backtest_conditions.wrong.number", what = row.label()),
                None => t!("backtest_conditions.wrong.around", most = AROUND_MAX_MIN),
            },
            Cause::Order(field) => {
                let what = field.row().map(Row::label).unwrap_or_default();
                t!("backtest_conditions.wrong.order", what = what)
            }
        }
        .to_string()
    }
}

/// The block as typed.
#[derive(Clone, Debug)]
pub(super) struct Draft {
    pub(super) texts: [String; Field::ALL.len()],
    pub(super) on: [bool; Row::ALL.len()],
    pub(super) range_over: RangeWindow,
    pub(super) turnover_over: TurnoverWindow,
}

impl Draft {
    /// Conditions laid into the fields. One that is not asked for is unchecked, with an example in its
    /// fields.
    pub(super) fn of(of: &Conditions) -> Self {
        let (shot, moved, traded) = (of.shot, of.range.moved, of.turnover.traded);
        let on = [
            shot.down.asks() || shot.up.asks(),
            moved.asks(),
            traded.asks(),
            of.burst.is_some(),
        ];
        let or = |on: bool, bounds: Bounds, example: f64| match on {
            true => bounds,
            false => Bounds::at_least(example),
        };
        let (down, up) = (or(on[0], shot.down, 1.5), or(on[0], shot.up, 1.5));
        let moved = or(on[1], moved, 3.0);
        let text = |value: Option<f64>| value.map(number).unwrap_or_default();
        let minutes = |of: u32| of.to_string();
        let texts = Field::ALL.map(|field| match field {
            Field::DownFrom => text(down.from),
            Field::DownTo => text(down.to),
            Field::UpFrom => text(up.from),
            Field::UpTo => text(up.to),
            Field::Within => shot.within_s.to_string(),
            Field::MovedFrom => text(moved.from),
            Field::MovedTo => text(moved.to),
            Field::TradedFrom => text(traded.from),
            Field::TradedTo => text(traded.to),
            Field::Burst => number(of.burst.unwrap_or(5.0)),
            Field::Before => minutes(of.before_min),
            Field::After => minutes(of.after_min),
            Field::Shortest if of.shortest_min == 0 => String::new(),
            Field::Shortest => minutes(of.shortest_min),
        });
        Self {
            texts,
            on,
            range_over: of.range.over,
            turnover_over: of.turnover.over,
        }
    }

    pub(super) fn text(&self, field: Field) -> &str {
        self.texts[field as usize].trim()
    }

    /// A number above zero; `None` of an empty field.
    fn value(&self, field: Field) -> Result<Option<f64>, Wrong> {
        let text = self.text(field);
        if text.is_empty() {
            return Ok(None);
        }
        let value = parse_decimal(text, DecimalPolicy::FinitePositive);
        value.map(Some).ok_or(Wrong(Cause::Number(field)))
    }

    /// A whole number up to a limit.
    fn whole(&self, field: Field, least: u32, most: u32) -> Result<u32, Wrong> {
        let value = self.text(field).parse().ok();
        let value = value.filter(|value| (least..=most).contains(value));
        value.ok_or(Wrong(Cause::Number(field)))
    }

    /// Minutes, none of an empty field.
    fn minutes(&self, field: Field) -> Result<u32, Wrong> {
        match self.text(field) {
            "" => Ok(0),
            _ => self.whole(field, 0, AROUND_MAX_MIN),
        }
    }

    fn bounds(&self, from: Field, to: Field) -> Result<Bounds, Wrong> {
        let bounds = Bounds {
            from: self.value(from)?,
            to: self.value(to)?,
        };
        match (bounds.from, bounds.to) {
            (Some(from), Some(top)) if from > top => Err(Wrong(Cause::Order(to))),
            _ => Ok(bounds),
        }
    }

    pub(super) fn read(&self) -> Result<Conditions, Wrong> {
        let is_on = |row: Row| self.on[row as usize];
        let asked = |row: Row, bounds: &[Bounds]| match bounds.iter().any(Bounds::asks) {
            true => Ok(()),
            false => Err(Wrong(Cause::Unbounded(row))),
        };
        let mut out = Conditions {
            before_min: self.minutes(Field::Before)?,
            after_min: self.minutes(Field::After)?,
            shortest_min: self.minutes(Field::Shortest)?,
            ..Conditions::default()
        };
        if is_on(Row::Shot) {
            out.shot = Shot {
                down: self.bounds(Field::DownFrom, Field::DownTo)?,
                up: self.bounds(Field::UpFrom, Field::UpTo)?,
                within_s: self.whole(Field::Within, 1, WITHIN_MAX_S)?,
            };
            asked(Row::Shot, &[out.shot.down, out.shot.up])?;
        }
        if is_on(Row::Range) {
            out.range = Range {
                moved: self.bounds(Field::MovedFrom, Field::MovedTo)?,
                over: self.range_over,
            };
            asked(Row::Range, &[out.range.moved])?;
        }
        if is_on(Row::Turnover) {
            out.turnover = Turnover {
                traded: self.bounds(Field::TradedFrom, Field::TradedTo)?,
                over: self.turnover_over,
            };
            asked(Row::Turnover, &[out.turnover.traded])?;
        }
        if is_on(Row::Burst) {
            out.burst = self.value(Field::Burst)?;
            (out.burst.is_some())
                .then_some(())
                .ok_or(Wrong(Cause::Unbounded(Row::Burst)))?;
        }
        match out.keeps_all() {
            true => Err(Wrong(Cause::NothingAsked)),
            false => Ok(out),
        }
    }
}
