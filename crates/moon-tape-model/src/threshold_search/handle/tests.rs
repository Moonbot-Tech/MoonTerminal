use super::*;

/// A Stop followed by a scope change must abort the trim again, not keep finishing for nobody.
#[test]
fn cancel_after_finish_drops_the_keep() {
    let handle = SearchHandle::new();
    handle.finish();
    assert!(handle.is_cancelled() && handle.keeps());
    assert!(!handle.aborts_trim());
    handle.cancel();
    assert!(handle.is_cancelled() && !handle.keeps());
    assert!(handle.aborts_trim());
}
