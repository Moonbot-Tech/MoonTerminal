//! Reading the schedule fields back into the windows the search works with: the inverse of
//! [`super::format_week_span`] and [`super::format_working_time`].

use super::{TimeWindow, WEEK_MINUTES};

/// Parse one edge of a week span: "day" or "day.hh:mm" (day 1..7) as an inclusive minute of the
/// week.
///
/// Args:
///     text: The edge as a strategy spells it.
///     is_end: Whether it closes the span: a bare day is then its end, and a time is the first
///         minute left out.
///
/// Returns:
///     `None` for an empty text, garbage and a day outside 1..7.
pub fn parse_week_endpoint(text: &str, is_end: bool) -> Option<u16> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (day, minute) = match text.split_once('.') {
        Some((day, time)) => (day, parse_time_of_day(time)?),
        None => (text, if is_end { 1440 } else { 0 }),
    };
    let day: u16 = day.trim().parse().ok()?;
    if !(1..=7).contains(&day) {
        return None;
    }
    let minute = (day - 1) * 1440 + minute;
    Some(if is_end {
        (minute + WEEK_MINUTES - 1) % WEEK_MINUTES
    } else {
        minute
    })
}

/// Parse a minute of the hour; one above 59 is taken as 59.
pub fn parse_minute_of_hour(text: &str) -> Option<u16> {
    text.trim().parse::<u8>().ok().map(|v| v.min(59).into())
}

/// Parse a time of day, "hh:mm" or the minute of the day; a minute past the day is its last.
pub fn parse_time_of_day(text: &str) -> Option<u16> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Some((hour, minute)) = text.split_once(':') {
        let hour: u16 = hour.trim().parse().ok()?;
        let minute: u16 = minute.trim().parse().ok()?;
        if hour > 23 || minute > 59 {
            return None;
        }
        Some(hour * 60 + minute)
    } else {
        text.parse::<u16>().ok().map(|v| v.min(1439))
    }
}

/// Parse a whole `WorkingWeekTime`; `None` for anything but one span.
pub(crate) fn parse_week_span(text: &str) -> Option<(u16, u16)> {
    let (from, to) = text.split_once('-')?;
    Some((
        parse_week_endpoint(from, false)?,
        parse_week_endpoint(to, true)?,
    ))
}

/// Parse a whole `WorkingTime`, in either of its two formats; `None` for anything but one window.
pub(crate) fn parse_working_time(text: &str) -> Option<TimeWindow> {
    let (from, to) = text.split_once('-')?;
    // The end is the first minute left out.
    let last = |end: u16, period: u16| (end + period - 1) % period;
    match (from.contains(':'), to.contains(':')) {
        (true, true) => Some(TimeWindow::Day(
            parse_time_of_day(from)?,
            last(parse_time_of_day(to)?, 1440),
        )),
        (false, false) => {
            let minute = |text: &str| text.trim().parse::<u8>().ok().filter(|v| *v < 60);
            let (from, to) = (minute(from)?, minute(to)?);
            Some(TimeWindow::Hour(from, last(to.into(), 60) as u8))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
