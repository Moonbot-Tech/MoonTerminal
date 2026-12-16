//! Exercise the real CLI and Station IPC using credential-free inactive cores.
#![cfg(target_os = "linux")]

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

#[path = "../../moon-ai/tests/support/strategy_preview.rs"]
mod strategy_preview;

const STATION: &str = env!("CARGO_BIN_EXE_moon-station");

/// Own a Station subprocess and its disposable directory without any live credentials.
struct Fixture {
    path: PathBuf,
    station: Option<Child>,
}

impl Fixture {
    /// Create independent scratch space so parallel tests cannot share Station files.
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("ms-agent-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self {
            path,
            station: None,
        }
    }

    /// Run Station with inactive cores and an operator-chosen binding for this test.
    fn start(&mut self, uid: u32, scopes: &str, large: bool) {
        let binding = format!("core = 79\nscopes = [{scopes}]");
        self.start_with_binding(uid, &binding, large);
    }

    fn start_with_binding(&mut self, uid: u32, binding: &str, large: bool) {
        let name = if large {
            "A".repeat(530_000)
        } else {
            "Fixture 79".into()
        };
        let cfg = format!(
            r#"
[update]
auto = false

[[core]]
uid = 79
name = "{name}"
active = false

[[core]]
uid = 80
name = "Fixture 80"
active = false

[[core]]
uid = 81
name = "Fixture 81"
active = false

[local_agent]
peer_uid = {uid}
{binding}
"#
        );
        std::fs::write(self.path.join("station.toml"), cfg).unwrap();
        let log = std::fs::File::create(self.path.join("station-fixture.log")).unwrap();
        self.station = Some(
            Command::new(STATION)
                .arg("--data")
                .arg(&self.path)
                .env_remove("CREDENTIALS_DIRECTORY")
                .env_remove("RUNTIME_DIRECTORY")
                .stdout(Stdio::from(log.try_clone().unwrap()))
                .stderr(Stdio::from(log))
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.socket().exists() {
            assert!(
                self.station.as_mut().unwrap().try_wait().unwrap().is_none(),
                "fixture station exited: {}",
                self.diagnostics()
            );
            assert!(
                Instant::now() < deadline,
                "fixture socket did not start: {}",
                self.diagnostics()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Keep client calls on the fixture socket instead of the default service endpoint.
    fn socket(&self) -> PathBuf {
        self.path.join("agent.sock")
    }

    /// Keep the child's startup output available in assertions after scratch cleanup.
    fn diagnostics(&self) -> String {
        std::fs::read_to_string(self.path.join("station-fixture.log")).unwrap_or_default()
    }

    /// The socket can serve requests before the report writer has created the replica tables.
    fn report_when_ready(&self, name: &str, args: &str) -> Value {
        let socket = self.socket();
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let output = agent(&socket, &["call", name, args]);
            if output.status.success() {
                return reply(output, true);
            }
            let result = reply(output, false);
            let error = &result["error"];
            let replica_starting = error["code"] == "operation_failed"
                && matches!(
                    error["message"].as_str(),
                    Some(
                        "report read failed: no such table: orders_rep"
                            | "report read failed: replica not ready"
                            | "report read failed: database is locked"
                    )
                );
            let readers_busy = error["code"] == "REPORT_READERS_BUSY" && error["retryable"] == true;
            assert!(
                (replica_starting || readers_busy) && Instant::now() < deadline,
                "fixture report did not become readable: {result}\n{}",
                self.diagnostics()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Fixture {
    /// Stop the fixture child before removing its private scratch data.
    fn drop(&mut self) {
        if let Some(child) = &mut self.station {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Exercise the real executable and capture its exit status and JSON output.
fn agent(socket: &Path, args: &[&str]) -> Output {
    Command::new(STATION)
        .arg("agent")
        .arg("--socket")
        .arg(socket)
        .args(args)
        .output()
        .unwrap()
}

/// Require both the expected process status and a structured response.
fn reply(output: Output, success: bool) -> Value {
    assert_eq!(
        output.status.success(),
        success,
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Call a named operation through the public CLI.
fn call(socket: &Path, name: &str, args: Value, success: bool) -> Value {
    reply(agent(socket, &["call", name, &args.to_string()]), success)
}

/// Write raw test payloads so malformed requests can bypass CLI validation.
fn send(stream: &mut UnixStream, body: &[u8]) {
    stream
        .write_all(&(body.len() as u32).to_be_bytes())
        .unwrap();
    stream.write_all(body).unwrap();
}

/// Read the raw length-framed handshake or reply.
fn receive(stream: &mut UnixStream) -> Vec<u8> {
    let mut len = [0; 4];
    stream.read_exact(&mut len).unwrap();
    let mut body = vec![0; u32::from_be_bytes(len) as usize];
    stream.read_exact(&mut body).unwrap();
    body
}

/// An authorized peer can discover and read its core, while out-of-scope requests never run.
#[test]
fn actual_station_read_only_identity_scopes_and_request_bounds() {
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return;
    }
    let mut fixture = Fixture::new();
    fixture.start(uid, "\"read\"", false);
    let socket = fixture.socket();
    let discovery = reply(agent(&socket, &["discover"]), true);
    assert_eq!(discovery["ok"]["core"], "79");
    assert_eq!(discovery["ok"]["scopes"], json!(["read"]));
    assert_eq!(discovery["ok"]["arguments_bytes"], 64 * 1024);
    assert_eq!(discovery["ok"]["request_bytes"], 128 * 1024);
    let names = discovery["ok"]["operations"].as_array().unwrap();
    for name in [
        "station_overview",
        "core_state",
        "strategy_list",
        "strategy_read",
        "strategy_schema",
        "reports_query",
        "reports_aggregate",
        "report_chart",
        "recorded_archive",
        "strategy_edit_history",
        "strategy_versions",
        "operation_get",
        "market_candles",
        "site_search",
        "site_read",
        "site_clip",
        "logs_start",
        "logs_get",
        "logs_stop",
        "events_read",
    ] {
        assert!(names.contains(&json!(name)), "missing {name}");
    }
    for name in ["action_preview", "action_apply"] {
        assert!(!names.contains(&json!(name)), "unexpected {name}");
    }
    let help = reply(agent(&socket, &["--help"]), true);
    assert!(help["ok"]["usage"].as_str().unwrap().contains("discover"));

    let describe = reply(agent(&socket, &["describe", "core_state"]), true);
    let sections = describe["ok"]["arguments"]["properties"]["section"]["enum"]
        .as_array()
        .unwrap();
    assert!(sections.contains(&json!("orders")));
    assert!(sections.contains(&json!("settings")));
    let forgotten = call(
        &socket,
        "operation_get",
        json!({"operation_id":"not-in-this-binding"}),
        true,
    );
    assert_eq!(forgotten["ok"]["result"]["status"], "unknown");
    let events = call(&socket, "events_read", json!({}), true);
    assert_eq!(events["ok"]["events"], json!([]));

    let overview = call(&socket, "station_overview", json!({}), true);
    assert_eq!(overview["ok"]["cores"].as_array().unwrap().len(), 1);
    assert_eq!(overview["ok"]["cores"][0]["name"], "Fixture 79");
    assert_eq!(overview["ok"]["cores"][0]["stale"], true);

    for (name, args, expected) in [
        (
            "core_state",
            json!({"core":"80","section":"status"}),
            "permission_denied",
        ),
        (
            "reports_query",
            json!({"filter":{"cores":["79","80"],"from_ms":1,"to_ms":1000}}),
            "permission_denied",
        ),
        (
            "core_state",
            json!({"core":79,"section":"status"}),
            "invalid_arguments",
        ),
        (
            "logs_start",
            json!({"cores":["79","80"],"seconds":5}),
            "permission_denied",
        ),
        (
            "report_chart",
            json!({"core":"80","report_uid":"-5"}),
            "permission_denied",
        ),
        (
            "action_preview",
            json!({"core":"79","action":{"kind":"order_cancel","uid":"5"}}),
            "permission_denied",
        ),
        (
            "action_apply",
            json!({"preview_id":"known-only-to-test"}),
            "permission_denied",
        ),
    ] {
        assert_eq!(call(&socket, name, args, false)["error"]["code"], expected);
    }
    // A what-if variant can contain a core selector independently of its baseline filter.
    // Both adapters must reject a foreign value even though the evaluator ignores it.
    for variant in [json!({"cores":["80"]}), json!({"cores":["79","80"]})] {
        let result = call(
            &socket,
            "reports_whatif",
            json!({"filter":{"cores":["79"],"from_ms":1,"to_ms":1000},"variant":variant}),
            false,
        );
        assert_eq!(result["error"]["code"], "permission_denied");
    }
    for variant in [json!({"cores":["79"]}), json!({"cores":[]})] {
        let result = fixture.report_when_ready(
            "reports_whatif",
            &json!({"filter":{"cores":["79"],"from_ms":1,"to_ms":1000},"variant":variant})
                .to_string(),
        );
        assert!(result["ok"]["replica_observation"].is_object());
    }
    for raw in [Some(br#"{"mcp":{"action":"status"}}"#.as_slice()), None] {
        let mut stream = UnixStream::connect(&socket).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let hello: Value = serde_json::from_slice(&receive(&mut stream)).unwrap();
        assert_eq!(hello["ok"]["protocol"], 1);
        if let Some(body) = raw {
            send(&mut stream, body);
        } else {
            stream
                .write_all(&(128 * 1024 + 1_u32).to_be_bytes())
                .unwrap();
        }
        let result: Value = serde_json::from_slice(&receive(&mut stream)).unwrap();
        assert_eq!(result["error"]["code"], "invalid_request");
    }
    let mut stream = UnixStream::connect(&socket).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let _: Value = serde_json::from_slice(&receive(&mut stream)).unwrap();
    let mut boundary = br#"{"op":"discover"}"#.to_vec();
    boundary.resize(128 * 1024, b' ');
    send(&mut stream, &boundary);
    let result: Value = serde_json::from_slice(&receive(&mut stream)).unwrap();
    assert_eq!(result["ok"]["core"], "79");
}

/// The CLI's larger byte envelope leaves the same compact tool-argument limit as MCP.
#[test]
fn actual_station_applies_the_shared_tool_argument_limit() {
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return;
    }
    let mut fixture = Fixture::new();
    fixture.start(uid, r#""read", "strategies""#, false);
    let socket = fixture.socket();
    let cap = 64 * 1024;
    for size in [65_460, cap] {
        let preview = strategy_preview::at_size("79", size);
        let result = call(&socket, "action_preview", preview, false);
        assert_eq!(result["error"]["message"], "core is not connected");
    }
    for (name, arguments) in [
        ("action_preview", strategy_preview::at_size("79", cap + 1)),
        (
            "action_apply",
            json!({"preview_id":"original", "extra":"Q".repeat(cap)}),
        ),
    ] {
        let result = call(&socket, name, arguments, false);
        assert_eq!(result["error"]["code"], "invalid_arguments");
        assert!(
            result["error"]["message"]
                .as_str()
                .unwrap()
                .contains("65536 bytes of compact JSON")
        );
        assert!(result["error"].get("operation_id").is_none());
    }
}

/// Check reply size and kernel peer authorization through the real socket.
#[test]
fn actual_station_replies_are_bounded_and_wrong_peer_is_refused() {
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return;
    }
    let mut denied = Fixture::new();
    denied.start(uid + 1, "\"read\"", false);
    assert_eq!(
        reply(agent(&denied.socket(), &["discover"]), false)["error"]["code"],
        "permission_denied"
    );

    let mut large = Fixture::new();
    large.start(uid, "\"read\"", true);
    let output = agent(&large.socket(), &["call", "station_overview", "{}"]);
    assert!(output.stdout.len() < 512);
    assert_eq!(reply(output, false)["error"]["code"], "response_too_large");
}

/// A lost reply keeps the original handle and leaves the apply outcome unknown.
#[test]
fn actual_cli_does_not_infer_effect_when_apply_response_is_lost() {
    let fixture = Fixture::new();
    let socket = fixture.socket();
    let listener = UnixListener::bind(&socket).unwrap();
    let serving = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        send(&mut stream, br#"{"ok":{"protocol":1}}"#);
        let request: Value = serde_json::from_slice(&receive(&mut stream)).unwrap();
        assert_eq!(request["arguments"]["preview_id"], "preserved-id");
    });
    let outcome = call(
        &socket,
        "action_apply",
        json!({"preview_id":"preserved-id"}),
        false,
    );
    serving.join().unwrap();
    assert_eq!(outcome["error"]["code"], "unknown");
    assert_eq!(outcome["error"]["operation_id"], "preserved-id");
}

/// A mutation scope does not bypass the action's own capability or live-core checks.
#[test]
fn actual_station_checks_explicit_action_scope_and_disconnected_core() {
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return;
    }
    let mut fixture = Fixture::new();
    fixture.start(uid, "\"read\", \"trading\"", false);
    let socket = fixture.socket();
    let discovery = reply(agent(&socket, &["discover"]), true);
    assert_eq!(discovery["ok"]["scopes"], json!(["read", "trading"]));
    assert!(
        discovery["ok"]["operations"]
            .as_array()
            .unwrap()
            .contains(&json!("action_preview"))
    );
    let forbidden = call(
        &socket,
        "action_preview",
        json!({"core":"79","action":{"kind":"strategy_delete","id":"5"}}),
        false,
    );
    assert_eq!(forbidden["error"]["code"], "permission_denied");
    let down = call(
        &socket,
        "action_preview",
        json!({"core":"79","action":{"kind":"order_cancel","uid":"5"}}),
        false,
    );
    assert_eq!(down["error"]["code"], "operation_failed");
    assert_eq!(down["error"]["message"], "core is not connected");
    let unknown = call(
        &socket,
        "operation_get",
        json!({"operation_id":"not-in-this-binding"}),
        true,
    );
    assert_eq!(unknown["ok"]["result"]["status"], "unknown");
    let missing = call(
        &socket,
        "action_apply",
        json!({"preview_id":"fabricated"}),
        false,
    );
    assert!(
        missing["error"]["message"]
            .as_str()
            .unwrap()
            .contains("not found")
    );
    assert!(
        !fixture.path.join("local-agent/audit.json").exists(),
        "no action was admitted"
    );
}

/// Stock removal may leave the agent stanza behind. Reload must revoke the running binding.
#[test]
fn actual_station_reload_revokes_binding_when_its_core_is_removed() {
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return;
    }
    let mut fixture = Fixture::new();
    fixture.start(uid, "\"read\"", false);
    let socket = fixture.socket();
    assert_eq!(
        reply(agent(&socket, &["discover"]), true)["ok"]["core"],
        "79"
    );
    let config = fixture.path.join("station.toml");
    let current = std::fs::read_to_string(&config).unwrap();
    let changed = current.replace(
        "[[core]]\nuid = 79\nname = \"Fixture 79\"\nactive = false\n",
        "",
    );
    assert_ne!(changed, current);
    let updated = config.with_extension("reload");
    std::fs::write(&updated, changed).unwrap();
    std::fs::rename(updated, config).unwrap();
    let process = fixture.station.as_mut().unwrap();
    assert_eq!(unsafe { libc::kill(process.id() as i32, libc::SIGHUP) }, 0);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let outcome = agent(&socket, &["discover"]);
        if !outcome.status.success() {
            assert_eq!(reply(outcome, false)["error"]["code"], "permission_denied");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "removed core still had agent access after reload"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(process.try_wait().unwrap().is_none());
}

/// Discover independent scopes and preserve the original core on historical receipts.
#[test]
fn actual_station_routes_two_scoped_cores_and_refuses_an_unlisted_core() {
    use std::os::unix::fs::DirBuilderExt;

    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return;
    }
    let mut fixture = Fixture::new();
    let audit_dir = fixture.path.join("local-agent");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&audit_dir)
        .unwrap();
    let audit = [
        (79, "for-79", uid),
        (81, "for-81", uid),
        (80, "for-80", uid),
        (81, "foreign", uid + 1),
    ]
    .map(|(core, operation, peer)| {
        json!({
            "at_ms":1, "grant_id":format!("unix:{peer}"), "action":"trading",
            "cores":[core], "outcome":"confirmed", "operation":operation
        })
    });
    std::fs::write(
        audit_dir.join("audit.json"),
        serde_json::to_vec(&audit).unwrap(),
    )
    .unwrap();
    fixture.start_with_binding(
        uid,
        r#"
[[local_agent.access]]
core = 79
scopes = ["read","trading"]

[[local_agent.access]]
core = 81
scopes = ["read","settings"]
"#,
        false,
    );
    let socket = fixture.socket();
    let discovery = reply(agent(&socket, &["discover"]), true);
    assert_eq!(
        discovery["ok"]["access"],
        json!([
            {"core":"79","scopes":["read","trading"]},
            {"core":"81","scopes":["read","settings"]}
        ])
    );
    assert!(discovery["ok"].get("core").is_none());
    let overview = call(&socket, "station_overview", json!({}), true);
    let cores = overview["ok"]["cores"].as_array().unwrap();
    assert_eq!(cores.len(), 2);
    for (core, section, scopes, action) in [
        (
            "79",
            "status",
            json!(["read", "trading"]),
            json!({"kind":"trading","running":true}),
        ),
        (
            "81",
            "status",
            json!(["read", "settings"]),
            json!({"kind":"settings_patch","fields":{"sample":true}}),
        ),
    ] {
        let row = cores.iter().find(|row| row["core"] == core).unwrap();
        assert_eq!(row["permissions"], scopes);
        let state = call(
            &socket,
            "core_state",
            json!({"core":core,"section":section}),
            true,
        );
        assert_eq!(state["ok"]["core"], core);
        assert_eq!(state["ok"]["connection"], "unavailable");
        assert_eq!(state["ok"]["stale"], true);
        let preview = call(
            &socket,
            "action_preview",
            json!({"core":core,"action":action}),
            false,
        );
        assert_eq!(preview["error"]["code"], "operation_failed");
        assert_eq!(preview["error"]["message"], "core is not connected");
    }
    for (name, args) in [
        ("core_state", json!({"core":"80","section":"status"})),
        (
            "strategy_compare",
            json!({"strategy_name":"fixture","cores":["79","80"]}),
        ),
        (
            "reports_query",
            json!({"filter":{"cores":["81","80"],"from_ms":1,"to_ms":1000}}),
        ),
        (
            "reports_whatif",
            json!({"filter":{"cores":["81"],"from_ms":1,"to_ms":1000},"variant":{"cores":["80"]}}),
        ),
        (
            "action_preview",
            json!({"core":"80","action":{"kind":"trading","running":true}}),
        ),
        (
            "action_preview",
            json!({"core":"81","action":{"kind":"trading","running":true}}),
        ),
        (
            "action_preview",
            json!({"core":"79","action":{"kind":"settings_patch","fields":{"sample":true}}}),
        ),
    ] {
        let denied = call(&socket, name, args, false);
        assert_eq!(
            denied["error"]["code"], "permission_denied",
            "{name}: {denied}"
        );
    }
    let comparison = call(
        &socket,
        "strategy_compare",
        json!({"strategy_name":"fixture"}),
        true,
    );
    for core in ["79", "81"] {
        assert_eq!(comparison["ok"]["coverage"][core]["status"], "unavailable");
    }
    assert!(comparison["ok"]["coverage"].get("80").is_none());
    for (operation, core) in [("for-79", "79"), ("for-81", "81")] {
        let receipt = call(
            &socket,
            "operation_get",
            json!({"operation_id":operation}),
            true,
        );
        assert_eq!(receipt["ok"]["cores"], json!([core]));
        assert_eq!(receipt["ok"]["receipt_source"], "bounded_station_audit");
        assert_eq!(receipt["ok"]["result"]["status"], "confirmed");
    }
    for operation in ["for-80", "foreign"] {
        let receipt = call(
            &socket,
            "operation_get",
            json!({"operation_id":operation}),
            true,
        );
        assert_eq!(receipt["ok"]["receipt_source"], "unavailable");
        assert_eq!(receipt["ok"]["result"]["status"], "unknown");
    }

    let mut original = fixture.station.take().unwrap();
    original.kill().unwrap();
    original.wait().unwrap();
    std::fs::remove_file(&socket).unwrap();
    let audit_file = audit_dir.join("audit.json");
    let mut audit = audit.to_vec();
    audit.push(
        json!({"at_ms":2,"grant_id":format!("unix:{uid}"),"action":"trading",
        "cores":[79],"outcome":"submitted","operation":"interrupted"}),
    );
    let original_bytes = serde_json::to_vec(&audit).unwrap();
    std::fs::write(&audit_file, &original_bytes).unwrap();
    fixture.start(uid, r#""read""#, false);
    let read = |operation| {
        call(
            &socket,
            "operation_get",
            json!({"operation_id":operation}),
            true,
        )
    };
    assert_eq!(read("for-79")["ok"]["result"]["status"], "confirmed");
    assert_eq!(read("interrupted")["ok"]["result"]["status"], "unknown");
    assert_eq!(
        read("interrupted")["ok"]["receipt_source"],
        "bounded_station_audit"
    );
    for hidden in ["for-80", "for-81", "foreign"] {
        assert_eq!(read(hidden)["ok"]["receipt_source"], "unavailable");
    }
    assert_eq!(std::fs::read(audit_file).unwrap(), original_bytes);
}

/// JSON Schema's integral numeric spellings resolve to the same native query and core scope.
#[test]
fn actual_station_accepts_integral_report_numbers_and_rejects_trace_limit() {
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return;
    }
    let mut fixture = Fixture::new();
    fixture.start(uid, r#""read""#, false);
    let args = |number| {
        format!(
            r#"{{"filter":{{"from_ms":{number},"to_ms":1000,"hold_ms_min":{number}}},"limit":{number},"offset":{number}}}"#
        )
    };
    let baseline = fixture.report_when_ready("reports_query", &args("1"));
    for spelling in ["1.0", "1e0"] {
        let actual = fixture.report_when_ready("reports_query", &args(spelling));
        for key in ["rows", "columns", "next_offset", "next_page", "coverage"] {
            assert_eq!(baseline["ok"][key], actual["ok"][key], "{spelling}: {key}");
        }
    }
    for spelling in ["1.5", "-1", "1001", "1e30"] {
        let bad = agent(
            &fixture.socket(),
            &["call", "reports_query", &args(spelling)],
        );
        assert_eq!(reply(bad, false)["error"]["code"], "invalid_arguments");
    }

    let schema = reply(
        agent(&fixture.socket(), &["describe", "recorded_archive"]),
        true,
    );
    assert_eq!(
        schema["ok"]["arguments"]["oneOf"].as_array().unwrap().len(),
        3
    );
    let error = call(
        &fixture.socket(),
        "recorded_archive",
        json!({"core":"79","source":"traces","report_uid":"33","limit":1}),
        false,
    );
    assert_eq!(error["error"]["code"], "invalid_arguments");
}

/// One MCP client keeps its adapter while the Station is down, starts, and is started anew.
#[test]
fn actual_mcp_client_outlives_the_station_it_reads() {
    use std::io::BufRead;

    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return;
    }
    let mut fixture = Fixture::new();
    let mut adapter = Command::new(STATION)
        .arg("mcp-stdio")
        .arg("--socket")
        .arg(fixture.socket())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = adapter.stdin.take().unwrap();
    let mut stdout = std::io::BufReader::new(adapter.stdout.take().unwrap()).lines();
    let mut heard = move || -> Value {
        serde_json::from_str(&stdout.next().expect("stdout open").unwrap()).unwrap()
    };
    let mut say = |id: u64, method: &str, params: Value| {
        let message = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        writeln!(stdin, "{message}").unwrap();
    };
    let overview = json!({"name":"station_overview","arguments":{}});

    say(
        0,
        "initialize",
        json!({"protocolVersion":"2025-11-25","capabilities":{},
            "clientInfo":{"name":"claude-code","version":"1"}}),
    );
    let greeted = heard();
    assert_eq!(
        greeted["result"]["capabilities"]["tools"]["listChanged"],
        true
    );
    say(1, "tools/list", json!({}));
    let refused = heard();
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("MoonStation does not answer")
    );

    fixture.start(uid, r#""read""#, false);
    assert_eq!(heard()["method"], "notifications/tools/list_changed");
    assert_eq!(heard()["method"], "notifications/resources/list_changed");
    say(2, "tools/list", json!({}));
    let listed = heard();
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|tool| tool["name"] == "station_overview"));
    assert!(!tools.iter().any(|tool| tool["name"] == "action_apply"));
    say(3, "tools/call", overview.clone());
    let read = heard();
    let cores = &read["result"]["structuredContent"]["cores"];
    assert_eq!(cores[0]["name"], "Fixture 79");
    assert!(cores[1].is_null(), "the one core of this user");

    let mut station = fixture.station.take().unwrap();
    assert_eq!(unsafe { libc::kill(station.id() as i32, libc::SIGTERM) }, 0);
    assert!(station.wait().unwrap().success());
    assert!(
        !fixture.socket().exists(),
        "a stopped Station leaves no socket"
    );
    fixture.start(uid, r#""read""#, false);
    say(4, "tools/call", overview);
    assert_eq!(
        heard()["result"]["structuredContent"]["cores"][0]["name"],
        "Fixture 79"
    );
    drop(stdin);
    assert!(adapter.wait().unwrap().success());
    assert!(
        fixture
            .station
            .as_mut()
            .unwrap()
            .try_wait()
            .unwrap()
            .is_none()
    );
}
