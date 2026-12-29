//! Runs of the real library through the crate.

use std::io::Write;
use std::sync::Arc;
use std::time::Instant;

use moon_backtest::library::{Installer, Library, Update};
use moon_backtest::pool::{self, Job};
use moon_backtest::reply::Report;
use moon_backtest::request::{InputError, Variant};
use moon_backtest::session::{History, RunError, Session};
use moon_tape_model::threshold_search::SearchHandle;
use serde_json::json;

use crate::body::Body;
use crate::{path, requests};

/// Threads a measurement may keep busy.
const THREADS: usize = 8;

/// The installed library.
fn library() -> Library {
    Installer::new(path("MOON_BACKTEST_DIR"))
        .open()
        .expect("the installed library")
}

/// The report of a body run alone.
fn alone(library: Library, body: &Body) -> Result<Report, RunError> {
    Session::new(library).run(
        History::Sources(&body.sources),
        &body.setup,
        &body.variants[0],
        &mut |_| true,
    )
}

/// The channel, the signature, the download and the load, as a new installation meets them.
#[test]
#[ignore = "downloads the published library"]
fn installs_from_the_channel() {
    let dir = tempfile::tempdir().expect("a directory");
    let installer = Installer::new(dir.path().join("backtest"));
    let steps = std::cell::Cell::new(0);
    let started = Instant::now();
    let first = installer.update(&|seen| {
        assert!(seen.received <= seen.total);
        steps.set(steps.get() + 1);
    });
    println!(
        "{first:?} in {:?}, {} steps",
        started.elapsed(),
        steps.get()
    );
    let Ok(Update::Installed(build)) = first else {
        panic!("not installed");
    };
    let started = Instant::now();
    let again = installer.update(&|_| panic!("downloaded twice"));
    println!("{again:?} in {:?}", started.elapsed());
    assert!(matches!(again, Ok(Update::Current(same)) if same == build));
}

/// What closed a trade by the library's own word and by the events: one report tells both.
#[test]
#[ignore = "needs MOON_BACKTEST_DIR and MOON_BACKTEST_BENCH"]
fn exit_reasons_are_those_of_the_events() {
    let library = library();
    let (mut same, mut other) = (0, std::collections::BTreeMap::new());
    for (name, bytes) in requests("a.bin") {
        let mut body = Body::decode(&bytes);
        (body.setup.events, body.setup.exit_reasons) = (true, true);
        let mut report = alone(library, &body).unwrap_or_else(|cause| panic!("{name}: {cause}"));
        let told: Vec<_> = report.deals.iter().map(|d| report.exit_reason(d)).collect();
        assert!(report.deals.iter().all(|deal| deal.exit_code.is_some()));
        report
            .deals
            .iter_mut()
            .for_each(|deal| deal.exit_code = None);
        for (deal, told) in report.deals.iter().zip(told) {
            let read = report.exit_reason(deal);
            if read == told {
                same += 1;
            } else {
                *other
                    .entry(format!("events {read:?}, library {told:?}"))
                    .or_insert(0) += 1;
            }
        }
    }
    println!("{same} the same, other: {other:#?}");
}

/// Every request of the bench, its reports written for a comparison with the reference script.
#[test]
#[ignore = "needs MOON_BACKTEST_DIR, MOON_BACKTEST_BENCH and MOON_BACKTEST_OUT"]
fn writes_the_bench_reports() {
    let library = library();
    let requests = requests("a.bin");
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out = std::fs::File::create(path("MOON_BACKTEST_OUT")).expect("the output");
    let out = std::sync::Mutex::new(std::io::BufWriter::new(out));
    let started = Instant::now();
    // All of them start at once: the first run of the process is as concurrent as any.
    let gate = std::sync::Barrier::new(THREADS);
    std::thread::scope(|scope| {
        for _ in 0..THREADS {
            scope.spawn(|| {
                gate.wait();
                while let Some((name, bytes)) =
                    requests.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    let report = alone(library, &Body::decode(bytes))
                        .unwrap_or_else(|cause| panic!("{name}: {cause}"));
                    let deals: Vec<_> = report
                        .deals
                        .iter()
                        .map(|d| {
                            let exit = d.exit.map_or((0.0, 0.0), |exit| (exit.at.ms(), exit.price));
                            json!([
                                d.id,
                                d.entry_order,
                                d.exit_order,
                                u8::from(d.short),
                                u8::from(d.closed),
                                d.entry_at.ms(),
                                exit.0,
                                d.entry_price,
                                exit.1,
                                d.entered_qty,
                                d.exited_qty
                            ])
                        })
                        .collect();
                    let events: Vec<_> = report
                        .events
                        .iter()
                        .map(|e| {
                            json!([
                                e.at.ms(),
                                e.id,
                                e.cause,
                                e.order_id,
                                e.deal_id,
                                e.kind.map_or(0, |kind| kind as u8 + 1),
                                e.reason_code,
                                e.trigger_key,
                                e.price,
                                e.qty,
                                e.remaining
                            ])
                        })
                        .collect();
                    let reasons: Vec<_> = report
                        .deals
                        .iter()
                        .map(|d| report.exit_reason(d).map(|reason| format!("{reason:?}")))
                        .collect();
                    let row = json!({
                        "name": name, "rules": report.summary.rules, "notes": report.summary.notes,
                        "deals": deals, "events": events, "reasons": reasons,
                    });
                    writeln!(out.lock().unwrap(), "{row}").expect("a row");
                }
            });
        }
    });
    println!("{} runs in {:?}", requests.len(), started.elapsed());
}

/// The same strategy as text at another price level, `n` variants from one block.
fn variants(text: &str, n: usize) -> Arc<[Variant]> {
    (0..n)
        .map(|index| {
            let text: Vec<String> = text
                .lines()
                .map(|line| match line.split_once('=') {
                    Some((name @ ("SellPrice" | "StopLoss"), value)) => {
                        let value: f64 = value.trim().parse().expect("a number");
                        format!("{name}={:.4}", value * (1.0 + index as f64 * 0.01))
                    }
                    _ => line.to_owned(),
                })
                .collect();
            Variant::text(text.join("\r\n"), Vec::new())
        })
        .collect()
}

/// A batch answers what its variants answer alone, and what one variant of it costs.
///
/// `requests/*t.bin` are bodies whose strategies are text, named by kind.
#[test]
#[ignore = "needs MOON_BACKTEST_DIR and a bench with text bodies"]
fn a_batch_answers_what_its_variants_answer_alone() {
    let library = library();
    for (name, bytes) in requests("t.bin") {
        let body = Body::decode(&bytes);
        let text = String::from_utf8_lossy(&bytes);
        let text = &text[text.find("##Begin_Strategy").expect("text strategies")..];
        let text = &text[..text.find("##End_Strategy").expect("an end") + "##End_Strategy".len()];
        let variants = variants(text, 50);
        let each: Vec<&Variant> = variants.iter().collect();
        let mut session = Session::new(library);
        let started = Instant::now();
        let batch = session
            .run_batch(
                History::Sources(&body.sources),
                &body.setup,
                &each,
                &mut |_| true,
            )
            .expect("a batch");
        let in_batch = started.elapsed();
        let started = Instant::now();
        let mut deals = 0;
        for (index, (variant, report)) in variants.iter().zip(&batch).enumerate() {
            let alone = session
                .run(History::Previous, &body.setup, variant, &mut |_| true)
                .expect("a run");
            let report = report.as_ref().expect("a variant of the batch");
            assert_eq!(*report, alone, "{name}, variant {index}");
            deals += report.deals.len();
        }
        println!(
            "{name}: 50 variants, {deals} deals the same; a variant takes {:.2} ms in the batch, {:.1} ms alone",
            in_batch.as_secs_f64() * 20.0,
            started.elapsed().as_secs_f64() * 20.0
        );
    }
}

/// The pool keeps its jobs' order, a broken job fails alone, and a stop is quick.
#[test]
#[ignore = "needs MOON_BACKTEST_DIR and a bench with text bodies"]
fn the_pool_keeps_order_and_stops() {
    let library = library();
    let bodies: Vec<Body> = requests("t.bin")
        .iter()
        .map(|(_, bytes)| Body::decode(bytes))
        .collect();
    let job = |index: usize| {
        let body = &bodies[index % bodies.len()];
        let mut setup = body.setup.clone();
        match index {
            3 => setup.warmup = setup.trade.to,
            4 => setup.options.push(("NoSuchOption".into(), "1".into())),
            _ => {}
        }
        let job = Job {
            sources: body.sources.clone(),
            setup,
            variants: body.variants.clone().into(),
        };
        Ok::<_, RunError>((job, ()))
    };
    let control = SearchHandle::new();
    let answers = pool::run(
        &*pool::here(library),
        24,
        THREADS,
        &control,
        job,
        |_, (), answers| answers,
    );
    assert_eq!((answers.len(), control.completed()), (24, 24));
    for (index, answer) in answers.iter().enumerate() {
        if index == 3 {
            assert_eq!(answer, &Err(RunError::Input(InputError::Period)));
            continue;
        }
        if index == 4 {
            // A bad common option is not a bad batch: every variant is refused on its own.
            let answers = answer.as_ref().expect("a job");
            println!("{}", answers[0].as_ref().expect_err("an unknown option"));
            continue;
        }
        let expected = alone(library, &bodies[index % bodies.len()]).expect("a run");
        let answer = answer.as_ref().expect("a job");
        assert_eq!(answer.len(), 1);
        assert_eq!(*answer[0].as_ref().expect("a report"), expected, "{index}");
    }

    let control = SearchHandle::new();
    let started = Instant::now();
    let (answers, asked) = std::thread::scope(|scope| {
        let running = scope.spawn(|| {
            pool::run(
                &*pool::here(library),
                100_000,
                THREADS,
                &control,
                job,
                |_, (), answers| answers,
            )
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        let asked = Instant::now();
        control.cancel();
        (running.join().expect("the pool"), asked)
    });
    let done = answers.iter().filter(|answer| answer.is_ok()).count();
    println!(
        "{done} jobs in {:?}, stopped in {:?}",
        started.elapsed(),
        asked.elapsed()
    );
    assert!(control.abandoned() && done > 0);
}

/// A context goes on in another thread, and repeats its run on the tape it kept.
#[test]
#[ignore = "needs MOON_BACKTEST_DIR and MOON_BACKTEST_BENCH"]
fn a_session_moves_between_threads() {
    let library = library();
    for (name, bytes) in requests("a.bin").iter().step_by(97) {
        let body = Body::decode(bytes);
        let (mut session, first) = std::thread::spawn({
            let bytes = bytes.clone();
            move || {
                let body = Body::decode(&bytes);
                let mut session = Session::new(library);
                let report = session.run(
                    History::Sources(&body.sources),
                    &body.setup,
                    &body.variants[0],
                    &mut |_| true,
                );
                (session, report)
            }
        })
        .join()
        .expect("the thread");
        let second = session.run(
            History::Previous,
            &body.setup,
            &body.variants[0],
            &mut |_| true,
        );
        assert_eq!(first.expect("a run"), second.expect("a repeat"), "{name}");
    }
}
