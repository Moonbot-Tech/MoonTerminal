//! Regression tests for the recurring updater schedule and lifecycle authority.

use std::{fs, time::Duration};

use moon_core::config::paths;
use moon_core::update::{DiscoveryRetry, ReleaseVersion};

use super::{
    POLL_WINDOW_SECONDS, PollSchedule, STARTUP_POLL_GAP_SECONDS, UpdateState, claim_polling,
    failure_backoff, next_regular_poll, polling_continues_after, read_helper_failure,
    record_helper_failure, reusable_installer_image, same_installed_target,
};

impl super::UpdateController {
    /// Exercise both update faces without polling a service or supplying an installer.
    pub(crate) fn offer_for_layout(&mut self) {
        self.state = UpdateState::Available(ReleaseVersion {
            major: 12,
            minor: 34,
            patch: 56,
        });
    }
}

/// Removing the five-minute startup gap would issue a duplicate request when an immediate scan
/// lands just before this process's UTC phase; delaying by more than one window would exceed the
/// promised 20-minute startup-edge discovery bound. The same phase is a lower bound after a
/// transient failure, so local recovery cannot pull a request ahead of the regular cadence, but a
/// 30-minute transient backoff may skip the next 15-minute slot.
#[test]
fn startup_scan_keeps_a_minimum_gap_without_missing_two_windows() {
    let attempt = 3_600;
    let completed = attempt + 1;
    let deadline = next_regular_poll(completed, attempt, 100);
    assert_eq!(deadline, 4_600);
    assert!(deadline >= attempt + STARTUP_POLL_GAP_SECONDS);
    assert!(deadline - completed <= POLL_WINDOW_SECONDS + STARTUP_POLL_GAP_SECONDS);

    let mut schedule = PollSchedule::new(100);
    assert_eq!(
        schedule.after_failure_hint(3_601, DiscoveryRetry::Transient, None),
        5_401
    );
}

/// Replacing the explicit UTC phase with a fixed sleep from completion would drift forever when
/// GitHub is slow. These fixed instants independently name the next quarter-hour phase, including
/// :15 / :45 so a regression to an 1800-second window is visible.
#[test]
fn regular_polling_stays_on_its_utc_phase() {
    assert_eq!(next_regular_poll(3_700, 3_400, 600), 4_200);
    assert_eq!(next_regular_poll(5_999, 5_600, 600), 6_000);
    assert_eq!(next_regular_poll(6_000, 5_600, 600), 6_900);
    assert_eq!(next_regular_poll(1, 0, 0), 900);
    assert_eq!(next_regular_poll(900, 0, 0), 1_800);
    assert_eq!(next_regular_poll(1_800, 1_500, 0), 2_700);
    assert_eq!(next_regular_poll(2_700, 2_400, 0), 3_600);
}

/// Removing the idempotent claim would let a second startup path create a parallel discovery loop
/// and double every process's shared-IP GitHub traffic.
#[test]
fn polling_start_can_be_claimed_exactly_once() {
    let mut started = false;
    assert!(claim_polling(&mut started));
    assert!(!claim_polling(&mut started));
    assert!(started);
}

/// Shortening or unbounding the retry tables would either hammer GitHub after failures or leave a
/// recovered terminal asleep indefinitely. Literal policy durations are the independent oracle.
#[test]
fn failure_backoff_grows_to_the_documented_caps() {
    let hours = |hours: u64| Duration::from_secs(hours * 60 * 60);
    assert_eq!(failure_backoff(DiscoveryRetry::RateLimited, 1), hours(1));
    assert_eq!(failure_backoff(DiscoveryRetry::RateLimited, 2), hours(2));
    assert_eq!(failure_backoff(DiscoveryRetry::RateLimited, 3), hours(4));
    assert_eq!(failure_backoff(DiscoveryRetry::RateLimited, 4), hours(8));
    assert_eq!(failure_backoff(DiscoveryRetry::RateLimited, 20), hours(8));
    assert_eq!(
        failure_backoff(DiscoveryRetry::Transient, 1),
        Duration::from_secs(30 * 60)
    );
    assert_eq!(failure_backoff(DiscoveryRetry::Transient, 2), hours(1));
    assert_eq!(failure_backoff(DiscoveryRetry::Transient, 3), hours(2));
    assert_eq!(failure_backoff(DiscoveryRetry::Transient, 4), hours(4));
    assert_eq!(failure_backoff(DiscoveryRetry::Transient, 20), hours(4));
    assert_eq!(failure_backoff(DiscoveryRetry::Protocol, 1), hours(8));
}

/// Ignoring a later server deadline would retry while GitHub still forbids it, while failing to
/// reset on success would keep a recovered connection on an hours-long local backoff.
#[test]
fn server_deadlines_win_and_success_resets_the_failure_streak() {
    let mut schedule = PollSchedule::new(0);
    assert_eq!(
        schedule.after_failure_hint(1_000, DiscoveryRetry::RateLimited, Some(10_000)),
        10_060
    );
    assert_eq!(
        schedule.after_failure_hint(20_000, DiscoveryRetry::RateLimited, None),
        27_200
    );
    let success = schedule.after_success(30_000, 29_900, None);
    assert!(success <= 31_800);
    assert_eq!(
        schedule.after_failure_hint(40_000, DiscoveryRetry::RateLimited, None),
        43_600
    );
}

/// Stopping after a successful `Current` result would recreate the original bug: a release
/// published later would remain invisible until restart. Success must always produce a future
/// anchored deadline, independent of whether that complete scan found a candidate.
#[test]
fn a_successful_current_scan_schedules_the_next_attempt() {
    let mut schedule = PollSchedule::new(300);
    let completed = 10_000;
    assert!(polling_continues_after(&UpdateState::Hidden));
    let deadline = schedule.after_success(completed, completed - 2, None);
    assert!(deadline > completed);
    assert!(deadline - completed <= POLL_WINDOW_SECONDS + STARTUP_POLL_GAP_SECONDS);
}

/// Removing `update.rs:record_helper_failure` or its parent-side read would leave a failed helper
/// opaque to the user instead of surfacing its bounded diagnostic; a missing file must retain the
/// existing opaque readiness error.
#[test]
fn helper_failure_reason_round_trips_and_absence_stays_opaque() {
    let nonce = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
    let missing_nonce = "b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2";
    let transaction = paths::update_transaction_paths(nonce).expect("derive transaction paths");
    let transaction_dir = transaction
        .manifest
        .parent()
        .expect("transaction manifest has a parent");
    fs::create_dir_all(transaction_dir).expect("create nonce-bound transaction directory");
    fs::write(&transaction.manifest, b"{}").expect("create canonical transaction manifest");

    record_helper_failure(
        &transaction.manifest,
        nonce,
        &anyhow::anyhow!("replacement helper could not open the installed executable"),
    );

    assert_eq!(
        read_helper_failure(nonce).as_deref(),
        Some("replacement helper could not open the installed executable")
    );
    assert_eq!(read_helper_failure(missing_nonce), None);

    fs::remove_file(&transaction.reason).expect("remove helper failure diagnostic");
    fs::remove_file(&transaction.manifest).expect("remove transaction manifest");
    fs::remove_dir(transaction_dir).expect("remove empty transaction directory");
}

/// Requiring `update.rs:same_installed_target` to retain the literal `MoonTerminal.exe` name
/// rejects a legitimate renamed portable install even though the manifest still binds it to the
/// derived install root.
#[test]
fn same_installed_target_accepts_a_renamed_install_name() {
    // Relative paths with `/`, which every platform this suite runs on splits the same way.
    let canonical = std::path::Path::new("install/MoonTerminal.exe");
    let renamed = std::path::Path::new("install/MoonTerminalX.exe");

    assert!(same_installed_target(renamed, canonical));
}

/// Removing `update.rs:same_installed_target`'s parent-directory comparison accepts a manifest
/// target outside its derived install root, allowing the updater to validate an unrelated
/// executable.
#[test]
fn same_installed_target_rejects_a_target_outside_the_derived_install_root() {
    let canonical = std::path::Path::new("install/MoonTerminal.exe");
    let outside = std::path::Path::new("other/MoonTerminal.exe");

    assert!(!same_installed_target(outside, canonical));
}

/// The macOS `Opened` state must stay a clickable, idle button (a click reopens the saved image)
/// that keeps discovery running, or a user who closed the image could never get it back and a
/// later release would never be offered.
#[test]
fn opened_installer_state_is_clickable_idle_and_keeps_polling() {
    let version = ReleaseVersion {
        major: 0,
        minor: 24,
        patch: 1,
    };
    let opened = UpdateState::Opened(version);
    assert!(opened.visible() && opened.clickable() && !opened.busy());
    assert_eq!(opened.version(), Some(version));
    assert!(polling_continues_after(&opened));
}

/// Reusing a vanished image would make the reopen click fail forever instead of downloading
/// again; a live image must be reused rather than downloaded twice.
#[test]
fn installer_image_is_reused_only_while_it_exists() {
    let root = std::env::temp_dir().join(format!("mt-image-reuse-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let image = root.join("MoonTerminal-0.24.1.dmg");
    fs::write(&image, b"dmg").unwrap();
    assert_eq!(
        reusable_installer_image(Some(image.clone())),
        Some(image.clone())
    );
    fs::remove_file(&image).unwrap();
    assert_eq!(reusable_installer_image(Some(image)), None);
    assert_eq!(reusable_installer_image(None), None);
    let _ = fs::remove_dir(&root);
}

/// An AI client keeps the installed executable running as `moonterminal mcp-stdio` across an
/// update. Regression target: a swap, a rollback or a cleanup that needs it gone, which would ask
/// the user to close Claude, leave a version that does not start, or keep the old one on disk.
#[cfg(windows)]
#[test]
fn an_update_goes_through_while_an_ai_client_runs_the_installed_executable() {
    use std::process::{Child, Command, Stdio};

    /// Stops the stand-in however the test ends.
    struct Adapter(Child);
    impl Drop for Adapter {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let root = std::env::temp_dir().join(format!("mt-live-swap-{}", std::process::id()));
    let updates = root.join(".moonterminal-update");
    let transaction = updates.join("a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1");
    fs::create_dir_all(&transaction).unwrap();
    let target = root.join("MoonTerminal.exe");
    let incoming = transaction.join("MoonTerminal.incoming.exe");
    let backup = transaction.join("MoonTerminal.backup.exe");
    // Any program that runs until it is stopped.
    let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap());
    fs::copy(system.join("System32/ping.exe"), &target).unwrap();
    let old = fs::read(&target).unwrap();
    let mut adapter = Adapter(
        Command::new(&target)
            .args(["-n", "600", "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );

    let swap = || {
        fs::write(&incoming, b"new").unwrap();
        super::replace_target(&target, &incoming, &backup).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
    };
    swap();
    // The new version did not come up healthy.
    super::restore_backup(&target, &backup).unwrap();
    assert_eq!(fs::read(&target).unwrap(), old);
    assert_eq!(fs::read_dir(&transaction).unwrap().count(), 0);
    swap();
    assert!(adapter.0.try_wait().unwrap().is_none(), "never stopped");
    drop(adapter);

    // Its manifest still names an update in progress: the backup is its way back.
    let manifest = transaction.join("transaction.json");
    fs::write(&manifest, b"{}").unwrap();
    super::sweep_finished_under(&updates);
    assert!(backup.exists());
    fs::remove_file(&manifest).unwrap();
    super::sweep_finished_under(&updates);
    assert!(!transaction.exists() && target.exists());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn repeated_network_failures_do_not_delay_recovery_by_hours() {
    let mut schedule = PollSchedule::new(100);
    for now in [3601, 4600, 5600, 6600] {
        let due = schedule.after_failure_hint(now, DiscoveryRetry::Transport, None);
        assert!(
            (now + POLL_WINDOW_SECONDS..=now + POLL_WINDOW_SECONDS + STARTUP_POLL_GAP_SECONDS)
                .contains(&due)
        );
    }
    assert!(schedule.after_failure_hint(7600, DiscoveryRetry::Transport, Some(20000)) > 20000);
}
