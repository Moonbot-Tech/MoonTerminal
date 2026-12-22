//! One request outside the page walks, from a caller that speaks its own request grammar.
//!
//! A venue counts every request of an address, whoever in the process sent it. So a caller with its
//! own query and its own parser still goes through the host's gate: it waits its turn, spends the
//! shared budget, is not sent while the host is closed, and reports what the host answered.

use std::time::{Duration, Instant};

use ureq::Body;
use ureq::http::Response;

use super::gate::{NoticeEffect, ReplayGate, absorb_response_notice};
use super::rest;

/// Why nothing was read.
#[derive(Debug)]
pub enum AskError<E> {
    /// The host is closed, for this many seconds yet; nothing was sent.
    Closed(u32),
    /// The request failed on the way.
    Transport(ureq::Error),
    /// The caller's own reading of the answer.
    Answer(E),
}

/// What an answer the caller could not use tells of the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostState {
    /// It answers: it does not have what was asked for.
    Answering,
    /// It refuses or fails, and nobody should ask it for a while.
    Failing,
    /// Nothing: the request was wrong, or what came makes no sense.
    Unknown,
}

/// Sends one request to `host` when its gate allows, reads the answer, and settles the gate by it.
///
/// It BLOCKS for the host's pace, see [`ReplayGate::pace_weighted`].
///
/// Args:
///     gate: The process-wide host gate.
///     host: Stable host key, from the route.
///     floor: Least time since the host's previous request.
///     weight: Weight the request spends, or 0 for a host that counts requests.
///     request: Sends it.
///     read: Reads the whole answer. It is judged here and not by the status alone, because a venue
///         may refuse inside an HTTP 200, and a body may break off after one.
///     host_state: What an error of `read` tells of the host.
///
/// Returns:
///     What `read` made of the answer.
pub fn ask<T, E>(
    gate: &ReplayGate,
    host: &'static str,
    (floor, weight): (Duration, u32),
    request: impl FnOnce() -> Result<Response<Body>, ureq::Error>,
    read: impl FnOnce(Response<Body>) -> Result<T, E>,
    host_state: impl FnOnce(&E) -> HostState,
) -> Result<T, AskError<E>> {
    // Before the pace, so that a closed host costs no slot; after it, because the host may have
    // closed while this caller waited for its turn.
    gate.claim(host, Instant::now()).map_err(AskError::Closed)?;
    gate.pace_weighted(host, floor, weight);
    let asked_at = Instant::now();
    gate.claim(host, asked_at).map_err(AskError::Closed)?;
    let response = request().map_err(|error| {
        gate.refuse(host, Instant::now());
        AskError::Transport(error)
    })?;
    let status = response.status().as_u16();
    let notice = rest::notice_from_headers(status, response.headers());
    let effect = absorb_response_notice(gate, host, &notice);
    let answer = read(response);
    match answer
        .as_ref()
        .map_or_else(host_state, |_| HostState::Answering)
    {
        HostState::Answering => gate.clear(host, asked_at),
        // Unless the headers brought a wait of their own.
        HostState::Failing if effect == NoticeEffect::None => gate.refuse(host, Instant::now()),
        HostState::Failing | HostState::Unknown => {}
    }
    answer.map_err(AskError::Answer)
}

#[cfg(test)]
mod tests;
