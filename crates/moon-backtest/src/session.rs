//! One context of the library: a run at a time, and the tape kept between runs.
//!
//! A call blocks until its run is over. The run itself goes in a thread of the library, so a
//! session costs one busy thread while it runs and none in between.

use std::ffi::c_void;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::library::Library;
use crate::reply::{self, Malformed, Refusal, Report, State};
use crate::request::{self, InputError, Setup, Source, Variant};

/// The protocol's version, the first byte of every request.
const PROTOCOL: u8 = 1;

/// The shortest and the longest wait between two looks at a run.
const LOOK_EVERY: (Duration, Duration) = (Duration::from_micros(200), Duration::from_millis(25));

/// The library's operations.
#[derive(Clone, Copy)]
#[repr(u8)]
enum Operation {
    Start = 1,
    Get = 2,
    Stop = 3,
}

/// Why a run has no result.
#[derive(Debug, PartialEq)]
pub enum RunError {
    /// The request could not be written.
    Input(InputError),
    /// A run was asked to use the tape of the one before it, and there was none.
    NoHistory,
    /// The library refused the request, or failed on it.
    Refused(Refusal),
    /// The library's reply does not have the documented layout.
    Reply(Malformed),
    /// The caller stopped it.
    Cancelled,
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Input(cause) => cause.fmt(f),
            Self::NoHistory => f.write_str("no earlier run left its tape to repeat on"),
            Self::Refused(cause) => cause.fmt(f),
            Self::Reply(cause) => cause.fmt(f),
            Self::Cancelled => f.write_str("the run was cancelled"),
        }
    }
}

impl std::error::Error for RunError {}

impl From<InputError> for RunError {
    fn from(cause: InputError) -> Self {
        Self::Input(cause)
    }
}

impl From<Malformed> for RunError {
    fn from(cause: Malformed) -> Self {
        Self::Reply(cause)
    }
}

/// The tape a run goes over.
#[derive(Clone, Copy, Debug)]
pub enum History<'a> {
    /// These rows; the session keeps a copy for [`Self::Previous`].
    Sources(&'a [Source]),
    /// The rows of the session's last run, not copied again. Everything else — account, orders,
    /// candles — starts anew, from the [`Setup`] given.
    Previous,
}

/// Told of a run's progress, in hundredths of a per cent of the tape; answers whether to go on.
pub type Watch<'a> = dyn FnMut(u16) -> bool + 'a;

/// One context of the library. Dropping it stops its run and frees its tape.
pub struct Session {
    library: Library,
    context: *mut c_void,
    /// The key of the run whose rows the library holds; `None` before the first, and after a run
    /// over new rows that was not accepted.
    last: Option<[u8; 16]>,
}

// SAFETY: the protocol asks for the calls on one context to come one after another, not from one
// thread. `&mut self` on every call gives the first, and the crate's bench checks the second.
unsafe impl Send for Session {}

impl Session {
    /// A context with no tape. The library allocates it on the first run.
    pub fn new(library: Library) -> Self {
        Self {
            library,
            context: std::ptr::null_mut(),
            last: None,
        }
    }

    /// Run one variant to the end.
    ///
    /// Args:
    ///     history: The tape.
    ///     setup: Everything around the strategies.
    ///     variant: The strategies.
    ///     watch: Called between looks at the run; `false` stops it.
    ///
    /// Returns:
    ///     The report, with events if the setup asks for them.
    pub fn run(
        &mut self,
        history: History<'_>,
        setup: &Setup,
        variant: &Variant,
        watch: &mut Watch<'_>,
    ) -> Result<Report, RunError> {
        let conditions = request::encode_one(setup, variant);
        self.finish(history, conditions, watch, |sections| {
            Ok(reply::report(sections)?)
        })
    }

    /// Run several variants over one pass of the tape, each with its own account and orders.
    ///
    /// Args:
    ///     history: The tape.
    ///     setup: What the variants share.
    ///     variants: The strategies of each, all in one form. Settings of one strategy share the
    ///         most work; two different strategies share only the market.
    ///     watch: Called between looks at the run; `false` stops it.
    ///
    /// Returns:
    ///     One answer a variant, in their order; a variant the library refuses fails alone.
    pub fn run_batch(
        &mut self,
        history: History<'_>,
        setup: &Setup,
        variants: &[&Variant],
        watch: &mut Watch<'_>,
    ) -> Result<Vec<Result<Report, Refusal>>, RunError> {
        let conditions = request::encode_batch(setup, variants);
        self.finish(history, conditions, watch, |[answers, _, _]| {
            let answers = reply::batch(answers)?;
            if answers.len() != variants.len() {
                return Err(Malformed("it answers another number of variants").into());
            }
            Ok(answers)
        })
    }

    /// Start a run, wait for it, and read its sections.
    ///
    /// The wait between two looks is a twentieth of the time the run has taken, within
    /// [`LOOK_EVERY`]: a run of ten milliseconds is seen finished half a millisecond late, one of
    /// a second is asked forty times a second.
    fn finish<T>(
        &mut self,
        history: History<'_>,
        conditions: Result<Vec<u8>, InputError>,
        watch: &mut Watch<'_>,
        read: impl FnOnce([&[u8]; 3]) -> Result<T, RunError>,
    ) -> Result<T, RunError> {
        if matches!(history, History::Sources(_)) {
            // Were this start to fail, a repeat would silently go over the tape before it.
            self.last = None;
        }
        let conditions = conditions?;
        let key = next_key();
        let mut start = request_head(Operation::Start, key);
        match history {
            History::Sources(sources) => request::encode_history(&mut start, sources)?,
            History::Previous => {
                start.push(1);
                start.extend(self.last.ok_or(RunError::NoHistory)?);
            }
        }
        start.extend(conditions);
        self.call(&start)?;
        // The library has its own copy; ours is up to several megabytes for the whole wait.
        drop(start);
        self.last = Some(key);
        let get = request_head(Operation::Get, key);
        let started = Instant::now();
        let mut stopping = false;
        loop {
            match reply::state(self.call(&get)?)? {
                State::Done(_) if stopping => return Err(RunError::Cancelled),
                State::Done(sections) => return read(sections),
                State::Stopped => return Err(RunError::Cancelled),
                State::Running(progress) => {
                    if !stopping && !watch(progress) {
                        stopping = true;
                        self.call(&request_head(Operation::Stop, key))?;
                    }
                }
            }
            let (shortest, longest) = LOOK_EVERY;
            std::thread::sleep((started.elapsed() / 20).clamp(shortest, longest));
        }
    }

    /// Make one call on the context.
    ///
    /// Returns:
    ///     The reply, in the library's own memory: good until the next call, which the borrow
    ///     holds back.
    fn call(&mut self, request: &[u8]) -> Result<&[u8], RunError> {
        let len = i32::try_from(request.len()).map_err(|_| InputError::TooLong("the request"))?;
        let (mut reply, mut written) = (std::ptr::null(), 0);
        // SAFETY: `request` is readable for `len` bytes and is copied by the library; the two
        // outputs and the context are ours for the length of the call; calls on one context do
        // not overlap, `&mut self`.
        let code = unsafe {
            (self.library.call)(
                &mut self.context,
                request.as_ptr(),
                len,
                &mut reply,
                &mut written,
            )
        };
        let reply = match usize::try_from(written) {
            Ok(written) if written > 0 && !reply.is_null() => {
                // SAFETY: the library says it wrote this many bytes there, and keeps them until
                // the next call on this context.
                unsafe { std::slice::from_raw_parts(reply, written) }
            }
            _ => &[],
        };
        match code {
            0 => Ok(reply),
            code => Err(RunError::Refused(Refusal {
                code: code.unsigned_abs(),
                text: String::from_utf8_lossy(reply).into_owned(),
            })),
        }
    }
}

impl Drop for Session {
    /// End the context, waiting for its run to stop.
    fn drop(&mut self) {
        if !self.context.is_null() {
            // SAFETY: the context came from this library, is closed once and not used after.
            unsafe { (self.library.close)(self.context) }
        }
    }
}

/// The first 18 bytes of a request.
fn request_head(operation: Operation, key: [u8; 16]) -> Vec<u8> {
    let mut out = vec![PROTOCOL, operation as u8];
    out.extend(key);
    out
}

/// A run key no other run of this process has. The protocol asks for a random one to keep it
/// from other clients of a core; a context of our own has no other clients.
fn next_key() -> [u8; 16] {
    static RUNS: AtomicU64 = AtomicU64::new(1);
    u128::from(RUNS.fetch_add(1, Ordering::Relaxed)).to_le_bytes()
}

#[cfg(test)]
mod tests;
