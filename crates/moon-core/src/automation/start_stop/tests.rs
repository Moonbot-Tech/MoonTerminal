use std::sync::mpsc;

use super::*;

type Answers = mpsc::Receiver<std::result::Result<Receipt, String>>;

/// A reply channel with the Station's capacity: the admission answer plus one outcome.
fn channel() -> (Reply, Answers) {
    mpsc::sync_channel(2)
}

/// The next answer's status and confirmation flag, or `None` when nothing was answered.
fn next(answers: &Answers) -> Option<(String, bool)> {
    let receipt = answers.try_recv().ok()?.ok()?;
    Some((
        receipt.value["status"].as_str()?.to_owned(),
        receipt.value["execution_confirmed"].as_bool()?,
    ))
}

/// Only the receipt carrying the request's own UID confirms it; another UID leaves it pending.
#[test]
fn only_the_requests_own_receipt_confirms_it() {
    let (reply, answers) = channel();
    let mut awaited = AwaitedStartStop::default();
    let admission = awaited.sent(7, reply);
    assert_eq!(admission.value["pending"], true);
    assert_eq!(admission.value["execution_confirmed"], false);

    assert!(!awaited.acknowledged(8));
    assert_eq!(next(&answers), None);

    assert!(awaited.acknowledged(7));
    assert_eq!(next(&answers), Some(("confirmed".into(), true)));
    // Cleared on the first match: a repeated receipt finds nothing to confirm.
    assert!(!awaited.acknowledged(7));
    drop(awaited);
    assert_eq!(next(&answers), None);
}

/// A newer request ends the earlier wait unconfirmed, and the earlier UID no longer confirms.
#[test]
fn a_newer_request_ends_the_earlier_wait_unconfirmed() {
    let (first, first_answers) = channel();
    let (second, second_answers) = channel();
    let mut awaited = AwaitedStartStop::default();
    awaited.sent(7, first);
    awaited.sent(9, second);
    assert_eq!(next(&first_answers), Some(("submitted".into(), false)));

    assert!(!awaited.acknowledged(7));
    assert_eq!(next(&second_answers), None);
    assert!(awaited.acknowledged(9));
    assert_eq!(next(&second_answers), Some(("confirmed".into(), true)));
}

/// A connection change drops the wait; the operation is answered unknown, not left pending.
#[test]
fn a_dropped_wait_answers_unknown() {
    let (reply, answers) = channel();
    let mut awaited = AwaitedStartStop::default();
    awaited.sent(7, reply);
    drop(awaited);
    assert_eq!(next(&answers), Some(("unknown".into(), false)));
}
