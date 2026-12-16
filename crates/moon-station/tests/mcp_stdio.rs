//! The local channel's clients as the programs they are: `moon-station mcp-stdio`, started the way
//! an AI client starts it, and `moon-station agent`, both against a host played in this process.
//!
//! What the messages hold is tested where they are made (`moon-ai`, `mcp/local/tests.rs`); here it
//! is what only a process has: the bytes on its stdout and stderr, its stdin closing, its exit.

use std::io::{BufRead, BufReader, Lines, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use moon_ai::mcp::local::{LocalServer, Peer};
use moon_ai::mcp::test_support::{HeldOwner, read_access};
use moon_core::station_api::mcp::Scope;
use serde_json::{Value, json};

const STATION: &str = env!("CARGO_BIN_EXE_moon-station");
const CORE: u64 = 79;

/// A channel name of one test's own, with the directory a Unix socket needs.
struct Endpoint(PathBuf);

impl Endpoint {
    fn new(test: &str) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let name = format!("{test}-{}-{}", std::process::id(), now.subsec_nanos());
        #[cfg(windows)]
        return Self(PathBuf::from(format!(r"\\.\pipe\moon-station-test-{name}")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            // Under /tmp: a socket path must fit 104 bytes on macOS.
            let dir = Path::new("/tmp").join(format!("ms-{name}"));
            std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
            Self(dir.join("agent.sock"))
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        #[cfg(unix)]
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}

/// Open the channel to this user, reading one core. Every queued call is answered with the name of
/// the tool and what it was asked, so a message mangled on its way is seen in its answer.
fn host(endpoint: &Path) -> LocalServer {
    let owner = HeldOwner::start();
    let client = owner.client();
    std::thread::spawn(move || {
        loop {
            let call = owner.next(Duration::from_secs(3600));
            let core = call.arguments()["core"].as_str().unwrap().parse().unwrap();
            match call.check(Scope::Read, &[core]) {
                Ok(()) => {
                    let answer = json!({"tool":call.name(),"asked":call.arguments(),
                        "connection":"Ready","name":"Тестовое ядро «79»"});
                    call.answer(core, answer)
                }
                Err(refusal) => call.refuse(refusal),
            };
        }
    });
    let peer = Peer::current().unwrap();
    let access = read_access(CORE, peer.identity());
    LocalServer::start(endpoint, peer, access, client).unwrap()
}

/// One AI client and the adapter it started.
struct Client {
    process: Child,
    stdin: Option<ChildStdin>,
    stdout: Lines<BufReader<ChildStdout>>,
}

impl Client {
    fn start(endpoint: &Path) -> Self {
        let mut process = Command::new(STATION)
            .arg("mcp-stdio")
            .arg("--socket")
            .arg(endpoint)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            stdin: process.stdin.take(),
            stdout: BufReader::new(process.stdout.take().unwrap()).lines(),
            process,
        }
    }

    fn ask(&mut self, message: &Value) -> Value {
        writeln!(self.stdin.as_ref().unwrap(), "{message}").unwrap();
        let line = self.stdout.next().expect("stdout open").unwrap();
        serde_json::from_str(&line).expect("nothing but JSON on stdout")
    }

    /// Close stdin, and give what the adapter said on stderr once it ended by itself.
    fn close(mut self) -> String {
        drop(self.stdin.take());
        let mut stderr = String::new();
        let mut pipe = self.process.stderr.take().unwrap();
        pipe.read_to_string(&mut stderr).unwrap();
        assert!(self.process.wait().unwrap().success());
        assert!(self.stdout.next().is_none(), "nothing left on stdout");
        stderr
    }
}

fn read_core(id: Value, note: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"core_state",
        "arguments":{"core":"79","section":"orders","order_uid":note}}})
}

/// Two clients on one host: each is answered in full UTF-8, and one leaving ends only its adapter.
#[test]
fn an_ai_client_reads_a_core_through_the_program_it_starts() {
    let endpoint = Endpoint::new("read");
    let host = host(&endpoint.0);
    let (mut leaving, mut staying) = (Client::start(&endpoint.0), Client::start(&endpoint.0));
    for (client, name) in [(&mut leaving, "claude-code"), (&mut staying, "claude-ai")] {
        let greeted = client.ask(
            &json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
            "protocolVersion":"2025-11-25","capabilities":{},
            "clientInfo":{"name":name,"version":"1"}}}),
        );
        let tools = &greeted["result"]["capabilities"]["tools"];
        assert_eq!(tools, &json!({}), "the host's own answer");
        let read = client.ask(&read_core(json!("строка-1"), "7"));
        assert_eq!(read["id"], "строка-1");
        let answer = &read["result"]["structuredContent"];
        assert_eq!(answer["tool"], "core_state");
        assert_eq!(answer["asked"]["order_uid"], "7");
        assert_eq!(answer["name"], "Тестовое ядро «79»");
    }
    let seen = host.clients();
    let names: Vec<_> = seen.iter().map(|client| client.name.as_str()).collect();
    assert_eq!(names, ["claude-ai", "claude-code"]);
    assert!(seen.iter().all(|client| client.read_ms.is_some()));

    assert_eq!(leaving.close(), "");
    assert_eq!(staying.ask(&read_core(json!(2), "8"))["id"], 2);
    drop(host);
    let away = staying.ask(&read_core(json!(3), "private-argument"));
    let text = away["error"]["message"].as_str().unwrap();
    assert!(text.starts_with("MoonStation does not answer"), "{text}");
    let stderr = staying.close();
    assert!(stderr.starts_with("mcp-stdio: tools/call: "), "{stderr}");
    assert!(
        !stderr.contains("private-argument") && !stderr.contains("core_state"),
        "what was asked stays out of the log: {stderr}"
    );
}

/// `agent call NAME -` answers exactly as the same arguments given on the command line.
#[test]
fn the_command_line_takes_its_arguments_from_stdin() {
    let endpoint = Endpoint::new("cli");
    let _host = host(&endpoint.0);
    let agent = |args: &[&str], stdin: &[u8]| -> Output {
        let mut process = Command::new(STATION)
            .args(["agent", "--socket"])
            .arg(&endpoint.0)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // A run that takes no arguments from stdin may be gone before it is written.
        let _ = process.stdin.take().unwrap().write_all(stdin);
        process.wait_with_output().unwrap()
    };
    let json = r#"{"core":"79","section":"status"}"#;
    let given = agent(&["call", "core_state", json], b"");
    assert!(given.status.success());
    let reply: Value = serde_json::from_slice(&given.stdout).unwrap();
    assert_eq!(reply["ok"]["asked"]["section"], "status");
    for piped in [format!("{json}\r\n"), format!("\u{feff}{json}\r\n")] {
        let read = agent(&["call", "core_state", "-"], piped.as_bytes());
        assert_eq!(
            (read.status, read.stdout),
            (given.status, given.stdout.clone())
        );
    }
    for (args, stdin, code) in [
        (
            &["call", "core_state", "-"][..],
            "{core:79}",
            "invalid_arguments",
        ),
        (&["call", "core_state"][..], json, "usage"),
        (&["call", "core_state", "-", "-"][..], json, "usage"),
    ] {
        let refused = agent(args, stdin.as_bytes());
        assert_eq!(refused.status.code(), Some(1));
        let reply: Value = serde_json::from_slice(&refused.stdout).unwrap();
        assert_eq!(reply["error"]["code"], code, "{args:?}");
    }
}

/// Not a test: a host for trying a real AI client by hand, open until killed. It answers for one
/// invented core and reaches no real one. Run with the channel's name in `MOON_AI_TEST_ENDPOINT`:
/// `cargo test -p moon-station --test mcp_stdio serve_a_test_host -- --ignored`, then point the
/// client at `moon-station mcp-stdio --socket NAME`.
#[test]
#[ignore = "serves until killed"]
fn serve_a_test_host() {
    let endpoint = std::env::var_os("MOON_AI_TEST_ENDPOINT").expect("MOON_AI_TEST_ENDPOINT");
    let host = host(Path::new(&endpoint));
    let mut shown = Vec::new();
    loop {
        let seen = host.clients();
        if seen != shown {
            eprintln!("clients: {seen:?}");
            shown = seen;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}
