//! `[mcp]` configuration: the public origin, the tunnel ID, and which of them a station needs.

use super::*;

/// Either way in is enough on its own; a tunnel-only section has no public origin to check.
#[test]
fn a_section_names_the_public_origin_the_tunnel_or_both() {
    let id = "tunnel_0123456789abcdef0123456789abcdef";
    let both: Config = toml::from_str(&format!(
        "public_url = 'https://203.0.113.7'\ntunnel_id = '{id}'"
    ))
    .unwrap();
    assert_eq!(
        both.origin().unwrap().as_deref(),
        Some("https://203.0.113.7")
    );
    assert_eq!(both.tunnel().unwrap().as_deref(), Some(id));
    let tunnel: Config = toml::from_str(&format!("tunnel_id = '{id}'")).unwrap();
    assert_eq!(tunnel.origin().unwrap(), None);
    let public: Config = toml::from_str("public_url = 'https://203.0.113.7'").unwrap();
    assert_eq!(public.tunnel().unwrap(), None);
    assert!(
        toml::from_str::<Config>("tunel_id = 'x'").is_err(),
        "a typo is refused"
    );
}

/// The ID goes into a URL path on OpenAI's API: only OpenAI's own shapes pass.
#[test]
fn only_openai_tunnel_ids_are_accepted() {
    assert!(valid_tunnel_id("tunnel_0123456789abcdef0123456789abcdef"));
    assert!(valid_tunnel_id(
        "tunnel_ab12_0123456789abcdef0123456789abcdef"
    ));
    for bad in [
        "",
        "tunnel_",
        "tunnel_0123456789ABCDEF0123456789ABCDEF",
        "tunnel_0123456789abcdef0123456789abcde",
        "tunnel_0123456789abcdef0123456789abcdef/../x",
        "tunnel_abc_0123456789abcdef0123456789abcdef",
        "0123456789abcdef0123456789abcdef",
    ] {
        assert!(!valid_tunnel_id(bad), "{bad}");
    }
}

/// A pending selected-book read uses the real Unix frame and queued dispatch path. A controlled
/// owner response holds it open until another socket's cancellation reaches that same owner.
#[cfg(target_os = "linux")]
#[test]
fn native_book_wait_leaves_status_and_cancel_independent() {
    use serde_json::json;
    use std::io::{Read, Write};
    use std::os::unix::fs::DirBuilderExt;
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};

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
    let nonce = auth::random().unwrap();
    let scratch = Scratch(PathBuf::from("/tmp").join(format!("m77-{}", &nonce[..12])));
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
    let (shared, calls) =
        Shared::channel(String::new(), auth::Auth::inactive(), Default::default());
    let server =
        crate::local_agent::LocalAgent::start(config(uid), &scratch.0, LocalClient(shared.clone()))
            .unwrap();

    let mut wait = request(
        &socket,
        book_observation::TOOL,
        json!({"core":"78","observation_id":"lease","after":"1","wait_ms":5000}),
    );
    let pending = calls.recv_timeout(LIMIT).unwrap();
    assert_eq!(pending.name, book_observation::TOOL);
    assert_eq!(pending.arguments["after"], "1");
    assert!(pending.who.check(&shared, Scope::Read, &[78]).is_ok());
    let (ended, complete) = oneshot::channel();
    let task = pending.runtime.spawn(async move {
        complete.await?;
        Ok(json!({"status":"cancelled"}))
    });
    assert!(
        pending
            .reply
            .send(Ok(OwnerReply::ScopedRead {
                core: 78,
                result: task
            }))
            .is_ok()
    );

    let mut status = request(
        &socket,
        "core_state",
        json!({"core":"78","section":"status"}),
    );
    let status_call = calls.recv_timeout(LIMIT).unwrap();
    assert_eq!(status_call.name, "core_state");
    assert!(status_call.who.check(&shared, Scope::Read, &[78]).is_ok());
    assert!(
        status_call
            .reply
            .send(Ok(OwnerReply::for_core(78, json!({"connection":"Ready"}))))
            .is_ok()
    );
    assert_eq!(read(&mut status)["ok"]["connection"], "Ready");

    let mut denied = request(
        &socket,
        "core_state",
        json!({"core":"80","section":"status"}),
    );
    let denied_call = calls.recv_timeout(LIMIT).unwrap();
    assert!(
        denied_call
            .reply
            .send(Err(denied_call
                .who
                .check(&shared, Scope::Read, &[80])
                .unwrap_err()))
            .is_ok()
    );
    assert_eq!(read(&mut denied)["error"]["code"], "permission_denied");

    let mut cancel = request(
        &socket,
        book_observation::TOOL,
        json!({"core":"78","observation_id":"lease","cancel":true}),
    );
    let cancel_call = calls.recv_timeout(LIMIT).unwrap();
    assert_eq!(cancel_call.arguments["cancel"], true);
    assert!(cancel_call.who.check(&shared, Scope::Read, &[78]).is_ok());
    assert!(
        cancel_call
            .reply
            .send(Ok(OwnerReply::for_core(78, json!({"status":"cancelled"}))))
            .is_ok()
    );
    ended.send(()).unwrap();
    assert_eq!(read(&mut cancel)["ok"]["status"], "cancelled");
    assert_eq!(read(&mut wait)["ok"]["status"], "cancelled");

    // A saved chart can complete after the old native execution timer while its producer ticket
    // is still making progress. Socket framing stays bounded once Station begins the reply.
    let mut chart = request(&socket, chart::TOOL, json!({"core":"78","report_uid":"33"}));
    let queued = calls.recv_timeout(LIMIT).unwrap();
    let (complete, reading) = oneshot::channel();
    let result = queued.runtime.spawn(async move {
        reading.await?;
        Ok(json!({"status":"complete"}))
    });
    assert!(
        queued
            .reply
            .send(Ok(OwnerReply::ScopedRead { core: 78, result }))
            .is_ok()
    );
    std::thread::sleep(Duration::from_millis(10_100));
    complete.send(()).unwrap();
    assert_eq!(read(&mut chart)["ok"]["status"], "complete");

    let mut idle = connect(&socket);
    assert_eq!(read(&mut idle)["ok"]["protocol"], 1);
    drop(server);
    assert_eq!(idle.read(&mut [0]).unwrap(), 0);
    let _wrong_peer = crate::local_agent::LocalAgent::start(
        config(uid.wrapping_add(1)),
        &scratch.0,
        LocalClient(shared),
    )
    .unwrap();
    assert_eq!(
        read(&mut connect(&socket))["error"]["code"],
        "permission_denied"
    );
    assert!(calls.try_recv().is_err());
}
