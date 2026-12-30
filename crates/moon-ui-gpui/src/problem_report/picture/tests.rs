//! Decode the final exported bytes rather than inspecting intermediate drawing commands.
use super::*;
use crate::problem_report::covers::Plate;

/// Raw strategy ids leave a blank column and cannot be matched to the report's short labels.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn loaded_strategy_uses_one_number_in_pixels_facts_and_logs() {
    use moon_core::problem_report::{
        clean::{Cleaner, KnownValues, MaskHistory},
        compose,
        input::{Order, Origin},
        logs::Source,
    };
    crate::test_locale::warm();
    let id = 18_000_000_000_000_000_001;
    let history = MaskHistory::default();
    let strip = Strip {
        core: None,
        exchange: None,
        taken_ms: 0,
        theme: UiThemeMode::Light,
        labels: Labels::new("ru"),
    };
    let colors = strip.colors();
    let map = CoverMap {
        width: 480,
        height: 40,
        scale: 1.,
        frames: vec![1],
        plates: vec![
            Plate {
                kind: Kind::Name(Alias::Strategy(3, id)),
                left: 0,
                top: 0,
                right: 100,
                bottom: 24,
            },
            Plate {
                kind: Kind::Name(Alias::Strategy(3, id)),
                left: 100,
                top: 0,
                right: 200,
                bottom: 6,
            },
        ],
    };
    let body = Body::cover(RgbImage::new(480, 40), map, strip, &history).unwrap();
    let png = image::load_from_memory(&body.caption(None).unwrap().png)
        .unwrap()
        .to_rgb8();
    let tile = text("Стратегия 1", 12, colors.name, colors.ink, false).unwrap();
    let mut expected = RgbImage::from_pixel(100, 24, Rgb(colors.name));
    image::imageops::replace(
        &mut expected,
        &tile,
        ((100 - tile.width()) / 2).into(),
        ((24 - tile.height()) / 2).into(),
    );
    assert!(image::imageops::crop_imm(&png, 0, 0, 100, 24).to_image() == expected);
    assert!((100..200).all(|x| (0..6).all(|y| png.get_pixel(x, y).0 == colors.name)));
    assert_eq!(history.strategy_number(Some(4), id), Some(2));
    for (x, label) in [(0, "Стр. 1"), (100, "1")] {
        let tile = text(label, 12, colors.name, colors.ink, false).unwrap();
        let (width, height) = tile.dimensions();
        let map = CoverMap {
            width: 480,
            height: 40,
            scale: 1.,
            frames: vec![2],
            plates: vec![Plate {
                kind: Kind::Name(Alias::Strategy(3, id)),
                left: x,
                top: 0,
                right: x + width,
                bottom: height,
            }],
        };
        let strip = Strip {
            core: None,
            exchange: None,
            taken_ms: 1,
            theme: UiThemeMode::Light,
            labels: Labels::new("ru"),
        };
        let next = Body::cover(RgbImage::new(480, 40), map, strip, &history).unwrap();
        assert!(image::imageops::crop_imm(&next.image, x, 0, width, height).to_image() == tile);
    }
    let mut cleaner = Cleaner::with_history(
        KnownValues {
            strategies: vec![(3, id, "UNIT_01".into()), (4, id, "UNIT_02".into())],
            ..Default::default()
        },
        history,
    )
    .unwrap();
    assert_eq!(cleaner.quote("UNIT_02 UNIT_01"), "Стратегия 2 Стратегия 1");
    let mut input = crate::problem_report::work::tests::input(String::new());
    input.origin = Origin::OrderRow {
        order: Order {
            chart_market: None,
            copy: None,
            uid: 3,
            coin: None,
            task: None,
            side: None,
            strategy: Some(id),
        },
        price: None,
        state: None,
    };
    let report = compose::compose(&input, &mut cleaner, &[]);
    assert!(report.text.contains("Стратегия 1\n"));
    assert!(!report.text.contains(&id.to_string()));
    assert_eq!(
        compose::clean_record(
            &mut cleaner,
            Source::Terminal,
            &format!("strat {id} «UNIT_01»")
        )
        .unwrap(),
        "стратегия 1"
    );
    assert_eq!(
        compose::clean_record(&mut cleaner, Source::Core(3), "strategy <UNIT_01>").unwrap(),
        "strategy <Стратегия 1>"
    );
}

/// A late retake must not show the old day or an exchange from a different host.
#[test]
fn metadata_tracks_the_pictured_window_across_midnight() {
    crate::test_locale::warm();
    let mut strip = Strip {
        core: Some(3),
        exchange: Some("XALPHA".into()),
        taken_ms: 86_399_999,
        theme: UiThemeMode::Light,
        labels: Labels::new("ru"),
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

/// A wire name and arbitrary DEX suffix must never become public caption text.
#[test]
fn strip_uses_only_directory_labels_and_the_captured_language() {
    use crate::problem_report::facts::public_venue;
    use moon_core::feed::ExchangeId;
    crate::test_locale::warm();
    assert_eq!(
        public_venue(ExchangeId::new(3)).as_deref(),
        Some("Binance Spot")
    );
    let dex = public_venue(ExchangeId::with_dex(13, "UNIT_01")).unwrap();
    assert!(dex.starts_with("Hyperliquid") && dex.ends_with("DEX") && !dex.contains("UNIT_01"));
    for id in [ExchangeId::new(255), ExchangeId::with_dex(3, "UNIT_01")] {
        let strip = Strip {
            core: Some(19),
            exchange: public_venue(id),
            taken_ms: 0,
            theme: UiThemeMode::Obsidian,
            labels: Labels::new("en"),
        };
        assert!(strip.exchange.is_none());
        assert!(
            strip
                .metadata("v1")
                .unwrap()
                .starts_with("Core 19 · unknown · ")
        );
        for (alias, text) in [
            (Alias::Core(19), "Core 19"),
            (Alias::Strategy(3, 45), "Strategy 1"),
            (Alias::Group, "Group"),
            (Alias::Preset, "Custom preset"),
        ] {
            assert_eq!(
                strip
                    .labels
                    .alias(alias, &Default::default())
                    .next()
                    .as_deref(),
                Some(text)
            );
        }
        assert_eq!(strip.labels.more, "… (full text in report)");
    }
}

/// A bare ellipsis would hide where to find the remainder of the trader's words.
#[test]
fn long_words_keep_the_cue_at_both_limits() {
    let measure = |text: &str| Some(text.chars().count() as u32);
    let cue = "… (полностью в отчёте)";
    let exact = "Я".repeat(210);
    assert_eq!(wrap(&exact, 210, cue, measure).unwrap(), [exact.as_str()]);
    assert_eq!(
        wrap(&"Я".repeat(211), 210, cue, measure).unwrap(),
        [format!("{}{cue}", "Я".repeat(180))]
    );
    let lines = wrap(&exact, 40, cue, measure).unwrap();
    assert_eq!(lines.len(), 2);
    assert!(lines[1].ends_with(cue));
    assert!(lines.iter().all(|l| l.chars().count() <= 40));
    assert!(wrap("", 40, cue, measure).unwrap().is_empty());
}

/// Use real pixels even on platforms without a native text painter.
fn covered_body(theme: UiThemeMode) -> Body {
    crate::test_locale::warm();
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
            theme,
            labels: Labels::new("ru"),
        },
        &Default::default(),
    )
    .unwrap()
}

/// Rounded or translucent edges would preserve private ink at the four corners.
#[test]
fn theme_plates_cover_the_last_pixel_of_each_private_region() {
    for (theme, name, sum) in [
        (UiThemeMode::Light, [238, 242, 246], [195, 204, 213]),
        (UiThemeMode::Dark, [38, 41, 47], [74, 80, 90]),
        (UiThemeMode::Graphite, [75, 80, 87], [107, 114, 123]),
        (UiThemeMode::Obsidian, [23, 26, 31], [58, 63, 71]),
    ] {
        let body = covered_body(theme);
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
    for (theme, paper, name, sum) in [
        (
            UiThemeMode::Light,
            [255, 255, 255],
            [238, 242, 246],
            [195, 204, 213],
        ),
        (UiThemeMode::Dark, [34, 37, 43], [38, 41, 47], [74, 80, 90]),
        (
            UiThemeMode::Graphite,
            [70, 75, 82],
            [75, 80, 87],
            [107, 114, 123],
        ),
        (
            UiThemeMode::Obsidian,
            [23, 26, 31],
            [23, 26, 31],
            [58, 63, 71],
        ),
    ] {
        let body = covered_body(theme);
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
