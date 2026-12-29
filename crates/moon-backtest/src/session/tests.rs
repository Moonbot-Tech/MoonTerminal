//! The session's side of the protocol, against a library made of two functions. The real one is
//! driven in `tests/bench`.

use std::sync::Mutex;

use super::*;
use crate::request::{DelayUs, Delays, Period, UnixUs};

/// What the fake library saw and says. One test at a time: a C function has no state of its own.
struct Fake {
    calls: Vec<Vec<u8>>,
    /// Answers to Get, given in turn; the last one stays.
    states: Vec<(i32, Vec<u8>)>,
    reply: Vec<u8>,
    closed: usize,
}

static FAKE: Mutex<Fake> = Mutex::new(Fake {
    calls: Vec::new(),
    states: Vec::new(),
    reply: Vec::new(),
    closed: 0,
});

/// `MoonBacktestLocalV1` of the fake.
unsafe extern "C" fn call(
    context: *mut *mut c_void,
    data: *const u8,
    len: i32,
    reply: *mut *const u8,
    written: *mut i32,
) -> i32 {
    let mut fake = FAKE.lock().unwrap();
    // SAFETY: the session passes its own live buffers, as the real library receives them.
    unsafe {
        let request = std::slice::from_raw_parts(data, len as usize).to_vec();
        let get = request[1] == Operation::Get as u8;
        fake.calls.push(request);
        *context = std::ptr::dangling_mut::<u8>().cast();
        let (code, body) = match get {
            true if fake.states.len() > 1 => fake.states.remove(0),
            true => fake.states[0].clone(),
            false => (0, Vec::new()),
        };
        fake.reply = body;
        *reply = fake.reply.as_ptr();
        *written = fake.reply.len() as i32;
        code
    }
}

/// `MoonBacktestCloseV1` of the fake.
unsafe extern "C" fn close(_context: *mut c_void) {
    FAKE.lock().unwrap().closed += 1;
}

/// Prepare the fake and run `test` alone with it.
fn with_fake(states: Vec<(i32, Vec<u8>)>, test: impl FnOnce(Library)) -> (Vec<Vec<u8>>, usize) {
    static ALONE: Mutex<()> = Mutex::new(());
    let _alone = ALONE.lock().unwrap_or_else(|lock| lock.into_inner());
    *FAKE.lock().unwrap() = Fake {
        calls: Vec::new(),
        states,
        reply: Vec::new(),
        closed: 0,
    };
    test(Library::fake(call, close));
    let mut fake = FAKE.lock().unwrap();
    (std::mem::take(&mut fake.calls), fake.closed)
}

/// The least a run can be given.
fn setup() -> Setup {
    let delay = DelayUs { min: 0, max: 0 };
    Setup {
        seed: 0,
        warmup: UnixUs::from_us(0),
        trade: Period {
            from: UnixUs::from_us(0),
            to: UnixUs::from_us(1),
        },
        events: true,
        delay_prints: false,
        exit_reasons: false,
        entry_snapshots: false,
        fixed_phase: false,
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
    }
}

/// A finished batch of no variants at all.
fn empty_batch() -> Vec<u8> {
    let mut out = vec![1];
    out.extend(4_u32.to_le_bytes());
    out.extend([0; 12]);
    out
}

#[test]
fn a_stop_asked_for_is_waited_for_and_the_tape_can_be_used_again() {
    let states = vec![
        (0, vec![0, 5, 0]),
        (0, vec![0, 6, 0]),
        (0, vec![2]),
        (422, b"no".to_vec()),
    ];
    let (calls, closed) = with_fake(states, |library| {
        let mut session = Session::new(library);
        let variant = Variant::text("", Vec::new());
        let mut seen = Vec::new();
        let stopped = session.run(History::Sources(&[]), &setup(), &variant, &mut |progress| {
            seen.push(progress);
            false
        });
        assert_eq!(stopped, Err(RunError::Cancelled));
        assert_eq!(seen, [5], "asked once, then left to finish");
        let refused = session.run(History::Previous, &setup(), &variant, &mut |_| true);
        assert_eq!(
            refused,
            Err(RunError::Refused(Refusal {
                code: 422,
                text: "no".into()
            }))
        );
    });
    let operations: Vec<u8> = calls.iter().map(|call| call[1]).collect();
    assert_eq!(operations, [1, 2, 3, 2, 2, 1, 2]);
    let (first, second) = (&calls[0], &calls[5]);
    assert_ne!(first[2..18], second[2..18], "every run has its own key");
    assert_eq!(second[18], 1, "repeats on a kept tape");
    assert_eq!(second[19..35], first[2..18], "the tape of the run before");
    assert_eq!(closed, 1);
}

#[test]
fn a_repeat_needs_a_run_before_it_and_makes_no_call() {
    let (calls, closed) = with_fake(vec![(0, vec![2])], |library| {
        let variant = Variant::text("", Vec::new());
        let answer =
            Session::new(library).run(History::Previous, &setup(), &variant, &mut |_| true);
        assert_eq!(answer, Err(RunError::NoHistory));
    });
    assert_eq!((calls.len(), closed), (0, 0));
}

/// The library still holds the tape before; going over it would answer for the wrong market.
#[test]
fn a_repeat_after_a_failed_start_does_not_go_back_to_an_older_tape() {
    let (calls, _) = with_fake(vec![(0, vec![2])], |library| {
        let mut session = Session::new(library);
        let variant = Variant::text("", Vec::new());
        let mut run = |history, setup| session.run(history, setup, &variant, &mut |_| true);
        let good = setup();
        let mut bad = setup();
        bad.trade.to = bad.trade.from;
        let too_many = vec![Source::bin(Vec::new()); 65_536];
        // The new rows are at fault, then the conditions they came with.
        for (rows, setup) in [(&too_many[..], &good), (&[], &bad)] {
            let first = run(History::Sources(&[]), &good);
            assert_eq!(first, Err(RunError::Cancelled));
            let failed = run(History::Sources(rows), setup);
            assert!(matches!(failed, Err(RunError::Input(_))));
            let repeat = run(History::Previous, &good);
            assert_eq!(repeat, Err(RunError::NoHistory));
        }
    });
    assert_eq!(calls.len(), 4);
}

#[test]
fn a_batch_answered_for_other_variants_is_not_believed() {
    with_fake(vec![(0, empty_batch())], |library| {
        let variant = Variant::text("", Vec::new());
        let answer = Session::new(library).run_batch(
            History::Sources(&[]),
            &setup(),
            &[&variant],
            &mut |_| true,
        );
        assert!(matches!(answer, Err(RunError::Reply(_))), "{answer:?}");
    });
}
