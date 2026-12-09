//! Carrying a core's strategy set over to its moved copy, through MoonProto.
//!
//! A settings snapshot normally carries the strategy file. When it does not, the new core starts
//! with a default set of its own — and every terminal that follows the core on its uid then reads
//! the real strategies as deleted and the default ones as new. So a move reads the old core's set
//! exactly as that core confirms it (rows in order, ids, folders, checked state) and writes it to
//! the new core. A core accepts a client's strategy under any unique id, the path a strategy
//! restore already takes, so the ids — and with them every terminal's strategy history and every
//! report row's `strategyid` — carry over. Strategies the new core holds beyond that set are
//! deleted.
//!
//! Checked strategies arrive checked: a moved core trades as the old one did.

use std::collections::HashSet;
use std::time::{Duration, Instant};

/// Connection configuration for reading or writing a strategy set.
pub use moonproto::ClientConfig;
use moonproto::{ConnectConfig, InitConfig, InitialStrategies, MoonClient, StrategySnapshot};

use crate::{view::StrategyView, wire::StrategyWire};

/// How often a wait below looks at the client's state again.
const POLL: Duration = Duration::from_millis(200);
/// How long a write waits for the target's own list before going on without it.
const SETTLE: Duration = Duration::from_secs(10);

/// A core's complete strategy set, as the core confirmed it.
#[derive(Clone)]
pub struct StrategySet {
    /// Every strategy, in the core's order.
    pub strategies: Vec<StrategySnapshot>,
    /// The core's folder tree, empty folders included.
    pub folders: Vec<String>,
}

/// What [`write_set`] changed on the target core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Carried {
    /// Strategies the target holds from the set after the write.
    pub written: usize,
    /// Strategies the target held beyond the set, deleted.
    pub deleted: usize,
}

/// Read the complete strategy set of the core at `cfg`.
pub fn read_set(cfg: ClientConfig, timeout: Duration) -> anyhow::Result<StrategySet> {
    let client = connect(cfg, timeout)?;
    let set = wait_for(&client, timeout, "the core's strategy list", |strats| {
        (strats.last_modified() != 0).then(|| StrategySet {
            strategies: strats
                .confirmed()
                .cloned()
                .map(|mut row| {
                    row.checked = strats
                        .confirmed_checked(row.strategy_id)
                        .unwrap_or(row.checked);
                    row
                })
                .collect(),
            folders: strats.folders().map(str::to_owned).collect(),
        })
    });
    let _ = client.disconnect();
    set
}

/// Make the core at `cfg` hold exactly `set`: its strategies with their ids, order, folders and
/// checked state, and none besides.
pub fn write_set(
    cfg: ClientConfig,
    set: &StrategySet,
    timeout: Duration,
) -> anyhow::Result<Carried> {
    let client = connect(cfg, timeout)?;
    let result = write_on(&client, set, timeout);
    let _ = client.disconnect();
    result
}

/// Carry and confirm a set on an open client before deleting destination-only rows.
pub fn write_on(
    wire: &impl StrategyWire,
    set: &StrategySet,
    timeout: Duration,
) -> anyhow::Result<Carried> {
    // A core that has never versioned its list — a fresh one holding only the default set it made
    // itself — sends no list on connect at all (measured on a 7.72 core). Give a versioned list a
    // moment to arrive, then go on either way.
    let _ = wait_for(wire, SETTLE, "the new core's strategy list", |strats| {
        (strats.last_modified() != 0 || strats.last_server_epoch() != 0).then_some(())
    });
    let wanted: HashSet<u64> = set.strategies.iter().map(|s| s.strategy_id).collect();
    // The folder tree can be sent only to a core that versions one; without it every row still
    // carries its folder in `path`, and only folders holding no strategy are left out.
    let has_folder_tree = wire
        .with_view(|strats| strats.folders_last_modified() != 0)
        .unwrap_or(false);
    if has_folder_tree {
        wire.sync_local_strategies_with_folders(set.strategies.clone(), set.folders.clone())?;
    } else {
        wire.sync_local_strategies(set.strategies.clone())?;
    }
    // The runtime can stage a checkbox only after the core publishes that row.
    wait_for(
        wire,
        timeout,
        "the new core to publish the strategies as sent",
        |view| matching_rows(view, set, &wanted).then_some(()),
    )?;
    // A snapshot does not transmit the check as a checked delta.
    let mut refused: Vec<_> = set
        .strategies
        .iter()
        .filter_map(|row| {
            wire.set_checked(row.strategy_id, row.checked)
                .err()
                .map(|error| format!("{}: {error}", row.strategy_id))
        })
        .collect();
    if let Err(error) = wire.send_checked_delta() {
        refused.push(format!("checked delta: {error}"));
    }
    anyhow::ensure!(
        refused.is_empty(),
        "the new core's strategy checks were not all sent ({})",
        refused.join("; ")
    );
    let extra = wait_for(
        wire,
        timeout,
        "the new core to confirm the strategies as sent",
        |view| {
            confirmed_rows(view, set, &wanted).then(|| {
                view.confirmed()
                    .map(|s| s.strategy_id)
                    .filter(|id| !wanted.contains(id))
                    .collect::<Vec<_>>()
            })
        },
    )?;
    // Every extra is asked for before any failure is reported: stopping at the first would leave
    // the rest on the core.
    let refused: Vec<String> = extra
        .iter()
        .filter_map(|id| wire.delete(*id, "").err().map(|e| format!("{id}: {e}")))
        .collect();
    anyhow::ensure!(
        refused.is_empty(),
        "the new core's own strategies were not all deleted ({})",
        refused.join("; ")
    );
    let deleted = extra.len();
    wait_for(
        wire,
        timeout,
        "the new core to delete its own strategies",
        |strats| {
            (strats.confirmed().count() == wanted.len() && confirmed_rows(strats, set, &wanted))
                .then_some(())
        },
    )?;
    Ok(Carried {
        written: wanted.len(),
        deleted,
    })
}

/// Compare the carried rows in order while allowing unrelated target rows until cleanup.
fn matching_rows(view: StrategyView<'_>, set: &StrategySet, wanted: &HashSet<u64>) -> bool {
    let mut actual = view
        .confirmed()
        .filter(|row| wanted.contains(&row.strategy_id));
    set.strategies.iter().all(|desired| {
        actual.next().is_some_and(|row| {
            row.strategy_id == desired.strategy_id
                && row.kind() == desired.kind()
                && row.path == desired.path
                && row.fields == desired.fields
        })
    }) && actual.next().is_none()
}

/// Require acknowledgement of the carried rows and their checked values.
fn confirmed_rows(view: StrategyView<'_>, set: &StrategySet, wanted: &HashSet<u64>) -> bool {
    matching_rows(view, set, wanted)
        && set
            .strategies
            .iter()
            .all(|row| view.confirmed_checked(row.strategy_id) == Some(row.checked))
}

/// Connect and wait until the client is ready, announcing no local strategies — what every
/// terminal announces, and a Full snapshot never deletes what it omits.
pub fn connect(cfg: ClientConfig, timeout: Duration) -> anyhow::Result<MoonClient> {
    let init = InitConfig {
        initial_strategies: Some(InitialStrategies::new(0, Vec::new())),
        ..Default::default()
    };
    MoonClient::connect_blocking(cfg, ConnectConfig::new(init), timeout)
        .map_err(|e| anyhow::anyhow!("MoonProto connect: {e}"))
}

/// Poll the client's strategy state until `ready` yields a value, or fail after `timeout` naming
/// `what` was awaited.
pub fn wait_for<T>(
    wire: &impl StrategyWire,
    timeout: Duration,
    what: &str,
    mut ready: impl FnMut(StrategyView<'_>) -> Option<T>,
) -> anyhow::Result<T> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(value) = wire.with_view(&mut ready).flatten() {
            return Ok(value);
        }
        anyhow::ensure!(
            Instant::now() < deadline,
            "timed out after {}s waiting for {what}",
            timeout.as_secs()
        );
        std::thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests;
