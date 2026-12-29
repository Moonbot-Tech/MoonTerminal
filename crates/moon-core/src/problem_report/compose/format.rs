//! Shared Russian number forms and fixed-width text layout. Times are UTC unless labelled.

use super::super::{DAY_MS, stamp, time};
use super::UNKNOWN;
use super::{Age, Cleaner};

/// Keep foreign content inside its own line, after whole-field cleaning.
pub(super) fn quote(cleaner: &mut Cleaner, text: Option<&str>) -> String {
    text.filter(|s| !s.trim().is_empty()).map_or_else(
        || UNKNOWN.into(),
        |s| cleaner.quote(s).replace(['\r', '\n', '\t'], " "),
    )
}

/// Fixed key width including padding, independent of UTF-8 byte length.
pub(super) fn key(k: &str, value: impl std::fmt::Display) -> String {
    format!("  {k:<13}{value}")
}

/// Report the observed number or its absence, without inventing a zero.
pub(super) fn number<T: std::fmt::Display>(n: Option<T>, unit: &str) -> String {
    n.map_or_else(|| UNKNOWN.into(), |n| format!("{n}{unit}"))
}

/// Use the same three-way rule for nouns and their agreeing verbs.
pub(super) fn plural(n: u64, forms: [&'static str; 3]) -> &'static str {
    match (n % 100, n % 10) {
        (11..=14, _) => forms[2],
        (_, 1) => forms[0],
        (_, 2..=4) => forms[1],
        _ => forms[2],
    }
}

/// Preserve a real false even if the positive spelling varies by field.
pub(super) fn flag(value: Option<bool>, yes: &str, no: &str) -> String {
    match value {
        Some(true) => yes,
        Some(false) => no,
        None => UNKNOWN,
    }
    .into()
}

/// A bare clock is unambiguous only on the day of collection.
pub(super) fn moment(ms: i64, click: i64) -> String {
    if ms.div_euclid(DAY_MS) == click.div_euclid(DAY_MS) {
        time(ms)
    } else {
        stamp(ms, false)
    }
}

/// Limit display width after cleaning so a secret straddling the cut stays hidden.
pub(super) fn cell(cleaner: &mut Cleaner, text: Option<&str>) -> String {
    let mut value = quote(cleaner, text);
    clip(&mut value, 64);
    value
}

/// Include the ellipsis in the character allowance.
pub(super) fn clip(value: &mut String, limit: usize) {
    let mut chars = value.char_indices().skip(limit - 1);
    if let Some((end, _)) = chars.next().filter(|_| chars.next().is_some()) {
        value.truncate(end);
        value.push('…');
    }
}

/// Fractional-hour time zones keep their minutes.
pub(super) fn offset(seconds: i32) -> String {
    let minutes = seconds.unsigned_abs() / 60;
    let sign = if seconds < 0 { '-' } else { '+' };
    let mut value = format!("UTC{sign}{}", minutes / 60);
    if !minutes.is_multiple_of(60) {
        value.push_str(&format!(":{:02}", minutes % 60));
    }
    value
}

/// Elapsed time in hours and minutes, including the leading zero on minutes.
pub(super) fn uptime(ms: i64) -> String {
    match ms {
        ..0 => UNKNOWN.into(),
        0..60_000 => format!("{} с", ms / 1000),
        60_000..3_600_000 => format!("{} мин", ms / 60_000),
        _ => format!("{} ч {:02} мин", ms / 3_600_000, ms / 60_000 % 60),
    }
}

/// Short samples use decimal seconds. Negative ages indicate an inconsistent clock.
pub(super) fn duration(ms: i64) -> String {
    if !(0..60_000).contains(&ms) {
        return uptime(ms);
    }
    if ms % 1000 == 0 {
        format!("{} с", ms / 1000)
    } else {
        format!("{:.1} с", ms as f64 / 1000.0).replace('.', ",")
    }
}

/// The observer can explicitly confirm that no updates arrived.
pub(super) fn age(value: &Age) -> String {
    match value {
        Age::Never => "не было".into(),
        Age::Unknown => UNKNOWN.into(),
        Age::Millis(ms) => duration(*ms),
    }
}

/// Grow a whole column for a long exchange, unknown metric or wide uid.
pub(super) fn grid<const N: usize>(
    mut widths: [usize; N],
    right: &[usize],
    rows: Vec<[String; N]>,
) -> String {
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    rows.into_iter()
        .map(|row| {
            let mut line = String::new();
            for (i, (cell, width)) in row.into_iter().zip(widths).enumerate() {
                line.push_str("  ");
                line.push_str(&if right.contains(&i) {
                    format!("{cell:>width$}")
                } else {
                    format!("{cell:<width$}")
                });
            }
            line.trim_end().to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Show the entry fraction even during an exit, without implying an unfilled exit quantity.
pub(super) fn entry_fill(phase: &str, percent: f32) -> String {
    let rounded = |n: f32| {
        let value = (n * 10.).round() / 10.;
        if n > 0. && value == 0. {
            "<0.1".to_owned()
        } else if n < 100. && value == 100. {
            ">99.9".to_owned()
        } else {
            value.to_string()
        }
    };
    let filled = rounded(percent);
    let mut line = format!("вход исполнен {filled} %");
    if phase == "BuySet" {
        line.push_str(&format!(", остаток {} %", rounded(100. - percent)));
    }
    line
}
