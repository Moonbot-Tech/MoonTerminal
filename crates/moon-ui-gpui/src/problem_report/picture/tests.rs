//! Decode the final exported bytes rather than inspecting intermediate drawing commands.
use super::*;
use crate::problem_report::covers::Plate;

/// A late retake must not show the old day or an exchange from a different host.
#[test]
fn metadata_tracks_the_pictured_window_across_midnight() {
    let mut strip = Strip {
        core: Some(3),
        exchange: Some("XALPHA".into()),
        taken_ms: 86_399_999,
        dark: false,
    };
    assert_eq!(
        strip.metadata("v1").unwrap(),
        "Ядро 3 · XALPHA · 01.01.1970 23:59:59 UTC · v1"
    );
    strip.taken_ms += 1;
    strip.core = None;
    assert_eq!(
        strip.metadata("v1").unwrap(),
        "02.01.1970 00:00:00 UTC · v1"
    );
}

/// A bare ellipsis would hide where to find the remainder of the trader's words.
#[test]
fn long_words_keep_the_cue_at_both_limits() {
    let measure = |text: &str| Some(text.chars().count() as u32);
    let cue = "… (полностью в отчёте)";
    let exact = "Я".repeat(210);
    assert_eq!(wrap(&exact, 210, measure).unwrap(), [exact.as_str()]);
    assert_eq!(
        wrap(&"Я".repeat(211), 210, measure).unwrap(),
        [format!("{}{cue}", "Я".repeat(180))]
    );
    let lines = wrap(&exact, 40, measure).unwrap();
    assert_eq!(lines.len(), 2);
    assert!(lines[1].ends_with(cue));
    assert!(lines.iter().all(|l| l.chars().count() <= 40));
    assert!(wrap("", 40, measure).unwrap().is_empty());
}

/// Use real pixels even on platforms without a native text painter.
fn covered_body(dark: bool) -> Body {
    let width = 480;
    let mut image = RgbImage::from_pixel(width, 50, Rgb([202, 0, 119]));
    image.put_pixel(0, 0, Rgb([1, 2, 3]));
    let plates = [Kind::Name(Alias::Core(3)), Kind::Sum, Kind::Whole]
        .into_iter()
        .enumerate()
        .map(|(i, kind)| Plate {
            kind,
            left: i as u32 * 150,
            top: 5,
            right: i as u32 * 150 + 150,
            bottom: 40,
        })
        .collect();
    Body::cover(
        image,
        CoverMap {
            width,
            height: 50,
            scale: 1.,
            frames: vec![5],
            plates,
        },
        Strip {
            core: Some(3),
            exchange: Some("XALPHA".into()),
            taken_ms: 0,
            dark,
        },
    )
    .unwrap()
}

/// Rounded or translucent edges would preserve private ink at the four corners.
#[test]
fn theme_plates_cover_the_last_pixel_of_each_private_region() {
    for (dark, name, sum) in [
        (false, [238, 242, 246], [195, 204, 213]),
        (true, [38, 41, 47], [74, 80, 90]),
    ] {
        let body = covered_body(dark);
        for y in 5..40 {
            for x in 0..450 {
                let pixel = body.image.get_pixel(x, y).0;
                assert_ne!(pixel, [202, 0, 119]);
                if x >= 150 {
                    assert_eq!(pixel, sum);
                } else if x == 0 || x == 149 || y == 5 || y == 39 {
                    assert_eq!(pixel, name);
                }
            }
        }
        assert_eq!(body.image.get_pixel(450, 39).0, [202, 0, 119]);
    }
}

/// Decode the final exported strip to check line limits, padding and both native painters.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn png_has_opaque_anonymous_plates_and_two_bounded_lines() {
    let mut cleaner = moon_core::problem_report::clean::Cleaner::new(Default::default()).unwrap();
    let input = crate::problem_report::work::tests::input("Я".repeat(8000));
    let words = moon_core::problem_report::compose::clean_words(&input, &mut cleaner);
    for (dark, paper, name, sum) in [
        (false, [255, 255, 255], [238, 242, 246], [195, 204, 213]),
        (true, [34, 37, 43], [38, 41, 47], [74, 80, 90]),
    ] {
        let body = covered_body(dark);
        let picture = body.caption(Some(&words)).unwrap();
        let png = image::load_from_memory(&picture.png).unwrap().to_rgb8();
        assert_eq!(png.get_pixel(0, 0).0, [1, 2, 3]);
        assert!((5..40).any(|y| (0..150).any(|x| png.get_pixel(x, y).0 != name)));
        for y in 5..40 {
            for x in 150..450 {
                assert_eq!(png.get_pixel(x, y).0, sum);
            }
        }
        for y in 51..png.height() {
            assert_eq!(png.get_pixel(19, y).0, paper);
            assert_eq!(png.get_pixel(460, y).0, paper);
        }
        for mut band in [63..91, 91..119, 121..145] {
            assert!(band.any(|y| (20..460).any(|x| png.get_pixel(x, y).0 != paper)));
        }
    }
}
