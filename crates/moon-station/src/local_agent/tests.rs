//! Verify that the native reply cap preserves recoverable action results.

use super::{Delivery, REPLY_BYTES, Reply, read_call_reply, reply_bytes};
use serde_json::{Value, json};

/// A bounded encoding failure cannot turn a possibly dispatched apply into a pre-dispatch error.
#[test]
fn oversized_apply_preserves_the_original_handle_and_unknown_outcome() {
    let reply = Reply::Ok(json!({"result":"x".repeat(REPLY_BYTES)}));
    let bytes = reply_bytes(reply, Delivery::Apply("same-preview".into())).unwrap();
    let bounded: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(bounded["error"]["code"], "unknown");
    assert_eq!(bounded["error"]["operation_id"], "same-preview");
    assert!(bytes.len() < 1024);
}

/// Known partial outcomes stay visible even when the adjusted-field detail is too large to send.
#[test]
fn oversized_receipt_keeps_status_handle_and_each_strategy_outcome() {
    let receipt = json!({
        "operation_id":"same-preview","core":"79",
        "result":{
            "status":"unknown","execution_confirmed":false,"strategies":{"unknown":["41"],"adjusted":["42"]},
            "adjusted_details_omitted":1,"adjusted":[{"id":"42","kept_by_core":"x".repeat(REPLY_BYTES)}]
        }
    });
    let bytes = reply_bytes(Reply::Ok(receipt), Delivery::Observe).unwrap();
    let bounded: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(bounded["ok"]["operation_id"], "same-preview");
    assert_eq!(bounded["ok"]["result"]["status"], "unknown");
    assert_eq!(
        bounded["ok"]["result"]["strategies"],
        json!({"unknown":["41"],"adjusted":["42"]})
    );
    assert_eq!(bounded["ok"]["result"]["adjusted_details_omitted"], 2);
    assert_eq!(bounded["ok"]["details_omitted"], true);
    assert!(bytes.len() < 1024);
}

#[test]
fn frame_timeout_starts_only_after_the_first_reply_byte() {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let frame_timeout = Duration::from_millis(100);
    let (mut client, mut station) = UnixStream::pair().unwrap();
    let responding = std::thread::spawn(move || {
        std::thread::sleep(frame_timeout * 2);
        let body = br#"{"ok":{"phase":"done"}}"#;
        station
            .write_all(&(body.len() as u32).to_be_bytes())
            .unwrap();
        station.write_all(body).unwrap();
    });
    assert!(
        matches!(read_call_reply(&mut client, frame_timeout).unwrap(), Reply::Ok(value) if value["phase"] == "done")
    );
    responding.join().unwrap();

    for partial in [&[0_u8][..], &[0, 0, 0, 4, b'{'][..]] {
        let (mut client, mut station) = UnixStream::pair().unwrap();
        station.write_all(partial).unwrap();
        let result = read_call_reply(&mut client, frame_timeout);
        assert!(
            matches!(result, Err(error) if error.downcast_ref::<std::io::Error>().is_some_and(|error| matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)))
        );
    }
}

/// A retained receipt is scoped to the current immutable Unix binding.
#[test]
fn audit_receipt_requires_same_uid_and_core_and_live_binding() {
    use super::{ActionAccess, AuditEntry, Binding, Config, Journal, Scope};
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    let entry = |grant_id: &str, cores, operation: &str| AuditEntry {
        at_ms: 1,
        grant_id: grant_id.into(),
        action: "settings_patch".into(),
        cores,
        outcome: "confirmed".into(),
        operation: operation.into(),
        client_name: String::new(),
        subject: None,
        changes: Vec::new(),
        changes_omitted: 0,
        strategies: 0,
        order: None,
    };
    let binding = Binding {
        config: toml::from_str::<Config>(
            r#"
peer_uid = 997
access = [{core=79, scopes=["read","settings"]}, {core=81, scopes=["read","trading"]}]
"#,
        )
        .unwrap(),
        active: AtomicBool::new(true),
        audit: Some(Mutex::new(Journal {
            path: PathBuf::new(),
            entries: VecDeque::from([
                entry("unix:997", vec![79], "same"),
                entry("unix:997", vec![81], "second"),
                entry("unix:998", vec![81], "other-uid"),
                entry("unix:997", vec![80], "other-core"),
                entry("unix:997", vec![79, 80], "mixed-core"),
                entry("unix:997", vec![], "no-core"),
            ]),
        })),
    };
    assert_eq!(
        binding.operation_receipt("same").unwrap().unwrap().cores,
        vec![79]
    );
    assert_eq!(
        binding.operation_receipt("second").unwrap().unwrap().cores,
        vec![81]
    );
    for hidden in ["other-uid", "other-core", "mixed-core", "no-core"] {
        assert!(
            binding.operation_receipt(hidden).unwrap().is_none(),
            "{hidden}"
        );
    }
    assert!(binding.access(Scope::Read, &[79, 80]).is_err());
    assert!(binding.check(Scope::Settings, 79).is_ok());
    assert!(binding.check(Scope::Trading, 81).is_ok());
    assert!(binding.check(Scope::Trading, 79).is_err());
    assert!(binding.check(Scope::Settings, 81).is_err());
    binding.active.store(false, Ordering::Release);
    assert!(binding.operation_receipt("same").is_err());
}

/// Old config deserializes to the same binding as an explicit single grant.
#[test]
fn local_access_configuration_requires_unambiguous_scoped_core_ids() {
    use super::Config;

    let legacy: Config = toml::from_str(
        r#"
peer_uid = 997
core = 79
scopes = ["read"]
"#,
    )
    .unwrap();
    let single: Config = toml::from_str(
        r#"
peer_uid = 997
access = [{core=79, scopes=["read"]}]
"#,
    )
    .unwrap();
    assert_eq!(legacy, single);
    assert!(legacy.validate().is_ok());

    let parse = |entry| toml::from_str::<Config>(&format!("peer_uid = 997\n{entry}"));
    for invalid in [
        r#"access = []"#,
        r#"access = [{core=0, scopes=["read"]}]"#,
        r#"access = [{core=79, scopes=["trading"]}]"#,
        r#"access = [{core=79, scopes=["read"]}, {core=79, scopes=["read"]}]"#,
    ] {
        let config = parse(invalid).unwrap();
        assert!(config.validate().is_err(), "{invalid}");
    }
    for ambiguous in [
        r#"core = 79
scopes = ["read"]
access = [{core=79, scopes=["read"]}]"#,
        r#"access = [{core=79, scopes=["read"], unknown=true}]"#,
    ] {
        assert!(parse(ambiguous).is_err(), "{ambiguous}");
    }
}
