//! Each core's PriceDown step lag, calibrated off the archived Exit lines of the rows an axis
//! load read, and held for the whole process: every path that replays a row — the load, the
//! fetch job, the startup autoload — reads it from here, so a row replayed anywhere steps on
//! the clock the last load found for its core. Only the load calibrates — a fetch walks one
//! cluster at a time, too few lines to take a median from — so a replay before the first load
//! of the axis in this process runs its core on the plain schedule; the load's own stage C
//! replays every row after calibrating, which is what the table and the variants then read.
//! The calibration itself is `moon_core::db::tuner::ticks::calibrate`.
//!
//! The same load also takes each core's replace round trip off the archived Entry lines — the
//! time a re-placed MoonShot order takes to reach the exchange — and the entry model replays
//! that core's orders on it (`Deal::round_trip_ms`); a core with too few re-places runs on the
//! model settings' one latency.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use moon_core::db::tuner::strategy_values_at;
use moon_core::db::tuner::ticks::{calibrate, params};

use super::load::ArchivedLines;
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
    let mut samples: HashMap<u64, Vec<i64>> = HashMap::new();
    let mut round_trips: HashMap<u64, Vec<i64>> = HashMap::new();
    for row in rows {
        // Only MoonShot: another kind's entry line moves on its own
        // rules and would skew the median a MoonShot of the same core runs on.
        if let Some(points) = traces
            .get(&row.deal.key())
            .filter(|_| row.deal.kind == moon_core::db::tuner::ticks::entry::KIND_MOONSHOT)
            .and_then(|lines| lines.entry_points.as_deref())
        {
            round_trips
                .entry(row.deal.core_uid)
                .or_default()
                .extend(calibrate::replace_round_trip_samples(points));
        }
        // Two steps at least, after the take: nothing shorter holds a pair of steps.
        let Some(points) = traces
            .get(&row.deal.key())
            .and_then(|lines| lines.exit_points.as_deref())
            .filter(|points| points.len() >= 3)
        else {
            continue;
        };
        let Some(values) = strategy_values_at(
            row.deal.strategy_id,
            Some(row.deal.core_uid),
            row.deal.buy_ms,
            &keys,
        ) else {
            continue;
        };
        let exit = params::exit_params(
            &params::StrategyValues {
                values: &values,
                defaults,
            },
            model,
        );
        samples
            .entry(row.deal.core_uid)
            .or_default()
            .extend(calibrate::step_lag_samples(&row.deal, &exit, points));
    }
    let mut moved = false;
    let mut store = lags();
    for (core, mut core_samples) in samples {
        if let Some(lag) = calibrate::median_step_lag(&mut core_samples) {
            moved |= store.insert(core, lag) != Some(lag);
        }
    }
    drop(store);
    let mut store = held(&ROUND_TRIPS);
    for (core, mut core_samples) in round_trips {
        if let Some(round_trip) = calibrate::median_step_lag(&mut core_samples) {
            moved |= store.insert(core, round_trip) != Some(round_trip);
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

/// The step lag of `core`, milliseconds; 0 when no load has calibrated it.
pub(super) fn step_lag_of(core: u64) -> f64 {
    lags().get(&core).copied().unwrap_or(0.0)
}

/// The replace round trip of `core`, milliseconds; `None` when no load has calibrated it, and
/// its orders replay on the model settings' latency.
pub(super) fn round_trip_of(core: u64) -> Option<f64> {
    held(&ROUND_TRIPS).get(&core).copied()
}
