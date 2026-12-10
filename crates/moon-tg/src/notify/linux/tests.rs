use super::*;

/// A journal line at `at` of `kind`.
fn event(at: i64, kind: LinuxEventKind) -> LinuxEvent {
    LinuxEvent {
        at,
        kind,
        detail: String::new(),
    }
}

/// A station restart must not replay the journal into the chats: the first read only sets the
/// cursor.
#[test]
fn the_first_read_tells_nothing() {
    let mut cursor = None;
    let events = vec![event(10, LinuxEventKind::Done)];
    assert!(drain(&mut cursor, &events).is_empty());
    assert_eq!(cursor, Some(Some(event(10, LinuxEventKind::Done))));
}

/// Each line is told once: what came after the cursor, then nothing until the journal grows.
#[test]
fn lines_after_the_cursor_are_told_once() {
    let mut cursor = Some(Some(event(10, LinuxEventKind::Reboot)));
    let events = vec![
        event(10, LinuxEventKind::Reboot),
        event(70, LinuxEventKind::Rebooted),
    ];
    assert_eq!(
        drain(&mut cursor, &events),
        vec![event(70, LinuxEventKind::Rebooted)]
    );
    assert!(drain(&mut cursor, &events).is_empty());
}

/// Two lines in one second are two events: the cursor is the line, not its time, so the second
/// is not lost when the first was already told.
#[test]
fn lines_in_the_same_second_are_both_told() {
    let installed = event(10, LinuxEventKind::Installed(3));
    let done = event(10, LinuxEventKind::Done);
    let mut cursor = Some(Some(installed.clone()));
    assert_eq!(drain(&mut cursor, &[installed, done.clone()]), vec![done]);
}

/// A journal that was empty at the first read tells everything it gains.
#[test]
fn an_empty_journal_tells_what_it_gains() {
    let mut cursor = Some(None);
    let failed = event(5, LinuxEventKind::Failed);
    assert_eq!(
        drain(&mut cursor, std::slice::from_ref(&failed)),
        vec![failed]
    );
}

/// A daily check that found nothing is not a message: the chat would hear "0 updates" every day.
#[test]
fn a_check_without_updates_is_not_told() {
    let linux = LinuxUpdate::default();
    let quiet = event(
        1,
        LinuxEventKind::Checked {
            count: 0,
            critical: 0,
        },
    );
    assert_eq!(notice(&quiet, &linux), None);
    let found = event(
        1,
        LinuxEventKind::Checked {
            count: 4,
            critical: 1,
        },
    );
    assert!(notice(&found, &linux).is_some());
}

/// The chat's own request was already answered when it was filed: its start is not told again.
#[test]
fn the_chats_own_start_is_not_told_again() {
    let linux = LinuxUpdate::default();
    let own = event(1, LinuxEventKind::Install(LinuxRequester::Bot));
    assert_eq!(notice(&own, &linux), None);
    let night = event(1, LinuxEventKind::Install(LinuxRequester::Auto));
    assert!(notice(&night, &linux).is_some());
}
