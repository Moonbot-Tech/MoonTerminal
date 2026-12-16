//! The local channel end to end in one process: the real transport of the system the tests run on,
//! the real MCP service, and a client's stdin and stdout held by the test.

use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use axum::body::Body;
use moon_core::station_api::mcp::{AdminRequest, AuditEntry, CoreAccess, Scope};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{
    AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, duplex,
};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::client::{exchange, read_reply, stdin_arguments};
use super::server::{Delivery, reply_bytes};
use super::stdio::Adapter;
use super::{
    LocalServer, MCP_REPLY_BYTES, Peer, Program, REPLY_BYTES, Reply, Request, platform, read_frame,
    write_frame,
};
use crate::mcp::local_fixture::read_access;
use crate::mcp::{
    ActionAccess, ActionIdentity, Call, Caller, LocalAccess, LocalClient, OwnerReply, Shared, auth,
    http,
};

/// Far past anything these tests wait for.
const LIMIT: Duration = Duration::from_secs(20);
const ABSENT: &str = "The fixture does not answer.";
const OUTDATED: &str = "Update the fixture.";
const ABOUT: &str = "This server is the fixture.";
const CORE: u64 = 79;

/// A channel name of this test's own, and the directory a Unix socket needs.
struct Endpoint(PathBuf);

impl Endpoint {
    fn new() -> Self {
        let name = auth::random().unwrap();
        #[cfg(windows)]
        return Self(PathBuf::from(format!(r"\\.\pipe\moon-ai-test-{name}")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            // Under /tmp: a socket path must fit 104 bytes on macOS.
            let dir = PathBuf::from("/tmp").join(format!("mai-{}", &name[..12]));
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

/// A host whose session owner answers every queued call with one value.
struct Host {
    server: LocalServer,
    shared: Arc<Shared>,
}

/// Serve `endpoint` to this user, reading one core.
fn host(endpoint: &Endpoint, answer: Value) -> Host {
    host_for(endpoint, Peer::current().unwrap(), answer)
}

fn host_for(endpoint: &Endpoint, peer: Peer, answer: Value) -> Host {
    let (shared, calls) =
        Shared::channel(String::new(), auth::Auth::inactive(), Default::default());
    own(shared.clone(), calls, answer);
    let access = read_access(CORE, peer.identity());
    let client = LocalClient(shared.clone());
    let server = LocalServer::start(&endpoint.0, peer, access, client).unwrap();
    Host { server, shared }
}

/// Play the session owner on a thread of its own, checking the caller as every tool does.
fn own(shared: Arc<Shared>, calls: mpsc::Receiver<Call>, answer: Value) {
    std::thread::spawn(move || {
        while let Ok(call) = calls.recv() {
            let core = call.arguments["core"].as_str().unwrap().parse().unwrap();
            let reply = call
                .who
                .check(&shared, Scope::Read, &[core])
                .map(|()| OwnerReply::for_core(core, answer.clone()));
            let _ = call.reply.send(reply);
        }
    });
}

/// What the adapter is told about the host of `endpoint`.
fn program(endpoint: &Endpoint) -> Program {
    Program {
        name: "fixture",
        endpoint: endpoint.0.clone(),
        absent: ABSENT,
        outdated: OUTDATED,
        about: ABOUT,
    }
}

/// One AI client: what it types into the adapter and reads from it.
struct Client {
    stdin: DuplexStream,
    stdout: Lines<BufReader<DuplexStream>>,
    adapter: JoinHandle<std::io::Result<()>>,
}

impl Client {
    fn start(endpoint: &Endpoint) -> Self {
        let (stdin, input) = duplex(1024);
        let (output, stdout) = duplex(1024);
        let adapter = Adapter::new(endpoint.0.clone(), &program(endpoint));
        Self {
            stdin,
            stdout: BufReader::new(stdout).lines(),
            adapter: tokio::spawn(
                async move { adapter.serve(BufReader::new(input), output).await },
            ),
        }
    }

    async fn say(&mut self, message: &Value) {
        self.line(message.to_string().as_bytes()).await;
    }

    async fn line(&mut self, raw: &[u8]) {
        self.stdin.write_all(raw).await.unwrap();
        self.stdin.write_all(b"\n").await.unwrap();
    }

    async fn heard(&mut self) -> Value {
        let line = tokio::time::timeout(LIMIT, self.stdout.next_line())
            .await
            .expect("an answer in time")
            .unwrap()
            .expect("stdout still open");
        serde_json::from_str(&line).unwrap()
    }

    async fn ask(&mut self, message: &Value) -> Value {
        self.say(message).await;
        self.heard().await
    }
}

fn initialize() -> Value {
    json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
        "protocolVersion":"2025-11-25","capabilities":{},
        "clientInfo":{"name":"claude-code","version":"2.1.332"}}})
}

fn plain(id: u64, method: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method})
}

fn call(id: impl Into<Value>, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id.into(),"method":"tools/call",
        "params":{"name":name,"arguments":arguments}})
}

fn status(id: impl Into<Value>) -> Value {
    call(id, "core_state", json!({"core":"79","section":"status"}))
}

/// The regression this guards is the adapter or the channel growing an answer of its own: every
/// message must come back as the very bytes the tunnel's service gives a caller of equal rights.
#[tokio::test]
async fn stdio_answers_are_the_bytes_of_the_in_process_service() {
    let endpoint = Endpoint::new();
    let answer = json!({"connection":"Ready","name":"Ядро «79»","path":"C:\\x \"y\"\n"});
    let host = host(&endpoint, answer);

    // The same service, asked as a paired ChatGPT account with read access to the same core.
    let store = std::env::temp_dir().join(format!("mai-{}.json", auth::random().unwrap()));
    let principal = {
        let mut auth = auth::Auth::open(store.clone()).unwrap();
        let now = auth::now();
        auth.admin(AdminRequest::SetEnabled { enabled: true }, &[CORE], now)
            .unwrap();
        let code = auth.tunnel_pairing("twin", now).unwrap();
        let access = vec![CoreAccess {
            core: CORE,
            scopes: vec![Scope::Read],
        }];
        auth.admin(AdminRequest::Approve { code, access }, &[CORE], now)
            .unwrap();
        let principal = auth.tunnel_caller("twin", now).unwrap();
        *host.shared.auth.lock().unwrap() = auth;
        principal
    };
    let service = http::in_process_service(host.shared.clone(), CancellationToken::new());

    let meta = json!({"io.modelcontextprotocol/protocolVersion":"2026-07-28",
        "io.modelcontextprotocol/clientInfo":{"name":"claude-code","version":"2.1.332"},
        "io.modelcontextprotocol/clientCapabilities":{}});
    let with_meta = |mut message: Value| {
        message["params"]["_meta"] = meta.clone();
        message
    };
    let messages = [
        initialize(),
        plain(1, "tools/list"),
        plain(2, "resources/list"),
        json!({"jsonrpc":"2.0","id":"a-3","method":"resources/read",
            "params":{"uri":"ui://moonstation/site-clip"}}),
        status("строка"),
        call(5, "core_state", json!({"core":"80","section":"status"})),
        call(6, "action_apply", json!({"preview_id":"p"})),
        call(7, "нет такого", json!({})),
        plain(8, "no/such"),
        plain(9, "ping"),
        // The protocol version that has no `initialize` and checks HTTP headers.
        with_meta(plain(10, "server/discover")),
        with_meta(plain(11, "tools/list")),
        with_meta(status(12)),
    ];
    let mut client = Client::start(&endpoint);
    for message in &messages {
        client.say(message).await;
        let heard = client.stdout.next_line().await.unwrap().unwrap();
        // What an HTTP client adds for that version, spelled out rather than shared.
        let params = &message["params"];
        let mut headers = Vec::new();
        if params["_meta"].is_object() {
            headers.push(("mcp-protocol-version", "2026-07-28"));
            headers.push(("mcp-method", message["method"].as_str().unwrap()));
            headers.extend(params["name"].as_str().map(|name| ("mcp-name", name)));
        }
        let headers = headers
            .into_iter()
            .map(|(name, value)| (name.parse().unwrap(), value.parse().unwrap()));
        let mut request = http::in_process_request(message, headers).unwrap();
        request.extensions_mut().insert(principal.clone());
        let body = Body::new(service.handle(request).await.into_body());
        let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        assert_eq!(heard, std::str::from_utf8(&body).unwrap(), "{message}");
        assert!(
            heard.contains(&message["id"].to_string()),
            "the caller's own id: {heard}"
        );
        // Not a refusal both sides happen to share.
        let expected = match message["id"].as_u64() {
            Some(1 | 11) => "station_overview",
            Some(10) => "supportedVersions",
            Some(12) => "Ready",
            _ => "",
        };
        assert!(heard.contains(expected), "{heard:.300}");
    }
    std::fs::remove_file(store).unwrap();
}

/// A tool result at the shared budget travels twice in one MCP answer, past the CLI's frame.
#[tokio::test]
async fn an_answer_at_the_tool_budget_fits_the_channel() {
    let endpoint = Endpoint::new();
    // Quotes double once more inside the text copy: the worst a result can grow.
    let name = "\"Ж".repeat((crate::mcp::RESPONSE_BUDGET - 64) / 4);
    let _host = host(&endpoint, json!({ "name": name }));
    let mut client = Client::start(&endpoint);
    let heard = client.ask(&status(1)).await;
    assert_eq!(heard["result"]["structuredContent"]["name"], name.as_str());
    let text = heard["result"]["content"][0]["text"].as_str().unwrap();
    let copy: Value = serde_json::from_str(text).unwrap();
    assert_eq!(copy["name"], name.as_str());
    assert!(heard.to_string().len() > 2 * REPLY_BYTES);
}

/// The host away at the start, back, gone and back again, under one client that never restarts.
#[tokio::test]
async fn a_client_outlives_its_host_and_learns_of_its_return() {
    let endpoint = Endpoint::new();
    let mut client = Client::start(&endpoint);
    // Claude Code's first message. Only a refusal sends it on to `initialize`.
    let probe = client.ask(&plain(9, "server/discover")).await;
    assert_eq!(probe["error"]["code"], -32603);
    let greeted = client.ask(&initialize()).await;
    let result = &greeted["result"];
    assert_eq!(result["protocolVersion"], "2025-11-25");
    assert_eq!(result["capabilities"]["tools"]["listChanged"], true);
    let instructions = result["instructions"].as_str().unwrap();
    assert!(instructions.contains(ABOUT) && instructions.contains("action_apply"));
    client
        .say(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
        .await;
    assert_eq!(client.ask(&plain(1, "ping")).await["result"], json!({}));
    let refused = client.ask(&plain(2, "tools/list")).await;
    assert_eq!(refused["id"], 2);
    let text = refused["error"]["message"].as_str().unwrap();
    assert!(
        text.starts_with(ABSENT) && text.contains("Nothing was sent"),
        "{text}"
    );
    // It goes on into a chat with a third party, and the channel's name says who the user is.
    let name = endpoint.0.file_name().unwrap().to_str().unwrap();
    assert!(!text.contains(name) && !text.contains("pipe"), "{text}");
    assert!(text.contains("nothing listens on it"), "{text}");

    let first = host(&endpoint, json!({"connection":"Ready"}));
    for list in ["tools", "resources"] {
        let method = format!("notifications/{list}/list_changed");
        assert_eq!(
            client.heard().await,
            json!({"jsonrpc":"2.0","method":method})
        );
    }
    let listed = client.ask(&plain(3, "tools/list")).await;
    assert!(!listed["result"]["tools"].as_array().unwrap().is_empty());
    assert!(client.ask(&status(4)).await["result"]["structuredContent"].is_object());
    drop(first);
    assert!(client.ask(&status(5)).await["error"].is_object());
    let _second = host(&endpoint, json!({"connection":"Again"}));
    // The call that failed is owed one more look at the lists; the next call need not wait for it.
    client.say(&status(6)).await;
    let heard = loop {
        let heard = client.heard().await;
        if heard["id"] == 6 {
            break heard;
        }
        assert!(heard["method"].is_string(), "{heard}");
    };
    assert_eq!(heard["result"]["structuredContent"]["connection"], "Again");
}

/// A host that greets, takes one request and does with it what the test says.
fn fake_host(endpoint: &Endpoint, reply: Option<Value>) -> JoinHandle<Value> {
    let peer = Peer::current().unwrap();
    let mut listener = platform::Listener::bind(&endpoint.0, &peer).unwrap();
    tokio::spawn(async move {
        let (mut stream, caller) = listener.accept().await.unwrap();
        assert_eq!(caller, Some(peer));
        let greeting = br#"{"ok":{"protocol":1}}"#;
        write_frame(&mut stream.0, greeting).await.unwrap();
        let request = read_frame(&mut stream.0, REPLY_BYTES).await.unwrap();
        if let Some(reply) = reply {
            let reply = reply.to_string();
            write_frame(&mut stream.0, reply.as_bytes()).await.unwrap();
            stream.finish().await;
        }
        serde_json::from_slice(&request).unwrap()
    })
}

/// An apply whose answer is lost is sent once, and comes back as unknown with the ID to observe.
#[tokio::test]
async fn a_lost_apply_is_unknown_and_never_repeated() {
    let endpoint = Endpoint::new();
    let mut client = Client::start(&endpoint);
    let host = fake_host(&endpoint, None);
    let apply = call(7, "action_apply", json!({"preview_id":"preserved"}));
    let heard = client.ask(&apply).await;
    assert_eq!(heard["id"], 7);
    assert_eq!(heard["result"]["isError"], true);
    let outcome = &heard["result"]["structuredContent"];
    assert_eq!(outcome["operation_id"], "preserved");
    assert_eq!(outcome["error_code"], "UNKNOWN");
    // One connection, carrying the message as it was: a second one would have found nobody, and
    // "nothing was sent" in place of this answer.
    assert_eq!(host.await.unwrap()["message"], apply);

    let host = fake_host(&endpoint, None);
    let heard = client.ask(&status(8)).await;
    let text = heard["error"]["message"].as_str().unwrap();
    assert!(text.contains("may have run"), "{text}");
    host.await.unwrap();
}

/// A station from before this operation rejects its name while reading the request. The text under
/// test is serde's, taken from the enum such a station has.
#[tokio::test]
async fn an_older_host_is_named_as_one_to_update() {
    #[derive(Debug, Deserialize)]
    #[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
    #[allow(dead_code)] // Only its refusal is read.
    enum Older {
        Discover,
        Describe { name: String },
        Call { name: String, arguments: Value },
    }
    let refusal = serde_json::from_str::<Older>(r#"{"op":"mcp","message":{}}"#)
        .unwrap_err()
        .to_string();
    let endpoint = Endpoint::new();
    let reply = json!({"error":{"code":"invalid_request","message":refusal}});
    let host = fake_host(&endpoint, Some(reply));
    let mut client = Client::start(&endpoint);
    let heard = client.ask(&plain(1, "tools/list")).await;
    assert_eq!(heard["error"]["message"], OUTDATED);
    host.await.unwrap();
}

/// Only the configured user is served; everyone else gets a refusal and no tool list.
#[cfg(unix)]
#[tokio::test]
async fn another_user_is_refused_before_anything_is_read() {
    let Peer::Unix(uid) = Peer::current().unwrap() else {
        unreachable!("a Unix user")
    };
    let endpoint = Endpoint::new();
    let _host = host_for(&endpoint, Peer::Unix(uid.wrapping_add(1)), json!({}));
    let reply = exchange::<Value>(&endpoint.0, &Request::Discover).await;
    assert!(matches!(reply, Ok(Reply::Error { code, .. }) if code == "permission_denied"));
    let heard = Client::start(&endpoint).ask(&plain(1, "tools/list")).await;
    let text = heard["error"]["message"].as_str().unwrap();
    assert!(text.contains("did not run"), "{text}");
}

/// What Windows itself holds a pipe to: its owner and the one user in its access list.
#[cfg(windows)]
#[tokio::test]
async fn a_pipe_is_opened_for_its_own_user_alone() {
    use super::client::Failure;

    // A pipe belongs to the user it admits, so this process opens none for another.
    let endpoint = Endpoint::new();
    let system = Peer::Windows("S-1-5-18".into());
    assert!(platform::Listener::bind(&endpoint.0, &system).is_err());

    // A name that is no pipe would open a file, or a pipe on another computer.
    for name in [
        r"\\.\pipe\",
        r"C:\agent.sock",
        r"\\server\pipe\moon",
        "/run/moon-station/agent.sock",
    ] {
        let Err(Failure::Unsent { message, .. }) =
            exchange::<Value>(name.as_ref(), &Request::Discover).await
        else {
            panic!("{name} was opened")
        };
        assert!(message.contains("not a pipe"), "{message}");
        assert!(!message.contains("moon"), "{message}");
        assert!(platform::Listener::bind(name.as_ref(), &Peer::current().unwrap()).is_err());
    }
}

/// A second host cannot take a name in use, and a closed one leaves it free at once.
///
/// The second one is refused inside a runtime, as every start here: one that ended a runtime of its
/// own on this thread would panic in place of the refusal.
#[tokio::test]
async fn the_endpoint_has_one_host_at_a_time() {
    let endpoint = Endpoint::new();
    let mut running = host(&endpoint, json!({}));
    for _ in 0..50 {
        assert!(second_host(&endpoint).is_err());
        drop(running);
        running = host(&endpoint, json!({}));
    }
}

/// A host on `endpoint`, where one may be running already.
fn second_host(endpoint: &Endpoint) -> anyhow::Result<LocalServer> {
    let (shared, _calls) =
        Shared::channel(String::new(), auth::Auth::inactive(), Default::default());
    let peer = Peer::current().unwrap();
    let access = read_access(CORE, peer.identity());
    LocalServer::start(&endpoint.0, peer, access, LocalClient(shared))
}

/// Regression target: an instance of the pipe that outlived its host, because of a client. The name
/// then stayed taken until that client left, or until the process ended.
#[tokio::test]
async fn no_client_holds_the_name_of_a_closed_host() {
    // Clients that connect while the host closes, and hold on to what they got.
    for _ in 0..20 {
        let endpoint = Endpoint::new();
        let first = host(&endpoint, json!({}));
        let (path, stop) = (endpoint.0.clone(), CancellationToken::new());
        let (stopping, (arrived, arrival)) = (stop.clone(), mpsc::channel());
        let arriving = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let mut held = Vec::new();
                while !stopping.is_cancelled() {
                    let connecting = platform::connect(&path);
                    let connected = tokio::time::timeout(Duration::from_millis(50), connecting);
                    if let Ok(Ok(stream)) = connected.await {
                        held.push(stream);
                        let _ = arrived.send(());
                    }
                }
            });
        });
        arrival.recv().unwrap();
        drop(first);
        second_host(&endpoint).expect("the name is free");
        stop.cancel();
        arriving.join().unwrap();
    }

    // A client that asked and reads nothing of a reply too long for the system to keep for it.
    let endpoint = Endpoint::new();
    let first = host(&endpoint, json!({"name":"x".repeat(REPLY_BYTES / 2)}));
    let mut stream = platform::connect(&endpoint.0).await.unwrap();
    read_frame(&mut stream, REPLY_BYTES).await.unwrap();
    let request = json!({"op":"call","name":"core_state",
        "arguments":{"core":"79","section":"status"}});
    write_frame(&mut stream, request.to_string().as_bytes())
        .await
        .unwrap();
    // Its length, so the rest is on its way.
    stream.read_u32().await.unwrap();
    drop(first);
    second_host(&endpoint).expect("the name is free");

    // One that was answered, by an owner that has kept the channel's runtime from its call.
    let endpoint = Endpoint::new();
    let (shared, calls) =
        Shared::channel(String::new(), auth::Auth::inactive(), Default::default());
    let peer = Peer::current().unwrap();
    let access = read_access(CORE, peer.identity());
    let first = LocalServer::start(&endpoint.0, peer, access, LocalClient(shared)).unwrap();
    let owner = std::thread::spawn(move || {
        let call = calls.recv().unwrap();
        let _ = call.reply.send(Ok(OwnerReply::for_core(CORE, json!({}))));
        call.runtime
    });
    let mut client = Client::start(&endpoint);
    client.ask(&status(1)).await;
    let _runtime = owner.join().unwrap();
    drop(first);
    second_host(&endpoint).expect("the name is free");
}

/// The page may say that Claude read a core only after a tool that reads cores succeeded for it.
#[tokio::test]
async fn the_host_knows_which_client_read_a_core() {
    let endpoint = Endpoint::new();
    let host = host(&endpoint, json!({"connection":"Ready"}));
    let mut client = Client::start(&endpoint);
    client.ask(&initialize()).await;
    for message in [
        plain(1, "tools/list"),
        call(2, "knowledge_search", json!({"query":"x"})),
        call(3, "core_state", json!({"core":"80","section":"status"})),
    ] {
        client.ask(&message).await;
        let seen = host.server.clients();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].name, "claude-code");
        assert_eq!(seen[0].read_ms, None, "{message} read no core");
    }
    client.ask(&status(4)).await;
    let read = host.server.clients()[0].clone();
    assert_eq!(read.read_ms, Some(read.seen_ms));

    // Names are the programs' own words: cut, and never more of them than a page can hold.
    for n in 0..12 {
        let mut hello = initialize();
        hello["params"]["clientInfo"]["name"] = json!(format!("{n:02}\n-{}", "x".repeat(500)));
        Client::start(&endpoint).ask(&hello).await;
    }
    let seen = host.server.clients();
    assert_eq!(seen.len(), 8);
    assert!(seen[0].name.starts_with("11-x"), "the latest first");
    assert!(seen.iter().all(|client| client.name.len() == 64));
}

/// What a client may type that is no message, between two that are.
#[tokio::test]
async fn a_bad_line_is_answered_and_the_next_one_still_served() {
    let endpoint = Endpoint::new();
    let _host = host(&endpoint, json!({}));
    let mut client = Client::start(&endpoint);
    let ping = plain(1, "ping");
    // An empty line, then a byte order mark and a Windows line end, as PowerShell pipes them.
    client.line(b"\r").await;
    client.line(format!("\u{feff}{ping}\r").as_bytes()).await;
    assert_eq!(client.heard().await["id"], 1);
    for (line, code) in [
        (b"{not json".to_vec(), -32700),
        (b"\xff\xfe{\0".to_vec(), -32700),
        (b"[]".to_vec(), -32600),
        (vec![b' '; 600 * 1024], -32600),
    ] {
        client.line(&line).await;
        let heard = client.heard().await;
        assert_eq!(heard["error"]["code"], code);
        assert_eq!(heard["id"], Value::Null);
    }
    // Too large for the host, but readable: the caller learns which request it was.
    let heard = client
        .ask(&call(
            2,
            "core_state",
            json!({"core":"x".repeat(140 * 1024)}),
        ))
        .await;
    assert_eq!(heard["id"], 2);
    assert_eq!(heard["error"]["code"], -32600);
    // With an id but no request in it: never a bare `null` line, and never without a reason.
    for odd in [
        json!({"jsonrpc":"2.0","id":3}),
        json!({"jsonrpc":"2.0","id":3,"result":{}}),
        json!({"jsonrpc":"2.0","id":1.5,"method":"notifications/initialized"}),
    ] {
        let heard = client.ask(&odd).await;
        let reason = heard["error"]["message"].as_str();
        assert!(reason.is_some_and(|reason| !reason.is_empty()), "{heard}");
    }
    assert_eq!(client.ask(&ping).await["id"], 1);
}

/// Closing one client's stdin ends its adapter after the answers it is owed, and nobody else's.
#[tokio::test]
async fn closing_stdin_ends_one_adapter_after_its_last_answer() {
    let endpoint = Endpoint::new();
    let _host = host(&endpoint, json!({"connection":"Ready"}));
    let (mut leaving, mut staying) = (Client::start(&endpoint), Client::start(&endpoint));
    leaving.say(&status(1)).await;
    drop(leaving.stdin);
    let line = leaving.stdout.next_line().await.unwrap().unwrap();
    assert!(line.contains("Ready"));
    assert_eq!(leaving.stdout.next_line().await.unwrap(), None);
    let ended = tokio::time::timeout(LIMIT, leaving.adapter).await;
    ended.expect("the adapter ends").unwrap().unwrap();

    assert_eq!(staying.ask(&status(2)).await["id"], 2);
    // A closed stdout ends it too, with stdin still open.
    drop(staying.stdout);
    let last = format!("{}\n", status(3));
    staying.stdin.write_all(last.as_bytes()).await.unwrap();
    let ended = tokio::time::timeout(LIMIT, staying.adapter).await;
    assert!(ended.expect("the adapter ends").unwrap().is_err());
}

/// Regression target: one request at a time. A read that waits must not hold up the next request.
#[tokio::test]
async fn a_waiting_request_does_not_hold_up_the_next() {
    let endpoint = Endpoint::new();
    let (shared, calls) =
        Shared::channel(String::new(), auth::Auth::inactive(), Default::default());
    let peer = Peer::current().unwrap();
    let access = read_access(CORE, peer.identity());
    let _server = LocalServer::start(&endpoint.0, peer, access, LocalClient(shared)).unwrap();
    std::thread::spawn(move || {
        // The first call is answered only once the second one arrived.
        let first = calls.recv().unwrap();
        let second = calls.recv().unwrap();
        for call in [second, first] {
            assert!(matches!(call.who, Caller::Local(_)));
            let _ = call.reply.send(Ok(OwnerReply::for_core(CORE, json!({}))));
        }
    });
    let mut client = Client::start(&endpoint);
    client.say(&status(1)).await;
    client.say(&status(2)).await;
    let mut ids = Vec::new();
    for _ in 0..2 {
        let heard = client.heard().await;
        assert!(heard["result"]["structuredContent"].is_object(), "{heard}");
        ids.push(heard["id"].as_u64().unwrap());
    }
    ids.sort_unstable();
    assert_eq!(ids, [1, 2]);
}

/// A user whose host opened no core at all.
struct NoCore(ActionIdentity);

impl ActionAccess for NoCore {
    fn identity(&self) -> ActionIdentity {
        self.0.clone()
    }
    fn check(&self, _: Scope, _: u64) -> anyhow::Result<()> {
        anyhow::bail!("no core")
    }
    fn audit(&self, _: AuditEntry) -> anyhow::Result<()> {
        anyhow::bail!("no core")
    }
    fn audit_outcome(&self, _: &str, _: &str) -> anyhow::Result<()> {
        anyhow::bail!("no core")
    }
}

impl LocalAccess for NoCore {
    fn access(&self, _: Scope, _: &[u64]) -> anyhow::Result<Vec<CoreAccess>> {
        anyhow::bail!("no core")
    }
}

/// Regression target: a host whose owner does not park on its thread, such as a window's. It hears
/// of a queued call through its own wake, and the client reads the host's own words.
#[tokio::test]
async fn a_host_is_woken_its_own_way_and_speaks_for_itself() {
    let endpoint = Endpoint::new();
    let (woken, wakes) = mpsc::channel();
    let mut host = crate::mcp::Host::station();
    host.wake = Box::new(move || woken.send(()).unwrap());
    host.words.about = ABOUT;
    host.words.refused = "The fixture opened no core.";
    let (shared, calls) = Shared::hosted(
        String::new(),
        auth::Auth::inactive(),
        Default::default(),
        host,
    );
    let peer = Peer::current().unwrap();
    let access = read_access(CORE, peer.identity());
    let client = LocalClient(shared.clone());
    let _server = LocalServer::start(&endpoint.0, peer, access, client.clone()).unwrap();
    std::thread::spawn(move || {
        while wakes.recv().is_ok() {
            let call = calls.try_recv().expect("a call is queued before the wake");
            let _ = call.reply.send(Ok(OwnerReply::for_core(CORE, json!({}))));
        }
    });
    let mut client_side = Client::start(&endpoint);
    let greeted = client_side.ask(&initialize()).await;
    let instructions = greeted["result"]["instructions"].as_str().unwrap();
    assert!(instructions.contains(ABOUT) && !instructions.contains("ActiveLib"));
    let answer = client_side.ask(&status(1)).await;
    assert!(
        answer["result"]["structuredContent"].is_object(),
        "{answer}"
    );

    let closed = Endpoint::new();
    let peer = Peer::current().unwrap();
    let access = Arc::new(NoCore(peer.identity()));
    let _refusing = LocalServer::start(&closed.0, peer, access, client).unwrap();
    let reply = exchange::<Value>(&closed.0, &Request::Discover).await;
    let Ok(Reply::Error { code, message, .. }) = reply else {
        panic!("a refusal");
    };
    assert_eq!(code, "permission_denied");
    assert_eq!(message, "The fixture opened no core.");
}

/// Windows PowerShell 5.1 strips the quotes of an argument, so the JSON comes by stdin there.
#[test]
fn arguments_from_stdin_survive_a_powershell_pipe() {
    let json = json!({"core":"79","q":"Ядро \"один\""});
    for raw in [
        json.to_string(),
        format!("\u{feff}{json}\r\n"),
        format!("\u{feff}\u{feff}{json}\r\n"),
        format!("  {json}\n"),
    ] {
        assert_eq!(stdin_arguments(raw.as_bytes()).unwrap(), json, "{raw:?}");
    }
    let cap = crate::mcp::REQUEST_ENVELOPE_BYTES;
    assert!(stdin_arguments("{core:79}".as_bytes()).is_err());
    assert!(stdin_arguments(" ".repeat(cap + 1).as_bytes()).is_err());
    let full = format!("\u{feff}\u{feff}{{}}{}", " ".repeat(cap - 2));
    assert_eq!(stdin_arguments(full.as_bytes()).unwrap(), json!({}));
}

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

#[tokio::test]
async fn frame_timeout_starts_only_after_the_first_reply_byte() {
    let frame_timeout = Duration::from_millis(100);
    let (mut client, mut station) = duplex(1024);
    let responding = tokio::spawn(async move {
        tokio::time::sleep(frame_timeout * 2).await;
        let body = br#"{"ok":{"phase":"done"}}"#;
        write_frame(&mut station, body).await.unwrap();
        station
    });
    let frame = read_reply(&mut client, MCP_REPLY_BYTES, frame_timeout).await;
    let reply: Reply = serde_json::from_slice(&frame.unwrap()).unwrap();
    assert!(matches!(reply, Reply::Ok(value) if value["phase"] == "done"));
    responding.await.unwrap();

    for partial in [&[0_u8][..], &[0, 0, 0, 4, b'{'][..]] {
        let (mut client, mut station) = duplex(1024);
        station.write_all(partial).await.unwrap();
        let halted = read_reply(&mut client, MCP_REPLY_BYTES, frame_timeout).await;
        assert!(halted.unwrap_err().is::<tokio::time::error::Elapsed>());
    }
}
