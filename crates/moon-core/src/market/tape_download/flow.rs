//! One market's proved prints on their way into the stores and the collection.
//!
//! Five-minute candles are folded out of all of them, then the conditions decide what is stored;
//! without conditions everything is. The prints are filed first and named by the collection right
//! after, a proved portion at a time, and only for that long is the store's cleaning held off. What
//! was read is told apart from what was kept: without conditions with every portion, with them when
//! the cutter's run has ended, for a run begun in the middle would cut otherwise.

use std::borrow::Cow;

use moon_market_record::candles::ChartCandle;
use moon_market_record::cut::{Conditions, Cutter, FiveFold};
use moon_market_record::fetch::bulk::{Cause, Gap};
use moon_market_record::fetch::venue_caps::TickValue;
use moon_market_record::store::tiles::TileSource;
use moon_market_record::store::trade::CleaningHold;
use moon_market_record::units::{part_in_coins, to_coins};
use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::Tick;

use super::desk::Desk;
use super::{Halt, Reason};

/// A whole period is stored in stretches of an hour, as the cutter's long ones are.
const HOUR_MS: i64 = 3_600_000;
/// Stored prints are read a day at a time.
const DAY_MS: i64 = 24 * HOUR_MS;

/// Prints without a hole between them.
struct Run {
    from_ms: i64,
    through_ms: i64,
    /// `None` where quantities are not known in coins: such a candle would tell a false volume.
    fold: Option<FiveFold>,
    /// The stretches cut out of it so far.
    kept: Vec<(i64, i64)>,
    /// What of it was read off the store and need not be stored again.
    own: Coverage,
    /// Without conditions: prints not stored yet, the moment they begin at, and the first moment
    /// the collection does not have.
    slice: Vec<Tick>,
    slice_from_ms: i64,
    filed_from_ms: i64,
}

/// What came of a market.
#[derive(Debug, Default)]
pub(super) struct Found {
    /// Whether there was anything to read at all, silence included.
    pub any: bool,
    /// The stretches now in the collection.
    pub kept: Coverage,
    /// Why parts of it are not to be had.
    pub reasons: Vec<Reason>,
}

pub(super) struct Flow<'a> {
    desk: &'a Desk<'a>,
    /// What the store held of the market when its turn came.
    held: Coverage,
    value: TickValue,
    conditions: Conditions,
    /// `None` without conditions.
    cutter: Option<Cutter>,
    run: Option<Run>,
    /// Folded and not stored yet.
    fives: Vec<ChartCandle>,
    /// Stored, and not named by the collection yet.
    fresh: Vec<(i64, i64)>,
    guard: Option<CleaningHold>,
    found: Found,
}

/// Why a stretch is missing, and whether asking again later may bring it.
fn reason_of(cause: Cause) -> (Reason, bool) {
    match cause {
        Cause::NotPublished => (Reason::NotYet, true),
        Cause::Refused(why) => (Reason::Refused(why), true),
        Cause::Damaged(why) => (Reason::Damaged(why), true),
        Cause::NoFile | Cause::Missing { .. } => (Reason::NoTrades, false),
        Cause::OutOfRetention => (Reason::TooOld, false),
        Cause::NoSource => (Reason::NoSource, false),
    }
}

impl<'a> Flow<'a> {
    /// Args:
    ///     held: What the store holds of the market.
    ///     value: What the venue's quantities count, [`TickValue::Unknown`] where nobody says.
    pub fn new(
        desk: &'a Desk<'a>,
        conditions: &Conditions,
        held: Coverage,
        value: TickValue,
    ) -> Self {
        Self {
            desk,
            held,
            value,
            conditions: *conditions,
            cutter: (!conditions.keeps_all()).then(|| Cutter::new(conditions)),
            run: None,
            fives: Vec::new(),
            fresh: Vec::new(),
            guard: None,
            found: Found::default(),
        }
    }

    pub fn desk(&self) -> &'a Desk<'a> {
        self.desk
    }

    fn is_sized(&self) -> bool {
        self.value != TickValue::Unknown
    }

    /// Whether there is room for a file: for its prints on their way and, without conditions, in the
    /// store.
    ///
    /// Args:
    ///     wanted: Bytes of the part of it that is wanted.
    ///     whole: Bytes of all of it.
    pub fn check_room(&self, wanted: u64, whole: u64) -> Result<(), Halt> {
        let stored = match self.cutter {
            None => super::stored_bytes(wanted),
            Some(_) => 0,
        };
        self.desk.check_room(stored, whole / 2)
    }

    /// Before a portion: hold the cleaning off, until [`Self::settle`].
    pub fn open(&mut self) {
        if self.guard.is_none() {
            self.guard = Some(self.desk.trades.hold_cleaning());
        }
    }

    /// Take prints that are all there were from one moment through another.
    pub fn prints(&mut self, from_ms: i64, ticks: &[Tick], through_ms: i64) -> Result<(), Halt> {
        let in_coins = match self.value {
            TickValue::Base | TickValue::Unknown => Cow::Borrowed(ticks),
            value => {
                let mut coins = ticks.to_vec();
                to_coins(&mut coins, TileSource::Venue, value);
                Cow::Owned(coins)
            }
        };
        self.feed(from_ms, ticks, &in_coins, self.is_sized(), through_ms)
    }

    fn feed(
        &mut self,
        from_ms: i64,
        ticks: &[Tick],
        in_coins: &[Tick],
        is_sized: bool,
        through_ms: i64,
    ) -> Result<(), Halt> {
        self.desk.go_on()?;
        if through_ms < from_ms {
            return Ok(());
        }
        if self.run.is_none() {
            self.begin(from_ms)?;
        }
        let Some(run) = &mut self.run else {
            return Ok(());
        };
        if is_sized {
            let fold = run.fold.get_or_insert_with(|| FiveFold::new(from_ms, None));
            fold.push(in_coins, &mut self.fives);
        } else if let Some(fold) = run.fold.take() {
            fold.finish(from_ms - 1, &mut self.fives);
        }
        match &mut self.cutter {
            Some(cutter) => cutter
                .push_counted(ticks, in_coins)
                .map_err(|why| Halt::Coin(Reason::Damaged(why.to_string())))?,
            None => run.slice.extend_from_slice(ticks),
        }
        run.through_ms = through_ms;
        self.store(false)
    }

    fn begin(&mut self, from_ms: i64) -> Result<(), Halt> {
        let looks_back = self.conditions.looks_back_ms();
        if let Some(cutter) = &mut self.cutter {
            let before = match looks_back {
                0 => Vec::new(),
                _ => {
                    // This may wait for the exchange, and all that is stored is named by now.
                    self.guard = None;
                    let before = self.desk.candles_before(from_ms, looks_back)?;
                    self.guard = Some(self.desk.trades.hold_cleaning());
                    before
                }
            };
            cutter.begin(from_ms, &before);
        }
        let price = || self.desk.close_before(from_ms);
        self.run = Some(Run {
            from_ms,
            through_ms: from_ms - 1,
            fold: (self.is_sized()).then(|| FiveFold::new(from_ms, price())),
            kept: Vec::new(),
            own: Coverage::none(),
            slice: Vec::new(),
            slice_from_ms: from_ms,
            filed_from_ms: from_ms,
        });
        self.found.any = true;
        Ok(())
    }

    /// Store what is decided on.
    ///
    /// Args:
    ///     all: Without conditions the hour begun too.
    fn store(&mut self, all: bool) -> Result<(), Halt> {
        let Some(run) = &mut self.run else {
            return Ok(());
        };
        let Some(cutter) = &mut self.cutter else {
            let mut done = 0;
            while run.slice_from_ms <= run.through_ms {
                let hour = run.slice_from_ms.div_euclid(HOUR_MS) * HOUR_MS + HOUR_MS - 1;
                if hour > run.through_ms && !all {
                    break;
                }
                let to_ms = hour.min(run.through_ms);
                let rest = &run.slice[done..];
                let count = rest.partition_point(|tick| tick.time_ms as i64 <= to_ms);
                let span = (run.slice_from_ms, to_ms);
                (self.desk).add(Coverage::one(span), rest[..count].to_vec())?;
                done += count;
                run.slice_from_ms = to_ms + 1;
            }
            run.slice.drain(..done);
            return Ok(());
        };
        for piece in cutter.take_pieces() {
            let span = (piece.from_ms, piece.to_ms);
            let own = run.own.clip(&Coverage::one(span));
            if !own.is_empty() && !self.desk.held(span)?.covers(&own) {
                return Err(Halt::Coin(Reason::Cleaned));
            }
            let covered = Coverage::one(span).minus(&own);
            if !covered.is_empty() {
                self.desk.add(covered, piece.prints)?;
            }
            run.kept.push(span);
            self.fresh.push(span);
        }
        Ok(())
    }

    /// Have the collection name what is stored: until then nothing protects it.
    fn name(&mut self) -> Result<(), Halt> {
        if let (Some(run), None) = (&mut self.run, &self.cutter) {
            let span = (run.filed_from_ms, run.slice_from_ms - 1);
            if span.0 <= span.1 {
                self.desk.filed(span, &[span])?;
                run.filed_from_ms = run.slice_from_ms;
                self.found.kept.add(span);
            }
        }
        let fresh = std::mem::take(&mut self.fresh);
        if !fresh.is_empty() {
            self.desk.keep(&fresh)?;
            fresh.iter().for_each(|&span| self.found.kept.add(span));
        }
        self.desk.store_fives(std::mem::take(&mut self.fives));
        Ok(())
    }

    /// After a portion: all that is decided on is stored and named, and the store may be cleaned.
    pub fn settle(&mut self) -> Result<(), Halt> {
        self.store(true)?;
        self.name()?;
        self.guard = None;
        Ok(())
    }

    /// The work ends in the middle of a portion: what is stored of it stays.
    pub fn rescue(&mut self) {
        if let Err(halt) = self.name() {
            log::warn!("tape download: the last portion is not named: {halt:?}");
        }
        self.guard = None;
    }

    /// Prints are missing: what lies before says nothing of what follows. Where the store has them
    /// all the same, they are taken from there.
    pub fn gap(&mut self, gap: Gap) -> Result<(), Halt> {
        let all = Coverage::one((gap.from_ms, gap.to_ms));
        let held = self.held.clip(&all);
        let lost = all.minus(&held);
        let (reason, may_come) = reason_of(gap.cause);
        if !lost.is_empty() {
            self.found.reasons.push(reason);
        }
        let held = held.spans().iter().map(|&span| (span, true));
        let mut parts: Vec<_> = held
            .chain(lost.spans().iter().map(|&span| (span, false)))
            .collect();
        parts.sort_unstable();
        for (span, is_held) in parts {
            if is_held {
                self.stored(span)?;
                continue;
            }
            self.end_run()?;
            if !may_come {
                // The exchange has answered: there is nothing.
                self.desk.filed(span, &[])?;
            }
        }
        Ok(())
    }

    /// Take a stretch the store holds. The cleaning is held off already.
    pub fn stored(&mut self, span: (i64, i64)) -> Result<(), Halt> {
        if self.cutter.is_none() {
            // Nothing is asked of its prints. The candles over it came when it was stored; for a
            // tape a core recorded the page has its "Download 5m".
            self.end_run()?;
            let held = self.desk.held(span)?.clip(&Coverage::one(span));
            for &span in held.spans() {
                self.desk.filed(span, &[span])?;
                self.found.kept.add(span);
                self.found.any = true;
            }
            if !held.contains(span) {
                self.found.reasons.push(Reason::Cleaned);
            }
            self.desk.seen(span.1);
            return Ok(());
        }
        if self.run.is_none() {
            // Before anything is read: it may let go of the cleaning for a while.
            self.begin(span.0)?;
        }
        let mut from_ms = span.0;
        while from_ms <= span.1 {
            let to_ms = (from_ms + DAY_MS - 1).min(span.1);
            for stored in self.desk.read((from_ms, to_ms))? {
                let part = (stored.from_ms.max(from_ms), stored.to_ms.min(to_ms));
                if part.0 != from_ms {
                    break;
                }
                let inside = |tick: &&Tick| (part.0..=part.1).contains(&(tick.time_ms as i64));
                let ticks: Vec<Tick> = stored.ticks.iter().filter(inside).copied().collect();
                let (in_coins, is_sized) =
                    part_in_coins(&stored.ticks, stored.source, self.value, part);
                if !is_sized && self.conditions.looks_back_ms() > 0 {
                    return Err(Halt::Coin(Reason::NoContractSize));
                }
                self.feed(part.0, &ticks, &in_coins, is_sized, part.1)?;
                if let Some(run) = &mut self.run {
                    run.own.add(part);
                }
                from_ms = part.1 + 1;
            }
            if from_ms <= to_ms {
                return Err(Halt::Coin(Reason::Cleaned));
            }
            self.desk.seen(to_ms);
        }
        Ok(())
    }

    /// The prints break off, or are at their end.
    pub fn end_run(&mut self) -> Result<(), Halt> {
        if self.run.is_none() {
            return Ok(());
        }
        self.open();
        if let Some(run) = &mut self.run {
            if let Some(fold) = run.fold.take() {
                fold.finish(run.through_ms, &mut self.fives);
            }
        }
        if let Some(cutter) = &mut self.cutter {
            cutter.end_run();
        }
        self.store(true)?;
        self.name()?;
        if let (Some(run), Some(_)) = (self.run.take(), &self.cutter) {
            self.desk.filed((run.from_ms, run.through_ms), &run.kept)?;
        }
        Ok(())
    }

    /// The market is gone over.
    pub fn finish(mut self) -> Result<Found, Halt> {
        self.end_run()?;
        Ok(self.found)
    }
}
