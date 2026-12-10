use super::*;

/// Midnight UTC on some day, and 25 s into the 02:00 minute two hours later.
const FROM: i64 = 1_700_006_400_000;
const NOW: i64 = FROM + 120 * HISTORY_TF_MS + 25_000;

fn bar(t: i64) -> [f64; 6] {
    [t as f64, 1.0, 1.0, 1.0, 1.0, 5.0]
}

/// Breakage: dropping the head check asks the venue again for a window the host already holds,
/// every minute the chart is open.
#[test]
fn a_series_from_the_window_start_asks_nothing() {
    let candles = [bar(FROM), bar(FROM + HISTORY_TF_MS)];
    assert_eq!(missing_head(&candles, FROM, NOW), None);
}

/// Breakage: asking up to `now` instead of the forming minute's open asks for a bar that is not
/// history yet, which the venue answers with a partial candle the cache then keeps.
#[test]
fn an_empty_series_asks_every_closed_minute_of_the_window() {
    let window = missing_head(&[], FROM, NOW).expect("the whole window is missing");
    assert_eq!(window.kind_min, 1);
    assert_eq!(window.from_ms, FROM);
    assert_eq!(window.to_ms, FROM + 120 * HISTORY_TF_MS);
    assert_eq!(window.min_ms, HISTORY_TF_MS);
}

/// Breakage: ending an empty series' window at the last closed minute makes every minute of an
/// untraded pair a fresh one-minute request, since the venue's memo has not seen it yet.
#[test]
fn an_empty_series_holds_its_window_end_for_a_quarter_hour() {
    for later in [0, 7, 14] {
        let now = NOW + later * HISTORY_TF_MS;
        let window = missing_head(&[], FROM, now).expect("the whole window is missing");
        assert_eq!(
            window.to_ms,
            FROM + 120 * HISTORY_TF_MS,
            "{later} min later"
        );
    }
    let next = missing_head(&[], FROM, NOW + 15 * HISTORY_TF_MS).expect("missing");
    assert_eq!(next.to_ms, FROM + 135 * HISTORY_TF_MS);
}

/// Breakage: a window that runs past the first held candle overlaps what the host's own prints
/// already built.
#[test]
fn a_late_series_asks_only_the_minutes_before_its_first_candle() {
    let first = FROM + 90 * HISTORY_TF_MS;
    let window = missing_head(&[bar(first), bar(first + HISTORY_TF_MS)], FROM, NOW)
        .expect("the head is missing");
    assert_eq!((window.from_ms, window.to_ms), (FROM, first));
}

/// Breakage: treating a quiet minute inside the series as a hole turns every illiquid pair into
/// a request a minute.
#[test]
fn a_quiet_minute_inside_the_series_is_not_asked_for() {
    let candles = [bar(FROM), bar(FROM + 5 * HISTORY_TF_MS)];
    assert_eq!(missing_head(&candles, FROM, NOW), None);
}

/// Breakage: only the forming minute held (a pair whose tape just began) must still ask for the
/// closed minutes before it, not stop at the forming bar.
#[test]
fn only_the_forming_minute_asks_the_closed_ones_before_it() {
    let forming = NOW.div_euclid(HISTORY_TF_MS) * HISTORY_TF_MS;
    let window = missing_head(&[bar(forming)], FROM, NOW).expect("the head is missing");
    assert_eq!((window.from_ms, window.to_ms), (FROM, forming));
}

/// A venue that records what it is asked: `busy` answers `fetching`, `room` the disk check.
#[derive(Default)]
struct FakeVenue {
    busy: std::cell::Cell<bool>,
    full: bool,
    asked: std::cell::RefCell<Vec<FillWindow>>,
    /// The venue picks a window up at once: `fetching` is true right after an ask.
    takes: bool,
}

impl TopUp for FakeVenue {
    fn fetching(&self) -> bool {
        self.busy.get()
    }

    fn room(&self, _bytes: u64) -> bool {
        !self.full
    }

    fn ask(&self, window: FillWindow) {
        self.asked.borrow_mut().push(window);
        if self.takes {
            self.busy.set(true);
        }
    }
}

/// The whole window from the cache, as it reads once the venue's bars landed.
fn landed(now: i64) -> Vec<[f64; 6]> {
    let (from, _) = coin_candle_window(CoinTfDto::M1, now);
    (0..120).map(|i| bar(from + i * HISTORY_TF_MS)).collect()
}

/// Breakage: a read that never asks the venue (the ask dropped) leaves a fresh pair's history
/// starting at its recorder lease, the defect this fixes; the station's wiring of the lent cache
/// is pinned by `station_contract.rs`.
/// Then, once the bars landed, a chart open for minutes asks nothing more: one fill per chart.
#[test]
fn a_fresh_pair_asks_the_venue_once_and_never_again_once_filled() {
    let venue = FakeVenue {
        takes: true,
        ..FakeVenue::default()
    };
    let (from, _) = coin_candle_window(CoinTfDto::M1, NOW);
    let first = compose(Some(&venue), Vec::new, from, NOW);
    assert!(first.pending, "the page must ask again shortly");
    assert_eq!(venue.asked.borrow().len(), 1);
    assert_eq!(venue.asked.borrow()[0].from_ms, from);
    venue.busy.set(false);
    for minute in 0..30 {
        let now = NOW + minute * HISTORY_TF_MS;
        let (from, _) = coin_candle_window(CoinTfDto::M1, now);
        let answer = compose(Some(&venue), || landed(now), from, now);
        assert_eq!(answer.candles.len(), 120);
        assert!(!answer.pending);
    }
    assert_eq!(
        venue.asked.borrow().len(),
        1,
        "a filled chart asks the venue again"
    );
}

/// Breakage: asking while a window is in flight adds a request per page read on top of
/// `kline_fill`'s own retries — every 3 s for the up-to-six minutes a failing window waits out.
#[test]
fn nothing_is_asked_while_a_window_is_in_flight() {
    let venue = FakeVenue::default();
    venue.busy.set(true);
    let (from, _) = coin_candle_window(CoinTfDto::M1, NOW);
    for _ in 0..100 {
        let answer = compose(Some(&venue), Vec::new, from, NOW);
        assert!(answer.pending);
    }
    assert!(venue.asked.borrow().is_empty());
}

/// Breakage: sampling `fetching` only after the read answers `pending: false` when the fill landed
/// between the two, and the page then waits a whole minute for bars already stored.
#[test]
fn a_fill_landing_during_the_read_still_answers_pending() {
    let venue = FakeVenue::default();
    venue.busy.set(true);
    let (from, _) = coin_candle_window(CoinTfDto::M1, NOW);
    let answer = compose(
        Some(&venue),
        || {
            venue.busy.set(false);
            Vec::new()
        },
        from,
        NOW,
    );
    assert!(answer.pending);
}

/// Breakage: dropping the reserve check lets a chart fill a station's disk past what its tape and
/// archive keep free.
#[test]
fn a_full_disk_asks_nothing() {
    let venue = FakeVenue {
        full: true,
        ..FakeVenue::default()
    };
    let (from, _) = coin_candle_window(CoinTfDto::M1, NOW);
    let answer = compose(Some(&venue), Vec::new, from, NOW);
    assert!(!answer.pending);
    assert!(venue.asked.borrow().is_empty());
}

/// Breakage: a host with no candle cache at all must still answer the prints it holds.
#[test]
fn without_a_cache_the_held_prints_still_answer() {
    let (from, _) = coin_candle_window(CoinTfDto::M1, NOW);
    let answer = compose(None, || landed(NOW), from, NOW);
    assert_eq!(answer.candles.len(), 120);
    assert!(!answer.pending);
    assert_eq!(answer.tf_ms, HISTORY_TF_MS);
}
