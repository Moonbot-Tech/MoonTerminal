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
        "MoonBot.zip"
    );
    let name = CoreVersion::Test.windows_package_with(|url| {
        assert_eq!(
            url,
            "https://api.moonbot.pro/files/win-core/latest-test.php"
        );
        Ok(br#"{"version":777,"name":"MoonBot-A5.zip","mtime":1798323214}"#.to_vec())
    });
    assert_eq!(name.unwrap(), "MoonBot-A5.zip");
}

/// A refused first host must not hide a test build published on the next mirror.
#[test]
fn windows_test_package_survives_a_refused_manifest() {
    let mut requests = Vec::new();
    let name = CoreVersion::Test.windows_package_with(|url| {
        requests.push(url.to_owned());
        match url {
            "https://api.moonbot.pro/files/win-core/latest-test.php" => anyhow::bail!("refused"),
            "https://api.moonbot.eu/files/win-core/latest-test.php" => {
                Ok(br#"{"name":"MoonBot-A6.zip"}"#.to_vec())
            }
            _ => panic!("unexpected lookup: {url}"),
        }
    });
    assert_eq!(name.unwrap(), "MoonBot-A6.zip");
    assert_eq!(requests.len(), 2);
}

/// Stopping after a parseable but unsafe answer would hide the last mirror's valid ZIP.
#[test]
fn windows_test_package_skips_invalid_names_through_the_last_mirror() {
    let name = CoreVersion::Test.windows_package_with(|url| {
        let body = match url {
            "https://api.moonbot.pro/files/win-core/latest-test.php" => r#"{"name":"sub/a.zip"}"#,
            "https://api.moonbot.eu/files/win-core/latest-test.php" => r#"{"name":"a?b.zip"}"#,
            "https://api.moonbot.tech/files/win-core/latest-test.php" => r#"{"name":"a.exe"}"#,
            "https://api.moon-bot.com/files/win-core/latest-test.php" => r#"{"name":"A7.zip"}"#,
            _ => panic!("unexpected lookup: {url}"),
        };
        Ok(body.as_bytes().to_vec())
    });
    assert_eq!(name.unwrap(), "A7.zip");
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
        r#"{"name":"MoonBot.zip"}"#,
        r#"{"name":"moonbot.zip"}"#,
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
