//! Stale or empty frames cannot be published, even with a valid marker.

use super::*;
use image::Rgb;

/// A live sender with no pixels must not stall the draft or trigger a stale-frame retry.
#[test]
fn missing_client_bytes_are_unreadable() {
    let (_sender, pixels) = std::sync::mpsc::channel();
    assert!(matches!(
        copied_pixels(pixels, Duration::ZERO),
        Err(NoPicture::NotReadable)
    ));
}

/// One client has the full click budget.
fn single(start: Instant) -> Turn {
    Turn::share(start, start, 1)
}

/// Simulate a uniformly coloured client bearing a valid frame 1 stamp at 100% DPI.
fn stamped() -> RgbImage {
    let mut image = RgbImage::from_pixel(190, 20, Rgb([33, 55, 80]));
    for cell in 0..42 {
        let shade = if matches!(cell, 0 | 1 | 35 | 38 | 40) {
            255
        } else {
            0
        };
        image.put_pixel(10 + cell * 4, 10, Rgb([shade; 3]));
    }
    image
}

/// The stamp itself does not make an otherwise blank capture usable.
#[test]
fn rejects_blank_and_uncovered_bitmaps() {
    assert!(verify(stamped(), 1., &|_| true).is_none());
    let mut image = stamped();
    image.put_pixel(4, 4, Rgb([42; 3]));
    assert!(verify(image.clone(), 1., &|n| n == 2).is_none());
    assert!(verify(image, 1., &|n| n == 1).is_some());
}

/// A panic in a callback cannot prevent the next click from acquiring an idle reader.
#[test]
fn recovers_an_idle_reader_after_a_worker_panic() {
    let lock = Mutex::new(());
    assert!(
        std::panic::catch_unwind(|| {
            let _guard = lease(&lock).unwrap();
            panic!("worker interrupted");
        })
        .is_err()
    );
    let _next = lease(&lock).expect("poisoned but idle");
    assert!(lease(&lock).is_none());
}

/// Several polls before paint must cost neither a native read nor the stale-frame retry.
#[test]
fn waits_for_the_first_paint_within_the_budget() {
    let pressed = Instant::now();
    let frames = FrameNumbers::default();
    let mut reads = 0;
    let mut polls = 0;
    let result = capture_with_pause(
        single(pressed),
        &frames,
        || {
            assert!(frames.contains(1));
            reads += 1;
            let mut image = stamped();
            image.put_pixel(4, 4, Rgb([42; 3]));
            Ok((pressed, image))
        },
        |image| verify(image, 1., &|n| frames.contains(n)),
        Instant::now,
        |delay| {
            assert!((1..=2).contains(&delay.as_millis()));
            polls += 1;
            if polls == 4 {
                frames.publish(1);
            }
        },
    );
    assert!(result.is_ok());
    assert_eq!((polls, reads), (4, 1));
}

/// A refusal interrupts the wait and invalidates a stamp even during a native read.
#[test]
fn refusal_preempts_both_wait_and_retry() {
    let frames = FrameNumbers::default();
    assert!(
        capture_with_pause(
            single(Instant::now()),
            &frames,
            || panic!("read before paint"),
            Some::<()>,
            Instant::now,
            |_| {
                assert!(frames.refusal().is_none(), "slept again after refusal");
                frames.reject();
            }
        )
        .is_err()
    );
    let frames = FrameNumbers::stamped(1);
    assert!(
        capture(
            single(Instant::now()),
            &frames,
            || {
                assert!(frames.contains(1));
                frames.reject();
                Ok((Instant::now(), ()))
            },
            |_| -> Option<()> { panic!("converted a refused frame") }
        )
        .is_err()
    );
    assert!(!frames.contains(1));
}

/// A delayed compositor can need several paced attempts, but never one after expiry.
#[test]
fn stale_presentations_are_paced_until_the_deadline() {
    let frames = FrameNumbers::stamped(1);
    let expired = Instant::now() - Duration::from_secs(1);
    assert!(capture(single(expired), &frames, || panic!("late read"), Some::<()>).is_err());
    let mut reads = 0;
    let mut pauses = 0;
    let start = Instant::now();
    let result = capture_with_pause(
        single(start),
        &frames,
        || {
            reads += 1;
            let mut image = stamped();
            if reads == 4 {
                image.put_pixel(4, 4, Rgb([42; 3]));
            }
            Ok((Instant::now(), image))
        },
        |image| verify(image, 1., &|n| frames.contains(n)),
        Instant::now,
        |pause| {
            assert!((2..=5).contains(&pause.as_millis()));
            pauses += 1;
        },
    );
    assert!(result.is_ok());
    assert_eq!((reads, pauses), (4, 3));
}

/// A late native still must be rejected before conversion, irrespective of how quickly it converts.
#[test]
fn deadline_is_at_native_completion() {
    let start = Instant::now();
    let late = || Ok((start + Duration::from_millis(250), ()));
    let frames = FrameNumbers::stamped(1);
    assert!(
        capture(single(start), &frames, late, |_| -> Option<()> {
            panic!("late conversion")
        })
        .is_err()
    );
    let mut image = stamped();
    image.put_pixel(4, 4, Rgb([42; 3]));
    let timely = || Ok((start + Duration::from_millis(249), image.clone()));
    assert!(capture(single(start), &frames, timely, Some).is_ok());
}

/// Reject short rows and preserve channels when AppKit provides little-endian ARGB.
#[test]
fn raw_pixels_preserve_order_and_shape() {
    let raw = |rows| RawClient {
        width: 2,
        height: 1,
        rows,
        rgb_indices: [2, 1, 0],
    };
    assert!(raw(vec![0; 7]).rgb().is_none());
    assert_eq!(
        raw(vec![1, 2, 3, 4, 5, 6, 7, 8]).pixel(1, 0),
        Some([7, 6, 5])
    );
    assert_eq!(
        raw(vec![3, 2, 1, 255, 6, 5, 4, 255])
            .rgb()
            .unwrap()
            .as_raw(),
        &[1, 2, 3, 4, 5, 6]
    );
}

/// A competing click cannot interleave, and completion must precede the next map.
#[test]
fn one_worker_finishes_each_window_before_reading_the_next() {
    let events = std::cell::RefCell::new(Vec::new());
    pictures(
        Instant::now(),
        [1, 2].into_iter(),
        |job, id| {
            assert!(Job::start(job.turn.pressed).is_none());
            events.borrow_mut().push(*id);
        },
        |id, _| events.borrow_mut().push(-id),
    )
    .unwrap();
    assert_eq!(events.into_inner(), [1, -1, 2, -2]);
    assert!(Job::start(Instant::now()).is_some());
}

/// An unseen first client gives back time to three fresh clients without sleeping.
#[test]
fn silent_or_stale_client_cannot_starve_the_next_three() {
    use std::cell::Cell;
    let start = Instant::now();
    for painted in [false, true] {
        let clock = Cell::new(start);
        let frames = FrameNumbers::default();
        if painted {
            frames.publish(2);
        }
        let reads = Cell::new(0);
        let stale = capture_with_pause(
            Turn::share(start, start, 4),
            &frames,
            || {
                assert!(painted);
                reads.set(reads.get() + 1);
                let mut old = stamped();
                old.put_pixel(4, 4, Rgb([42; 3]));
                Ok((clock.get(), old))
            },
            |image| verify(image, 1., &|n| frames.contains(n)),
            || clock.get(),
            |delay| clock.set(clock.get() + delay),
        );
        assert_eq!(
            stale.unwrap_err(),
            if painted {
                NoPicture::Stale
            } else {
                NoPicture::OutOfTime
            }
        );
        assert_eq!(reads.get() > 0, painted);
        assert!(clock.get() <= start + BUDGET / 4);
        for remaining in (1..=3).rev() {
            let turn = Turn::share(start, clock.get(), remaining);
            if remaining == 1 {
                assert_eq!(turn.retry_until, start + BUDGET);
            }
            if remaining == 2 {
                assert!(turn.retry_until - clock.get() > BUDGET / 4);
            }
            let mut next = stamped();
            next.put_pixel(4, 4, Rgb([42; 3]));
            let current = FrameNumbers::stamped(1);
            let result = capture_with_pause(
                turn,
                &current,
                || {
                    clock.set(clock.get() + Duration::from_millis(20));
                    Ok((clock.get(), next.clone()))
                },
                |image| verify(image, 1., &|n| current.contains(n)),
                || clock.get(),
                |_| panic!("unexpected retry"),
            );
            assert!(result.is_ok());
        }
    }
}

/// An in-flight first request still has the rest of the click, including on AppKit.
#[test]
fn the_turn_only_limits_the_start_of_another_read() {
    let at = Instant::now();
    let turn = Turn::share(at, at, 4);
    let late_in_turn = at + Duration::from_millis(100);
    assert!(late_in_turn > turn.retry_until);
    assert_eq!(turn.reply_left(late_in_turn), Duration::from_millis(150));
    assert!(turn.reply_left(at + BUDGET).is_zero());
    assert_eq!(
        capture_with_pause(
            turn,
            &FrameNumbers::stamped(1),
            || Ok((late_in_turn, 1)),
            Some,
            || at,
            |_| panic!("unexpected retry")
        ),
        Ok(1)
    );
}

/// A minimized client is unavailable immediately. A late capture has a different remedy.
#[test]
fn unavailable_and_late_reads_have_different_reasons() {
    let at = Instant::now();
    for (read, expected) in [
        (Err(NoPicture::NotReadable), NoPicture::NotReadable),
        (Ok((at + BUDGET, ())), NoPicture::OutOfTime),
    ] {
        let result = capture_with_pause(
            single(at),
            &FrameNumbers::stamped(1),
            || read.clone(),
            Some,
            || at,
            |_| panic!("unexpected retry"),
        );
        assert_eq!(result, Err(expected));
    }
}
