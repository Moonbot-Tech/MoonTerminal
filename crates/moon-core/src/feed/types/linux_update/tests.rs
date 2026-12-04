use super::*;

fn state(phase: &str, available: Option<u32>) -> LinuxUpdateState {
    LinuxUpdateState {
        host_id: "h".to_string(),
        host: "vps".to_string(),
        revision: 3,
        phase: LinuxUpdatePhase::parse(phase),
        available,
        severity: LinuxUpdateSeverity::Noncritical,
        checked_utc: Some(1),
        check_error: String::new(),
        severity_error: String::new(),
        detail: String::new(),
        cores: Vec::new(),
        progress_percent: String::new(),
        progress_message: String::new(),
        events: Vec::new(),
    }
}

/// The button follows the core's own rule: start only with packages and nothing running, cancel
/// only while preparing. A start offered mid-installation would ask the core to restart a run
/// that can no longer be stopped.
#[test]
fn offers_start_only_idle_with_packages_and_cancel_only_while_preparing() {
    assert_eq!(
        state("idle", Some(7)).offered_action(),
        Some(LinuxUpdateAction::Start)
    );
    assert_eq!(
        state("done", Some(2)).offered_action(),
        Some(LinuxUpdateAction::Start)
    );
    assert_eq!(state("idle", Some(0)).offered_action(), None);
    assert_eq!(state("idle", None).offered_action(), None);
    assert_eq!(
        state("preparing", Some(7)).offered_action(),
        Some(LinuxUpdateAction::Cancel)
    );
    for phase in [
        "cancelling",
        "installing",
        "rebooting",
        "restoring",
        "failed",
    ] {
        assert_eq!(state(phase, Some(7)).offered_action(), None, "{phase}");
    }
}

/// A phase this build does not know is kept and offers nothing, rather than reading as idle.
#[test]
fn an_unknown_phase_is_kept_and_offers_nothing() {
    let s = state("upgrading-kernel", Some(5));
    assert_eq!(
        s.phase,
        LinuxUpdatePhase::Other("upgrading-kernel".to_string())
    );
    assert_eq!(s.offered_action(), None);
}

#[test]
fn a_failed_install_or_an_incomplete_check_is_a_problem_and_a_clean_state_is_not() {
    assert!(!state("idle", Some(7)).is_problem());
    assert!(state("failed", Some(7)).is_problem());
    assert!(state("setup_failed", None).is_problem());
    let mut s = state("idle", Some(7));
    s.check_error = "apt failed".to_string();
    assert!(s.is_problem());
}
