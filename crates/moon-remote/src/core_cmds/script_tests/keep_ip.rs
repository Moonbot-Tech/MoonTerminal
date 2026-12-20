//! Keeping the server's DHCP address, which an install — fresh or a move — does before the core's
//! first start, so a provider's DHCP outage cannot take the address and the network with it.

use super::swap::{calls, install_fresh, position, server};
use super::*;

/// What `networkctl status` says for an interface netplan configured through systemd-networkd.
const MANAGED: &str = "* 2: eth0\n\
                       \x20                  Link File: /run/systemd/network/10-netplan-eth0.link\n\
                       \x20               Network File: /run/systemd/network/10-netplan-eth0.network\n\
                       \x20                      State: routable (configured)\n";

/// A server whose primary address comes by DHCP under systemd-networkd, with memory enough that
/// the install needs no swap; `takes` says whether networkd drops the lease lifetime on reconfigure.
fn networkd_server(takes: bool) -> Option<Sandbox> {
    let sandbox = server(2048, 0, 20_000)?;
    sandbox.answer("networkctl_status", MANAGED);
    sandbox.answer("networkctl_takes", if takes { "1\n" } else { "" });
    Some(sandbox)
}

/// Where the install puts the drop-in for the fixture's interface.
fn dropin(sandbox: &Sandbox) -> PathBuf {
    sandbox
        .networkd_dir()
        .join("10-netplan-eth0.network.d")
        .join("90-moonterminal-keep-ip.conf")
}

/// A DHCP address under networkd gets the drop-in beside the .network file networkd already uses,
/// is reloaded and reconfigured, and is kept before the core's first start.
#[test]
fn a_dhcp_address_under_networkd_is_kept_before_the_first_start() {
    let Some(sandbox) = networkd_server(true) else {
        return;
    };

    let output = install_fresh(&sandbox);

    assert_ok(&output);
    let text = stdout(&output);
    assert!(text.contains("KEEPIP_MADE=eth0\n"), "{text}");
    assert!(text.contains("MOVE_DIRECTORY="), "{text}");
    let conf = sandbox.read(&dropin(&sandbox));
    assert!(
        conf.lines().any(|line| line == "[Network]"),
        "a section-less setting is ignored by networkd: {conf}"
    );
    assert!(
        conf.lines().any(|line| line == "KeepConfiguration=yes"),
        "{conf}"
    );
    let calls = calls(&sandbox);
    let reload = position(&calls, "networkctl reload").expect("networkd reloaded");
    let reconfigure =
        position(&calls, "networkctl reconfigure -- eth0").expect("the interface reconfigured");
    let start = position(&calls, "enable --now").expect("the core was started");
    assert!(reload < reconfigure && reconfigure < start, "{calls:?}");
}

/// A setting networkd does not take — the address still expires, or the reload itself fails — is
/// said with its reason, leaves no drop-in behind, and the core is installed and started all the
/// same.
#[test]
fn a_setting_that_does_not_take_is_removed_and_the_install_goes_on() {
    for (reload_fails, expected) in [
        (
            false,
            "KEEPIP_FAILED=the address still expires 1 s after systemd-networkd took the setting\n",
        ),
        (
            true,
            "KEEPIP_FAILED=Failed to reload network settings: Access denied\n",
        ),
    ] {
        let Some(sandbox) = networkd_server(false) else {
            return;
        };
        sandbox.answer(
            "networkctl_reload_fail",
            if reload_fails { "1\n" } else { "" },
        );

        let output = install_fresh(&sandbox);

        assert_ok(&output);
        let text = stdout(&output);
        assert!(text.contains(expected), "{text}");
        assert!(!dropin(&sandbox).exists());
        assert!(!dropin(&sandbox).parent().unwrap().exists());
        assert!(position(&calls(&sandbox), "enable --now").is_some());
    }
}

/// A DHCP address networkd does not manage (ifupdown, NetworkManager) is only reported: nothing is
/// written and networkd is not touched.
#[test]
fn a_dhcp_address_outside_networkd_is_reported_and_left_alone() {
    let Some(sandbox) = server(2048, 0, 20_000) else {
        return;
    };

    let output = install_fresh(&sandbox);

    assert_ok(&output);
    assert!(stdout(&output).contains("KEEPIP_UNMANAGED=eth0\n"));
    assert!(!sandbox.networkd_dir().exists());
    let calls = calls(&sandbox);
    assert!(position(&calls, "networkctl reload").is_none(), "{calls:?}");
}

/// A primary address without a lease lifetime — static, or kept already — says nothing and asks
/// networkd nothing; a core on the terminal's own computer (`local`) is not looked at either.
#[test]
fn an_address_that_does_not_expire_or_a_local_core_is_left_alone() {
    let Some(sandbox) = networkd_server(true) else {
        return;
    };
    sandbox.answer(
        "ip_addr",
        "2: eth0    inet 203.0.113.11/24 brd 203.0.113.255 scope global eth0\\       \
         valid_lft forever preferred_lft forever\n",
    );
    let output = install_fresh(&sandbox);
    assert_ok(&output);
    assert!(!stdout(&output).contains("KEEPIP_"), "{}", stdout(&output));
    assert!(position(&calls(&sandbox), "networkctl").is_none());

    let Some(sandbox) = networkd_server(true) else {
        return;
    };
    let output = sandbox.run(&[
        "install-fresh",
        &sandbox.posix(&sandbox.root.join("root").join("fresh")),
        "3302",
        "https://example.invalid/MoonBot.zip",
        "local",
    ]);
    assert_ok(&output);
    assert!(!stdout(&output).contains("KEEPIP_"), "{}", stdout(&output));
    assert!(position(&calls(&sandbox), "networkctl").is_none());
}

/// A move's install keeps the address as well, and still leaves the core unstarted for the old
/// core's stop.
#[test]
fn a_move_install_keeps_the_address_and_does_not_start_the_core() {
    let Some(sandbox) = networkd_server(true) else {
        return;
    };
    let work = sandbox.root.join("work");
    sandbox.answer_at(&work.join("state.zip"), "zip");
    sandbox.answer_at(&work.join("key"), "packet");

    let output = sandbox.run(&[
        "install",
        &sandbox.posix(&work),
        &sandbox.posix(&sandbox.root.join("root").join("moved")),
        "3302",
        "https://example.invalid/MoonBot.zip",
    ]);

    assert_ok(&output);
    let text = stdout(&output);
    assert!(text.contains("KEEPIP_MADE=eth0\n"), "{text}");
    assert!(dropin(&sandbox).exists());
    assert!(position(&calls(&sandbox), "enable --now").is_none());
}
