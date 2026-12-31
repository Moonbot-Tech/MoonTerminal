//! Repeatable worker profile with a fixed incident clock and separate private run registry.
use super::*;
use crate::{problem_report::work::tests::synthetic_shots, test_support::fixtures};
use moon_core::{
    applog,
    config::paths,
    problem_report::{input::Origin, runs},
};
use sha2::{Digest, Sha256};
use std::fs;

const AT: i64 = 1_704_196_800_000;

/// Keep the saturated and tiny controls independent of the order traffic sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Traffic {
    Full,
    Tiny,
    Orders,
}

/// Two exchange replies and thirteen embedded clocks per sixteen rows. Three adjacent
/// attempts at each step share their message, while intervening diagnostics are unique.
fn order_message(n: i64) -> String {
    let order = 7000000 + n / 16;
    let prefix = format!("XALPHAUSDT<Short> : [1] ({order})");
    match n % 16 {
        0..=2 => format!(
            "{prefix} Prepare WS_API order.cancelReplace price: 0.041350 OrderCheck: vol: 5000.00 ActualQ: 5000.00"
        ),
        3 => format!(
            r#"WS_API {n} => {{"id":{n},"status":200,"result":{{"symbol":"XALPHAUSDT","orderId":{order},"price":"0.041350","origQty":"5000","executedQty":"0","status":"NEW","timeInForce":"GTC","type":"LIMIT","side":"SELL","transactTime":1704196800000}},"rateLimits":[]}}"#
        ),
        4..=6 => format!(
            "{prefix} order replaced ! price: 0.041350 LastBID: 0.041250 ID: {order} side: SELL"
        ),
        7 => format!(
            r#"==> {{"code":"00000","msg":"success","requestTime":1704196800000,"data":{{"symbol":"XALPHAUSDT","orderId":"{order}","price":"0.041350","state":"live","size":"5000","side":"sell","orderType":"limit","force":"gtc","cTime":"1704196800000"}}}}"#
        ),
        8..=10 => format!(
            "{prefix} CancelReplace result: Done ID: {order} price: 0.041350 Avg.Price: 0.041350 side: SELL"
        ),
        _ => format!(
            "{prefix} WS_API update {n} price: 0.041350 LastBID: 0.041250 Spread: 0.23% delay: {n} ms"
        ),
    }
}

/// Write the incident day's 58 files. The saturated control totals 7.8 MB.
fn populate(traffic: Traffic) {
    use std::fmt::Write as _;
    let dir = paths::logs_dir();
    fs::create_dir_all(&dir).unwrap();
    let date = applog::split_unix_ms(AT).0;
    for uid in 0..=57 {
        let label = if uid == 0 {
            "app".to_owned()
        } else {
            let name = format!("UNIT_{uid:02}");
            runs::note(runs::Fact::LogFile {
                uid,
                file: name.clone(),
                from: AT - logs::WINDOW_MS,
                to: None,
            });
            name
        };
        let rows = match uid {
            _ if traffic == Traffic::Tiny => 10,
            _ if traffic == Traffic::Orders => 256,
            0 => 3500,
            1..=23 => 1300,
            24 => 650,
            _ => 150,
        };
        let mut data = String::new();
        for n in 0..rows {
            if traffic == Traffic::Orders {
                let at = AT - logs::WINDOW_MS + 1000 + n * 7000;
                let time = applog::split_unix_ms(at).1;
                let message = order_message(n);
                if n % 16 < 13 {
                    let inner = applog::split_unix_ms(at - 119).1;
                    writeln!(data, "{time}\tINFO\t\t{inner}  {message}").unwrap();
                } else {
                    writeln!(data, "{time}\tINFO\t\t{message}").unwrap();
                }
                continue;
            }
            let time = applog::split_unix_ms(AT - 10_000 + n).1;
            let msg = format!(
                "{time}\tINFO\tfeed\tcore {uid} «{label}» tick {n} price=12.34 quantity=10 market XALPHAUSDT received packet from 192.0.2.1:8080 обновление данных {uid} order_id=12345678"
            );
            writeln!(
                data,
                "{msg:<width$}",
                width = 199 - (msg.len() - msg.chars().count())
            )
            .unwrap();
        }
        fs::write(dir.join(applog::file_name(&date, &label)), data).unwrap();
    }
}

/// Keep real cleaner and preview callbacks on the same thread, timing their disjoint work.
fn profile(backend: &gpui::Entity<crate::Backend>, cx: &mut App, traffic: Traffic) {
    populate(traffic);
    let start = Instant::now();
    let press = Press {
        at: AT,
        pressed: start,
        core: None,
        coin: None,
        from: None,
        origin: Origin::StatusBar,
    };
    let (_, mut snap) = collect_press(press, backend, None, cx);
    let (commands, recv) = mpsc::channel();
    let (send, updates) = updates();
    let mut draft = Draft::new(recv, send, synthetic_shots(AT));
    let png = Instant::now();
    draft.initial_offers().unwrap();
    let encoding = png.elapsed();
    snap.complete();
    snap.input.system.uptime_ms = Some(60_000);
    snap.input.system.build = Some("fixture".into());
    let values = std::sync::Arc::make_mut(&mut snap.known);
    values.secrets.push("p7".into());
    for uid in 1..=57 {
        values
            .secrets
            .push(format!("{:x}", Sha256::digest(format!("test unit {uid}"))));
        values.secrets.push(format!(
            "{:x}",
            Sha256::digest(format!("test access {uid}"))
        ));
        for id in 1..=50 {
            values
                .strategies
                .push((uid, id, format!("UNIT_{uid:02} test slot {id:02}")));
        }
    }
    known::include_keys(values, std::mem::take(&mut snap.keys)).unwrap();
    known::complete(values, &snap.markets);
    let mut cleaner = Cleaner::new(values.clone()).unwrap();
    assert_eq!(snap.input.logs.cores.len(), 57);
    for core in &mut snap.input.logs.cores {
        core.label = format!("UNIT_{:02}", core.uid);
        core.clock.offset_secs = Some(0);
        core.clock.observed_at_utc = AT - logs::WINDOW_MS;
    }
    let budget = compose::budget_with_display(&snap.input, &mut cleaner, &snap.display);
    let request = logs::LogRequest {
        cores: std::mem::take(&mut snap.input.logs.cores),
        peers: std::mem::take(&mut snap.input.logs.peers),
        ..snap.input.logs
    };
    let sources: Vec<_> = std::iter::once(Source::Terminal)
        .chain(request.cores.iter().map(|s| Source::Core(s.uid)))
        .collect();
    draft.cores_total = request.cores.len();
    draft.snapshot = Some(snap);
    let mut camera = |_: &[ShotBody], _: Option<Shot>| panic!("unexpected retake");
    draft.progress(&mut cleaner, &sources, &mut camera).unwrap();
    let first = start.elapsed();
    let cleaner = std::cell::RefCell::new(cleaner);
    let scan = Instant::now();
    let mut read = Duration::ZERO;
    let mut preview = Duration::ZERO;
    let mut count = 0;
    let blocks = logs::collect(
        &request,
        budget,
        |source, line| {
            count += 1;
            compose::clean_record(&mut cleaner.borrow_mut(), source, line)
        },
        |done, total, partial| {
            if done == total / 2 {
                read = scan.elapsed();
            }
            if done < total {
                let now = Instant::now();
                draft
                    .prefix(&mut cleaner.borrow_mut(), &sources, partial, &mut camera)
                    .unwrap();
                preview += now.elapsed();
            }
        },
    )
    .unwrap();
    let clean = scan.elapsed() - read - preview;
    let mut cleaner = cleaner.into_inner();
    let composing = Instant::now();
    draft.snapshot.as_mut().unwrap().input.logs = request;
    draft.accept_logs(blocks, &mut cleaner);
    draft.compose(&mut cleaner, &[]).unwrap();
    let compose = composing.elapsed();
    let saving = Instant::now();
    commands.send(Command::Save(0)).unwrap();
    draft.drain().unwrap();
    draft.check_words(&mut cleaner).unwrap();
    draft.save().unwrap();
    let save = saving.elapsed();
    let ready = start.elapsed();
    let saved = std::iter::from_fn(|| updates.try_recv().ok())
        .find_map(|update| match update {
            Update::Saved(_, saved, _) => Some(saved),
            _ => None,
        })
        .unwrap();
    let bytes = fs::read(&saved.text).unwrap();
    let cut = draft
        .logs
        .iter()
        .filter(|b| b.notes.middle.is_some())
        .count();
    eprintln!(
        "{traffic:?} first={first:?} read={read:?} clean_and_fit={clean:?} preview={preview:?} compose={compose:?} png={encoding:?} save={save:?} ready={ready:?} rows={count} cut={cut} lines={} bytes={} sha256={:x}",
        std::str::from_utf8(&bytes).unwrap().lines().count(),
        bytes.len(),
        Sha256::digest(&bytes)
    );
    assert_eq!(saved.pictures.len(), 1);
    // Machine, release and time-zone fields vary across hosts. Compare the actual
    // files against a base run from this machine instead of baking in a host hash.
    if traffic != Traffic::Orders
        && let Some(base) = std::env::var_os("MOON_REPORT_FLEET_BASE")
    {
        let relative = saved.text.strip_prefix(paths::reports_dir()).unwrap();
        let reference = fs::read(std::path::PathBuf::from(base).join(relative)).unwrap();
        assert_eq!(bytes.len(), reference.len(), "report length changed");
        assert_eq!(
            bytes.iter().zip(reference).position(|(a, b)| *a != b),
            None,
            "first differing byte"
        );
    }
    assert_eq!(bytes, draft.preview.unwrap().text.as_bytes());
    assert_eq!(cut > 0, traffic == Traffic::Full);
    if traffic == Traffic::Orders {
        let report = std::str::from_utf8(&bytes).unwrap();
        assert_eq!(report.matches("==== ЛОГ ").count(), 58);
        assert_eq!(report.matches(" => ").count(), 58 * 16);
        assert_eq!(report.matches("==> ").count(), 58 * 16);
        assert!(
            draft
                .logs
                .iter()
                .all(|block| block.notes.cleaner_drops == 0)
        );
    }
    assert!(draft.logs.iter().all(|block| !block.records.is_empty()));
    assert!(!std::str::from_utf8(&bytes).unwrap().contains("192.0.2.1"));
}

/// Set MOON_REPORT_FLEET_BASE to the base run's reports directory for byte parity.
#[test]
#[ignore = "large synthetic daily files and process-wide run registry"]
fn fleet() {
    crate::problem_report::work::tests::timed_process(concat!(module_path!(), "::fleet"), || {
        let app = fixtures::visual_app();
        app.update(moon_ui::init);
        let backend = app.update(|cx| fixtures::backend_with_cores(57, cx));
        applog::set_file_logging(true, 1);
        let mut run = runs::RunOwner::open("fixture", AT - logs::WINDOW_MS).unwrap();
        run.checkpoint(AT, Some(AT), None, true, 0).unwrap();
        app.update(|cx| profile(&backend, cx, Traffic::Full));
        app.update(|cx| profile(&backend, cx, Traffic::Tiny));
        app.update(|cx| profile(&backend, cx, Traffic::Orders));
        app.quit();
    });
}
