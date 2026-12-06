use super::*;

/// `command_vocab.rs:UpdateTarget::expected_suffix` must keep the letter's case and must not
/// turn a bare `MoonBot-` into an empty letter. Folding case, or treating the bare prefix as a
/// release, would judge `moonbot-r3` against `R3` and would accept a prefix-only name as installed.
#[test]
fn expected_suffix_strips_only_a_moonbot_prefix() {
    assert_eq!(
        UpdateTarget::Named("MoonBot-R3".to_string()).expected_suffix(),
        Some("R3")
    );
    assert_eq!(
        UpdateTarget::Named("moonbot-r3".to_string()).expected_suffix(),
        Some("r3")
    );
    assert_eq!(
        UpdateTarget::Named("MoonBot-".to_string()).expected_suffix(),
        Some("MoonBot-")
    );
    assert_eq!(
        UpdateTarget::Named("Custom".to_string()).expected_suffix(),
        Some("Custom")
    );
    assert_eq!(UpdateTarget::Release.expected_suffix(), None);
}

/// `parse_release_version` must read a typed release number and never a test-build name: reading
/// `N8` or `MoonBot-N8` as a number would send a release where a test build was asked for.
#[test]
fn a_release_number_is_read_and_a_build_name_is_not() {
    assert_eq!(parse_release_version("7.74"), Some(774));
    assert_eq!(parse_release_version(" v7.85 "), Some(785));
    assert_eq!(parse_release_version("V7,74"), Some(774));
    assert_eq!(parse_release_version("10.01"), Some(1001));
    for not_a_release in [
        "MoonBot-N8",
        "N8",
        "InstallTestVersion MoonBot-N8",
        "774",
        "7.7",
        "7.745",
        "0.74",
        "7.7a",
        "",
        "7.",
    ] {
        assert_eq!(
            parse_release_version(not_a_release),
            None,
            "{not_a_release}"
        );
    }
}

/// `is_core_update_version_not_found` must match the updater's own result line and nothing that
/// merely quotes it; `core_update_refusal` must keep the `BGF-SUB4` reading.
#[test]
fn the_updaters_version_not_found_line_is_a_refusal() {
    assert!(is_core_update_version_not_found(
        "[updater] Command result: Version not found"
    ));
    assert!(is_core_update_version_not_found(
        "  [updater] Command result: Version not found  "
    ));
    assert!(!is_core_update_version_not_found(
        "diagnostic: [updater] Command result: Version not found"
    ));
    assert!(!is_core_update_version_not_found(
        "[updater] Command result: Version not found yet"
    ));
    assert!(!is_core_update_version_not_found(
        "x[updater] Command result: Version not found"
    ));
    assert!(!is_core_update_version_not_found(
        "[updater] DOWNLOAD_FAILED HTTP 404"
    ));
    assert_eq!(
        core_update_refusal("[updater] Command result: Version not found"),
        Some(CoreUpdateRefusal::VersionNotFound)
    );
    assert_eq!(
        core_update_refusal("BGF-SUB4: Wrong version name!"),
        Some(CoreUpdateRefusal::WrongName)
    );
    assert_eq!(
        core_update_refusal("[RemoteUpdate] Test version: 7.74"),
        None
    );
}
