//! Scripted spot source shared with moon-core provider adapter tests.

use std::sync::Mutex;

use super::{FetchFailure, SpotCandle, SpotRateSource};

/// Deterministic route script recording every provider/symbol request.
pub(super) struct FakeSource {
    /// Canonical provider, market, and inclusive range recorded for every request.
    pub(super) calls: Mutex<Vec<(String, String, i64, i64)>>,
    answers: Mutex<Vec<Result<Vec<SpotCandle>, FetchFailure>>>,
}

impl FakeSource {
    /// Build a fake whose answers are consumed in request order.
    ///
    /// Args:
    ///     answers: Scripted route results in expected request order.
    ///
    /// Returns:
    ///     Deterministic source with an empty request log.
    pub(super) fn new(answers: Vec<Result<Vec<SpotCandle>, FetchFailure>>) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            answers: Mutex::new(answers.into_iter().rev().collect()),
        }
    }
}

impl SpotRateSource for FakeSource {
    /// Record one route and return its scripted response.
    ///
    /// Args:
    ///     provider: Canonical provider identifier.
    ///     symbol: Provider-native spot symbol.
    ///     start_minute_utc: First requested UTC minute.
    ///     end_minute_utc: Last requested UTC minute.
    ///
    /// Returns:
    ///     Next scripted candle result.
    ///
    /// Panics:
    ///     Panics when the test performs more requests than it scripted.
    fn candles(
        &self,
        provider: &'static str,
        symbol: &str,
        start_minute_utc: i64,
        end_minute_utc: i64,
    ) -> Result<Vec<SpotCandle>, FetchFailure> {
        self.calls.lock().expect("lock fake calls").push((
            provider.to_string(),
            symbol.to_string(),
            start_minute_utc,
            end_minute_utc,
        ));
        self.answers
            .lock()
            .expect("lock fake answers")
            .pop()
            .expect("script one answer per route")
    }
}
