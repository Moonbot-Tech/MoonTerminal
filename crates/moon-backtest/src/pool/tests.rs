use std::sync::Mutex;

use super::*;

/// The numbers a pool answered for, or `None` where it did not get to.
fn numbers(answers: Vec<Result<usize, RunError>>) -> Vec<Option<usize>> {
    answers.into_iter().map(Result::ok).collect()
}

#[test]
fn answers_come_back_in_order_and_a_failure_is_its_own() {
    let control = SearchHandle::new();
    let answers = spread(100, 8, &control, |index| {
        // The later a job is, the sooner it ends.
        std::thread::sleep(std::time::Duration::from_micros(200 - 2 * index as u64));
        if index == 40 {
            return Err(RunError::NoHistory);
        }
        Ok(index)
    });
    assert_eq!(answers[40], Err(RunError::NoHistory));
    let expected: Vec<_> = (0..100).map(|n| (n != 40).then_some(n)).collect();
    assert_eq!(numbers(answers), expected);
    assert_eq!((control.completed(), control.abandoned()), (100, false));
}

#[test]
fn no_more_threads_work_than_were_asked_for() {
    let (now, most) = (AtomicUsize::new(0), Mutex::new(0));
    spread(40, 3, &SearchHandle::new(), |_| {
        let running = now.fetch_add(1, Ordering::SeqCst) + 1;
        let mut seen = most.lock().unwrap();
        *seen = running.max(*seen);
        drop(seen);
        std::thread::sleep(std::time::Duration::from_millis(1));
        now.fetch_sub(1, Ordering::SeqCst);
        Ok::<_, RunError>(())
    });
    assert!(*most.lock().unwrap() <= 3);
}

#[test]
fn a_stop_keeps_what_is_done_and_cancels_the_rest() {
    let control = SearchHandle::new();
    let answers = spread(1000, 1, &control, |index| {
        if index == 5 {
            control.cancel();
        }
        Ok(index)
    });
    assert_eq!(answers.len(), 1000);
    assert_eq!(answers[5], Ok(5));
    assert!(
        answers[6..]
            .iter()
            .all(|answer| *answer == Err(RunError::Cancelled))
    );
    assert!(control.abandoned());
}

#[test]
fn no_jobs_are_no_work() {
    let answers = spread(0, 4, &SearchHandle::new(), |_| Ok::<(), RunError>(()));
    assert!(answers.is_empty());
}
