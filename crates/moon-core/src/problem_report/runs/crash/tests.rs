//! Recovery when a return marker cannot reach the panic file.

use super::*;

/// Reopening read-only after the header simulates a failure confined to the return write.
#[test]
fn failed_return_reaches_the_watchdog_once() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("10-3.crash");
    let log = CrashLog::create(&path, "10-3")?;
    let result = catch_unwind(|| {
        log.panic(11, "worker", None, "test", "sample").unwrap();
        log.panics.lock().unwrap().file = File::open(&path).unwrap();
        std::panic::resume_unwind(Box::new(()));
    });
    assert!(result.is_err());
    assert!(!read(File::open(path)?, "10-3").unwrap().panics[0].returned);
    assert_eq!(log.take_unmarked_return(), Some(1));
    assert_eq!(log.take_unmarked_return(), None);
    Ok(())
}
