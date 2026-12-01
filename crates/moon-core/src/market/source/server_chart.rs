//! The manual ChartServer load — the coin menu's «Загрузить историю с сервера» on a chart.
//!
//! Charts ask the ChartServer archive on their own when the core's switch allows it (see the
//! archive gate's `server` module). This entry asks it on the user's word, whatever the switch
//! says: Moonbot's own hint for that switch promises exactly this — "if unchecked, you can still
//! load the chart manually through the menu". The archive merges into the rings of the client the
//! chart reads, so the chart deepens the same way an automatic load deepens it; the answer is
//! queued for the toast that tells the user what came of it.

use crate::session::CoreId;

use super::MarketDataSource;
use super::archive::ServerChartResult;

/// Why a manual load did not go out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerChartRefusal {
    /// No connected core serves this market's chart right now.
    NoProvider,
    /// The serving core has not answered the chart's own archive yet — it is still connecting,
    /// or it is older than Moonbot 7.73 N5 and never will.
    NotReady,
    /// The client refused to send it; its text.
    Client(String),
}

impl MarketDataSource {
    /// Load `market`'s ChartServer archive into the rings of the core that serves `core`'s chart
    /// of it.
    ///
    /// Args:
    ///     core: The core the user clicked; the provider that actually holds the chart's rings
    ///         may be another core of the same exchange.
    ///     market: Exchange-native market name.
    ///
    /// Errors:
    ///     [`ServerChartRefusal`] when nothing was sent.
    pub fn request_server_chart(
        &self,
        core: CoreId,
        market: &str,
    ) -> Result<(), ServerChartRefusal> {
        let (provider, client, epoch, archive) = {
            let inner = self.inner.read().expect("market source poisoned");
            let provider = inner
                .market_provider(core, market)
                .ok_or(ServerChartRefusal::NoProvider)?;
            let (client, epoch) = inner
                .clients
                .get(&provider)
                .and_then(|slot| slot.get_with_epoch())
                .ok_or(ServerChartRefusal::NoProvider)?;
            (provider, client, epoch, inner.archive.clone())
        };
        archive
            .request_manual(provider, core, market, &client, epoch)
            .map_err(|refusal| match refusal {
                super::archive::ManualRefusal::NotReady => ServerChartRefusal::NotReady,
                super::archive::ManualRefusal::Client(error) => ServerChartRefusal::Client(error),
            })
    }

    /// Manual loads answered since the last call, oldest first.
    pub fn take_server_chart_results(&self) -> Vec<ServerChartResult> {
        self.inner
            .read()
            .expect("market source poisoned")
            .archive
            .take_results()
    }
}
