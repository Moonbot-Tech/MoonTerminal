//! Isolated, synthetic report paths. No test opens the user's database.
use super::*;

/// A provisional manual draft can be offered before the first workspace has been saved.
pub(in crate::problem_report) fn pending_preset(
    group: &str,
    sections: moon_core::config::presets::Sections,
) -> moon_core::config::presets::drafts::KeptDraft {
    use moon_core::config::presets::{
        PresetId, PresetMode,
        drafts::{KeptDraft, definition_hash},
        edit::{Draft, DraftRecord},
        user,
    };
    let preset = user::snapshot("DRAFT_A", PresetMode::Manual, sections).expect("preset");
    let record = DraftRecord {
        definition_hash: definition_hash(&preset),
        import_widened: false,
        draft: Draft::open(preset, &[], 41, Default::default(), Default::default()).expect("draft"),
    };
    KeptDraft::new(
        Some(group.into()),
        Some(PresetId::builtin("scalping")),
        "DRAFT_A".into(),
        record,
    )
}

/// Read the same retained vocabulary as a report that stays open across preset edits.
pub(crate) fn watch_presets(
    backend: &gpui::Entity<crate::Backend>,
    cx: &mut App,
) -> impl Fn() -> Vec<String> + use<> {
    let (values, keys) = known::collect(backend.read(cx));
    let reader = history::attach(backend, (std::sync::Arc::new(values), keys), cx);
    move || {
        reader
            .current()
            .expect("report history available")
            .expect("new private vocabulary")
            .own_presets
    }
}

#[cfg(windows)]
pub(in crate::problem_report) mod four;
#[cfg(any(windows, target_os = "macos"))]
mod joined;
#[cfg(windows)]
mod tools;

use crate::test_support::fixtures;
use moon_core::{
    config::{Secret, paths},
    problem_report::{
        compose,
        input::{CoreFacts, Order, OrderState, Origin, ReportInput},
        logs::LogRequest,
        runs::{RunOwner, Verdict},
    },
};
use std::time::{Duration, Instant};

thread_local! {
    static MENU: std::cell::RefCell<Option<Origin>> = const { std::cell::RefCell::new(None) };
}

/// Observe the real menu's frozen object without executing trading commands or opening a report.
pub(crate) fn observe_menu(origin: &Origin) {
    MENU.with(|pending| pending.replace(Some(origin.clone())));
}

/// Collect the clicked menu through the same inventory and snapshot as the worker launch.
pub(crate) fn menu_snapshot(
    backend: &gpui::Entity<crate::Backend>,
    front: gpui::AnyWindowHandle,
    cx: &mut App,
) -> ReportInput {
    let origin = MENU
        .with(|pending| pending.take())
        .expect("report menu item");
    let press = Press {
        origin,
        from: Some(front),
        at: 0,
        pressed: Instant::now(),
        core: None,
        coin: None,
    };
    let (windows, snapshot) = collect_press(press, backend, None, cx);
    let mut input = snapshot.input;
    if let Some(window) = windows.iter().find(|candidate| candidate.handle == front)
        && let Some(chart) = &window.chart
    {
        assert_eq!(window.strip.core, Some(chart.core));
        assert_eq!(
            window
                .identity
                .verify_live(backend.read(cx), front.window_id(), cx),
            Ok(())
        );
        input.charts.push(chart.as_fact());
    }
    input
}

/// Minimal input for independent caption and phase checks.
pub(crate) fn input(words: String) -> ReportInput {
    ReportInput {
        pressed_at: 0,
        offset_secs: None,
        words,
        origin: Origin::StatusBar,
        cores: vec![],
        table: None,
        charts: vec![],
        system: Default::default(),
        freezes: vec![],
        memory: vec![],
        survived_panics: vec![],
        unknown_panics: vec![],
        last_crash: None,
        logs: LogRequest::ending_at(0, &Verdict::None),
    }
}

/// A retained completion, unconfirmed reconnect and confirmed absence have different evidence.
#[test]
fn terminal_order_lifetime_is_independent_of_table_visibility() {
    use moon_core::problem_report::input::CurrentOrder;
    let mut row = fixtures::order_row(0, &[]);
    row.status = "BuySet".into();
    row.fill_pct = 0.;
    row.job_is_done = false;
    let task = row.uid;
    let observe =
        |rows: &[moon_core::feed::OrderRow]| facts::observed_order(true, rows, task, None);
    assert!(matches!(
        observe(std::slice::from_ref(&row)),
        Some(CurrentOrder::Present(_))
    ));
    row.job_is_done = true;
    assert!(matches!(
        observe(std::slice::from_ref(&row)),
        Some(CurrentOrder::Completed)
    ));
    assert!(matches!(observe(&[]), Some(CurrentOrder::Missing)));
    assert!(facts::observed_order(false, &[row], task, None).is_none());
}

/// A switched market or an unrelated window cannot inherit the incident's core.
#[test]
fn caption_follows_the_pictured_window_on_retake() {
    let mut chart = facts::ChartAtPress {
        in_press_window: None,
        copy: None,
        core: 5,
        coin: "XALPHA".into(),
        absent: vec![],
        retaken_ms: None,
    };
    assert_eq!(ui::picture_core(Some(2), Some(&chart)), Some(2));
    assert_eq!(ui::picture_core(None, Some(&chart)), Some(5));
    chart.core = 9;
    chart.retaken_ms = Some(3_000);
    assert_eq!(ui::picture_core(None, Some(&chart)), Some(9));
    assert_eq!(ui::picture_core(None, None), None);
}

/// Content zoom must never turn a one-to-one display into high DPI.
#[test]
fn monitor_scale_excludes_interface_zoom() {
    assert_eq!(ui::native_scale(1.25, 1.25), Some(1.));
    assert_eq!(ui::native_scale(2.5, 1.25), Some(2.));
    assert_eq!(ui::native_scale(1., 0.), None);
}

/// Pending and partial entries share a phase, never the filled fraction or remainder.
#[test]
fn entry_phase_is_not_a_fill_percentage() {
    let mut row = fixtures::order_row(0, &[]);
    row.status = "BuySet".into();
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let mut i = input(String::new());
    i.cores.push(CoreFacts {
        uid: 7,
        ..Default::default()
    });
    for (pct, remaining) in [(0., 100), (30., 70)] {
        row.fill_pct = pct;
        row.filled = pct > 0.;
        i.origin = Origin::OrderRow {
            order: Order {
                uid: 7,
                ..Default::default()
            },
            price: None,
            state: OrderState::from_row(&row),
        };
        let text = compose::compose(&i, &mut cleaner, &[]).text;
        assert!(
            text.contains("BuySet") && text.contains("ждут рынок") && text.contains("неизвестно")
        );
        assert!(text.contains(&format!("вход исполнен {pct} %, остаток {remaining} %")));
    }
    row.status = "SellSet".into();
    row.fill_pct = 33.333332;
    if let Origin::OrderRow { state, .. } = &mut i.origin {
        *state = OrderState::from_row(&row);
    }
    let display = moon_core::problem_report::input::DisplayFacts {
        current_order: Some(moon_core::problem_report::input::CurrentOrder::Missing),
        ..Default::default()
    };
    let words = compose::clean_words(&i, &mut cleaner);
    let text = compose::with_display(&i, &mut cleaner, &[], &words, &display).text;
    assert!(text.contains("вход исполнен 33.3 %") && !text.contains("остаток"));
    assert!(text.contains("в терминале такого ордера сейчас нет"));
    assert!(
        compose::budget_with_display(&i, &mut cleaner, &display)
            < compose::budget_with_display(&i, &mut cleaner, &Default::default())
    );
}

/// An untitled root has no authority to opt in. Once registered, the owner names it even on Windows.
#[test]
fn unnamed_window_requires_an_owner() {
    use gpui::AppContext as _;
    use moon_core::problem_report::input::Window;
    fixtures::with_visual_backend(
        concat!(module_path!(), "::unnamed_window_requires_an_owner"),
        57,
        |backend, app| {
            let _locale = crate::test_locale::force("ru");
            let handle = app
                .open_window(Default::default(), |w, cx| {
                    let content = cx.new(|_| gpui::Empty);
                    cx.new(|cx| moon_ui::Root::new(content, w, cx))
                })
                .expect("untitled root");
            let inventory = |cx: &mut App| ui::inventory(&backend, Some(handle.into()), cx);
            assert!(inventory(app).0.is_empty());
            let minimized = |cx: &mut App| {
                ui::inventory_with(&backend, Some(handle.into()), None, cx, |_| Some(true))
            };
            assert!(minimized(app).0.is_empty());
            backend.update(app, |b, _| b.settings_window = Some(handle));
            assert!(inventory(app).0.is_empty());
            backend.update(app, |b, _| {
                b.settings_window = None;
                b.screener_window = Some(handle);
            });
            let (offers, visible) = inventory(app);
            assert_eq!(offers.len(), 1);
            assert_eq!(offers[0].title, "Скринер");
            let (unavailable, hidden) = minimized(app);
            assert!(hidden.windows.is_empty() && hidden.system.windows.is_empty());
            assert_eq!(unavailable.len(), 1);
            assert_eq!(unavailable[0].title, "Скринер");
            assert_eq!(unavailable[0].refusal, Some(NoPicture::NotReadable));
            assert!(unavailable[0].chart.is_none() && unavailable[0].strip.core.is_none());
            assert!(matches!(
                visible.system.windows.as_slice(),
                [Window::Screener]
            ));
            backend.update(app, |b, _| {
                b.screener_window = None;
                b.profit_monitor_window = Some(handle);
            });
            let (offers, visible) = inventory(app);
            assert_eq!(offers[0].title, "Монитор прибыли");
            assert!(matches!(
                visible.system.windows.as_slice(),
                [Window::ProfitMonitor]
            ));
        },
    );
}

/// An unreadable stamp is a zoom limit even on a visible window.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn small_stamp_keeps_its_own_reason() {
    assert_eq!(
        adapter::reason(crate::problem_report::covers::Refusal::UnreadableStamp),
        NoPicture::SmallScale
    );
}

/// The exported subject is independent of the editor language and never invents a log timestamp.
#[test]
fn public_fault_keys_and_ticker_have_their_own_russian_text() {
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let mut i = input(String::new());
    for (key, label) in [
        ("core_status.restart.status", "перезапуск"),
        ("core_run.status_offline", "нет связи с ядром"),
        ("core_status.fault.short.access", "ключ / доступ"),
    ] {
        i.origin = Origin::CoreFault {
            uid: 7,
            reason: Some(key.into()),
        };
        let report = compose::compose(&i, &mut cleaner, &[]);
        assert_eq!(report.text.matches(label).count(), 2);
        assert!(!report.text.contains(key));
        assert!(
            !report
                .text
                .lines()
                .any(|s| s.trim_start().starts_with("последнее "))
        );
    }
    i.origin = Origin::Ticker;
    let report = compose::compose(&i, &mut cleaner, &[]);
    assert!(report.text.contains("окно графика, без сделки"));
    assert!(!report.text.contains("горячая клавиша"));
}

/// A closed or minimized front handle is absent from the readable subset.
#[test]
fn incident_retake_falls_back_to_a_readable_owner() {
    for (front, expected) in [(None, 2), (Some(Shot(1)), 2), (Some(Shot(3)), 3)] {
        assert_eq!(
            shots::first_readable(front, [Shot(2), Shot(3)].into_iter()),
            Some(Shot(expected))
        );
    }
    assert_eq!(
        shots::first_readable(Some(Shot(1)), std::iter::empty()),
        None
    );
}

/// Slot-only names have no invented number and must never mask a real identity.
#[test]
fn slot_fallback_never_overrides_an_identity() {
    let mut cleaner = Cleaner::new(moon_core::problem_report::clean::KnownValues {
        strategies: vec![
            (7, 0, "AlphaSlot".into()),
            (7, 55, "AlphaSlot".into()),
            (7, 0, "BetaSlot".into()),
        ],
        ..Default::default()
    })
    .unwrap();
    assert_eq!(cleaner.words("AlphaSlot"), "Стратегия 1");
    assert_eq!(cleaner.words("BetaSlot"), "стратегия ?");
}

/// A disconnected UI must discard the queued save at the next collection boundary.
#[test]
fn dropping_work_abandons_a_queued_save() {
    let (commands, recv) = mpsc::channel();
    let (send, updates) = updates();
    let mut draft = Draft::new(recv, send, vec![]);
    let work = Work { commands, updates };
    work.commands.send(Command::Save(0)).unwrap();
    drop(work);
    assert!(draft.drain().is_none());
}

/// A suspended draft keeps one pair and all surrounding delivery events in order.
#[test]
fn slow_consumer_keeps_latest_preview_and_receipts() {
    let (send, rx) = updates();
    send.send(Update::Offers(0, vec![], vec![])).unwrap();
    for rev in 0..100 {
        send.publish(
            rev,
            vec![],
            Preview {
                text: rev.to_string().into(),
                sections: vec![].into(),
                file_name: "unit.txt".into(),
                cores_total: 1,
                cores_done: 0,
                pending: vec![Source::Core(7)],
                incomplete: vec![],
            },
        )
        .unwrap();
        if rev == 1 {
            send.send(Update::Saved(
                1,
                moon_core::problem_report::store::Saved {
                    number: 1,
                    text: "unit.txt".into(),
                    pictures: vec![],
                    prune_error: None,
                },
                vec![],
            ))
            .unwrap();
            send.send(Update::SaveFailed(
                2,
                moon_core::problem_report::store::SaveError::Other,
            ))
            .unwrap();
        }
    }
    send.send(Update::Failed).unwrap();
    assert!(matches!(rx.try_recv(), Ok(Update::Offers(0, _, _))));
    assert!(matches!(rx.try_recv(), Ok(Update::Saved(1, _, _))));
    assert!(matches!(rx.try_recv(), Ok(Update::SaveFailed(2, _))));
    assert!(matches!(rx.try_recv(), Ok(Update::Pictures(99, _))));
    assert!(matches!(rx.try_recv(), Ok(Update::Preview(99, p)) if &*p.text == "99"));
    assert!(matches!(rx.try_recv(), Ok(Update::Failed)));
    assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
}

/// A private field omitted by the UI collector would survive into both outputs.
#[test]
fn backend_to_saved_folder() {
    fixtures::with_visual_backend(
        concat!(module_path!(), "::backend_to_saved_folder"),
        2,
        |backend, cx| {
            backend.update(cx, |b, _| {
                let s = &mut b.config.servers[0];
                s.name = "CORE_PRIVATE".into();
                s.key = Secret::new("SecretAlpha712");
                s.replacement_key = Some(Secret::new("NextSecret473"));
                s.endpoint_override = "privatebox:3101".into();
                s.group = "PrivateTeam".into();
                s.manual_strategy = Some(moon_core::config::ManualStratState {
                    strategy: "PrivateStyle".into(),
                    id: 8,
                    on: true,
                    mb_logic: false,
                });
                b.layout
                    .core_server_names
                    .insert("10.2.3.4".into(), "ServerAlpha".into());
                b.config.telegram.token = Secret::new("TokenSecret917");
                b.config.telegram.owner_chat_id = Some(202010101);
                b.config.servers[1].active = false;
                b.config.servers[0].feed.log = false;
                let hosts = &mut b.core_cmds.hosts;
                hosts.pin("oldnode:22", "OldPinValue").unwrap();
                hosts.set_admin("oldnode:22", "FirstOperator").unwrap();
                hosts.pin("oldnode:24", "SecondPinValue").unwrap();
                hosts.set_key_login("oldnode:24", "SecondOperator").unwrap();
                b.core_cmds.facts.insert(
                    999,
                    crate::backend::core_cmds::CoreFacts {
                        target: "oldnode".into(),
                        port: 24,
                        key: Some(zeroize::Zeroizing::new("CachedKey".to_owned())),
                        located: None,
                        status: None,
                        info: None,
                        log: None,
                        exchanges: None,
                        phases: Default::default(),
                        checked_at: None,
                        retry_elapsed: None,
                        retarget_recovery: false,
                        exchange_switched: false,
                        day_log: Default::default(),
                        stream_port: None,
                    },
                );
            });
            let private = [
                "CORE_PRIVATE",
                "SecretAlpha712",
                "NextSecret473",
                "privatebox",
                "PrivateTeam",
                "PrivateStyle",
                "10.2.3.4",
                "ServerAlpha",
                "TokenSecret917",
                "202010101",
                "FirstOperator",
                "SecondOperator",
                "oldnode",
                "OldPinValue",
                "SecondPinValue",
                "CachedKey",
                "AfterRename",
                "AfterSecret",
                "375.81",
            ];
            let words = format!(
                "visible {} size=375.81",
                private[..private.len() - 1].join(" ")
            );
            drive(backend, cx, &words, &private, false);
        },
    );
}

/// Run the production snapshot, worker and store with an edit overtaking the first save.
fn drive(
    backend: gpui::Entity<crate::Backend>,
    cx: &mut App,
    words: &str,
    private: &[&str],
    timing: bool,
) {
    let at = moon_core::util::now_unix_ms_i64();
    let started = Instant::now();
    let press = Press {
        at,
        pressed: started,
        core: None,
        coin: None,
        from: None,
        origin: Origin::StatusBar,
    };
    let (windows, visible) = ui::inventory(&backend, None, cx);
    let mut snap = facts::snapshot(press.clone(), backend.read(cx), visible, cx);
    assert!(snap.input.table.is_none());
    if !timing {
        assert_eq!(snap.input.cores.len(), 2);
        assert!(matches!(
            snap.input.cores[1].link,
            Some(moon_core::problem_report::input::Link::Disabled)
        ));
        assert_eq!(snap.input.logs.cores.len(), 1);
        let (_, mut later) = ui::inventory(&backend, None, cx);
        later.front = Some(8);
        let incident = Press {
            origin: Origin::Crash { at: at - 1 },
            ..press.clone()
        };
        let old = facts::snapshot(incident, backend.read(cx), later, cx);
        assert!(
            old.display.target.is_none() && old.display.chart_core.is_none() && old.core.is_none()
        );
        let uid = snap.input.cores[1].uid;
        let (_, visible) = ui::inventory(&backend, None, cx);
        let selected = Press {
            origin: Origin::CoreFault { uid, reason: None },
            ..press
        };
        let attached = facts::snapshot(selected, backend.read(cx), visible, cx);
        assert!(attached.input.logs.cores.iter().any(|c| c.uid == uid));
        draft::tests::partial_file(attached);
    }
    let ui = ui::Ui::new(backend.clone(), snap.history_seed(), cx);
    let shots = if timing {
        shots::capture_all(&ui, windows, started, at, || {})
    } else {
        synthetic_shots(at)
    };
    let count = shots.len();
    let (commands, recv) = mpsc::channel();
    let (send, updates) = updates();
    let mut draft = Draft::new(recv, send, shots);
    let words = words.to_owned();
    let words_for_caption = words.clone();
    // Both prepare and run drain commands. Queue the entire edit between them.
    let (prepared, wait_for_prepare) = mpsc::channel();
    let (queued, wait_for_batch) = mpsc::channel();
    let client = std::thread::spawn(move || {
        let mut final_text = None;
        let mut offered = None;
        let mut edited = false;
        let mut png = None;
        loop {
            match updates
                .recv_timeout(Duration::from_secs(180))
                .expect("worker update")
            {
                Update::Offers(_, _, _) => {
                    offered = Some(started.elapsed());
                }
                Update::Preview(0, _) if !edited => {
                    edited = true;
                    wait_for_prepare.recv().expect("draft prepared");
                    commands.send(Command::Save(0)).unwrap();
                    commands.send(Command::Words(1, words.clone())).unwrap();
                    commands.send(Command::Save(1)).unwrap();
                    queued.send(()).unwrap();
                }
                Update::Preview(1, p) if p.pending.is_empty() => {
                    assert_eq!(p.cores_done, p.cores_total);
                    assert_eq!(
                        p.file_name.as_ref(),
                        moon_core::problem_report::store::file_name(at)
                    );
                    final_text = Some(p.text);
                }
                Update::Pictures(1, pictures) => {
                    png = pictures.first().map(|(_, picture)| picture.png.clone());
                }
                Update::Saved(rev, saved, paths) => {
                    let elapsed = started.elapsed();
                    assert_eq!(rev, 1);
                    assert_eq!(saved.number, 1);
                    assert_eq!(paths.last(), Some(&saved.text));
                    assert_eq!(paths.len(), count + 1);
                    if count > 0 {
                        assert_eq!(std::fs::read(&paths[0]).unwrap(), png.unwrap().as_ref());
                    }
                    let bytes = std::fs::read(&saved.text).unwrap();
                    assert_eq!(bytes, final_text.unwrap().as_bytes());
                    assert!(bytes.len() <= 3_000_000);
                    if timing {
                        println!(
                            "offers={:?} saved={elapsed:?} bytes={}",
                            offered.unwrap(),
                            bytes.len()
                        );
                        assert!(bytes.len() > 2_000_000);
                    }
                    return String::from_utf8(bytes).unwrap();
                }
                Update::Failed | Update::SaveFailed(..) => panic!("draft failed"),
                _ => {}
            }
        }
    });
    let _ = std::fs::create_dir_all(paths::runs_dir());
    if !timing {
        let mut cache = known::vocabulary(backend.read(cx));
        assert!(cache.refresh(backend.read(cx)).is_none());
        backend.update(cx, |b, _| {
            b.config.servers[0].name = "AfterRename".into();
            b.config.servers[0].key = Secret::new("AfterSecret");
        });
        assert!(cache.refresh(backend.read(cx)).is_some());
        assert!(cache.refresh(backend.read(cx)).is_none());
        let mut union = (*snap.known).clone();
        history::include(&mut union, known::collect(backend.read(cx)).0);
        let mut cleaner = Cleaner::new(union).unwrap();
        snap.input.words = words_for_caption;
        let caption = compose::clean_words(&snap.input, &mut cleaner);
        assert_safe(caption.text(), private);
        snap.input.words.clear();
    }
    let current = || Some(Some(known::collect(backend.read(cx)).0));
    draft.current = Some(&current);
    let mut cleaner = prepare(snap, &mut draft, &ui, &mut |_, _| {
        panic!("unexpected retake")
    })
    .unwrap();
    prepared.send(()).unwrap();
    wait_for_batch.recv().expect("save, edit and save queued");
    let _ = draft.run(&mut cleaner, |_, _| panic!("unexpected retake"));
    let file = client.join().unwrap();
    assert_safe(&file, private);
}

/// Inject an already verified surface without opening a native window.
#[cfg(any(windows, target_os = "macos"))]
pub(super) fn synthetic_shots(at: i64) -> Vec<shots::ShotBody> {
    use crate::problem_report::{covers::CoverMap, picture::Body};
    crate::test_locale::warm();
    let image = image::RgbImage::from_pixel(600, 60, image::Rgb([58, 64, 76]));
    let map = CoverMap {
        width: 600,
        height: 60,
        scale: 1.,
        frames: vec![1],
        plates: vec![],
    };
    let body = Body::cover(
        image,
        map,
        crate::problem_report::picture::Strip {
            core: Some(1),
            exchange: None,
            taken_ms: at,
            theme: moon_core::config::UiThemeMode::Light,
            labels: crate::problem_report::picture::Labels::new("ru"),
        },
        &Default::default(),
    )
    .expect("fixture geometry");
    vec![shots::ShotBody {
        group: None,
        offer: Offer {
            shot: Shot(4),
            title: "Test".into(),
            retake: None,
            picture: Ok(None),
        },
        body: Some(body),
        chart: None,
    }]
}

/// Linux still saves the same file with no image path.
#[cfg(not(any(windows, target_os = "macos")))]
fn synthetic_shots(_: i64) -> Vec<shots::ShotBody> {
    Vec::new()
}

/// Reject secret substrings even if punctuation or formatting changes.
fn assert_safe(text: &str, private: &[&str]) {
    assert!(text.contains("visible"));
    for (n, item) in private.iter().enumerate() {
        assert!(!text.contains(item), "private field {n}");
    }
}

/// Run timing fixtures in a fresh process. Only the parent can remove the open crash file.
pub(super) fn timed_process(test: &str, body: impl FnOnce() + Send + 'static) {
    const DIR: &str = "MOON_REPORT_TIMING_DIR";
    let Some(root) = std::env::var_os(DIR) else {
        let case = test.rsplit("::").next().unwrap();
        let path = std::env::temp_dir().join(format!("report-{case}-{}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        let name = test.split_once("::").unwrap().1;
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--ignored", "--nocapture"])
            .env(DIR, &path)
            .status()
            .unwrap();
        std::fs::remove_dir_all(path).unwrap();
        assert!(status.success());
        return;
    };
    assert!(paths::set_data_dir_override(root.into()));
    fixtures::on_visual_stack(body);
}

/// Explicit isolated timing run. The file is produced by the actual daily writer.
#[test]
#[ignore = "3 MB synthetic disk and cleaner timing, run alone"]
fn three_mb() {
    timed_process(concat!(module_path!(), "::three_mb"), || {
        let app = fixtures::visual_app();
        app.update(moon_ui::init);
        let backend = app.update(|cx| fixtures::backend(vec![], cx));
        let now = moon_core::util::now_unix_ms_i64();
        moon_core::applog::set_file_logging(true, 1);
        let mut run = RunOwner::open("fixture", now - 60_000).unwrap();
        let mut writer = moon_core::applog::DatedWriter::new("app");
        let (date, time) = moon_core::applog::split_unix_ms(now - 1000);
        let msg = "price changed ".repeat(100);
        for _ in 0..2100 {
            writer.write(&date, &time, "INFO", "moonterminal::chart", &msg);
        }
        drop(writer);
        run.checkpoint(now, Some(now), None, true, 0).unwrap();
        app.update(|cx| drive(backend, cx, "visible", &[], true));
        app.run_until_parked();
        app.quit();
    });
}

/// Exercise actual commands, receipt order and retention across successful and failed retakes.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn retake_preserves_closed_and_included_windows() {
    use moon_core::problem_report::store;
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::retake_preserves_closed_and_included_windows"
        ),
        0,
        |backend, cx| {
            let press = Press {
                at: 100,
                pressed: Instant::now(),
                core: None,
                coin: None,
                from: None,
                origin: Origin::StatusBar,
            };
            let (_, visible) = ui::inventory(&backend, None, cx);
            let snap = facts::snapshot(press, backend.read(cx), visible, cx);
            let ui = ui::Ui::new(backend, snap.history_seed(), cx);
            let (commands, recv) = mpsc::channel();
            let (send, updates) = updates();
            let mut bodies = synthetic_shots(100);
            let mut b = synthetic_shots(200).pop().unwrap();
            b.offer.shot = Shot(5);
            bodies.push(b);
            let mut draft = Draft::new(recv, send, bodies);
            let mut cleaner = prepare(snap, &mut draft, &ui, &mut |_, _| {
                panic!("unexpected retake")
            })
            .unwrap();
            let client = std::thread::spawn(move || {
                let mut last = Vec::new();
                let mut pinned = None;
                let mut offers = Vec::new();
                loop {
                    match updates.recv_timeout(Duration::from_secs(30)).unwrap() {
                        Update::Offers(rev, items, ids) => {
                            offers.push(rev);
                            assert_eq!(items.len(), 2);
                            assert_eq!(
                                items[0].retake,
                                match rev {
                                    3 => Some(NoPicture::NotReadable),
                                    4 => Some(NoPicture::OpenLayer),
                                    _ => None,
                                }
                            );
                            if rev == 0 {
                                assert_eq!(ids, [Shot(4)]);
                                assert!(matches!(items[1].picture, Ok(None)));
                            } else {
                                assert_eq!(ids, [Shot(5), Shot(4)]);
                            }
                        }
                        Update::Pictures(rev, pics) => {
                            last = pics.iter().map(|(id, p)| (rev, *id, p.taken_at)).collect();
                        }
                        Update::Preview(rev, preview) if preview.pending.is_empty() => {
                            assert!(last.iter().all(|(r, _, _)| *r == rev));
                            match rev {
                                0 => {
                                    commands.send(Command::Include(1, vec![Shot(5)])).unwrap();
                                    commands.send(Command::Save(1)).unwrap();
                                }
                                1 => assert_eq!(last, [(1, Shot(5), 200)]),
                                2..=4 => {
                                    assert_eq!(last, [(rev, Shot(5), 200), (rev, Shot(4), 300)]);
                                    if rev < 4 {
                                        commands
                                            .send(Command::Retake(rev + 1, Some(Shot(4))))
                                            .unwrap();
                                    } else {
                                        commands.send(Command::Save(4)).unwrap();
                                    }
                                }
                                _ => panic!("unexpected revision"),
                            }
                        }
                        Update::Saved(1, saved, _) => {
                            assert_eq!(saved.pictures.len(), 1);
                            for _ in 0..4 {
                                store::save(100, "fixture", &[], None).unwrap();
                            }
                            pinned = Some(saved.text);
                            commands.send(Command::Pinned(Some(saved.number))).unwrap();
                            commands.send(Command::Retake(2, Some(Shot(4)))).unwrap();
                        }
                        Update::Saved(4, saved, _) => {
                            assert_eq!(saved.pictures.len(), 2);
                            assert!(pinned.unwrap().is_file());
                            assert_eq!(offers, [0, 2, 3, 4]);
                            return;
                        }
                        Update::Saved(..) | Update::Failed | Update::SaveFailed(..) => {
                            panic!("unexpected outcome")
                        }
                        _ => {}
                    }
                }
            });
            let mut pass = 0;
            draft.run(&mut cleaner, |known, target| {
                assert_eq!(target, Some(Shot(4)));
                assert!(shots::wanted(known, target, Shot(4)));
                assert!(!shots::wanted(known, target, Shot(5)));
                assert!(shots::wanted(known, target, Shot(6)));
                pass += 1;
                let fresh = match pass {
                    1 => synthetic_shots(300),
                    2 => vec![],
                    _ => vec![shots::ShotBody {
                        group: None,
                        offer: Offer {
                            shot: Shot(4),
                            title: "Test".into(),
                            retake: None,
                            picture: Err(NoPicture::OpenLayer),
                        },
                        body: None,
                        chart: None,
                    }],
                };
                Some((target, fresh))
            });
            client.join().unwrap();
            assert_eq!(pass, 3);
        },
    );
}
