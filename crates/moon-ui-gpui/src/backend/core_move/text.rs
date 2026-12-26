//! A move's steps in the user's language: `moon_remote` reports them as data and says nothing.

use moon_remote::core_move::{MoveStep, MoveWarning};
use rust_i18n::t;

/// One progress line for `step`; `None` for a count still moving, which the settings row shows
/// in place — a line a second would push the move's real lines out of its capped log.
pub(super) fn step(step: &MoveStep) -> Option<String> {
    let line = match step {
        MoveStep::SnapshotReceiving { .. } => return None,
        MoveStep::SnapshotTaken { bytes, exchange } => t!(
            "core_move.step.snapshot",
            size = megabytes(*bytes as u64),
            exchange = exchange.as_deref().unwrap_or("—")
        ),
        MoveStep::Composed {
            exchange,
            report_db,
            ..
        } => match report_db {
            Some(_) => t!("core_move.step.composed_db", exchange = exchange),
            None => t!("core_move.step.composed", exchange = exchange),
        },
        MoveStep::ReportDb {
            rows, open_rows, ..
        } => t!("core_move.step.report_db", rows = rows, open = open_rows),
        MoveStep::ReportDbSkipped => t!("core_move.step.report_db_skipped"),
        MoveStep::OldStrategies {
            strategies,
            folders,
        } => t!(
            "core_move.step.strategies_read",
            n = strategies,
            folders = folders
        ),
        MoveStep::Checked => t!("core_move.step.checked"),
        MoveStep::Uploaded => t!("core_move.step.uploaded"),
        MoveStep::Installed => t!("core_move.step.installed"),
        MoveStep::StopRequested => t!("core_move.step.stop_requested"),
        MoveStep::AutoStartOff => t!("core_move.autostart_off"),
        MoveStep::OldStopped => t!("core_move.step.old_stopped"),
        MoveStep::OldRefused { open_deals } => match open_deals {
            Some(n) => t!("core_move.step.old_refused", n = n),
            None => t!("core_move.step.old_refused_unknown"),
        },
        MoveStep::Started => t!("core_move.step.started"),
        MoveStep::StrategiesWritten { written, deleted } => t!(
            "core_move.step.strategies_written",
            n = written,
            deleted = deleted
        ),
        MoveStep::Finished => t!("core_move.step.finished"),
        MoveStep::Removed => t!("core_move.step.removed"),
        MoveStep::Warning(kind, detail) => {
            let key = match kind {
                MoveWarning::CheckStartup => "core_move.check_autostart",
                MoveWarning::ExchangeNotAsked => "core_move.warn.exchange",
                MoveWarning::StrategiesNotRead => "core_move.warn.strategies_read",
                MoveWarning::StrategiesNotRefreshed => "core_move.warn.strategies_refresh",
                MoveWarning::StrategiesNotConfirmed => "core_move.warn.strategies_written",
            };
            t!(key, detail = detail)
        }
    };
    Some(line.to_string())
}

/// `bytes` as megabytes with one decimal: the log's snapshot line and the settings row's count
/// say one number the same way.
pub(crate) fn megabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_048_576.0)
}

/// Entries can fill without protection while neither process is running.
/// Pending entries are local instructions, not exchange orders.
pub(super) fn orders(rows: Option<&[moon_core::feed::OrderRow]>, cancel: Option<bool>) -> String {
    let setting = format!(
        "{} — {}",
        t!("core_expert.as_cancel_buys_on_exit"),
        t!(match cancel {
            Some(true) => "dialogs.yes",
            Some(false) => "dialogs.no",
            None => "core_cmds.status.unknown",
        })
    );
    let Some(rows) = rows else {
        return format!("{}\n{setting}", t!("core_move.orders_unknown"));
    };
    let mut sells = 0;
    let mut entries = Vec::new();
    let mut pending = Vec::new();
    for row in rows.iter().filter(|row| !row.job_is_done) {
        if row.status == "SellSet" {
            sells += 1;
        } else if row.pending || (!row.emulator && row.status == "BuySet") {
            let list = if row.pending {
                &mut pending
            } else {
                &mut entries
            };
            list.push(format!(
                "{} {}",
                row.market_display,
                if row.is_short { "Short" } else { "Long" }
            ));
        }
    }
    let mut lines = vec![
        t!(
            "core_move.orders",
            sales = sells,
            entries = entries.len(),
            pending = pending.len()
        )
        .to_string(),
    ];
    if !entries.is_empty() {
        lines.push(entries.join(", "));
    }
    if !pending.is_empty() {
        lines.push(format!(
            "{} {}",
            t!("core_move.pending"),
            pending.join(", ")
        ));
    }
    lines.push(setting);
    lines.join("\n")
}
