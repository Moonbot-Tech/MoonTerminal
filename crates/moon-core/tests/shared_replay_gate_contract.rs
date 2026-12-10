//! Guard the production replay paths against independent per-venue refusal ledgers.

use std::path::Path;

/// Locate all workspace crate sources, including the recorder implementation.
fn crates_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
}

/// Ignore whitespace and line comments when checking the wiring and construction sites.
fn code(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        .lines()
        .flat_map(|line| line.split("//").next().unwrap_or_default().chars())
        .filter(|ch| !ch.is_whitespace())
        .collect()
}

/// Production entries use the singleton and forward it to candle, trade, and archive consumers.
#[test]
fn production_paths_share_the_replay_gate() {
    let wiring: &[(&str, &[&str])] = &[
        (
            "moon-market-record/src/kline/fill.rs",
            &["letgate=gate::shared();", "walk_klines(agent,gate,"],
        ),
        (
            "moon-core/src/market/trade_replay/worker/ingress.rs",
            &[
                "gate:gate::shared(),",
                "serve_with_core(agent,gate,",
                "serve_ticks(agent,gate,",
            ],
        ),
        (
            "moon-core/src/market/trade_replay/worker/ticks.rs",
            &[
                "fetch_archive(archive,&request.market,&missing,gate)",
                "archive::fill_cancellable(route,market,spans,gate,",
                "archive::fill(route,market,spans,gate)",
                "gate::settle_verdict(gate,",
            ],
        ),
        (
            "moon-core/src/market/trade_replay/archive.rs",
            &[
                "archive::fill(route,market,spans,gate,",
                "archive::fill_cancellable(route,market,spans,gate,",
                "archive::fill_counted(route,market,spans,gate,",
            ],
        ),
        (
            "moon-core/src/market/tape_recorder/catchup.rs",
            &[
                "executor::run_job_at(job,crate::util::now_unix_ms_i64(),crate::market::trade_replay::gate::shared(),",
            ],
        ),
        (
            "moon-core/src/market/tape_recorder/catchup/executor.rs",
            &["archive::fill_counted(route,market,spans,gate::shared(),"],
        ),
        (
            "moon-market-record/src/tape/catchup/executor.rs",
            &["letmutobserver=CatchupObserver{gate,route};"],
        ),
        (
            "moon-core/src/market/tape_recorder/catchup/state.rs",
            &["executor::run_pass_with(pass.jobs,crate::util::now_unix_ms_i64,gate::shared(),"],
        ),
    ];
    for (file, patterns) in wiring {
        let source = code(&crates_dir().join(file));
        for pattern in *patterns {
            assert!(
                source.contains(*pattern),
                "{file}: missing shared gate wiring {pattern}"
            );
        }
    }
}

/// Only the shared gate module may construct replay gates in production code.
#[test]
fn production_never_constructs_an_independent_replay_gate() {
    let gate = crates_dir().join("moon-market-record/src/fetch/gate.rs");
    let mut pending = Vec::new();
    for entry in std::fs::read_dir(crates_dir()).unwrap() {
        let src = entry.unwrap().path().join("src");
        if src.is_dir() {
            pending.push(src);
        }
    }
    let mut scanned = 0;
    while let Some(path) = pending.pop() {
        for entry in std::fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() && entry.file_name() != "tests" {
                pending.push(path);
            } else if kind.is_file()
                && path.extension().is_some_and(|ext| ext == "rs")
                && entry.file_name() != "tests.rs"
                && path != gate
            {
                scanned += 1;
                let source = code(&path);
                assert!(
                    !source.contains("ReplayGate::new(")
                        && !source.contains("ReplayGate::default(")
                        && !source.contains("ReplayGate{"),
                    "{} independently constructs a replay gate",
                    path.display()
                );
            }
        }
    }
    assert!(scanned > 0, "the source tree must not be empty");
}
