//! How much of its history a row must have read for its answer to count as complete — ONE rule,
//! read by the chart's "not enough history" note (`moon-ui-gpui`,
//! `chartdx::auto_figures_sync::job`) and by the screener's scan ([`super::scan`]), so a row the
//! chart calls complete is scanned, and a row it calls short is not, on the same bars.
//!
//! The share depends on what the row's answer is made of (`docs-internal/AUTO_FIGURES.md` §13.3):
//! a row that SAMPLES its bars ([`SAMPLE_HISTORY_PCT`]) or a CALENDAR row whose answer is a fact
//! about every bar of its period ([`CALENDAR_HISTORY_PCT`]).
//!
//! One row has no share at all: levels that live until the first wick (`super::first_wick`) are
//! complete on any bars that can hold one. Each such level is a fact of the bars after its turn and says
//! nothing of the ones before, so fewer bars than the row looks back over leave its oldest levels out
//! and change no other: a new installation, with 41 hours of a thousand-bar depth, has all the levels of
//! those hours.

use moon_core::config::auto_figures::{DetectorParams, LevelRule};

use super::extremes::day_of;

/// Share of `DetectorParams::bars_needed` a row that SAMPLES its bars must have read, in %, before
/// it counts as having its full history.
///
/// Not 100: the local 5-minute cache is written only while the terminal runs, so holes are
/// normal, and a pivot row whose resampled bars come out a few short has its answer all the same —
/// its levels are the turns of whatever bars it has. On the scenes' recorded set the 4h levels row
/// reads 68 of its 72 bars — 94 % — and calling that "not enough history" told the reader
/// something false about a row that found its levels. Below 90 % a missing day starts to be a
/// missing swing, and the note is worth showing. Calendar rows ask for all of it instead.
pub const SAMPLE_HISTORY_PCT: u64 = 90;

/// Share of `DetectorParams::bars_needed` a CALENDAR row (period extreme, period level, volume
/// profile) must have read, in %: all of it.
///
/// Such a row's answer is a fact about every bar of its period, not a sample of them: the period's
/// open IS its first bar, its high or low may be in any one bar, and every bar's volume moves the
/// profile's POC. One bar missing can therefore change or erase the line itself — and a line that
/// is silently missing or wrong is exactly what the note must not hide. The alternative ("short
/// only when the detector found nothing") was rejected: a period-level row with the day open found
/// and the week open lost finds something, and a week high taken from an incomplete week is found
/// too — wrong, and unmarked.
pub const CALENDAR_HISTORY_PCT: u64 = 100;

/// The share of `bars_needed` a row of `params` must read to count as complete, in % — by what its
/// answer is made of. Exhaustive on purpose: a new detector kind has to say which it is.
///
/// A formation samples its bars like the pivot rows it is built from: its sides run through
/// whatever swings the bars hold.
pub fn full_history_pct(params: &DetectorParams) -> u64 {
    match params {
        DetectorParams::Swing(_)
        | DetectorParams::Trend(_)
        | DetectorParams::Squeeze(_)
        | DetectorParams::Formation(_)
        // One bar needed: 90 % and 100 % of it are the same test.
        | DetectorParams::RoundLevels(_) => SAMPLE_HISTORY_PCT,
        DetectorParams::PeriodExtreme(_)
        | DetectorParams::PeriodLevel(_)
        | DetectorParams::VolumeProfile(_) => CALENDAR_HISTORY_PCT,
    }
}

/// Whether `have` closed bars are a full history for a row of `params` that needs `needed` — at
/// least [`full_history_pct`] % of them, or for levels that live until the first wick enough for one
/// turn: its left side, itself and a bar after it. Integer arithmetic, so the boundary is exact: 9 of
/// 10 bars is 90 %, not 89.99…
pub fn history_full(have: usize, needed: u32, params: &DetectorParams) -> bool {
    if let DetectorParams::Swing(p) = params {
        if p.rule == LevelRule::FirstWick {
            return have >= usize::from(p.pivot_left) + 2;
        }
    }
    (have as u64).saturating_mul(100) >= u64::from(needed) * full_history_pct(params)
}

/// `needed` as the completeness check counts it ([`history_full`]): for a row read from daily bars
/// ([`DetectorParams::reads_day_so_far`]) on a market known to have been listed at `listed_ms`, no
/// more than the whole days from the listing to `reference_ms` — today, which may not have a bar
/// yet, not counted. Every other row's `needed` as is.
///
/// A coin listed in March has fewer days than a year holds, and all of them are its year: without
/// this its year row would say "not enough history" for ever, and the scan would never run it. Only
/// the check counts fewer; the detector is still handed up to `needed` bars, so the listing day
/// itself is never cut off the front.
pub fn needed_since_listing(
    needed: u32,
    params: &DetectorParams,
    listed_ms: Option<f64>,
    reference_ms: f64,
) -> u32 {
    let Some(listed) = listed_ms.filter(|l| l.is_finite() && params.reads_day_so_far()) else {
        return needed;
    };
    let days = day_of(reference_ms) - day_of(listed);
    needed.min(u32::try_from(days.max(1)).unwrap_or(u32::MAX))
}

#[cfg(test)]
mod tests;
