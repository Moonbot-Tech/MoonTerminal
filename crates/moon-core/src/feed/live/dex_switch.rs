//! What the feed publishes for a Hyperliquid deployer switch (`CoreCmd::SwitchDex`): the deployers
//! a futures core can move to, and the core's refusal.
//!
//! The deployer list rides the core's AuthCheck answer, which can land a pass after BaseCheck and
//! be replaced by a later handshake on the same client, so it is compared on every pass rather than
//! latched; the comparison allocates nothing, and the list is rebuilt only when it changed.
//!
//! The refusal has no receipt. MoonBot 7.73 N13 refuses a switch while orders or a position remain
//! on the current deployer (core commit c96a094) and writes only a log line beginning
//! `SwitchDex rejected`. The source the terminal can read predates that build, so the exact line is
//! unknown: its neighbour, `Srv: SwitchDex from client [<token>]: <name> (idx=…, current=…)`
//! (`MoonProto/MoonProtoServer.pas`, written through `MLog`, which prefixes `Srv: `), sets the
//! shape. The match is therefore TOLERANT on purpose — the `SwitchDex` token as a word, then
//! `rejected` in any case — and everything after it is the reason, with a
//! `from client [<token>]` part dropped when the core writes one.

use moonproto::MoonStateSnapshot;

use crate::feed::{FeedMsg, FeedTx};
use crate::venue::market::switchable_deployers;

/// The command's name as MoonBot writes it in its log, an identifier and so compared exactly.
const SWITCH_DEX_TOKEN: &str = "SwitchDex";

/// The word after [`SWITCH_DEX_TOKEN`] that makes the line a refusal, compared without case.
const REJECTED_WORD: &str = "rejected";

/// The deployer list this feed last published, as the core sent it.
#[derive(Default)]
pub(super) struct DeployerPublisher {
    /// `(wire name, collateral token id)` per entry of the last published answer; `None` before
    /// the first publication of this feed.
    last: Option<Vec<(String, u16)>>,
}

impl DeployerPublisher {
    /// Publish the core's switchable deployers when its AuthCheck answer reads differently from the
    /// last one published, an absent answer reading as an empty list.
    ///
    /// Args:
    ///     snap: The client's current snapshot.
    ///     tx: The feed's sender.
    pub(super) fn publish(&mut self, snap: &MoonStateSnapshot, tx: &FeedTx) {
        let known = snap
            .auth_info()
            .map_or(&[][..], |auth| &auth.known_dexes[..]);
        let unchanged = self.last.as_ref().is_some_and(|last| {
            last.len() == known.len()
                && last
                    .iter()
                    .zip(known)
                    .all(|((name, token), dex)| *name == dex.name && *token == dex.collateral_token)
        });
        if unchanged {
            return;
        }
        let raw: Vec<(String, u16)> = known
            .iter()
            .map(|dex| (dex.name.clone(), dex.collateral_token))
            .collect();
        let offered = switchable_deployers(raw.iter().map(|(name, token)| (name.as_str(), *token)));
        let _ = tx.send(FeedMsg::KnownDexes(offered));
        self.last = Some(raw);
    }
}

/// Forward a core log line that refuses a deployer switch as [`FeedMsg::DexSwitchRejected`].
///
/// Args:
///     msg: One raw `ServerLogEvent.msg` line.
///     tx: The feed's sender.
pub(super) fn forward_rejection(core: crate::session::CoreId, msg: &str, tx: &FeedTx) {
    if let Some(reason) = rejection_reason(msg) {
        log::warn!(
            "{} refused a deployer switch: {reason}",
            crate::feed::core_label(core)
        );
        let _ = tx.send(FeedMsg::DexSwitchRejected(reason));
    }
}

/// The reason in a core log line that refuses a deployer switch, or `None` for any other line.
///
/// See the module documentation for why the match is tolerant. The `SwitchDex` token must stand
/// as a word (`TSwitchDexCommand rejected` is not this line) and be followed, after spaces or a
/// colon, by `rejected`. Machine addresses are redacted: the reason is shown in a toast.
///
/// Args:
///     msg: One raw `ServerLogEvent.msg` line, arbitrary core text.
///
/// Returns:
///     The reason after the word; when the core gave none, the whole line without MoonProto's
///     `Srv: ` prefix.
fn rejection_reason(msg: &str) -> Option<String> {
    let is_word_char = |c: char| c.is_ascii_alphanumeric() || c == '_';
    for (start, _) in msg.match_indices(SWITCH_DEX_TOKEN) {
        let end = start + SWITCH_DEX_TOKEN.len();
        let before_ok = msg[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !is_word_char(c));
        let after = msg[end..].trim_start_matches(|c: char| c.is_whitespace() || c == ':');
        let rejected = after
            .get(..REJECTED_WORD.len())
            .is_some_and(|word| word.eq_ignore_ascii_case(REJECTED_WORD));
        let word_ends = after
            .get(REJECTED_WORD.len()..)
            .and_then(|rest| rest.chars().next())
            .is_none_or(|c| !is_word_char(c));
        if !(before_ok && rejected && word_ends) {
            continue;
        }
        let rest = trim_separators(&after[REJECTED_WORD.len()..]);
        let rest = strip_client_token(rest);
        let reason = if rest.is_empty() {
            let line = msg.trim();
            line.strip_prefix("Srv:").map_or(line, str::trim_start)
        } else {
            rest
        };
        return Some(crate::applog::redact::literal_addresses(reason).into_owned());
    }
    None
}

/// `text` without the separators a log line puts between its parts.
fn trim_separators(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '-' | ',' | '.'))
}

/// `text` without a leading `from client [<token>]`, the part MoonBot's neighbouring `SwitchDex`
/// line uses to name the requester; the token means nothing to the reader.
fn strip_client_token(text: &str) -> &str {
    let Some(head) = text.get(.."from client".len()) else {
        return text;
    };
    if !head.eq_ignore_ascii_case("from client") {
        return text;
    }
    let tail = text["from client".len()..].trim_start();
    match tail.strip_prefix('[').and_then(|t| t.split_once(']')) {
        Some((_, rest)) => trim_separators(rest),
        None => text,
    }
}

#[cfg(test)]
mod tests;
