//! Moonbot's backtest, run on this machine from recorded tape.
//!
//! The calculation itself is Moonbot's closed library, `MoonBacktest.dll` / `libMoonBacktest.so` /
//! `libMoonBacktest.dylib`: the same strategy code the core trades with, replayed over prints. This
//! crate is everything around it, and nothing of the terminal:
//!
//! - [`library`] obtains the library, checks Moonbot's signature, keeps the previous build and
//!   loads one build per process;
//! - [`request`] is what goes in: the tape, the markets, the profile, the strategies;
//! - [`session`] owns one library context and runs one request at a time;
//! - [`remote`] is the same request and reply for a run a connected core makes;
//! - [`reply`] is what comes out: the summary, the deals, the annotated events;
//! - [`pool`] spreads many tapes, each with its own variants of settings, over a bounded number of
//!   threads;
//! - [`tuner`] runs the tuner's closed trades through all of that, and answers in the types the
//!   Entry/Exit axis already shows.
//!
//! Every call here blocks — a run for milliseconds to seconds, a download for as long as the
//! network takes. The caller keeps them off the UI thread.
//!
//! The library exists for Windows x86-64, Linux x86-64 with glibc and macOS on Apple silicon.
//! Elsewhere the crate still builds, and [`library::Installer`] answers
//! [`library::InstallError::Unsupported`].

pub mod library;
pub mod pool;
pub mod remote;
pub mod reply;
pub mod request;
pub mod session;
pub mod tuner;
