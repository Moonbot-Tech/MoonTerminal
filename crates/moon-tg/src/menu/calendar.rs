//! The inline calendar of the custom-period screen: one month, Monday first.
//!
//! The first press picks the first day (the screen comes back with it marked); the second picks
//! the last and opens the report. A day after today, or more than a year after the first day, is
//! out of reach and does nothing; a day before the first one starts the pick again from there.

use crate::t;
use jiff::ToSpan as _;
use jiff::civil::Date;
use moon_core::telegram::api::InlineKeyboardButton;
use moon_core::telegram::menu_action::MenuAction;
use moon_core::telegram::report::{MAX_SPAN_DAYS, ReportRequest};

/// A cell that shows nothing; Telegram refuses an empty button text.
const BLANK: &str = "\u{2800}";
/// A day out of reach.
const OUT: &str = "\u{00b7}";

/// The calendar rows: the month bar, the weekday captions, and the weeks.
///
/// Args:
///     month: The month to show; the first day's month, else today's, when absent.
///     from: The first day, once picked.
///     today: Today in the report zone; nothing after it can be picked or browsed to.
pub(super) fn rows(
    month: Option<Date>,
    from: Option<Date>,
    today: Date,
) -> Vec<Vec<InlineKeyboardButton>> {
    let this_month = today.first_of_month();
    let month = month
        .or(from)
        .unwrap_or(today)
        .first_of_month()
        .min(this_month);
    let noop = || MenuAction::Noop.callback();
    let browse = |month: Date| MenuAction::Custom {
        month: Some(month),
        from,
    };
    let previous = month
        .checked_sub(1.month())
        .ok()
        .filter(|m| m.year() >= 1970);
    let next = month
        .checked_add(1.month())
        .ok()
        .filter(|m| *m <= this_month);
    let arrow = |glyph: &str, target: Option<Date>| match target {
        Some(target) => InlineKeyboardButton::callback(glyph, browse(target).callback()),
        None => InlineKeyboardButton::callback(BLANK, noop()),
    };
    let mut rows = vec![vec![
        arrow("\u{25c0}", previous),
        InlineKeyboardButton::callback(month_caption(month), noop()),
        arrow("\u{25b6}", next),
    ]];
    rows.push(
        t!("telegram.menu.weekdays")
            .split_whitespace()
            .take(7)
            .map(|day| InlineKeyboardButton::callback(day, noop()))
            .collect(),
    );
    let lead = month.weekday().to_monday_zero_offset() as usize;
    let mut week: Vec<InlineKeyboardButton> = (0..lead)
        .map(|_| InlineKeyboardButton::callback(BLANK, noop()))
        .collect();
    let mut day = month;
    while day.month() == month.month() {
        week.push(day_cell(day, from, today));
        if week.len() == 7 {
            rows.push(std::mem::take(&mut week));
        }
        let Ok(after) = day.tomorrow() else {
            break;
        };
        day = after;
    }
    if !week.is_empty() {
        week.resize_with(7, || InlineKeyboardButton::callback(BLANK, noop()));
        rows.push(week);
    }
    rows
}

/// One day: picks the first day, picks the last and opens the report, or does nothing.
fn day_cell(day: Date, from: Option<Date>, today: Date) -> InlineKeyboardButton {
    let number = day.day().to_string();
    let noop = || InlineKeyboardButton::callback(OUT, MenuAction::Noop.callback());
    if day > today {
        return noop();
    }
    let pick_first = || {
        InlineKeyboardButton::callback(
            number.clone(),
            MenuAction::Custom {
                month: Some(day.first_of_month()),
                from: Some(day),
            }
            .callback(),
        )
    };
    let Some(from) = from.filter(|from| *from <= day) else {
        return pick_first();
    };
    if i64::from((day - from).get_days()) >= MAX_SPAN_DAYS {
        return noop();
    }
    let Some(request) = ReportRequest::span(from, day) else {
        return noop();
    };
    let text = if day == from {
        format!("\u{2022}{number}")
    } else {
        number
    };
    InlineKeyboardButton::callback(text, request.callback())
}

/// "September 2026" in the chat's language.
fn month_caption(month: Date) -> String {
    let names = t!("telegram.menu.months");
    let name = names
        .split_whitespace()
        .nth((month.month() - 1) as usize)
        .unwrap_or_default()
        .to_string();
    format!("{name} {}", month.year())
}
