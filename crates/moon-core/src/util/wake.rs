//! The computer woke from sleep.
//!
//! While the computer sleeps the terminal receives nothing, yet the core on its server keeps
//! trading and recording. On waking the live feed simply resumes under the same `MoonClient` —
//! after a soft reconnect, or with no reconnect at all when packets arrive before MoonProto's
//! silence check runs — so its install epoch does not move, and nothing marks the hole: the chart
//! archive is asked once per client and core process, and the CoinCard ring only while its newest
//! bar is missing, which the live tail fills at once. [`epoch`] counts the wakes, so the chart read
//! path can ask the core again.
//!
//! A sleep is told by the wall clock: a watcher thread looks every [`LOOK`], and a look that finds
//! more than [`SLEPT`] of wall time gone means the whole process was suspended. A forward clock
//! correction of the same size reads as a wake too; it costs one extra archive request per open
//! chart, nothing more.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// How often the watcher looks.
const LOOK: Duration = Duration::from_secs(5);

/// Wall time between two looks past which the process was suspended — twelve looks, so a loaded
/// machine that starves the watcher for a while is not taken for a sleep.
const SLEPT: Duration = Duration::from_secs(60);

/// Wakes seen since the watcher started.
static EPOCH: AtomicU64 = AtomicU64::new(0);

/// Set once the watcher was spawned (or failed to be).
static STARTED: OnceLock<()> = OnceLock::new();

/// How many times the computer woke since the watcher started; 0 before any.
///
/// Starts the watcher on the first call, so a process that never reads a chart never runs it.
/// Two atomic loads afterwards: cheap enough for the chart read path.
pub fn epoch() -> u64 {
    STARTED.get_or_init(|| {
        let spawned = std::thread::Builder::new()
            .name("wake-watch".into())
            .spawn(watch);
        if let Err(e) = spawned {
            log::warn!("wake: watcher not started: {e}");
        }
    });
    EPOCH.load(Ordering::Relaxed)
}

/// The watcher's loop: one wall-clock look every [`LOOK`], for the life of the process.
fn watch() {
    let mut last = SystemTime::now();
    loop {
        std::thread::sleep(LOOK);
        let now = SystemTime::now();
        // A clock set backwards fails here and reads as no time gone: never a wake.
        let gone = now.duration_since(last).unwrap_or_default();
        if gone > SLEPT {
            EPOCH.fetch_add(1, Ordering::Relaxed);
            log::info!("wake: the process was suspended for {}s", gone.as_secs());
        }
        last = now;
    }
}
