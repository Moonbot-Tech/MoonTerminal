//! Synthetic run evidence shared by file-level and privacy tests.

mod survival;

use super::{input::*, logs, runs};
use crate::feed::CoreTimeOffsetStatus;

pub(super) const DAY: i64 = 1_798_329_600_000;
pub(super) const CLICK: i64 = DAY + 40_936_000;

/// The clock is independent of the host time zone and the report formatter.
pub(super) fn at(h: i64, m: i64, s: i64) -> i64 {
    DAY + (3600 * h + 60 * m + s) * 1000
}

/// A single labelled writer interval with no global registry.
pub(super) fn run() -> runs::RunRecord {
    runs::RunRecord {
        version: 1,
        id: "run".into(),
        pid: 1,
        build: "1a41606af".into(),
        labels: 1,
        start: at(6, 10, 28),
        state: runs::State::Running,
        ui: None,
        recovered: None,
        last_alive: CLICK,
        quitting_at: None,
        freeze: None,
        opening_report: false,
        seen: false,
        disk_logging: true,
        disk_changes: None,
        facts: Default::default(),
    }
}

/// No configured cores or measurements until the case supplies them.
pub(super) fn input() -> ReportInput {
    ReportInput {
        pressed_at: CLICK,
        offset_secs: Some(7200),
        words: String::new(),
        origin: Origin::StatusBar,
        cores: Vec::new(),
        table: None,
        charts: Vec::new(),
        system: Default::default(),
        freezes: Vec::new(),
        memory: Vec::new(),
        survived_panics: Vec::new(),
        unknown_panics: Vec::new(),
        last_crash: None,
        logs: logs::LogRequest::ending_at(CLICK, &runs::Verdict::None),
    }
}

/// Attribute each synthetic file to its core for exactly the requested period.
pub(super) fn source(uid: u64, label: &str, run: &mut runs::RunRecord) -> logs::CoreSource {
    run.facts.entries.push(runs::Fact::LogFile {
        uid,
        file: label.into(),
        from: run.start,
        to: None,
    });
    logs::CoreSource {
        uid,
        label: label.into(),
        stream_on: true,
        memory: vec![],
        offsets: vec![],
        clock: CoreTimeOffsetStatus {
            offset_secs: Some(0),
            observed_at_utc: DAY,
            ..Default::default()
        },
    }
}
