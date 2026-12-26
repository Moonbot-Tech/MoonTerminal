use super::*;
use crate::core_move::{SCRIPT, command};

/// Extract a found location or fail when the parser chose another outcome.
fn located(text: &str) -> Located {
    let LocateResult::Found(located) = parse_locate(text) else {
        panic!("expected a located core");
    };
    located
}

/// Losing ownership, executable flags or the no-core outcome would enable commands on the wrong core.
#[test]
fn locate_reads_ours_hand_installed_and_missing_cores() {
    let ours = located(
        "LOCATE_DIRECTORY=/root/moonbot-a\nLOCATE_SERVICE=moonbot@root-moonbot-a.service\nLOCATE_OURS=1\nLOCATE_MB=1\n",
    );
    assert_eq!(ours.dir, "/root/moonbot-a");
    assert_eq!(ours.unit, "moonbot@root-moonbot-a.service");
    assert!(ours.ours && ours.has_mb);
    assert_eq!(ours.active, None);

    let hand = located(
        "LOCATE_DIRECTORY=/opt/CORE_A\nLOCATE_SERVICE=UNIT_01.service\nLOCATE_OURS=0\nLOCATE_MB=0\n",
    );
    assert!(!hand.ours && !hand.has_mb);
    assert_eq!(parse_locate("LOCATE_NONE=1\n"), LocateResult::None);
}

/// Promoting an unknown-port candidate could start an unrelated trading service.
#[test]
fn locate_promotes_only_a_lone_candidate_with_a_confirmed_port() {
    let confirmed = "LOCATE_CANDIDATE=UNIT_01.service|/root/moonbot-a|1|1\n";
    let LocateResult::Found(one) =
        locate_reply(confirmed, 3302, |_| panic!("marker already matched"))
    else {
        panic!("a port-confirmed lone candidate must be usable");
    };
    assert_eq!(one.unit, "UNIT_01.service");
    assert!(one.port_known);
    assert_eq!(one.active, Some(false));

    let unknown = "LOCATE_CANDIDATE=UNIT_01.service|/root/moonbot-a|1|0\n";
    let LocateResult::Candidates(one) = locate_reply(unknown, 3302, |_| None) else {
        panic!("an unknown-port candidate must not become the requested core");
    };
    assert_eq!(one.len(), 1);
    assert!(!one[0].port_known);

    let two = parse_locate(
        "LOCATE_CANDIDATE=UNIT_01.service|/root/moonbot-a|1|1\nLOCATE_CANDIDATE=UNIT_02.service|/root/moonbot-b|0|0\n",
    );
    let LocateResult::Candidates(two) = two else {
        panic!("expected two candidates");
    };
    assert_eq!(two.len(), 2);
    assert_eq!(two[1].dir, "/root/moonbot-b");
    assert!(!two[1].has_mb);
}

/// A core that cannot tell its key must stay "not known": read as "another key", it would let a
/// second core onto its account without a word, and read as "the same" it would claim a match.
#[test]
fn a_running_core_says_whose_exchange_key_it_uses() {
    let core =
        |status: serde_json::Value| RunningCore::from_status("/root/a".into(), Some(&status));
    let known = core(serde_json::json!({
        "ok": true, "exchange_name": "Hyper", "has_api_keys": true, "api_key": "0xAbC1",
    }));
    assert_eq!(known.exchange, "Hyper");
    assert_eq!(known.uses_key(Some(" 0xabc1\n")), Some(true));
    assert_eq!(known.uses_key(Some("0xabc2")), Some(false));
    assert_eq!(known.uses_key(None), None);

    let old_build = core(serde_json::json!({"ok": true, "has_api_keys": true}));
    assert_eq!(old_build.uses_key(Some("0xabc1")), None);
    let silent = RunningCore::from_status("/root/a".into(), None);
    assert_eq!(silent.uses_key(Some("0xabc1")), None);

    // Without keys it trades on no account, whatever the new core gets.
    let no_keys = core(serde_json::json!({"ok": true, "has_api_keys": false}));
    assert_eq!(no_keys.uses_key(None), Some(false));
}

/// Treating an empty memory value as zero would show a stopped core as using no memory rather than unknown.
#[test]
fn info_keeps_empty_memory_unknown() {
    let info = parse_info(
        "LOCATE_DIRECTORY=/root/moonbot-a\nLOCATE_SERVICE=UNIT_01.service\nLOCATE_OURS=1\nLOCATE_MB=1\nINFO_ACTIVE=active\nINFO_UPTIME=42\nINFO_MEMORY=\n",
    )
    .unwrap();
    assert_eq!(info.active, "active");
    assert_eq!(info.located.active, Some(true));
    assert_eq!(info.uptime_s, Some(42));
    assert_eq!(info.memory, None);
}

/// Keeping SSH or journal prefixes would make protocol noise appear as core log content.
#[test]
fn log_drops_everything_through_the_begin_marker() {
    let tail = parse_log("SSH banner\nLOG_BEGIN\nfirst raw line\nsecond raw line\n");
    assert_eq!(tail.lines, ["first raw line", "second raw line"]);
    assert!(parse_log("no marker\n").lines.is_empty());
}

/// A core installed by MoonBot's own installer carries no marker; gating on it again would grey the
/// five settings rows of every such core, and dropping the wrapper check would send commands to a
/// core that cannot take them.
#[test]
fn gate_follows_the_wrapper_not_the_installer() {
    let settings = [
        Cmd::SwitchExchange,
        Cmd::ApiKeys,
        Cmd::ConnectionKey,
        Cmd::MoonProtoAddress,
        Cmd::UpdateCore,
    ];
    let foreign = Located {
        dir: "/opt/CORE_A".into(),
        unit: "UNIT_01.service".into(),
        ours: false,
        has_mb: true,
        active: None,
        port_known: true,
    };
    for cmd in settings {
        assert_eq!(gate(&foreign, cmd), Ok(()), "{cmd:?}");
    }

    let no_mb = Located {
        ours: true,
        has_mb: false,
        ..foreign
    };
    for cmd in settings.into_iter().chain([Cmd::Status, Cmd::RetryLogin]) {
        assert_eq!(gate(&no_mb, cmd), Err(Refusal::NoMb), "{cmd:?}");
    }
    assert_eq!(gate(&no_mb, Cmd::Log), Ok(()));
    assert_eq!(gate(&no_mb, Cmd::Restart), Ok(()));
}

/// Changing argument quoting would make the server parse a different step, port or instance path.
#[test]
fn command_lines_use_the_frozen_steps_and_quoting() {
    assert!(command("locate", &["3302"]).ends_with("moonbot-move locate '3302'"));
    assert!(
        command("service", &["restart", "3302"]).ends_with("moonbot-move service 'restart' '3302'")
    );
    assert!(command("log", &["3302", "500"]).ends_with("moonbot-move log '3302' '500'"));
    assert!(
        command("mb", &["/root/moonbot-a", "--moonProtoKey"])
            .ends_with("moonbot-move mb '/root/moonbot-a' '--moonProtoKey'")
    );
    assert!(
        command("retarget", &["/root/moonbot-a", "3305"])
            .ends_with("moonbot-move retarget '/root/moonbot-a' '3305'")
    );
}

/// Returning a retarget error directly would discard the key after MoonProto was already configured.
#[test]
fn address_change_keeps_key_and_redacts_retarget_failure() {
    let changed = address_changed(
        Zeroizing::new("CORE_A".to_owned()),
        Err(anyhow::anyhow!("SECRETPACKET")),
    );
    assert_eq!(changed.key.as_str(), "CORE_A");
    let error = changed.retarget.unwrap_err();
    assert_eq!(
        error,
        "MoonProto was configured, but its marker and firewall rule could not be updated"
    );
    assert!(!error.contains("SECRETPACKET"));
}

/// Cloning or failing to trim a key would leave extra secret copies or an unusable connection packet.
#[test]
fn connection_key_is_moved_and_trimmed() {
    let key = connection_key(serde_json::json!({"key": "  CORE_A\n"})).unwrap();
    assert_eq!(key.as_str(), "CORE_A");
}

/// Including malformed or missing key material in an error would disclose secret reply content.
#[test]
fn invalid_connection_key_errors_exclude_the_input() {
    for reply in [
        serde_json::json!({"key": "  \n"}),
        serde_json::json!({"other": "SECRETPACKET"}),
        serde_json::json!({"key": ["SECRETPACKET"]}),
    ] {
        let error = connection_key(reply).unwrap_err();
        assert!(!format!("{error:#}").contains("SECRETPACKET"));
    }
}

/// MoonBot 7.73 answers `--moonProtoKey` with the bare packet: reading only JSON replies made the
/// window's "connection key" command fail on every release core.
#[test]
fn a_bare_packet_reply_is_the_key() {
    let packet = format!("{}==", "A1b2+/".repeat(20));
    let key = key_reply(true, &format!("\n{packet}\n"), "").unwrap();
    assert_eq!(key.as_str(), packet);
    // A notice around the packet does not hide it.
    let noisy = format!("{{\"note\":\"x\"}}\n{packet}\nsee mb --help\n");
    assert_eq!(key_reply(true, &noisy, "").unwrap().as_str(), packet);
    // The JSON form older builds answered with still reads.
    let json = format!("{{\"ok\":true,\"key\":\"{packet}\"}}");
    assert_eq!(key_reply(true, &json, "").unwrap().as_str(), packet);
}

/// A failed or garbled bare reply must fail without quoting stdout, which may hold the key.
#[test]
fn a_bad_bare_reply_errors_without_the_input() {
    let secret = format!("SECRETPACKET{}", "x".repeat(60));
    for (ok, stdout) in [
        (false, secret.clone()),
        (true, format!("{secret} trailing words")),
        (true, "short".to_owned()),
        (true, String::new()),
    ] {
        let error = key_reply(ok, &stdout, "core is busy").unwrap_err();
        assert!(!format!("{error:#}").contains("SECRETPACKET"), "{error:#}");
    }
    // A core that is not running says so on stderr only, or not at all: the reason is never blank.
    let error = key_reply(false, "", "").unwrap_err();
    assert!(!format!("{error:#}").trim_end().ends_with(':'), "{error:#}");
}

/// Including stdout in a parse error would disclose the MoonProto connection key to logs and UI.
#[test]
fn unreadable_moonproto_key_reply_excludes_the_key() {
    let error =
        crate::core_new::parse_reply(true, "{\"ok\":true,\"key\":\"SECRETPACKET", "").unwrap_err();
    assert!(!format!("{error:#}").contains("SECRETPACKET"));
}

/// Formatting raw service output into Display would leak the journal instead of using its typed tail.
#[test]
fn failed_service_display_excludes_journal_text() {
    let error = service_output(Output {
        status: Some(1),
        stdout: b"partial output".to_vec(),
        stderr: b"JOURNAL_SECRET\nsecond line\n".to_vec(),
    })
    .unwrap_err();
    assert!(!format!("{error:#}").contains("JOURNAL_SECRET"));
    assert!(!format!("{error:#}").contains("partial output"));
    let failure = error.downcast_ref::<ServiceFailed>().unwrap();
    assert_eq!(failure.tail, ["JOURNAL_SECRET", "second line"]);
}

/// A hand-installed core, and one without the `mb` wrapper, must still hand over its own log.
#[test]
fn a_day_pull_is_open_to_every_located_core() {
    let hand = Located {
        dir: "/opt/CORE_A".into(),
        unit: "UNIT_01.service".into(),
        ours: false,
        has_mb: false,
        active: Some(false),
        port_known: true,
    };
    assert_eq!(gate(&hand, Cmd::LogDay), Ok(()));
}

/// Offering a name that is not a day would put a path fragment the script refuses into the menu,
/// and an unsorted list would hide yesterday below last month.
#[test]
fn the_day_listing_keeps_only_calendar_days_newest_first() {
    let reply = "noise before\nLOGDAY=1999-01-01 7\nLOGDAYS_BEGIN\n\
                 LOGDAY=2026-01-02 2048\nLOGDAY=2026-01-10 31\nLOGDAY=abcd-ef-gh 5\n\
                 LOGDAY=2026-01-03 many\nLOGDAY=2026-01-04\nother line\n";
    assert_eq!(
        parse_log_days(reply),
        [
            LogDay {
                date: "2026-01-10".into(),
                bytes: 31
            },
            LogDay {
                date: "2026-01-02".into(),
                bytes: 2048
            },
        ]
    );
    assert!(parse_log_days("LOGDAY=2026-01-02 2048\n").is_empty());
    for bad in ["2026-1-02", "2026-01-02 ", "../../etc/pw", "2026/01/02", ""] {
        assert!(!is_log_date(bad), "{bad:?} must not pass as a day");
    }
}

/// Reading the marker inside the binary, or taking "no such day" for an empty file, would save
/// garbage under the day's name.
#[test]
fn the_day_reply_splits_at_the_first_line_start_marker() {
    assert_eq!(
        split_log_day(b"LOGDAY_BEGIN\n\x1f\x8bLOGDAY_NONE=1\nLOGDAY_BEGIN\nrest"),
        Some(LogDayReply::Gzip(
            b"\x1f\x8bLOGDAY_NONE=1\nLOGDAY_BEGIN\nrest"
        ))
    );
    assert_eq!(
        split_log_day(b"a notice\nLOGDAY_NONE=1\n"),
        Some(LogDayReply::Absent)
    );
    assert_eq!(
        split_log_day(b"LOGDAY_TOO_BIG=987654321\n"),
        Some(LogDayReply::TooBig(987_654_321))
    );
    assert_eq!(split_log_day(b"LOGDAY_TOO_BIG=many\n"), None);
    assert_eq!(split_log_day(b"xLOGDAY_BEGIN\n\x1f\x8b"), None);
    assert_eq!(split_log_day(b""), None);
}

/// A dropped connection must not be saved as a whole day.
#[test]
fn a_cut_day_is_refused_and_a_whole_one_unpacks() {
    use std::io::Write;

    let day = "00:00:01  first\n23:59:59  last\n".repeat(400);
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(day.as_bytes()).unwrap();
    let gzip = encoder.finish().unwrap();

    assert_eq!(gunzip_log_day(&gzip).unwrap(), day.as_bytes());
    assert!(gunzip_log_day(&gzip[..gzip.len() / 2]).is_err());
    assert!(gunzip_log_day(b"00:00:01  plain text, not gzip\n").is_err());
}

/// Removing a script arm or broadening the exception would leave the typed API calling a missing step.
#[test]
fn embedded_script_has_all_steps_and_only_safe_mb_exceptions() {
    for arm in [
        "locate)",
        "info)",
        "service)",
        "log)",
        "logdays)",
        "logday)",
        "retarget)",
        "open-udp)",
    ] {
        assert!(SCRIPT.contains(arm), "missing script arm {arm}");
    }
    assert!(SCRIPT.contains("--status|--retry-login"));
}

#[test]
fn stopped_services_need_one_matching_configuration_and_an_available_wrapper() {
    let text = "LOCATE_CANDIDATE=a.service|/a|1|0\nLOCATE_CANDIDATE=b.service|/b|1|0\nLOCATE_CANDIDATE=old.service|/old|0|0\n";
    let result = locate_reply(text, 3302, |dir| match dir {
        "/a" => Some(3301),
        "/b" => Some(3302),
        _ => panic!("cannot query a legacy executable"),
    });
    let LocateResult::Found(found) = result else {
        panic!("expected only b")
    };
    assert_eq!(found.unit, "b.service");
    assert_eq!(found.active, Some(false));
    assert!(matches!(
        locate_reply(text, 3302, |_| Some(3302)),
        LocateResult::Candidates(_)
    ));
    assert!(matches!(
        locate_reply(text, 3302, |_| Some(3303)),
        LocateResult::Candidates(_)
    ));
}
