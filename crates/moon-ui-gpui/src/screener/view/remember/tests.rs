//! Tests for `remember.rs`: which Calculate answers a closing window may hand on.

use std::rc::Rc;

use super::super::super::auto_figures::ScanBook;
use super::finished_book;

/// A run still in progress must not be handed on: its slices die with the closing window, and the
/// next window would show the run as going forever.
#[test]
fn a_run_in_progress_is_not_handed_on() {
    let mut book = ScanBook::default();
    book.begin(1_700_000_000_000, 3);
    assert!(finished_book(&Rc::new(book)).is_none());
}

/// A complete run, and a book never pressed, are handed on as they are.
#[test]
fn a_finished_or_unpressed_book_is_handed_on() {
    let mut finished = ScanBook::default();
    finished.begin(1_700_000_000_000, 0);
    let finished = Rc::new(finished);
    let kept = finished_book(&finished).expect("a finished run is kept");
    assert!(Rc::ptr_eq(&kept, &finished));

    assert!(finished_book(&Rc::new(ScanBook::default())).is_some());
}
