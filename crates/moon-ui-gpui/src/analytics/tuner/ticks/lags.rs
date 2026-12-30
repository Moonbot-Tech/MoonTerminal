//! Each core's PriceDown step lag, calibrated off the archived Exit lines of the rows an axis
//! load read, and held for the whole process: every path that replays a row — the load, the
//! fetch job, the startup autoload — reads it from here, so a row replayed anywhere steps on
//! the clock the last load found for its core. Only the load calibrates — a fetch walks one
//! cluster at a time, too few lines to take a median from — so a replay before the first load
//! of the axis in this process runs its core on the plain schedule; the load's own stage C
//! replays every row after calibrating, which is what the table and the variants then read.
//! The calibration itself is `moon_core::db::tuner::ticks::replay::calibrate_clocks`.
//!
//! The same load also takes each core's replace round trip off the archived Entry lines — the
//! time a re-placed MoonShot order takes to reach the exchange — and the entry model replays
//! that core's orders on it (`Deal::round_trip_ms`); a core with too few re-places runs on the
//! model settings' one latency.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use moon_core::db::tuner::strategy_values_at;
use moon_core::db::tuner::ticks::replay::{self, ArchivedLines, Clocks};
use moon_core::db::tuner::ticks::{Deal, params};

use super::state::{DealKey, DealRow};

/// Core uid → its step lag, milliseconds.
static LAGS: OnceLock<Mutex<HashMap<u64, f64>>> = OnceLock::new();
/// Core uid → its replace round trip, milliseconds.
static ROUND_TRIPS: OnceLock<Mutex<HashMap<u64, f64>>> = OnceLock::new();

/// Bumped whenever a calibration changes some core's lag or round trip, so a consumer that
/// counted under the old values knows to look again.
static REVISION: AtomicU64 = AtomicU64::new(0);

fn held(
    cell: &'static OnceLock<Mutex<HashMap<u64, f64>>>,
) -> std::sync::MutexGuard<'static, HashMap<u64, f64>> {
    cell.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn lags() -> std::sync::MutexGuard<'static, HashMap<u64, f64>> {
    held(&LAGS)
}

/// Calibrate every core of `rows` off the archived Exit lines in `traces`, each row on the
/// strategy parameters as of its buy. A core with too few samples in these rows keeps what an
/// earlier load found for it; a core never calibrated steps on the plain schedule.
///
/// Args:
///     rows: The rows of the load.
///     traces: Their archived lines, by core and report id.
///     defaults: The strategy-field defaults of the live schema.
///     model: The model settings the rows are replayed under.
pub(super) fn calibrate_from<'a>(
    rows: impl IntoIterator<Item = &'a DealRow>,
    traces: &HashMap<DealKey, ArchivedLines>,
    defaults: &HashMap<String, f64>,
    model: moon_core::db::tuner::ticks::ModelSettings,
) {
    let keys = params::param_keys();
    let rows = rows
        .into_iter()
        .filter_map(|row| Some((&row.deal, traces.get(&row.deal.key())?)));
    let values = |deal: &Deal| {
        let core = Some(deal.core_uid);
        strategy_values_at(deal.strategy_id, core, deal.buy_ms, &keys)
    };
    let mut moved = false;
    for (core, clocks) in replay::calibrate_clocks(rows, values, defaults, model) {
        if let Some(lag) = clocks.step_lag_ms {
            moved |= lags().insert(core, lag) != Some(lag);
        }
        if let Some(round_trip) = clocks.round_trip_ms {
            moved |= held(&ROUND_TRIPS).insert(core, round_trip) != Some(round_trip);
        }
    }
    if moved {
        REVISION.fetch_add(1, Ordering::Relaxed);
    }
}

/// The calibration revision: moves whenever some core's lag or round trip changed.
pub(in crate::analytics::tuner) fn revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}

/// What the replay of `cores` steps on — each core's lag and round trip — folded into `hasher`.
pub(in crate::analytics::tuner) fn hash_calibration(
    hasher: &mut std::collections::hash_map::DefaultHasher,
    cores: impl IntoIterator<Item = u64>,
) {
    let mut cores: Vec<u64> = cores.into_iter().collect();
    cores.sort_unstable();
    cores.dedup();
    let lags = lags();
    let round_trips = held(&ROUND_TRIPS);
    for core in cores {
        let lag = lags.get(&core).map(|v| v.to_bits());
        let round_trip = round_trips.get(&core).map(|v| v.to_bits());
        super::signature::hash_debug(hasher, &(core, lag, round_trip));
    }
}

/// Put `core`'s calibration in force, as a load would.
#[cfg(test)]
pub(in crate::analytics::tuner) fn set_for_test(core: u64, lag: f64) {
    if lags().insert(core, lag) != Some(lag) {
        REVISION.fetch_add(1, Ordering::Relaxed);
    }
}

/// The clocks of `core` as some load calibrated them: a core none did steps on the plain schedule,
/// and its orders replay on the model settings' latency.
pub(super) fn clocks_of(core: u64) -> Clocks {
    Clocks {
        step_lag_ms: lags().get(&core).copied(),
        round_trip_ms: held(&ROUND_TRIPS).get(&core).copied(),
    }
}
