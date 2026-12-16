use std::process::Command;
use std::time::{Duration, Instant};

use super::{Error, run};

#[test]
fn a_hanging_program_is_stopped_at_the_timeout() {
    let mut hanging = Command::new(if cfg!(windows) { "ping" } else { "sleep" });
    if cfg!(windows) {
        hanging.args(["-n", "30", "127.0.0.1"]);
    } else {
        hanging.arg("30");
    }
    let start = Instant::now();
    let result = run(hanging, Duration::from_millis(300));
    assert!(matches!(result, Err(Error::TimedOut)), "{result:?}");
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_failing_program_is_reported_in_its_own_words() {
    // The test executable itself: it rejects an unknown option on stderr.
    let mut failing = Command::new(std::env::current_exe().unwrap());
    failing.arg("--bogus-option");
    let result = run(failing, Duration::from_secs(30));
    assert!(
        matches!(&result, Err(Error::Refused(text)) if text.contains("bogus-option")),
        "{result:?}"
    );
}
