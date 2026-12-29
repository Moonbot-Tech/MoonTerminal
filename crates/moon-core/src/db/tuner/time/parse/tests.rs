use super::*;
use crate::db::tuner::{format_week_span, format_working_time};

/// The core reads the end as the first minute left out, and a bare last day as its midnight.
#[test]
fn whole_fields_are_read_as_the_core_reads_them() {
    assert_eq!(parse_week_span("1-5"), Some((0, 5 * 1440 - 1)));
    assert_eq!(
        parse_week_span("1.23:44-6.22:22"),
        Some((1424, 5 * 1440 + 22 * 60 + 21))
    );
    assert_eq!(
        parse_working_time("22:00-06:30"),
        Some(TimeWindow::Day(1320, 389))
    );
    assert_eq!(parse_working_time("50-10"), Some(TimeWindow::Hour(50, 9)));
}

/// What the search writes, a caller may hand back as the window to keep.
#[test]
fn a_written_window_reads_back_as_itself() {
    for span in [(0, 1439), (1424, 8541), (9000, 100), (3, 10_078)] {
        assert_eq!(parse_week_span(&format_week_span(span)), Some(span));
    }
    for window in [
        TimeWindow::Day(0, 0),
        TimeWindow::Day(1320, 389),
        TimeWindow::Hour(50, 9),
        TimeWindow::Hour(0, 58),
    ] {
        assert_eq!(
            parse_working_time(&format_working_time(window)),
            Some(window)
        );
    }
}

/// A window misread would restrict the fit to other trades without a word.
#[test]
fn anything_but_one_window_is_refused() {
    for text in [
        "",
        "10:00",
        "10:00-14",
        "25:00-26:00",
        "10-70",
        "1:00-2:00,3:00-4:00",
    ] {
        assert_eq!(parse_working_time(text), None, "{text}");
    }
    for text in ["", "0-5", "1-8", "1-5,7-7", "mon-fri"] {
        assert_eq!(parse_week_span(text), None, "{text}");
    }
}
