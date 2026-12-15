//! The `open-udp` step: one more UDP port of a core through the server's firewall.

use super::*;

/// A running core on MoonProto UDP 3302, installed by this terminal when `marker` is given.
fn core(sandbox: &Sandbox, marker: Option<&str>) -> PathBuf {
    let dir = sandbox.instance("moonbot-a");
    sandbox.executable(&dir.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    if let Some(marker) = marker {
        sandbox.answer_at(&dir.join(".moonterminal-move"), marker);
    }
    sandbox.live_owner(&dir, "UNIT_01.service", "MoonBot");
    dir
}

/// Leaving the port out of the marker would keep it open after the core is removed; taking the
/// core's own port down with it, or leaving another instance's rule, is the opposite mistake.
#[test]
fn the_opened_port_is_recorded_and_closed_with_the_core() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = core(&sandbox, Some("3302\nufw4\nkept\n"));
    let dir_text = sandbox.posix(&dir);
    sandbox.answer("ufw_active", "1\n");
    let neighbour = format!("2503/udp ALLOW IN Anywhere # MoonBot {dir_text}b\n");
    sandbox.answer(
        "ufw_rules",
        &format!("3302/udp ALLOW IN Anywhere # MoonBot {dir_text}\n"),
    );

    let output = sandbox.run(&["open-udp", "3302", "2503"]);

    assert_ok(&output);
    assert_eq!(stdout(&output), "OPEN_UDP=opened\n");
    let marker = dir.join(".moonterminal-move");
    assert_eq!(
        sandbox.read(&marker),
        "3302\nufw4\nkept\nufw4 2503\nufw6 2503\n"
    );
    let rules = sandbox.read(&sandbox.root.join("ufw_rules"));
    assert!(
        rules.contains(&format!(
            "2503/udp ALLOW IN Anywhere # MoonBot {dir_text}\n"
        )),
        "{rules}"
    );

    // A second press finds the port open and records nothing twice.
    let again = sandbox.run(&["open-udp", "3302", "2503"]);
    assert_ok(&again);
    assert_eq!(stdout(&again), "OPEN_UDP=already\n");
    assert_eq!(
        sandbox.read(&marker),
        "3302\nufw4\nkept\nufw4 2503\nufw6 2503\n"
    );

    // The MoonProto port moves without touching the stream port's record or rule.
    assert_ok(&sandbox.run(&["retarget", &dir_text, "3305"]));
    assert_eq!(
        sandbox.read(&marker),
        "3305\nkept\nufw4 2503\nufw6 2503\nufw4\nufw6\n"
    );

    let rules = sandbox.read(&sandbox.root.join("ufw_rules"));
    sandbox.answer("ufw_rules", &format!("{neighbour}{rules}"));
    // `active_state` is empty in the fixture, so the stop check passes.
    assert_ok(&sandbox.run(&["remove", &dir_text]));
    assert_eq!(sandbox.read(&sandbox.root.join("ufw_rules")), neighbour);
}

/// A port the server's owner opened is theirs: claiming it would close it with the core.
#[test]
fn an_already_open_port_is_left_to_its_owner() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = core(&sandbox, Some("3302\n"));
    sandbox.answer("ufw_active", "1\n");
    let rules = "2503/udp ALLOW IN Anywhere\n2503/udp (v6) ALLOW IN Anywhere (v6)\n";
    sandbox.answer("ufw_rules", rules);

    let output = sandbox.run(&["open-udp", "3302", "2503"]);

    assert_ok(&output);
    assert_eq!(stdout(&output), "OPEN_UDP=already\n");
    assert_eq!(sandbox.read(&sandbox.root.join("ufw_rules")), rules);
    assert_eq!(sandbox.read(&dir.join(".moonterminal-move")), "3302\n");
}

/// A hand-installed core has no marker: creating one would make every other step take the
/// instance for this terminal's own and `remove` delete it.
#[test]
fn a_hand_installed_core_gets_the_rule_and_no_marker() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = core(&sandbox, None);
    sandbox.answer("ufw_active", "1\n");

    let output = sandbox.run(&["open-udp", "3302", "2503"]);

    assert_ok(&output);
    assert_eq!(stdout(&output), "OPEN_UDP=opened\n");
    assert!(!dir.join(".moonterminal-move").exists());
}

/// Without ufw the step changes nothing, and it must tell a server that closes no port from one
/// whose other firewall closes them all: calling the second "nothing to open" sends the user
/// looking for the fault in the streamer.
#[test]
fn without_ufw_another_firewall_is_told_from_none() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = core(&sandbox, Some("3302\n"));
    let fail2ban = "-P INPUT ACCEPT\n-A INPUT -p tcp -m tcp --dport 22 -j f2b-sshd\n";
    let blacklist = "table ip ban {\n\tchain input {\n\
                     \t\ttype filter hook input priority filter; policy accept;\n\
                     \t\tip saddr @banned drop\n\t}\n\
                     \tchain output {\n\t\tdrop\n\t}\n}\n";
    let firewalld = "table inet firewalld {\n\tchain filter_INPUT {\n\
                     \t\ttype filter hook input priority filter + 10; policy accept;\n\
                     \t\tct state established,related accept\n\
                     \t\treject with icmpx admin-prohibited\n\t}\n}\n";
    let by_policy = "table inet filter {\n\tchain input {\n\
                     \t\ttype filter hook input priority filter; policy drop;\n\t}\n}\n";
    for (iptables, nft, expected) in [
        ("", "", "none"),
        (fail2ban, blacklist, "none"),
        ("-P INPUT DROP\n", "", "other"),
        (
            "-P INPUT ACCEPT\n-A INPUT -j REJECT --reject-with icmp-host-prohibited\n",
            "",
            "other",
        ),
        ("", firewalld, "other"),
        ("", by_policy, "other"),
    ] {
        sandbox.answer("iptables_input", iptables);
        sandbox.answer("nft_ruleset", nft);

        let output = sandbox.run(&["open-udp", "3302", "2503"]);

        assert_ok(&output);
        assert_eq!(
            stdout(&output),
            format!("OPEN_UDP={expected}\n"),
            "{iptables}{nft}"
        );
    }
    assert_eq!(sandbox.read(&dir.join(".moonterminal-move")), "3302\n");
    assert!(
        !sandbox
            .read(&sandbox.root.join("ufw_calls"))
            .contains("allow")
    );
}

/// A port that is not a number, or no core behind the MoonProto port, opens nothing.
#[test]
fn a_bad_port_or_a_missing_core_opens_nothing() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    core(&sandbox, Some("3302\n"));
    sandbox.answer("ufw_active", "1\n");
    for args in [
        ["open-udp", "3302", "2503; reboot"],
        ["open-udp", "3302", "0"],
        ["open-udp", "3302", ""],
    ] {
        assert!(!sandbox.run(&args).status.success(), "{args:?}");
    }
    sandbox.answer("ss_ulnp", "");
    let missing = sandbox.run(&["open-udp", "3309", "2503"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("No core is installed for UDP 3309"));
    assert_eq!(sandbox.read(&sandbox.root.join("ufw_rules")), "");
}
