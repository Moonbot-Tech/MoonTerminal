//! Present cleaned log records without changing the collector's evidence or coverage counts.
use super::{
    DAY_MS,
    logs::{self, CleanRecord},
    reply,
};
use std::fmt::Write as _;

/// Keep fields separate when comparing rows. Equal-looking labels at different levels
/// or on different targets are independent evidence.
#[derive(PartialEq)]
struct Fields<'a> {
    level: &'a str,
    target: &'a str,
    message: &'a str,
}

/// Only a leading, valid millisecond clock can duplicate the outer one.
fn fields(text: &str) -> Option<(&str, Fields<'_>)> {
    let (time, rest) = text.split_once('\t')?;
    let at = logs::clock_ms(time.as_bytes())?;
    let (level, rest) = rest.split_once('\t')?;
    let (target, mut message) = rest.split_once('\t')?;
    if level == "INFO" {
        if let Some(inner) = message.get(..12).and_then(|s| logs::clock_ms(s.as_bytes())) {
            let delta = (at - inner).abs();
            let body = message[12..].trim_start_matches([' ', '\t']);
            if delta.min(DAY_MS - delta) < 1000
                && !body.is_empty()
                && body.len() < message.len() - 12
            {
                message = body;
            }
        }
    }
    Some((
        time,
        Fields {
            level,
            target,
            message,
        },
    ))
}

/// The first row supplies the message and the last supplies the end of the run.
/// Never compare projected replies or truncated rows, or cross a gap or change of clock.
pub(super) fn write(text: &mut String, rows: &[CleanRecord], expand: bool) {
    let sep = if expand { "  " } else { "\t" };
    let mut rows = rows.iter().peekable();
    while let Some(row) = rows.next() {
        text.push('\n');
        let Some((time, first)) = fields(&row.text) else {
            text.push_str(&row.text);
            continue;
        };
        let mut last = time;
        let mut count = 1;
        if row.dropped_bytes == 0 {
            while let Some(next) = rows.peek() {
                if next.dropped_bytes != 0
                    || row.memory != next.memory
                    || row.receipt != next.receipt
                {
                    break;
                }
                let Some((end, other)) = fields(&next.text) else {
                    break;
                };
                if first != other {
                    break;
                }
                last = end;
                count += 1;
                rows.next();
            }
        }
        text.push_str(time);
        text.push_str(sep);
        if first.level != "INFO" {
            text.push_str(first.level);
            text.push_str(sep);
        }
        if !first.target.is_empty() || first.level != "INFO" {
            text.push_str(first.target);
            text.push_str(sep);
        }
        let brief = if first.level == "INFO" && row.dropped_bytes == 0 {
            reply::success(first.message)
        } else {
            None
        };
        text.push_str(brief.as_deref().unwrap_or(first.message));
        if count > 1 {
            write!(text, " [x{count}, {last}]").expect("write to string");
        }
    }
}
