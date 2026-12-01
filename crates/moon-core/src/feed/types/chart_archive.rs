//! What a core answered to one chart-archive request — its own archive (`request_chart`) or the
//! ChartServer download it fetched on our behalf (`request_server_chart`, Moonbot 7.73 N6).
//!
//! The answer travels from the feed to the market source's archive gate, which needs to tell a
//! merged archive from a refusal and a refusal's reason from another: a core that does not let
//! this client use ChartServer at all is asked no further for that connection, while a busy core
//! is asked again a little later. MoonProto hands the refusal over as one string,
//! `"<Method> failed with code <N>: <message>"`; [`ChartArchiveAnswer::code`] reads `N` back.

/// Outcome of one chart-archive request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChartArchiveAnswer {
    /// The archive was merged into this client's retained rings.
    Merged {
        /// Trade rows the archive carried, before merging and capacity trimming.
        trades: usize,
        /// First and last trade stamp of the archive, UTC milliseconds; `None` for an empty tape.
        range_ms: Option<(i64, i64)>,
    },
    /// The client or the core refused the request; `error` is MoonProto's text as it came.
    Failed { error: String },
}

/// Refusal codes that mean "this core will not fetch from ChartServer for this client": 400 is
/// what a core older than 7.73 N6 answers for the method it does not know, 403 is a core whose
/// license does not include ChartServer downloads. Neither changes until the core does.
const CORE_WIDE_REFUSALS: [u16; 2] = [400, 403];

/// The code a core answered with when ChartServer downloads are busy (four at once).
const BUSY: u16 = 503;

impl ChartArchiveAnswer {
    /// The core's error code, when the refusal carries one.
    ///
    /// Returns `None` for a merged archive and for a refusal raised before the core answered (a
    /// local refusal or a dropped connection), whose text names no code.
    pub fn code(&self) -> Option<u16> {
        let Self::Failed { error } = self else {
            return None;
        };
        let rest = error.split_once("failed with code ")?.1;
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    }

    /// Whether the refusal applies to every market of this core for this connection.
    pub fn refuses_core_wide(&self) -> bool {
        self.code()
            .is_some_and(|code| CORE_WIDE_REFUSALS.contains(&code))
    }

    /// Whether the core was only busy and may take the same request a little later.
    pub fn is_busy(&self) -> bool {
        self.code() == Some(BUSY)
    }
}

#[cfg(test)]
mod tests;
