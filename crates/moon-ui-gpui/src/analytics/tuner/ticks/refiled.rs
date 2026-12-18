//! Reuse of the last published Entry/Exit replay.
//!
//! A station import can extend a covered trade's post-close tail. A local venue walk already
//! updates its own rows, so local writes only reopen recoverable refusals and settled misses.
//! An archive wait expires at its deadline even when no market has been written.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use moon_core::db::tuner::ticks::{Deal, ModelSettings};
use moon_core::market::trade_replay::{TickStatus, trade_cache::FilingChanges};

use super::load::{carryable, miss_holds};
use super::signature::SamplePolicy;
use super::state::{DealKey, DealRow, RowAddress, SettledMiss, TapeStatus, TicksData};
use super::tail::Admission;

#[cfg(test)]
mod tests;

/// Index a filing snapshot once. A large table repeats the same markets across many deals;
/// borrowed lookups avoid allocating two fresh strings per deal and per source.
#[derive(Default)]
struct Markets(HashMap<String, HashSet<String>>);

impl Markets {
    /// Move the exchange and market strings out of the filing log's snapshot.
    fn new(changes: HashSet<(String, String)>) -> Self {
        let mut markets = Self::default();
        for (exchange, market) in changes {
            markets.0.entry(exchange).or_default().insert(market);
        }
        markets
    }

    /// The same ticker on a different exchange has independent coverage.
    fn contains(&self, address: &RowAddress) -> bool {
        self.0
            .get(&address.exchange_key)
            .is_some_and(|markets| markets.contains(&address.market))
    }
}

/// One stage B pass borrows the published row index. Only a row actually carried is cloned.
pub(super) struct ReplayCarry {
    previous: Option<Arc<TicksData>>,
    settled: Arc<HashMap<DealKey, SettledMiss>>,
    markets: Markets,
    station: Markets,
    model: ModelSettings,
    sample: SamplePolicy,
    admission: Admission,
    same_scope: bool,
    refusals: HashMap<u64, Option<Markets>>,
}

impl ReplayCarry {
    /// Pin the inputs for the whole pass, including the clock used to test publication deadlines.
    pub(super) fn new(
        previous: Option<Arc<TicksData>>,
        settled: Arc<HashMap<DealKey, SettledMiss>>,
        changes: FilingChanges,
        model: ModelSettings,
        sample: SamplePolicy,
        admission: Admission,
        same_scope: bool,
    ) -> Self {
        Self {
            previous,
            settled,
            markets: Markets::new(changes.markets),
            station: Markets::new(changes.station),
            model,
            sample,
            admission,
            same_scope,
            refusals: HashMap::new(),
        }
    }

    /// Keep a verdict only for the same report inputs and resolved market. A changed venue or
    /// BTC reference can change the model even when the report still names the same coin.
    pub(super) fn lookup(&mut self, deal: &Deal, address: Option<&RowAddress>) -> Option<&DealRow> {
        let address = address?;
        let data = self.previous.as_ref()?;
        let key = deal.key();
        let row = data.rows.get(*data.row_index.get(&key)?)?;
        if row.address.as_deref() != Some(address)
            || data.report_hook_depths.get(&key).copied() != deal.hook_depth_pct
            || !carryable(&row.deal, deal)
        {
            return None;
        }
        if self.station.contains(address) {
            return None;
        }
        match row.tape {
            TapeStatus::Missing => {
                let miss = self.settled.get(&key)?;
                if miss.model != self.model || miss.sample != self.sample || miss.held != row.held {
                    return None;
                }
                // Cache one snapshot per refusal revision. A refusal elsewhere leaves this miss valid.
                let refused = self
                    .refusals
                    .entry(miss.refusal_revision)
                    .or_insert_with(|| {
                        super::fetch::station::refusals_since(miss.refusal_revision)
                            .map(Markets::new)
                    })
                    .as_ref()?;
                (!refused.contains(address)
                    && !self.markets.contains(address)
                    && miss_holds(row, miss, deal, address, &self.admission))
                .then_some(row)
            }
            TapeStatus::Refused(TickStatus::ArchivePending { retry_at_ms })
                if retry_at_ms <= self.admission.now_ms =>
            {
                None
            }
            TapeStatus::Refused(
                TickStatus::NoRoute
                | TickStatus::OutOfRetention { .. }
                | TickStatus::ArchivePending { .. },
            ) if self.markets.contains(address) => None,
            // A failed venue walk is the fetch job's to retry. Carrying a capped row into a
            // narrower selection, however, would never give it its tape back.
            TapeStatus::Covered | TapeStatus::Refused(_) => {
                // A station refresh of the same selection would only evict a capped row again.
                // A newly admitted short tail, however, may never have had its tape retained.
                let capped = self.same_scope
                    && data.retained_min_s == self.admission.min_s
                    && self.admission.holds(row.held);
                (capped || !row.lost_tape(&self.admission)).then_some(row)
            }
            TapeStatus::NoAddress | TapeStatus::Fetching => None,
        }
    }
}
