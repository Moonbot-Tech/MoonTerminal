//! Delivery of a Moon Streamer request to the core.

use moonproto::MoonClient;

use crate::feed::{
    EngineActionKind, EngineActionResult, FeedMsg, FeedTx, MoonStreamerCmd, MoonStreamerSource,
};

use super::super::convert::moon_streamer_source_to_proto;

/// Hand one Moon Streamer request to the client, reporting a refusal as its Engine action result.
///
/// The build decides the path, read from what this client holds now rather than from the moment
/// the UI queued the request: an N2 core takes the full `moon_streamer()` API and answers each
/// request, an N1 core knows only the reception switch, sent through the older settings command,
/// which has no answer — its confirmation is the next runtime report. Anything else on an N1 core,
/// and every request to an older one, is refused here instead of being sent to a core that would
/// drop it without a word.
///
/// Args:
///     client: The core's client.
///     core: The core's display label, for the log.
///     cmd: The request.
///     tx: The feed's message channel, for a refusal.
pub(super) fn send(
    client: &MoonClient,
    core: impl std::fmt::Display,
    cmd: MoonStreamerCmd,
    tx: &FeedTx,
) {
    let runtime = client
        .snapshot()
        .and_then(|snap| snap.settings().runtime_state.clone());
    let full = runtime.as_ref().is_some_and(|r| r.moon_streamer.is_some());
    let switch_only = runtime
        .as_ref()
        .is_some_and(|r| r.moon_stream_enabled.is_some());
    let stream = client.moon_streamer();
    let sent: Result<(), String> = if full {
        match cmd {
            MoonStreamerCmd::Refresh => stream.refresh(),
            MoonStreamerCmd::SetReceive(on) => stream.set_receive_enabled(on),
            MoonStreamerCmd::SetSource(source) => {
                stream.set_source(moon_streamer_source_to_proto(source))
            }
            MoonStreamerCmd::SetDistribution(on) => stream.set_distribution_enabled(on),
            MoonStreamerCmd::Reconnect => stream.reconnect(),
            MoonStreamerCmd::RequestSubscribers => stream.request_subscribers(),
        }
        .map(|_ticket| ())
        .map_err(|error| error.to_string())
    } else if let (true, MoonStreamerCmd::SetReceive(on)) = (switch_only, cmd) {
        client
            .settings()
            .set_moon_stream_enabled(on)
            .map_err(|error| error.to_string())
    } else {
        Err(
            "the core build does not report Moon Streamer settings (needs Moonbot core 7.73 N2)"
                .into(),
        )
    };
    match sent {
        Ok(()) => {
            // A refresh runs every few seconds while a view is open; logging each would flood
            // the app log with a line nobody reads.
            if cmd != MoonStreamerCmd::Refresh {
                log::info!("core {core} moon streamer {}", describe(cmd));
            }
        }
        Err(error) => {
            log::warn!(
                "core {core} moon streamer {} failed: {error}",
                describe(cmd)
            );
            let action = cmd.action();
            if !action.is_silent() {
                let _ = tx.send(FeedMsg::EngineActions(vec![EngineActionResult::not_sent(
                    EngineActionKind::MoonStreamer(action),
                    error,
                )]));
            }
        }
    }
}

/// Log wording of a request. The custom address is the user's own server, not a secret of the
/// terminal's, and the log is where a wrong one gets noticed.
fn describe(cmd: MoonStreamerCmd) -> String {
    match cmd {
        MoonStreamerCmd::Refresh => "refresh".into(),
        MoonStreamerCmd::SetReceive(on) => format!("reception -> {on}"),
        MoonStreamerCmd::SetSource(MoonStreamerSource::Common) => "source -> common".into(),
        MoonStreamerCmd::SetSource(MoonStreamerSource::Custom(ip)) => format!("source -> {ip}"),
        MoonStreamerCmd::SetDistribution(on) => format!("distribution -> {on}"),
        MoonStreamerCmd::Reconnect => "reconnect".into(),
        MoonStreamerCmd::RequestSubscribers => "subscribers".into(),
    }
}
