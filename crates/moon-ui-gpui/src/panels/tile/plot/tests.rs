//! Gaps and unrepresentable values must not turn into zero points on a tile.

use super::{fitting_line, vertices};
use crate::design;
use gpui::{AnyWindowHandle, Bounds, Empty, Size, point, px, size};

/// A suffix may give way to a whole signed amount. A measured value never becomes a gap.
#[test]
fn narrow_amounts_drop_only_the_currency_before_reporting_a_width_limit() {
    crate::test_support::fixtures::on_visual_stack(|| {
        let mut app = crate::test_support::fixtures::visual_app();
        let window = app.open_window(size(px(420.), px(90.)), |_, _| Empty);
        AnyWindowHandle::from(window)
            .update(&mut app, |_, window, cx| {
                for zoom in [1., 2.] {
                    window.set_content_zoom(zoom, cx);
                    for text in [
                        "-12123456789.25 USDT",
                        "+0.25 BTC",
                        "-0.01%",
                        "3",
                        "0.00 USDT",
                    ] {
                        let money = text.ends_with("USDT") || text.ends_with("BTC");
                        let numeric = text.split_whitespace().next().unwrap();
                        for width in [28., 64., 108., 180., 400.] {
                            let size = size(px(width), design::t_title(cx) + px(4.));
                            let line = fitting_line(text, money, 0, size, window, cx);
                            if let Some(line) = &line {
                                assert!(
                                    line.width() <= size.width
                                        && line.ascent + line.descent <= size.height
                                );
                                assert!(
                                    line.text.as_ref() == text
                                        || (money && line.text.as_ref() == numeric)
                                );
                            }
                            if width == 400. {
                                assert_eq!(line.as_ref().unwrap().text.as_ref(), text);
                            }
                            if width == 28. && text.starts_with("-1212") {
                                assert!(line.is_none());
                            }
                        }
                    }
                    let size = size(px(400.), design::t_title(cx) + px(4.));
                    let bare = fitting_line("-1234.56", false, 0, size, window, cx).unwrap();
                    let narrow = Size {
                        width: bare.width().ceil(),
                        ..size
                    };
                    let line = fitting_line("-1234.56 USDT", true, 0, narrow, window, cx).unwrap();
                    assert_eq!(line.text.as_ref(), "-1234.56");
                    assert!(line.width() <= narrow.width);
                    assert_eq!(
                        fitting_line("—", false, 0, size, window, cx)
                            .unwrap()
                            .text
                            .as_ref(),
                        "—"
                    );
                }
            })
            .unwrap();
    });
}

/// Preserve time and the common vertical scale across a missing day.
#[test]
fn the_missing_day_keeps_its_space_and_breaks_the_line() {
    let bounds = Bounds::new(point(px(10.), px(10.)), size(px(102.), px(24.)));
    let points = vertices(&[Some(8.), Some(6.), None, Some(2.), Some(0.)], bounds);
    assert_eq!(
        points,
        [
            Some(point(px(11.), px(12.))),
            Some(point(px(36.), px(17.))),
            None,
            Some(point(px(86.), px(27.))),
            Some(point(px(111.), px(32.))),
        ]
    );
    assert!(vertices(&[None, Some(f64::INFINITY)], bounds).is_empty());
    assert!(
        vertices(
            &[Some(1.), Some(2.)],
            Bounds::new(bounds.origin, size(px(100.), px(3.)))
        )
        .is_empty()
    );
}
