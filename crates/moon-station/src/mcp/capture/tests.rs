//! Log redaction must happen before a diagnostic line enters any model-facing buffer.

use super::*;

fn line(core: &str, received_ms: i64, text: &str) -> Value {
    json!({"core":core,"received_ms":received_ms,"text":text})
}

/// Regression target: the filter matching case-sensitively. A core writes «Order» and «order».
#[test]
fn contains_keeps_matching_lines_ignoring_case() {
    let rows = [
        line("1", 10, "Order 42 placed"),
        line("1", 20, "ticker update"),
        line("2", 30, "order 43 cancelled"),
    ];
    let kept = select(&rows, Some("ORDER"));
    assert_eq!(kept.len(), 2);
    assert_eq!(select(&rows, None).len(), 3);
}

/// A repeated message about different numbers is one line in a summary, most frequent first.
#[test]
fn a_summary_folds_numbers_and_counts_repeats() {
    let rows = [
        line("1", 10, "Order 42 cancelled at 0.1234"),
        line("2", 20, "Order 43 cancelled at 0.1250"),
        line("1", 30, "Connected"),
        line("1", 40, "Order 44 cancelled at 0.1300"),
    ];
    let refs: Vec<&Value> = rows.iter().collect();
    let groups = summarize(&refs, true, true);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0]["count"], 3);
    assert_eq!(
        groups[0]["sample"], "Order 42 cancelled at 0.1234",
        "a real line"
    );
    assert_eq!(groups[0]["first_received_ms"], 10);
    assert_eq!(groups[0]["last_received_ms"], 40);
    assert_eq!(groups[0]["cores"], json!(["1", "2"]));
    assert_eq!(groups[1]["count"], 1);
    // One core: the list of cores says nothing and is left out.
    let single = summarize(&refs, false, true);
    assert!(single[0].get("cores").is_none());
}

/// Regression target: ranking a capture that is still collecting, where a group overtaking another
/// between two page reads is skipped by one page and repeated by the next.
#[test]
fn a_collecting_summary_keeps_first_seen_order() {
    let rows = [
        line("1", 10, "Connected"),
        line("1", 20, "Order 1 placed"),
        line("1", 30, "Order 2 placed"),
    ];
    let refs: Vec<&Value> = rows.iter().collect();
    let collecting = summarize(&refs, false, false);
    assert_eq!(collecting[0]["sample"], "Connected");
    let ended = summarize(&refs, false, true);
    assert_eq!(ended[0]["sample"], "Order 1 placed");
}

/// Regression target: repeating the time-axis labels and the core on every line, about 110 bytes of
/// each one on a live log.
#[test]
fn a_line_carries_only_what_differs_from_line_to_line() {
    let row = json!({"core":"1","server_time_ms":5,"received_ms":6,"text":"x"});
    assert_eq!(
        compact(&row, false),
        json!({"received_ms":6,"server_time_ms":5,"text":"x"})
    );
    assert_eq!(compact(&row, true)["core"], "1");
}

/// Secret-labelled lines must be removed before storage without erasing useful order evidence.
#[test]
fn credential_lines_are_removed_but_order_diagnostics_remain_readable() {
    let cfg = AppConfig::headless(Vec::new());
    assert_eq!(
        redact("API_KEY=do-not-send", &cfg),
        "[credential-bearing line redacted]"
    );
    assert_eq!(
        redact("Authorization: Bearer do-not-send", &cfg),
        "[credential-bearing line redacted]"
    );
    assert_eq!(
        redact("Order 42 BTCUSDT cancelled: insufficient balance", &cfg),
        "Order 42 BTCUSDT cancelled: insufficient balance"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn shared_capture_windows_keep_owner_scope_and_new_lines() {
    use crate::local_agent::Binding;
    use moon_core::feed::{ConnStatus, CoreLogLine, FeedMsg};
    use moon_core::station_api::mcp::{AdminRequest, CoreAccess};

    let path = std::env::temp_dir().join(format!("station-capture-{}", auth::random().unwrap()));
    let mut access = auth::Auth::open(path.clone()).unwrap();
    let now = auth::now();
    access
        .admin(AdminRequest::SetEnabled { enabled: true }, &[79], now)
        .unwrap();
    let code = access.tunnel_pairing("observer", now).unwrap();
    access
        .admin(
            AdminRequest::Approve {
                code,
                access: vec![CoreAccess {
                    core: 79,
                    scopes: vec![Scope::Read],
                }],
            },
            &[79],
            now,
        )
        .unwrap();
    let mcp = Caller::Mcp(access.tunnel_caller("observer", now).unwrap());
    let (shared, _) = Shared::channel(String::new(), access, Default::default());
    std::fs::remove_file(path).unwrap();

    let local = || Caller::Local(Binding::read_fixture(79, 997));
    let foreign = Caller::Local(Binding::read_fixture(79, 998));
    let cfg = AppConfig::headless(Vec::new());
    let mut store = CoreStore::default();
    store.ensure(79);
    store.core_mut(79).unwrap().status = ConnStatus::Ready;
    let emit = |store: &mut CoreStore, text: &str| {
        store
            .core_mut(79)
            .unwrap()
            .apply(FeedMsg::ServerLog(vec![CoreLogLine {
                time_ms: 123,
                recv_ms: auth::now(),
                msg: text.into(),
            }]));
    };
    let mut captures = Captures::default();
    emit(&mut store, "Needle from before capture");
    for seconds in [4, 121] {
        assert!(
            captures
                .start(&store, &shared, local(), vec![79], seconds)
                .is_err()
        );
    }
    assert!(
        captures
            .start(&store, &shared, local(), vec![79, 81], 5)
            .is_err()
    );
    let first = captures
        .start(&store, &shared, local(), vec![79], 120)
        .unwrap();
    let second = captures
        .start(&store, &shared, mcp.clone(), vec![79], 5)
        .unwrap();
    let first = first["capture_id"].as_str().unwrap();
    let second = second["capture_id"].as_str().unwrap();
    assert_ne!(first, second);

    for text in ["Needle alpha", "noise", "nEEdle beta"] {
        emit(&mut store, text);
    }
    assert_eq!(
        captures.collect(&store, &cfg, &shared),
        BTreeSet::from([79])
    );
    let read = |offset| Read {
        offset,
        lines: 1,
        contains: Some("NEEDLE"),
        summary: false,
    };
    for (id, caller) in [(first, local()), (second, mcp.clone())] {
        let (page, scoped) = captures.get(id, &caller, read(0), false, &shared).unwrap();
        assert_eq!(scoped, vec![79]);
        assert_eq!(page["received_lines"], 3);
        assert_eq!(page["matched_lines"], 2);
        assert_eq!(page["next_offset"], 1);
        assert_eq!(page["has_more"], true);
        assert_eq!(page["lines"][0]["text"], "Needle alpha");
        assert_eq!(page["lines"][0]["server_time_ms"], 123);
        let (next, _) = captures.get(id, &caller, read(1), false, &shared).unwrap();
        assert_eq!(next["lines"][0]["text"], "nEEdle beta");
        assert_eq!(next["next_offset"], 2);
        assert_eq!(next["has_more"], false);
        for summary in [false, true] {
            let unmatched = Read {
                contains: Some("not present"),
                summary,
                ..read(0)
            };
            let (empty, _) = captures
                .get(id, &caller, unmatched, false, &shared)
                .unwrap();
            assert_eq!(empty["next_offset"], 0);
            assert_eq!(empty["has_more"], false);
            assert_eq!(empty["status"], "collecting");
        }
        for (offset, has_more) in [(0, true), (1, false)] {
            let summary = Read {
                summary: true,
                ..read(offset)
            };
            let (group, _) = captures.get(id, &caller, summary, false, &shared).unwrap();
            assert_eq!(group["distinct_lines"], 2);
            assert_eq!(group["next_offset"], offset + 1);
            assert_eq!(group["has_more"], has_more);
        }
    }
    for (id, caller) in [(first, foreign), (first, mcp.clone()), (second, local())] {
        for stopping in [false, true] {
            assert!(
                captures
                    .get(id, &caller, read(0), stopping, &shared)
                    .unwrap_err()
                    .is::<auth::Denied>()
            );
        }
    }
    let (stopped, _) = captures
        .get(first, &local(), read(0), true, &shared)
        .unwrap();
    assert_eq!(stopped["status"], "stopped_by_client");
    emit(&mut store, "nEEdle gamma after stopping");
    assert_eq!(
        captures.collect(&store, &cfg, &shared),
        BTreeSet::from([79])
    );
    assert_eq!(
        captures
            .get(first, &local(), read(0), false, &shared)
            .unwrap()
            .0["received_lines"],
        3
    );
    assert_eq!(
        captures
            .get(second, &mcp, read(0), false, &shared)
            .unwrap()
            .0["received_lines"],
        4
    );
    let (late, _) = captures.get(second, &mcp, read(2), false, &shared).unwrap();
    assert_eq!(late["lines"][0]["text"], "nEEdle gamma after stopping");
    assert_eq!(late["next_offset"], 3);
    assert_eq!(late["has_more"], false);
    assert_eq!(late["status"], "collecting");
    captures.captures.get_mut(second).unwrap().deadline = Instant::now();
    assert!(captures.collect(&store, &cfg, &shared).is_empty());
    let (ended, _) = captures.get(second, &mcp, read(0), false, &shared).unwrap();
    assert_eq!(ended["status"], "duration_elapsed");
    captures.captures.get_mut(second).unwrap().retain_until = Instant::now();
    captures.collect(&store, &cfg, &shared);
    assert!(captures.get(second, &mcp, read(0), false, &shared).is_err());
}
