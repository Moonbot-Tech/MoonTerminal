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

/// Write the incident day's 58 files. The busiest file is 700 kB, the fleet totals 7.8 MB.
fn populate(full: bool) {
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
            _ if !full => 10,
            0 => 3500,
            1..=23 => 1300,
            24 => 650,
            _ => 150,
        };
        let mut data = String::new();
        for n in 0..rows {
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
fn profile(backend: &gpui::Entity<crate::Backend>, cx: &mut App, full: bool) {
    populate(full);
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
    let bytes = fs::read(saved.text).unwrap();
    let cut = draft
        .logs
        .iter()
        .filter(|b| b.notes.middle.is_some())
        .count();
    eprintln!(
        "full={full} first={first:?} read={read:?} clean_and_fit={clean:?} preview={preview:?} compose={compose:?} png={encoding:?} save={save:?} ready={ready:?} lines={count} cut={cut} bytes={} sha256={:x}",
        bytes.len(),
        Sha256::digest(&bytes)
    );
    assert_eq!(saved.pictures.len(), 1);
    assert_eq!(bytes, draft.preview.unwrap().text.as_bytes());
    assert_eq!(cut > 0, full);
    assert!(draft.logs.iter().all(|block| !block.records.is_empty()));
    assert!(!std::str::from_utf8(&bytes).unwrap().contains("192.0.2.1"));
}

/// Run alone. The parent removes the registry after the process holding its crash handle exits.
#[test]
#[ignore = "large synthetic daily files and process-wide run registry"]
fn fleet() {
    const DIR: &str = "MOON_REPORT_FLEET_DIR";
    let Some(root) = std::env::var_os(DIR) else {
        let path = std::env::temp_dir().join(format!("report-fleet-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let name = concat!(module_path!(), "::fleet")
            .split_once("::")
            .unwrap()
            .1;
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--ignored", "--nocapture"])
            .env(DIR, &path)
            .status()
            .unwrap();
        fs::remove_dir_all(path).unwrap();
        assert!(status.success());
        return;
    };
    assert!(paths::set_data_dir_override(root.into()));
    fixtures::on_visual_stack(|| {
        let app = fixtures::visual_app();
        app.update(moon_ui::init);
        let backend = app.update(|cx| fixtures::backend_with_cores(57, cx));
        applog::set_file_logging(true, 1);
        let mut run = runs::RunOwner::open("fixture", AT - logs::WINDOW_MS).unwrap();
        run.checkpoint(AT, Some(AT), None, true, 0).unwrap();
        app.update(|cx| profile(&backend, cx, true));
        app.update(|cx| profile(&backend, cx, false));
        app.quit();
    });
}
