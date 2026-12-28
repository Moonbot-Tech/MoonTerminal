//! Server-check error messages without opening a connection.

use super::check_failure;
use moon_remote::setup::FirstAccess;
use moon_remote::ssh::OpenError;
use zeroize::Zeroizing;

/// Demo and archive restores must keep their settings without overriding the selected download.
#[test]
fn server_installs_keep_the_version_with_each_source_of_settings() {
    use super::{CoreVersion, core_new, install_package};
    for (version, url) in [
        (
            CoreVersion::default(),
            "https://api.moonbot.pro/files/linux/MoonBot.zip",
        ),
        (
            CoreVersion::Test,
            "https://api.moonbot.pro/files/latest-linux-test.php",
        ),
    ] {
        assert_eq!(install_package(version, false, None), (url, None));
        let (package, demo) = install_package(version, true, None);
        assert_eq!(package, url);
        assert!(demo == Some(core_new::DEMO_SETTINGS));
        let archive = b"saved settings".as_slice();
        assert_eq!(
            install_package(version, false, Some(archive)),
            (url, Some(archive))
        );
    }
}

/// A generic SSH refusal hides which account was tried and where newcomers can find it.
#[test]
fn password_refusal_names_login_and_provider_email() {
    let _locale = crate::test_locale::force("en");
    let first = FirstAccess::Password {
        user: "admin".into(),
        password: Zeroizing::new("synthetic-secret".into()),
    };
    let error = anyhow::Error::new(OpenError::Refused {
        password_offered: true,
    })
    .context("synthetic check context");
    let shown = check_failure(&error, &first);
    assert!(shown.contains("login admin"), "{shown}");
    assert!(shown.contains("VPS provider's email"), "{shown}");
    assert!(!shown.contains("synthetic-secret"));
}

/// Misclassifying other SSH failures as bad credentials would hide host-key security errors.
#[test]
fn other_check_failures_keep_their_diagnostics() {
    let _locale = crate::test_locale::force("en");
    let first = FirstAccess::Password {
        user: "root".into(),
        password: Zeroizing::new("synthetic-secret".into()),
    };
    let error = anyhow::Error::new(OpenError::HostKeyChanged {
        pinned: "synthetic-old".into(),
        presented: "synthetic-new".into(),
    });
    let shown = check_failure(&error, &first);
    assert!(shown.contains("synthetic-old"), "{shown}");
    assert!(shown.contains("synthetic-new"), "{shown}");
    assert!(!shown.contains("VPS provider's email"));
}
