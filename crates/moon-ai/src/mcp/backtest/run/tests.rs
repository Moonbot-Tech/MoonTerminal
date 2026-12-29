use super::*;

#[test]
fn a_library_too_old_ends_the_run_and_a_refused_tape_does_not() {
    let old = "MoonBacktest refused: Unsupported run flags (code 422)";
    assert!(matches!(refused(old.into()), Stopped::Unknown(_)));
    let tape = "MoonBacktest refused: Missing trades (code 422)";
    assert_eq!(refused(tape.into()), Stopped::Tape(tape.into()));
}

/// A job of nothing: what it asks of the library is all that is looked at.
fn job() -> Job {
    use moon_backtest::request::{DelayUs, Delays, Period, Setup, UnixUs};
    let (from, to) = (UnixUs::from_us(0), UnixUs::from_us(1));
    let delay = DelayUs { min: 0, max: 0 };
    Job {
        sources: Vec::new(),
        setup: Setup {
            seed: 0,
            warmup: from,
            trade: Period { from, to },
            events: false,
            exit_reasons: true,
            entry_snapshots: false,
            delay_prints: false,
            fixed_phase: true,
            timezone_minutes: 0,
            balance: 1.0,
            maker_fee: 0.0,
            taker_fee: 0.0,
            delays: Delays {
                market: delay,
                command: delay,
                reply: delay,
                private: delay,
            },
            markets: Vec::new(),
            tapes: Vec::new(),
            options: Vec::new(),
        },
        variants: Vec::new().into(),
    }
}

/// A library of before the snapshots refuses the whole request by its flags: the run goes on without
/// them, and is not asked for them again on every tape.
#[test]
fn a_library_that_cannot_tell_the_market_is_asked_once() {
    let mut job = job();
    let tells = AtomicBool::new(true);
    let mut asked = Vec::new();
    for _ in 0..2 {
        let done = with_snapshots(&tells, &mut job, |job| {
            asked.push(job.setup.entry_snapshots);
            if job.setup.entry_snapshots {
                return Err(refused("Unsupported run flags".into()));
            }
            Ok(Vec::new())
        });
        assert!(done.is_ok());
        assert!(!job.setup.entry_snapshots);
    }
    assert_eq!(asked, [true, false, false]);
}
