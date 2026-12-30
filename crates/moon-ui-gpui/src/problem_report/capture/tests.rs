//! Stale or empty frames cannot be published, even with a valid marker.

use super::*;
use image::Rgb;

/// Sharing one short click budget loses every window on a loaded desktop.
#[test]
fn loaded_five_window_capture() {
    let press = Instant::now();
    // A delayed foreground handoff forces later turns past press + one second.
    let armed_at = press + Duration::from_millis(900);
    let clock = std::cell::Cell::new(armed_at);
    let mut accepted = Vec::new();
    let requests = [60, 80, 90, 100, 70]
        .into_iter()
        .enumerate()
        .map(|(i, ms)| {
            let armed = clock.get();
            (armed, (i, armed + Duration::from_millis(ms)))
        });
    pictures(
        press,
        requests,
        |job, &(_, paint)| {
            let frames = FrameNumbers::default();
            capture_with_pause(
                job.turn,
                &frames,
                || {
                    let mut image = stamped();
                    image.put_pixel(4, 4, Rgb([42; 3]));
                    Ok((clock.get(), image))
                },
                |image| verify(image, 1., &|n| frames.contains(n)),
                || clock.get(),
                |delay| {
                    clock.set(clock.get() + delay);
                    if clock.get() >= paint {
                        frames.publish(1);
                    }
                },
            )
        },
        |(i, paint), result, deadline| {
            assert!(deadline > paint);
            if result.is_ok() {
                accepted.push(i);
            }
        },
    )
    .unwrap();
    assert_eq!(accepted, [0, 1, 2, 3, 4]);
    assert_eq!(clock.get() - armed_at, Duration::from_millis(400));
}

/// A live sender with no pixels must not stall the draft or trigger a stale-frame retry.
#[test]
fn missing_client_bytes_are_unreadable() {
    let (_sender, pixels) = std::sync::mpsc::channel();
    assert!(matches!(
        copied_pixels(pixels, Duration::ZERO),
        Err(NoPicture::NotReadable)
    ));
}

/// A client armed immediately has its whole individual interval.
fn single(start: Instant) -> Turn {
    Turn::new(start, start)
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
        image.put_pixel(10 + cell * 4, 4, Rgb([shade; 3]));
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
    let late = || Ok((start + Duration::from_secs(1), ()));
    let frames = FrameNumbers::stamped(1);
    assert!(
        capture(single(start), &frames, late, |_| -> Option<()> {
            panic!("late conversion")
        })
        .is_err()
    );
    let mut image = stamped();
    image.put_pixel(4, 4, Rgb([42; 3]));
    let timely = || Ok((start + Duration::from_millis(999), image.clone()));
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
        [1, 2].into_iter().map(|id| (Instant::now(), id)),
        |job, id| {
            assert!(Job::start(job.turn.armed).is_none());
            events.borrow_mut().push(*id);
        },
        |id, _, _| events.borrow_mut().push(-id),
    )
    .unwrap();
    assert_eq!(events.into_inner(), [1, -1, 2, -2]);
    pictures(
        Instant::now(),
        std::iter::empty::<(Instant, ())>(),
        |_, _| (),
        |_, _, _| {},
    )
    .unwrap();
}

/// A silent or foreign first frame costs one turn, leaving the next clients intact.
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
            Turn::new(start, start),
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
        assert_eq!(clock.get() - start, Duration::from_secs(1));
        for _ in 0..3 {
            let turn = Turn::new(start, clock.get());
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

/// A late or pre-arm still cannot borrow validity from the next window or a later stamp.
#[test]
fn native_replies_must_belong_to_the_armed_interval() {
    let at = Instant::now();
    let armed = at + Duration::from_millis(3900);
    let turn = Turn::new(at, armed);
    for (ms, expected) in [
        (3899, Err(NoPicture::OutOfTime)),
        (3999, Ok(1)),
        (4000, Err(NoPicture::OutOfTime)),
    ] {
        let result = capture_with_pause(
            turn,
            &FrameNumbers::stamped(1),
            || Ok((at + Duration::from_millis(ms), 1)),
            Some,
            || armed,
            |_| panic!("unexpected retry"),
        );
        assert_eq!(result, expected);
    }
    let expired = at + Duration::from_secs(4);
    assert_eq!(
        capture_with_pause(
            Turn::new(at, expired),
            &FrameNumbers::stamped(1),
            || panic!("read past the set limit"),
            Some::<()>,
            || expired,
            |_| panic!("late wait")
        ),
        Err(NoPicture::OutOfTime)
    );
}

/// A minimized client is unavailable immediately. A late capture has a different remedy.
#[test]
fn unavailable_and_late_reads_have_different_reasons() {
    let at = Instant::now();
    for (read, expected) in [
        (Err(NoPicture::NotReadable), NoPicture::NotReadable),
        (Ok((at + WINDOW_LIMIT, ())), NoPicture::OutOfTime),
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
