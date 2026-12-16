//! The Station's binding to one Unix user, and that user's requests through the real socket.

use serde_json::{Value, json};

/// A retained receipt is scoped to the current immutable Unix binding.
#[test]
fn audit_receipt_requires_same_uid_and_core_and_live_binding() {
    use super::{ActionAccess, AuditEntry, Binding, Config, Journal, LocalAccess, Scope};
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

/// A pending selected-book read uses the real Unix frame and queued dispatch path. A controlled
/// owner response holds it open until another socket's cancellation reaches that same owner.
#[test]
fn native_book_wait_leaves_status_and_cancel_independent() {
    use super::{LocalAgent, Scope};
    use moon_ai::mcp::test_support::HeldOwner;
    use std::io::{Read, Write};
    use std::os::unix::fs::DirBuilderExt;
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::time::Duration;
    use tokio::sync::oneshot;

    const BOOK: &str = "market_book_observe";
    const LIMIT: Duration = Duration::from_secs(2);
    fn read(stream: &mut UnixStream) -> Value {
        crate::api::read_frame_with_limit(stream, 256 * 1024).unwrap()
    }
    fn connect(path: &Path) -> UnixStream {
        let stream = UnixStream::connect(path).unwrap();
        stream.set_read_timeout(Some(LIMIT)).unwrap();
        stream.set_write_timeout(Some(LIMIT)).unwrap();
        stream
    }
    fn request(path: &Path, name: &str, arguments: Value) -> UnixStream {
        let mut stream = connect(path);
        assert_eq!(read(&mut stream)["ok"]["protocol"], 1);
        let message =
            serde_json::to_vec(&json!({"op":"call","name":name,"arguments":arguments})).unwrap();
        stream
            .write_all(&(message.len() as u32).to_be_bytes())
            .unwrap();
        stream.write_all(&message).unwrap();
        stream
    }

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir(&self.0);
        }
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch =
        Scratch(PathBuf::from("/tmp").join(format!("m77-{}-{nonce}", std::process::id())));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&scratch.0)
        .unwrap();
    let socket = scratch
        .0
        .join(moon_core::config::paths::STATION_LOCAL_AGENT_SOCKET_FILE);
    let config =
        |uid| toml::from_str(&format!("peer_uid={uid}\ncore=78\nscopes=['read']")).unwrap();
    let uid = unsafe { libc::geteuid() };
    let owner = HeldOwner::start();
    let server = LocalAgent::start(config(uid), &scratch.0, owner.client()).unwrap();

    let mut wait = request(
        &socket,
        BOOK,
        json!({"core":"78","observation_id":"lease","after":"1","wait_ms":5000}),
    );
    let pending = owner.next(LIMIT);
    assert_eq!(pending.name(), BOOK);
    assert_eq!(pending.arguments()["after"], "1");
    assert!(pending.check(Scope::Read, &[78]).is_ok());
    let (ended, complete) = oneshot::channel();
    assert!(pending.answer_later(78, async move {
        complete.await?;
        Ok(json!({"status":"cancelled"}))
    }));

    let mut status = request(
        &socket,
        "core_state",
        json!({"core":"78","section":"status"}),
    );
    let status_call = owner.next(LIMIT);
    assert_eq!(status_call.name(), "core_state");
    assert!(status_call.check(Scope::Read, &[78]).is_ok());
    assert!(status_call.answer(78, json!({"connection":"Ready"})));
    assert_eq!(read(&mut status)["ok"]["connection"], "Ready");

    let mut denied = request(
        &socket,
        "core_state",
        json!({"core":"80","section":"status"}),
    );
    let denied_call = owner.next(LIMIT);
    let refusal = denied_call.check(Scope::Read, &[80]).unwrap_err();
    assert!(denied_call.refuse(refusal));
    assert_eq!(read(&mut denied)["error"]["code"], "permission_denied");

    let mut cancel = request(
        &socket,
        BOOK,
        json!({"core":"78","observation_id":"lease","cancel":true}),
    );
    let cancel_call = owner.next(LIMIT);
    assert_eq!(cancel_call.arguments()["cancel"], true);
    assert!(cancel_call.check(Scope::Read, &[78]).is_ok());
    assert!(cancel_call.answer(78, json!({"status":"cancelled"})));
    ended.send(()).unwrap();
    assert_eq!(read(&mut cancel)["ok"]["status"], "cancelled");
    assert_eq!(read(&mut wait)["ok"]["status"], "cancelled");

    // A saved chart can complete after the old native execution timer while its producer ticket
    // is still making progress. Socket framing stays bounded once Station begins the reply.
    let mut chart = request(
        &socket,
        "report_chart",
        json!({"core":"78","report_uid":"33"}),
    );
    let queued = owner.next(LIMIT);
    let (complete, reading) = oneshot::channel();
    assert!(queued.answer_later(78, async move {
        reading.await?;
        Ok(json!({"status":"complete"}))
    }));
    std::thread::sleep(Duration::from_millis(10_100));
    complete.send(()).unwrap();
    assert_eq!(read(&mut chart)["ok"]["status"], "complete");

    let mut idle = connect(&socket);
    assert_eq!(read(&mut idle)["ok"]["protocol"], 1);
    drop(server);
    assert_eq!(idle.read(&mut [0]).unwrap(), 0);
    let _wrong_peer =
        LocalAgent::start(config(uid.wrapping_add(1)), &scratch.0, owner.client()).unwrap();
    assert_eq!(
        read(&mut connect(&socket))["error"]["code"],
        "permission_denied"
    );
    assert!(owner.is_idle());
}
