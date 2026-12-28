use super::*;

/// Accidentally using the release for both channels would lose test-only exchanges on a move.
#[test]
fn linux_package_defaults_to_stable_and_follows_test_on_request() {
    assert_eq!(
        CoreVersion::default().linux_package(),
        "https://api.moonbot.pro/files/linux/MoonBot.zip"
    );
    assert_eq!(
        CoreVersion::Test.linux_package(),
        "https://api.moonbot.pro/files/latest-linux-test.php"
    );
}

/// Stable installs must not depend on test metadata, and the test name must come from that reply.
#[test]
fn windows_test_package_uses_only_the_published_filename() {
    assert_eq!(
        CoreVersion::default()
            .windows_package_with(|_| panic!("unexpected lookup"))
            .unwrap(),
        "https://api.moonbot.pro/files/win-core/MoonBot.zip"
    );
    let url = CoreVersion::Test.windows_package_with(|url| {
        assert_eq!(
            url,
            "https://api.moonbot.pro/files/win-core/latest-test.php"
        );
        Ok(br#"{"version":777,"name":"MoonBot-A5.zip","mtime":1798323214}"#.to_vec())
    });
    assert_eq!(
        url.unwrap(),
        "https://api.moonbot.pro/files/win-core/MoonBot-A5.zip"
    );
}

/// A broken lookup must fail the install instead of fetching stable or following an untrusted path.
#[test]
fn windows_test_package_rejects_bad_metadata_and_request_failures() {
    for reply in [
        "unreadable",
        "{}",
        r#"{"name":null}"#,
        r#"{"name":1}"#,
        r#"{"name":"sub/file.zip"}"#,
        r#"{"name":"sub\\file.zip"}"#,
        r#"{"name":"file.exe"}"#,
        r#"{"name":".zip"}"#,
        r#"{"name":"..%2ffile.zip"}"#,
        r#"{"name":"other?file.zip"}"#,
        r#"{"name":"other#file.zip"}"#,
    ] {
        assert!(
            CoreVersion::Test
                .windows_package_with(|_| Ok(reply.as_bytes().to_vec()))
                .is_err(),
            "{reply}"
        );
    }
    assert!(
        CoreVersion::Test
            .windows_package_with(|_| anyhow::bail!("offline"))
            .is_err()
    );
}

#[test]
fn the_check_reports_what_the_server_has() {
    let out = "Installing: unzip\nCHECK_OS=Debian GNU/Linux 13 (trixie)\nCHECK_GLIBC=2.41\n\
               CHECK_MEM_TOTAL_MB=961\nCHECK_MEM_AVAILABLE_MB=540\nCHECK_UFW=active\n\
               CHECK_VULTR=1\nCHECK_OK\n";
    assert_eq!(
        ServerCheck::parse(out),
        ServerCheck {
            os: "Debian GNU/Linux 13 (trixie)".into(),
            glibc: "2.41".into(),
            mem_total_mb: 961,
            mem_available_mb: 540,
            ufw_active: true,
            egress: Default::default(),
            vultr: true,
        }
    );
}

/// Each `SWAP_*` line of an install step reads as what it says; no line is no swap needed.
#[test]
fn the_install_reports_its_swap() {
    let ok = "MOVE_DIRECTORY=/root/a\nMOVE_SERVICE=moonbot@root-a.service\n";
    assert_eq!(Swap::parse(ok), Swap::NotNeeded);
    assert_eq!(
        Swap::parse(&format!("SWAP_MADE=1024\n{ok}")),
        Swap::Made { mb: 1024 }
    );
    assert_eq!(
        Swap::parse(&format!("SWAP_NO_ROOM=2900\n{ok}")),
        Swap::NoRoom { free_mb: 2900 }
    );
    assert_eq!(
        Swap::parse("SWAP_FAILED=swapon: /swapfile: swapon failed: Invalid argument\n"),
        Swap::Failed("swapon: /swapfile: swapon failed: Invalid argument".into())
    );
}

/// Each `KEEPIP_*` line of an install step reads as what it says; no line is nothing to do. The
/// keys are the script's own (`ensure_keep_ip` in `moonbot-move.sh`): a rename on either side
/// would leave the wizard silent about an address it did or did not keep.
#[test]
fn the_install_reports_whether_it_kept_the_address() {
    let ok = "MOVE_DIRECTORY=/root/a\nMOVE_SERVICE=moonbot@root-a.service\n";
    assert_eq!(KeepIp::parse(ok), KeepIp::NotNeeded);
    assert_eq!(
        KeepIp::parse(&format!("SWAP_MADE=1024\nKEEPIP_MADE=enp1s0\n{ok}")),
        KeepIp::Made
    );
    assert_eq!(
        KeepIp::parse(&format!("KEEPIP_UNMANAGED=enp1s0\n{ok}")),
        KeepIp::Unmanaged
    );
    assert_eq!(
        KeepIp::parse("KEEPIP_FAILED=Failed to reload network settings: Access denied\n"),
        KeepIp::Failed("Failed to reload network settings: Access denied".into())
    );
}

/// A number that does not parse is never taken for a made swap.
#[test]
fn a_garbled_swap_line_is_a_failure_not_a_made_swap() {
    assert_eq!(
        Swap::parse("SWAP_MADE=lots\n"),
        Swap::Failed("SWAP_MADE=lots".into())
    );
}
