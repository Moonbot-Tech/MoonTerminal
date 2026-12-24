use super::*;

#[test]
fn a_library_too_old_ends_the_run_and_a_refused_tape_does_not() {
    let old = "MoonBacktest refused: Unsupported run flags (code 422)";
    assert!(matches!(refused(old.into()), Stopped::All(_)));
    let tape = "MoonBacktest refused: Missing trades (code 422)";
    assert_eq!(refused(tape.into()), Stopped::Tape(tape.into()));
}
