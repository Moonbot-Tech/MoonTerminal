//! The real window state talks to the real worker. Only the native camera is synthetic.
use super::*;
use crate::problem_report::state::{self, Delivery, Stage, State};

/// Use a fresh press for recovery, including a new clock, vocabulary and collection.
fn start(
    backend: gpui::Entity<crate::Backend>,
    cx: &mut App,
    automatic: bool,
) -> (state::Draft, std::thread::JoinHandle<()>) {
    let at = moon_core::util::now_unix_ms_i64();
    let press = Press {
        at,
        pressed: Instant::now(),
        core: None,
        coin: None,
        from: None,
        origin: if automatic {
            Origin::Crash { at: at - 1000 }
        } else {
            Origin::StatusBar
        },
    };
    let (_, visible) = ui::inventory(&backend, None, cx);
    let snap = facts::snapshot(press, backend.read(cx), visible, cx);
    let ui = ui::Ui::new(backend, snap.history_seed(), cx);
    let (commands, recv) = mpsc::channel();
    let (send, updates) = updates();
    let worker = std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(move || {
            let mut retakes = 0;
            serve(
                snap,
                &ui,
                recv,
                send,
                || Some(Default::default()),
                |at| {
                    assert!(!automatic, "incident captured the restarted terminal");
                    let mut first = synthetic_shots(at);
                    let mut second = synthetic_shots(at + 1).pop().unwrap();
                    second.offer.shot = Shot(5);
                    first.push(second);
                    first
                },
                |known, shot| {
                    retakes += 1;
                    if retakes == 2 {
                        return None;
                    }
                    if automatic {
                        assert!(known.is_empty() && shot.is_none());
                    } else {
                        assert_eq!(shot, Some(Shot(4)));
                        assert_eq!(known.len(), 2);
                    }
                    // The second window has closed. Its last good picture must still be deliverable.
                    Some((Some(Shot(4)), synthetic_shots(at + 2)))
                },
            );
        })
        .unwrap();
    (
        state::Draft::new(at, None, automatic, Work { commands, updates }),
        worker,
    )
}

/// Block only on the worker's own update stream, never spin the UI event loop.
fn next(state: &mut State) -> Option<Delivery> {
    let update = state
        .draft
        .work
        .updates
        .recv_timeout(Duration::from_secs(30))
        .unwrap();
    state.draft.update(update)
}

/// The clipboard receives exactly the reviewed images in chip order and the matching file last.
fn check_copy(state: &mut State) {
    state.draft.request();
    let delivery = loop {
        if let Some(delivery) = next(state) {
            break delivery;
        }
        assert!(!state.draft.failed);
    };
    let d = &state.draft;
    assert_eq!(delivery.paths.len(), d.included.len() + 1);
    for (id, path) in d.included.iter().zip(&delivery.paths) {
        let offer = d.offers.iter().find(|o| o.shot == *id).unwrap();
        let picture = offer.picture.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(std::fs::read(path).unwrap(), picture.png.as_ref());
    }
    let text = std::fs::read_to_string(delivery.paths.last().unwrap()).unwrap();
    assert_eq!(text, d.preview.as_ref().unwrap().text.as_ref());
    assert!(text.contains("visible words"));
}

/// A failed work channel is replaced while editor text survives, including during incident recovery.
#[test]
fn editor_and_worker_share_revisions_and_recover() {
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::editor_and_worker_share_revisions_and_recover"
        ),
        0,
        |backend, cx| {
            let (draft, first) = start(backend.clone(), cx, false);
            let mut state = State::new(draft);
            // A fast worker may already have replaced the partial with the complete preview.
            while state.draft.preview.is_none() {
                next(&mut state);
            }
            state.edit("visible words");
            state.draft.select(Shot(5));
            state.draft.select(Shot(4));
            state.draft.retake();
            check_copy(&mut state);
            assert_eq!(state.draft.included, [Shot(4), Shot(5)]);
            assert_eq!(state.draft.current, Some(Shot(4)));
            state.draft.retake();
            while !state.draft.failed {
                next(&mut state);
            }
            first.join().unwrap();
            let (draft, recovery) = start(backend, cx, true);
            state.replace(draft);
            assert!(state.previous.is_none());
            assert_eq!(state.words, "visible words");
            while state.draft.stage != Stage::Ready {
                next(&mut state);
            }
            assert!(state.draft.offers.is_empty() && state.draft.included.is_empty());
            assert!(
                state
                    .draft
                    .preview
                    .as_ref()
                    .unwrap()
                    .text
                    .contains("visible words")
            );
            state.draft.retake();
            check_copy(&mut state);
            assert_eq!(state.draft.included, [Shot(4)]);
            drop(state);
            recovery.join().unwrap();
        },
    );
}

/// A too-narrow picture cannot fit the caption padding. The text must still be deliverable.
#[test]
fn broken_caption_still_saves_text() {
    use crate::problem_report::{covers::CoverMap, picture::Body};
    fixtures::with_visual_backend(
        concat!(module_path!(), "::broken_caption_still_saves_text"),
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
            let worker = std::thread::Builder::new()
                .stack_size(8 << 20)
                .spawn(move || {
                    serve(
                        snap,
                        &ui,
                        recv,
                        send,
                        || Some(Default::default()),
                        |at| {
                            let mut shots = synthetic_shots(at);
                            let map = CoverMap {
                                width: 10,
                                height: 50,
                                scale: 1.,
                                frames: vec![1],
                                plates: vec![],
                            };
                            shots[0].body = Some(
                                Body::cover(
                                    image::RgbImage::new(10, 50),
                                    map,
                                    crate::problem_report::picture::Strip {
                                        core: None,
                                        exchange: None,
                                        taken_ms: at,
                                        theme: moon_core::config::UiThemeMode::Light,
                                        labels: crate::problem_report::picture::Labels::new("ru"),
                                    },
                                    &ui.history.masks,
                                )
                                .unwrap(),
                            );
                            shots
                        },
                        |_, _| None,
                    );
                })
                .unwrap();
            let mut state = State::new(state::Draft::new(
                100,
                None,
                false,
                Work { commands, updates },
            ));
            while !state.draft.offered {
                next(&mut state);
            }
            assert!(matches!(
                state.draft.offers[0].picture,
                Err(NoPicture::NotReadable)
            ));
            assert!(state.draft.included.is_empty());
            // Simulate an inclusion edit made before the caption refusal reached the window.
            state
                .draft
                .work
                .commands
                .send(Command::Include(0, vec![Shot(4)]))
                .unwrap();
            state.edit("visible words");
            check_copy(&mut state);
            drop(state);
            worker.join().unwrap();
        },
    );
}
