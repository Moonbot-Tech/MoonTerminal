//! Deterministic source boundaries without thread timing or filesystem dependencies.
use super::*;
use moon_core::problem_report::logs::CleanRecord;

#[cfg(any(windows, target_os = "macos"))]
mod profile;

/// A rename while typing must be hidden in the partial preview and stay hidden through
/// another rename, a save and the transfer of the original words to another incident.
#[test]
fn session_names_survive_rechecks_and_replacement() {
    use crate::problem_report::state;
    use crate::test_support::fixtures;
    use moon_core::problem_report::input::Origin;
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::session_names_survive_rechecks_and_replacement"
        ),
        1,
        |backend, cx| {
            let make = |cx: &mut gpui::App| {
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
                let reader = history::attach(&backend, snap.history_seed(), cx);
                let cleaner =
                    Cleaner::with_history((*snap.known).clone(), reader.masks.clone()).unwrap();
                let (commands, recv) = std::sync::mpsc::channel();
                let (send, updates) = updates();
                let mut worker = Draft::new(recv, send, vec![]);
                worker.snapshot = Some(snap);
                let mut editor = state::Draft::new(100, None, false, Work { commands, updates });
                worker.initial_offers().unwrap();
                let offers = editor.work.updates.try_recv().unwrap();
                editor.update(offers);
                (worker, editor, cleaner, reader)
            };
            backend.update(cx, |b, _| b.config.servers[0].name = "CORE_A".into());
            let (mut worker, editor, mut cleaner, reader) = make(cx);
            let mut state = state::State::new(editor);
            let current = || reader.current();
            worker.current = Some(&current);
            let refresh = |cx: &gpui::App| history::capture(backend.read(cx), cx);
            let receive = |state: &mut state::State| {
                while let Ok(update) = state.draft.work.updates.try_recv() {
                    state.draft.update(update);
                }
                let file = &state.draft.preview.as_ref().unwrap().text;
                assert!(file.contains("stopped"));
                assert!(!file.contains("CORE_A") && !file.contains("CORE_B"));
            };
            backend.update(cx, |b, _| b.config.servers[0].name = "CORE_B".into());
            state.edit("CORE_A CORE_B stopped");
            worker.drain().unwrap();
            refresh(cx);
            worker.compose(&mut cleaner, &[Source::Terminal]).unwrap();
            receive(&mut state);
            state.resume_words();
            worker.drain().unwrap();
            worker.compose(&mut cleaner, &[]).unwrap();
            receive(&mut state);
            backend.update(cx, |b, _| b.config.servers[0].name = "CORE_C".into());
            state.draft.request();
            worker.drain().unwrap();
            assert!(worker.edits.save);
            refresh(cx);
            worker.compose(&mut cleaner, &[]).unwrap();
            receive(&mut state);
            backend.update(cx, |b, _| b.config.servers.clear());
            let (mut next, editor, mut other, next_reader) = make(cx);
            state.replace(editor);
            let next_current = || next_reader.current();
            next.current = Some(&next_current);
            refresh(cx);
            next.drain().unwrap();
            next.compose(&mut other, &[]).unwrap();
            receive(&mut state);
            state.swap();
            worker.drain().unwrap();
            worker.compose(&mut cleaner, &[]).unwrap();
            receive(&mut state);
        },
    );
}

/// A refusal is retried even when another window was selected. A successful replacement
/// clears the old refusal instead of leaving a permanent warning beside fresh pixels.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn retake_repairs_unselected_failures_and_clears_the_reason() {
    let (_commands, recv) = std::sync::mpsc::channel();
    let (send, _updates) = updates();
    let mut missing = super::super::tests::synthetic_shots(1);
    missing[0].body = None;
    missing[0].offer.picture = Err(NoPicture::OpenLayer);
    assert!(shots::wanted(&missing, Some(Shot(5)), Shot(4)));
    let mut worker = Draft::new(recv, send, missing);
    worker.merge(Some(Shot(5)), super::super::tests::synthetic_shots(2));
    assert!(!shots::wanted(&worker.shots, Some(Shot(5)), Shot(4)));
    worker.merge(Some(Shot(4)), vec![]);
    assert_eq!(worker.shots[0].offer.retake, Some(NoPicture::NotReadable));
    worker.merge(Some(Shot(4)), super::super::tests::synthetic_shots(3));
    assert_eq!(worker.shots[0].offer.retake, None);
    let mut narrow = super::super::tests::synthetic_shots(4);
    narrow[0].body = crate::problem_report::picture::Body::cover(
        image::RgbImage::new(10, 50),
        crate::problem_report::covers::CoverMap {
            width: 10,
            height: 50,
            scale: 1.,
            frames: vec![1],
            plates: vec![],
        },
        crate::problem_report::picture::Strip {
            core: None,
            exchange: None,
            taken_ms: 4,
            theme: moon_core::config::UiThemeMode::Light,
            labels: crate::problem_report::picture::Labels::new("ru"),
        },
        &Default::default(),
    );
    assert!(narrow[0].body.is_some());
    worker.merge(Some(Shot(4)), narrow);
    let offer = &worker.shots[0].offer;
    assert_eq!(offer.retake, Some(NoPicture::NotReadable));
    assert_eq!(
        offer.picture.as_ref().unwrap().as_ref().unwrap().taken_at,
        3
    );
}

/// Group names belong only on the editor's duplicate chips. Changing a group must not
/// change the exported PNG, the composed text or the worker's entry diagnostic.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn group_suffixes_are_local_to_duplicate_offers() {
    use super::super::tests::synthetic_shots;
    crate::test_support::fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::group_suffixes_are_local_to_duplicate_offers"
        ),
        0,
        |backend, cx| {
            let make = |id, group: &str| {
                let mut shot = synthetic_shots(1).pop().unwrap();
                shot.offer.shot = Shot(id);
                shot.group = Some(group.to_owned());
                shot
            };
            let mut list = vec![make(4, "UNIT_01")];
            assert_eq!(shots::offers(&list)[0].title, "Test");
            list.push(make(5, "UNIT_02"));
            let original = list[0].body.as_ref().unwrap().caption(None).unwrap();
            let (_commands, recv) = std::sync::mpsc::channel();
            let (send, updates) = updates();
            let mut worker = Draft::new(recv, send, list);
            worker.initial_offers().unwrap();
            let Update::Offers(_, offers, _) = updates.try_recv().unwrap() else {
                panic!("no offers")
            };
            assert_eq!(offers[0].title, "Test · UNIT_01");
            assert_eq!(offers[1].title, "Test · UNIT_02");
            assert_eq!(
                offers[0].picture.as_ref().unwrap().as_ref().unwrap().png,
                original.png
            );
            let press = Press {
                at: 1,
                pressed: Instant::now(),
                core: None,
                coin: None,
                from: None,
                origin: moon_core::problem_report::input::Origin::StatusBar,
            };
            let (_, snapshot) = collect_press(press, &backend, None, cx);
            assert_eq!(entry(&snapshot.input.origin), "status bar");
            worker.snapshot = Some(snapshot);
            let mut cleaner = Cleaner::new(Default::default()).unwrap();
            worker.compose(&mut cleaner, &[]).unwrap();
            assert!(!worker.preview.as_ref().unwrap().text.contains("UNIT_"));
            worker.shots.push(make(6, "UNIT_02"));
            worker.shots.push(make(7, ""));
            let offers = shots::offers(&worker.shots);
            assert_eq!(offers[1].title, "Test · #2");
            assert_eq!(offers[2].title, "Test · #3");
            assert_eq!(offers[3].title, "Test · #4");
            let numbered = shots::offers(&[make(8, "#2"), make(9, "")]);
            assert_eq!(numbered[0].title, "Test · #2");
            assert_ne!(numbered[0].title, numbered[1].title);
        },
    );
}

/// The first cleaned section must be readable before the next core finishes.
pub(in crate::problem_report::work) fn partial_file(snapshot: Snapshot) {
    let (_commands, recv) = std::sync::mpsc::channel();
    let (send, updates) = updates();
    let mut draft = Draft::new(recv, send, Vec::new());
    let at = snapshot.input.pressed_at;
    let core = Source::Core(snapshot.input.cores[0].uid);
    draft.snapshot = Some(snapshot);
    draft.cores_total = 1;
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let sources = [Source::Terminal, core];
    let mut camera = |_: &[ShotBody], _: Option<Shot>| None;
    draft
        .prefix(&mut cleaner, &sources, None, &mut camera)
        .unwrap();
    let partial = LogBlock {
        source: Source::Terminal,
        state: CoverageState::Whole,
        notes: Default::default(),
        records: vec![CleanRecord {
            at_ms: at,
            text: "11:00:00.000\tINFO\tapp\tЯдро 2 finished section SilverFinch size=<сумма>"
                .into(),
            dropped_bytes: 0,
            memory: false,
            receipt: false,
        }],
    };
    let retained = partial.clone();
    draft
        .prefix(&mut cleaner, &sources, Some(vec![partial]), &mut camera)
        .unwrap();
    assert!(matches!(updates.try_recv(), Ok(Update::Pictures(0, _))));
    let Update::Preview(0, file) = updates.try_recv().unwrap() else {
        panic!("missing partial file")
    };
    assert!(file.text.contains("finished section"));
    assert_eq!(file.sections.len(), 2);
    assert_eq!(file.pending, [core]);
    assert_eq!((file.cores_done, file.cores_total), (0, 1));
    assert!(updates.try_recv().is_err());
    assert!(file.text.contains("SilverFinch"));
    let changed = || {
        Some(Some(KnownValues {
            cores: vec![(1, "Ядро 2".into())],
            strategies: vec![(1, 7, "SilverFinch".into())],
            ..Default::default()
        }))
    };
    draft.current = Some(&changed);
    draft.edits.apply(Command::Save(0));
    draft.compose(&mut cleaner, &[]).unwrap();
    let updated = &draft.preview.as_ref().unwrap().text;
    assert!(!updated.contains("SilverFinch"));
    assert!(updated.contains("Ядро 2 finished section Стратегия 1 size=<сумма>"));
    draft.accept_logs(vec![retained.clone()], &mut cleaner);
    draft.compose(&mut cleaner, &[]).unwrap();
    assert!(!draft.preview.as_ref().unwrap().text.contains("SilverFinch"));

    // Simulate a returning prefix whose last memory row no longer passes inspection.
    let mut prefix = retained;
    prefix.state = CoverageState::Cut;
    prefix.notes.size_only = true;
    draft.accept_logs(vec![prefix.clone()], &mut cleaner);
    draft.compose(&mut cleaner, &[]).expect("limited preview");
    assert!(matches!(
        draft.preview.as_ref().unwrap().incomplete.as_slice(),
        [(Source::Terminal, LogIssue::Limited)]
    ));
    prefix.notes.memory_lines = 1;
    prefix.notes.memory_is_tail = true;
    prefix.notes.receipt_rows = 1;
    prefix.notes.last_ms = Some(at + 1);
    prefix.records.push(CleanRecord {
        at_ms: at + 1,
        text: "11:00:00.001\tINFO\tapp\tlogin password hunter2!".into(),
        dropped_bytes: 0,
        memory: true,
        receipt: true,
    });
    draft.accept_logs(vec![prefix], &mut cleaner);
    draft
        .compose(&mut cleaner, &[])
        .expect("other evidence stays available");
    let block = &draft.logs[0];
    assert_eq!(block.state, CoverageState::Cut);
    assert_eq!(block.notes.cleaner_drops, 1);
    assert!(matches!(
        draft.preview.as_ref().unwrap().incomplete.as_slice(),
        [(Source::Terminal, LogIssue::Warning(CoverageState::Cut))]
    ));
    assert_eq!((block.notes.memory_lines, block.notes.receipt_rows), (0, 0));
    assert!(!block.notes.memory_is_tail);
    assert_eq!(block.notes.last_ms, Some(at + 1));
    assert_eq!(block.records.len(), 1);
    assert_eq!(block.records[0].at_ms, at);
    let text = &draft.preview.as_ref().expect("preview after refresh").text;
    assert!(text.contains("finished section") && !text.contains("hunter2"));
    assert!(text.contains("убрано 1 строка, похожая на секрет"));
}
