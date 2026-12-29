//! Stale or empty frames cannot be published, even with a valid marker.

use super::*;
use image::Rgb;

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
        1.,
        pressed,
        &frames,
        || {
            assert!(frames.contains(1));
            reads += 1;
            let mut image = stamped();
            image.put_pixel(4, 4, Rgb([42; 3]));
            Some((pressed, image))
        },
        Some,
        |delay| {
            assert!((1..=2).contains(&delay.as_millis()));
            polls += 1;
            if polls == 4 {
                frames.publish(1);
            }
        },
    );
    assert!(result.is_some());
    assert_eq!((polls, reads), (4, 1));
}

/// A refusal interrupts the wait and invalidates a stamp even during a native read.
#[test]
fn refusal_preempts_both_wait_and_retry() {
    let frames = FrameNumbers::default();
    assert!(
        capture_with_pause(
            1.,
            Instant::now(),
            &frames,
            || panic!("read before paint"),
            Some,
            |_| {
                assert!(frames.refusal().is_none(), "slept again after refusal");
                frames.reject();
            }
        )
        .is_none()
    );
    let frames = FrameNumbers::stamped(1);
    assert!(
        capture(
            1.,
            Instant::now(),
            &frames,
            || {
                assert!(frames.contains(1));
                frames.reject();
                Some((Instant::now(), ()))
            },
            |_| panic!("converted a refused frame")
        )
        .is_none()
    );
    assert!(!frames.contains(1));
}

/// A delayed compositor can need several paced attempts, but never one after expiry.
#[test]
fn stale_presentations_are_paced_until_the_deadline() {
    let frames = FrameNumbers::stamped(1);
    let expired = Instant::now() - Duration::from_secs(1);
    assert!(capture(1., expired, &frames, || panic!("late read"), Some).is_none());
    let mut reads = 0;
    let mut pauses = 0;
    let start = Instant::now();
    let result = capture_with_pause(
        1.,
        start,
        &frames,
        || {
            reads += 1;
            let mut image = stamped();
            if reads == 4 {
                image.put_pixel(4, 4, Rgb([42; 3]));
            }
            Some((Instant::now(), image))
        },
        Some,
        |pause| {
            assert!((2..=5).contains(&pause.as_millis()));
            pauses += 1;
        },
    );
    assert!(result.is_some());
    assert_eq!((reads, pauses), (4, 3));
}

/// A late native still must be rejected before conversion, irrespective of how quickly it converts.
#[test]
fn deadline_is_at_native_completion() {
    let start = Instant::now();
    let late = || Some((start + Duration::from_millis(250), ()));
    let frames = FrameNumbers::stamped(1);
    assert!(capture(1., start, &frames, late, |_| panic!("late conversion")).is_none());
    let mut image = stamped();
    image.put_pixel(4, 4, Rgb([42; 3]));
    let timely = || Some((start + Duration::from_millis(249), image.clone()));
    assert!(capture(1., start, &frames, timely, Some).is_some());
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
        [1, 2],
        |job, id| {
            assert!(Job::start(job.pressed).is_none());
            events.borrow_mut().push(*id);
            None
        },
        |id, _| events.borrow_mut().push(-id),
    )
    .unwrap();
    assert_eq!(events.into_inner(), [1, -1, 2, -2]);
    assert!(Job::start(Instant::now()).is_some());
}
