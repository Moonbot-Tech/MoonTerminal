//! Exercise discovery, browser consent, token exchange and MCP authorization through real routers.

use super::*;
use axum::body::{Body, to_bytes};
use std::sync::{Mutex, mpsc};
use tower::ServiceExt;

#[path = "../../../tests/support/strategy_preview.rs"]
mod strategy_preview;

/// A client failure must identify the exact protocol step without echoing arbitrary URI data.
#[test]
fn log_route_names_cover_discovery_and_consent_without_private_paths() {
    for (path, label) in [
        ("/.well-known/oauth-protected-resource/mcp", "mcp_resource"),
        ("/.well-known/oauth-protected-resource", "resource"),
        (
            "/.well-known/oauth-authorization-server",
            "authorization_server",
        ),
        ("/oauth/register", "register"),
        ("/oauth/authorize", "authorize"),
        ("/oauth/continue", "continue"),
        ("/oauth/token", "token"),
        ("/mcp", "mcp"),
        ("/oauth/token/secret-1234abcd", "other"),
    ] {
        assert_eq!(route_label(path), label);
    }
}

/// Isolated application state with no core connections and no external knowledge downloads.
struct Fixture {
    shared: Arc<Shared>,
    router: Router,
    path: std::path::PathBuf,
    calls: mpsc::Receiver<super::super::Call>,
}

impl Fixture {
    /// Enable only through the private store before exposing the HTTP surface.
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "moon-mcp-http-{}.json",
            auth::random().expect("random")
        ));
        let mut store = auth::Auth::open(path.clone()).expect("auth store");
        store
            .admin(
                moon_core::station_api::mcp::AdminRequest::SetEnabled { enabled: true },
                &[7],
                auth::now(),
            )
            .expect("enable");
        let (calls, receiver) = mpsc::sync_channel(4);
        let shared = Arc::new(Shared {
            origin: "https://station.example".into(),
            auth: Arc::new(Mutex::new(store)),
            calls,
            journals: Default::default(),
            host: crate::mcp::Host::station(),
            knowledge: Arc::new(std::sync::RwLock::new(
                super::super::knowledge::Snapshot::default(),
            )),
            http_slots: Arc::new(tokio::sync::Semaphore::new(8)),
            report_slots: Arc::new(tokio::sync::Semaphore::new(2)),
            ticket_slots: Arc::new(tokio::sync::Semaphore::new(2)),
            site: Arc::new(super::super::site::Client::new()),
            site_slots: Arc::new(tokio::sync::Semaphore::new(1)),
            candle_slots: Arc::new(tokio::sync::Semaphore::new(1)),
            backtests: Default::default(),
            searches: Default::default(),
            set_work: Arc::new(tokio::sync::Semaphore::new(1)),
        });
        Self {
            router: router(shared.clone(), CancellationToken::new()),
            shared,
            path,
            calls: receiver,
        }
    }

    /// All test requests traverse host/origin and authentication middleware.
    async fn request(
        &self,
        method: &str,
        uri: &str,
        body: String,
        headers: &[(&str, &str)],
    ) -> (StatusCode, HeaderMap, String) {
        let mut request = axum::http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "station.example");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = self
            .router
            .clone()
            .oneshot(request.body(Body::from(body)).expect("request"))
            .await
            .expect("router");
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = to_bytes(response.into_body(), 1024 * 1024)
            .await
            .expect("body");
        (
            status,
            headers,
            String::from_utf8(bytes.to_vec()).expect("UTF8"),
        )
    }
}

impl Drop for Fixture {
    /// Credentials are test-local and never retained after a test completes.
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Exercise the complete HTTP handshake so transport context cannot bypass private consent.
#[tokio::test]
async fn oauth_consent_unlocks_mcp_and_revocation_blocks_it_again() {
    let f = Fixture::new();
    let (status, headers, _) = f
        .request(
            "POST",
            "/mcp",
            "{}".into(),
            &[("content-type", "application/json")],
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(
        headers["www-authenticate"]
            .to_str()
            .expect("challenge")
            .contains("oauth-protected-resource/mcp")
    );
    let requested_scopes = headers["www-authenticate"]
        .to_str()
        .unwrap()
        .split("scope=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_owned();
    let (status,_,body)=f.request("POST","/oauth/register",json!({"client_name":"Test AI","redirect_uris":["https://ai.example/callback"],"token_endpoint_auth_method":"none"}).to_string(),&[("content-type","application/json")]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let client: Value = serde_json::from_str(&body).expect("client JSON");
    let verifier = "x".repeat(43);
    let query = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs([
            ("response_type", "code"),
            ("client_id", client["client_id"].as_str().expect("id")),
            ("redirect_uri", "https://ai.example/callback"),
            ("resource", "https://station.example/mcp"),
            ("code_challenge_method", "S256"),
            ("code_challenge", &auth::hash(&verifier)),
            ("scope", requested_scopes.as_str()),
            ("state", "safe-state"),
        ])
        .finish();
    let (status, headers, body) = f
        .request(
            "GET",
            &format!("/oauth/authorize?{query}"),
            String::new(),
            &[],
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let code = body
        .split("<code>")
        .nth(1)
        .and_then(|s| s.split("</code>").next())
        .expect("owner code");
    let cookie = headers["set-cookie"]
        .to_str()
        .expect("cookie")
        .split(';')
        .next()
        .expect("pair");
    let pending = f.shared.auth.lock().expect("lock").status().pending[0]
        .request_id
        .clone();
    let (status, _, _) = f
        .request(
            "GET",
            &format!("/oauth/continue?request={pending}"),
            String::new(),
            &[],
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    f.shared
        .auth
        .lock()
        .expect("lock")
        .admin(
            moon_core::station_api::mcp::AdminRequest::Approve {
                code: code.into(),
                access: vec![moon_core::station_api::mcp::CoreAccess {
                    core: 7,
                    scopes: vec![Scope::Read, Scope::Strategies],
                }],
            },
            &[7],
            auth::now(),
        )
        .expect("private approval");
    let (status, headers, _) = f
        .request(
            "GET",
            &format!("/oauth/continue?request={pending}"),
            String::new(),
            &[("cookie", cookie)],
        )
        .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let redirect = url::Url::parse(headers["location"].to_str().expect("location")).expect("URL");
    let fields: BTreeMap<_, _> = redirect.query_pairs().into_owned().collect();
    assert_eq!(fields["state"], "safe-state");
    let form = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs([
            ("grant_type", "authorization_code"),
            ("client_id", client["client_id"].as_str().expect("id")),
            ("redirect_uri", "https://ai.example/callback"),
            ("code", fields["code"].as_str()),
            ("code_verifier", verifier.as_str()),
            ("resource", "https://station.example/mcp"),
        ])
        .finish();
    let (status, _, body) = f
        .request(
            "POST",
            "/oauth/token",
            form,
            &[("content-type", "application/x-www-form-urlencoded")],
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tokens: Value = serde_json::from_str(&body).expect("tokens");
    assert_eq!(tokens["scope"], "read strategies");
    let bearer = format!(
        "Bearer {}",
        tokens["access_token"].as_str().expect("access")
    );
    let headers = [
        ("authorization", bearer.as_str()),
        ("content-type", "application/json"),
        ("accept", "application/json, text/event-stream"),
        ("mcp-protocol-version", "2025-11-25"),
    ];
    let (status,_,body)=f.request("POST","/mcp",json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}).to_string(),&headers).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = f
        .request(
            "POST",
            "/mcp",
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}).to_string(),
            &headers,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body.contains("action_preview") && body.contains("logs_start"),
        "{body}"
    );
    for extra in [0, 1] {
        let mut query =
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}).to_string();
        let bytes = super::super::REQUEST_ENVELOPE_BYTES + extra;
        query.push_str(&" ".repeat(bytes - query.len()));
        let (status, _, body) = f.request("POST", "/mcp", query, &headers).await;
        if extra == 0 {
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(body.contains("logs_start"), "{body}");
        } else {
            assert!(!status.is_success(), "over-budget request: {body}");
        }
    }
    // Even the compact JSON-RPC envelope exceeds the old raw limit for this valid batch.
    let cap = super::super::TOOL_ARGUMENT_BYTES;
    for size in [65_460, cap] {
        let preview = strategy_preview::at_size("7", size);
        let request = json!({"jsonrpc":"2.0","id":3,"method":"tools/call",
            "params":{"name":"action_preview","arguments":preview}});
        assert!(request.to_string().len() > cap);
        let request = serde_json::to_string_pretty(&request).unwrap();
        let handle_one_call = async {
            let call = tokio::time::timeout(std::time::Duration::from_secs(2), async {
                loop {
                    match f.calls.try_recv() {
                        Ok(call) => break call,
                        Err(mpsc::TryRecvError::Empty) => tokio::task::yield_now().await,
                        Err(error) => panic!("owner queue: {error}"),
                    }
                }
            })
            .await
            .expect("valid preview reaches owner");
            assert_eq!(call.name, "action_preview");
            assert_eq!(call.arguments, preview);
            assert!(
                call.reply
                    .send(Err(anyhow::anyhow!("core is not connected")))
                    .is_ok()
            );
        };
        let ((status, _, body), ()) = tokio::join!(
            f.request("POST", "/mcp", request, &headers),
            handle_one_call
        );
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains("core is not connected"), "{body}");
    }

    for (name, arguments) in [
        ("action_preview", strategy_preview::at_size("7", cap + 1)),
        (
            "action_apply",
            json!({"preview_id":"original", "extra":"Q".repeat(cap)}),
        ),
    ] {
        let request = json!({"jsonrpc":"2.0","id":3,"method":"tools/call",
            "params":{"name":name,"arguments":arguments}});
        let (status, _, body) = f
            .request("POST", "/mcp", request.to_string(), &headers)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(
            body.contains("INVALID_ARGUMENTS") && body.contains("65536 bytes of compact JSON"),
            "{body}"
        );
        assert!(
            !body.contains("operation_id") && !body.contains("outcome is unknown"),
            "{body}"
        );
        assert!(matches!(f.calls.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }
    // Cross-field selections are enforced by invoke before the owner can receive a read.
    for (name, arguments) in [
        (
            "strategy_schema",
            json!({"core":"7","field":"A","field_prefix":"A"}),
        ),
        (
            "strategy_read",
            json!({"core":"7","strategy_id":"1","view":"doc_groups","fields":["A"]}),
        ),
        (
            "strategy_read",
            json!({"core":"7","strategy_id":"1","view":"field_docs"}),
        ),
        (
            "strategy_read",
            json!({"core":"7","strategy_id":"1","view":"field_docs","fields":["A"],"doc_group":"Tab"}),
        ),
    ] {
        let request = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":name,"arguments":arguments}});
        let (status, _, body) = f
            .request("POST", "/mcp", request.to_string(), &headers)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains("invalid tool arguments"), "{body}");
        assert!(matches!(f.calls.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }
    for arguments in [
        json!({"core":"7","source":"traces","report_uid":"33","limit":1}),
        json!({"core":"7","source":"tape","market":"BTCUSDT","from_ms":1,"to_ms":2,"view":"states"}),
    ] {
        let request = json!({"jsonrpc":"2.0","id":4,"method":"tools/call",
            "params":{"name":"recorded_archive","arguments":arguments}});
        let (status, _, body) = f
            .request("POST", "/mcp", request.to_string(), &headers)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains("invalid tool arguments"), "{body}");
        assert!(matches!(f.calls.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }
    let grant = f.shared.auth.lock().expect("lock").status().grants[0]
        .id
        .clone();
    f.shared
        .auth
        .lock()
        .expect("lock")
        .admin(
            moon_core::station_api::mcp::AdminRequest::Revoke { grant_id: grant },
            &[7],
            auth::now(),
        )
        .expect("revoke");
    assert_eq!(
        f.request("POST", "/mcp", "{}".into(), &headers).await.0,
        StatusCode::UNAUTHORIZED
    );
}

/// RFC 7591 §3.2.1: a public client gets no `client_secret` and no `client_secret_expires_at` at
/// all — the MCP SDK's registration schema rejects `null` for either and aborts the flow (#1557).
/// A confidential client still receives both.
#[tokio::test]
async fn registration_omits_secret_fields_for_public_clients() {
    let f = Fixture::new();
    let register = |method: &'static str| {
        json!({"client_name":"Test AI","redirect_uris":["https://ai.example/callback"],"token_endpoint_auth_method":method})
            .to_string()
    };
    let headers = [("content-type", "application/json")];

    let (status, _, body) = f
        .request("POST", "/oauth/register", register("none"), &headers)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let public: Value = serde_json::from_str(&body).expect("client JSON");
    let public = public.as_object().expect("JSON object");
    assert!(!public.contains_key("client_secret"), "{body}");
    assert!(!public.contains_key("client_secret_expires_at"), "{body}");
    assert_eq!(public["token_endpoint_auth_method"], "none");
    assert!(public["client_id"].is_string(), "{body}");

    let mut oversized = register("none");
    oversized.push_str(&" ".repeat(64 * 1024 + 1 - oversized.len()));
    assert_eq!(
        f.request("POST", "/oauth/register", oversized, &headers)
            .await
            .0,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let (status, _, body) = f
        .request(
            "POST",
            "/oauth/register",
            register("client_secret_post"),
            &headers,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let confidential: Value = serde_json::from_str(&body).expect("client JSON");
    assert!(confidential["client_secret"].is_string(), "{body}");
    assert_eq!(confidential["client_secret_expires_at"], 0, "{body}");
}

/// Register a public client, take it through owner consent and the code exchange; return the
/// client id and the token response.
async fn consented_tokens(f: &Fixture) -> (String, Value) {
    let (status,_,body)=f.request("POST","/oauth/register",json!({"client_name":"Test AI","redirect_uris":["https://ai.example/callback"],"token_endpoint_auth_method":"none"}).to_string(),&[("content-type","application/json")]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let client: Value = serde_json::from_str(&body).expect("client JSON");
    let client = client["client_id"].as_str().expect("id").to_owned();
    let verifier = "x".repeat(43);
    let query = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs([
            ("response_type", "code"),
            ("client_id", client.as_str()),
            ("redirect_uri", "https://ai.example/callback"),
            ("resource", "https://station.example/mcp"),
            ("code_challenge_method", "S256"),
            ("code_challenge", &auth::hash(&verifier)),
            ("scope", "read"),
        ])
        .finish();
    let (status, headers, body) = f
        .request(
            "GET",
            &format!("/oauth/authorize?{query}"),
            String::new(),
            &[],
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let code = body
        .split("<code>")
        .nth(1)
        .and_then(|s| s.split("</code>").next())
        .expect("owner code");
    let cookie = headers["set-cookie"]
        .to_str()
        .expect("cookie")
        .split(';')
        .next()
        .expect("pair")
        .to_owned();
    let pending = f.shared.auth.lock().expect("lock").status().pending[0]
        .request_id
        .clone();
    f.shared
        .auth
        .lock()
        .expect("lock")
        .admin(
            moon_core::station_api::mcp::AdminRequest::Approve {
                code: code.into(),
                access: vec![moon_core::station_api::mcp::CoreAccess {
                    core: 7,
                    scopes: vec![Scope::Read],
                }],
            },
            &[7],
            auth::now(),
        )
        .expect("private approval");
    let (status, headers, _) = f
        .request(
            "GET",
            &format!("/oauth/continue?request={pending}"),
            String::new(),
            &[("cookie", cookie.as_str())],
        )
        .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let redirect = url::Url::parse(headers["location"].to_str().expect("location")).expect("URL");
    let fields: BTreeMap<_, _> = redirect.query_pairs().into_owned().collect();
    let form = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs([
            ("grant_type", "authorization_code"),
            ("client_id", client.as_str()),
            ("redirect_uri", "https://ai.example/callback"),
            ("code", fields["code"].as_str()),
            ("code_verifier", verifier.as_str()),
            ("resource", "https://station.example/mcp"),
        ])
        .finish();
    let (status, _, body) = f
        .request(
            "POST",
            "/oauth/token",
            form,
            &[("content-type", "application/x-www-form-urlencoded")],
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    (client, serde_json::from_str(&body).expect("tokens"))
}

/// Refresh with `resource` omitted, equal, or different (#1700). A stock refresher such as
/// golang.org/x/oauth2's posts only `grant_type` and `refresh_token`; RFC 8707 §2.2 makes
/// `resource` optional on a refresh and names `invalid_target` for an unacceptable one. The
/// authorization code exchange keeps the exact match.
#[tokio::test]
async fn refresh_without_resource_renews_and_a_foreign_resource_is_invalid_target() {
    let f = Fixture::new();
    let (client, tokens) = consented_tokens(&f).await;
    let form_headers = [("content-type", "application/x-www-form-urlencoded")];
    let refresh = |token: &str, resource: Option<&str>| {
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        form.extend_pairs([
            ("grant_type", "refresh_token"),
            ("client_id", client.as_str()),
            ("refresh_token", token),
        ]);
        if let Some(resource) = resource {
            form.append_pair("resource", resource);
        }
        form.finish()
    };
    let token = tokens["refresh_token"].as_str().expect("refresh token");

    let (status, _, body) = f
        .request("POST", "/oauth/token", refresh(token, None), &form_headers)
        .await;
    assert_eq!(status, StatusCode::OK, "omitted resource: {body}");
    let renewed: Value = serde_json::from_str(&body).expect("tokens");
    assert!(renewed["access_token"].is_string(), "{body}");
    let token = renewed["refresh_token"].as_str().expect("rotated refresh");

    let (status, _, body) = f
        .request(
            "POST",
            "/oauth/token",
            refresh(token, Some("https://station.example/mcp/")),
            &form_headers,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let error: Value = serde_json::from_str(&body).expect("error JSON");
    assert_eq!(error["error"], "invalid_target", "{body}");

    // The rejected refresh neither consumed the token nor revoked the grant.
    let (status, _, body) = f
        .request(
            "POST",
            "/oauth/token",
            refresh(token, Some("https://station.example/mcp")),
            &form_headers,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "equal resource: {body}");

    let code_without_resource = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs([
            ("grant_type", "authorization_code"),
            ("client_id", client.as_str()),
            ("redirect_uri", "https://ai.example/callback"),
            ("code", "unused"),
            ("code_verifier", "x".repeat(43).as_str()),
        ])
        .finish();
    let (status, _, body) = f
        .request("POST", "/oauth/token", code_without_resource, &form_headers)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body.contains("invalid_grant") && body.contains("resource must equal"),
        "{body}"
    );
}

/// Browser cross-origin requests and invented public approval routes grant no authority.
#[tokio::test]
async fn foreign_browser_origins_cannot_register_or_authorize() {
    let f = Fixture::new();
    let (status, _, _) = f
        .request(
            "POST",
            "/oauth/register",
            "{}".into(),
            &[
                ("content-type", "application/json"),
                ("origin", "https://evil.example"),
            ],
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = f
        .request(
            "POST",
            "/oauth/approve",
            "{}".into(),
            &[("content-type", "application/json")],
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
