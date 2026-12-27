//! Persist retired core identities under the station's report-replica lease.

use std::path::Path;

use anyhow::Context;
use moon_core::config::paths;

/// Raise the station-owned watermark before admitting cores, never lowering it after removal.
/// The caller holds the report-replica lease, which serializes stations sharing this data root.
pub fn raise(floor: &mut u64) -> u64 {
    let observed = crate::cores::observed_high_water(*floor);
    let saved = raise_at(
        &paths::station_core_uid_path(),
        observed,
        &paths::damaged_reports_dir(),
    )
    .unwrap_or_else(|error| {
        log::error!("station uid history unavailable: {error:#}; new core allocation disabled");
        u64::MAX
    });
    // Retain the last real observation even when writing it to disk failed.
    if observed != u64::MAX {
        *floor = if saved == u64::MAX { observed } else { saved };
    }
    saved
}

/// Read and atomically replace a watermark; malformed or inaccessible state refuses admission.
fn raise_at(path: &Path, observed: u64, root: &Path) -> anyhow::Result<u64> {
    if observed == u64::MAX {
        return Ok(u64::MAX);
    }
    let saved = match std::fs::read_to_string(path) {
        Ok(text) => Some(
            text.trim()
                .parse::<u64>()
                .context("invalid station uid watermark")?,
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).context("read station uid watermark"),
    };
    // An old build persisted a read failure as MAX. Real TOML and SQLite ids fit in i64.
    let saved = saved.filter(|id| *id != u64::MAX);
    // A fresh replica cannot seed a legacy station if old IDs may survive only
    // in a recovery snapshot. That remains true after a restart.
    if saved.is_none() && root.try_exists()? {
        for entry in std::fs::read_dir(root)? {
            let entry = entry?;
            anyhow::ensure!(
                !entry.file_type()?.is_dir()
                    || !paths::report_recovery_metadata_path(&entry.path()).try_exists()?,
                "replaced report has no UID history, restore the last assigned UID in station-core-uid.txt"
            );
        }
    }
    let high_water = observed.max(saved.unwrap_or(0));
    if saved != Some(high_water) {
        moon_core::config::write_file_atomic(
            path,
            format!("{high_water}\n").as_bytes(),
            "station uid watermark",
        )?;
    }
    Ok(high_water)
}

#[cfg(test)]
mod tests;
