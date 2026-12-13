use jiff::tz::TimeZone;
use moon_core::station_api::linux::{
    LinuxEvent, LinuxEventKind, LinuxOwner, LinuxPhase, LinuxUpdate,
};
use moon_ui::MoonPalette;

use super::{checked_note, journal_lines, state_color};

/// A station's state with a journal of two lines.
fn state() -> LinuxUpdate {
    LinuxUpdate {
        owner: LinuxOwner::Station,
        count: Some(3),
        checked: Some(1_765_400_000),
        events: vec![
            LinuxEvent {
                at: 1_765_390_000,
                kind: LinuxEventKind::Reboot,
                detail: String::new(),
            },
            LinuxEvent {
                at: 1_765_390_100,
                kind: LinuxEventKind::Rebooted,
                detail: String::new(),
            },
        ],
        ..LinuxUpdate::default()
    }
}

/// The journal reads newest first: the line on top is what happened last.
#[test]
fn the_journal_is_newest_first() {
    let lines = journal_lines(&state(), &TimeZone::UTC);
    assert_eq!(lines.len(), 2);
    assert!(lines[0].starts_with("10.12"), "{lines:?}");
    assert!(lines[0].contains("18:08"), "{lines:?}");
    assert!(lines[1].contains("18:06"), "{lines:?}");
}

/// A failed installation shows the package manager's words under the state, not only "failed".
#[test]
fn a_failure_keeps_its_words_under_the_state() {
    // The note's `t!` may be the process's first: build the dictionary on a stack that holds it.
    crate::test_locale::warm();
    let failed = LinuxUpdate {
        phase: LinuxPhase::Failed,
        detail: "E: dpkg was interrupted".into(),
        ..state()
    };
    let note = checked_note(&failed, &TimeZone::UTC).expect("a note");
    assert!(note.contains("E: dpkg was interrupted"), "{note}");
}

/// Red for a failure, amber while something critical waits, plain text when all is well — the
/// Core status panel's own rule for a core's server.
#[test]
fn the_state_colour_follows_the_core_panels_rule() {
    let p = MoonPalette::LIGHT;
    assert_eq!(state_color(&state(), p), p.text);
    let critical = LinuxUpdate {
        critical: 1,
        ..state()
    };
    assert_eq!(state_color(&critical, p), p.amber);
    let failed = LinuxUpdate {
        phase: LinuxPhase::Failed,
        ..state()
    };
    assert_eq!(state_color(&failed, p), p.red);
}
