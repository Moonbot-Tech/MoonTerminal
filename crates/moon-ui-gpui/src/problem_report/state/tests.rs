//! Drive commands against an isolated channel, including arrivals after a close.
use super::*;
use moon_core::problem_report::{logs::Source, store::Saved};
use std::sync::mpsc::{Receiver, channel};

/// Keep the receiving end so tests can inspect exactly which revisions were requested.
fn draft(at: i64) -> (Draft, Receiver<Command>) {
    let (commands, rx) = channel();
    (
        Draft::new(
            at,
            None,
            false,
            Work {
                commands,
                updates: crate::problem_report::model::updates().1,
            },
        ),
        rx,
    )
}

/// A source left in the preview prevents an early disk request.
fn preview(r: u64, pending: bool) -> Update {
    Update::Preview(
        r,
        Preview {
            file_name: "report.txt".into(),
            cores_total: 0,
            cores_done: 0,
            text: "report".into(),
            sections: Arc::from([]),
            pending: if pending {
                vec![Source::Terminal]
            } else {
                vec![]
            },
            incomplete: vec![],
        },
    )
}

/// Publish the actual text last, optionally omitting it to simulate partial success.
fn saved(r: u64, whole: bool) -> Update {
    let text = PathBuf::from("7/report.txt");
    let paths = if whole { vec![text.clone()] } else { vec![] };
    Update::Saved(
        r,
        Saved {
            number: 7,
            text,
            pictures: vec![],
            prune_error: None,
        },
        paths,
    )
}

/// A press must survive either ordering of preview and capture, and repeated clicks.
#[test]
fn copy_waits_for_both_results_once() {
    for early in [true, false] {
        let (mut d, rx) = draft(1);
        d.request();
        d.request();
        d.update(preview(0, true));
        if early {
            d.update(preview(0, false));
        }
        assert!(rx.try_recv().is_err());
        d.update(Update::Offers(0, vec![], vec![]));
        if !early {
            assert!(rx.try_recv().is_err());
            d.update(preview(0, false));
        }
        d.update(preview(0, false));
        assert!(matches!(rx.try_recv(), Ok(Command::Save(0))));
        assert!(rx.try_recv().is_err());
        let delivery = d.update(saved(0, true)).expect("whole report");
        assert_ne!(d.outcome, Outcome::Copied);
        d.delivered(&delivery.valid, Outcome::Copied);
        assert_eq!(d.outcome, Outcome::Copied);
        d.lost();
        assert_eq!(d.outcome, Outcome::Editing);
        assert!(matches!(rx.try_recv(), Ok(Command::Pinned(None))));
    }
}

/// A close, edit or second incident cancels the queued paste, including during delivery.
#[test]
fn only_a_current_visible_revision_can_publish() {
    for action in ["edit", "close", "second", "swap"] {
        let (d, rx) = draft(1);
        let mut s = State::new(d);
        s.draft.update(Update::Offers(0, vec![], vec![]));
        s.edit("first");
        assert!(matches!(rx.try_recv(),Ok(Command::Words(1,w)) if w=="first"));
        s.draft.request();
        s.draft.update(preview(1, false));
        assert!(matches!(rx.try_recv(), Ok(Command::Save(1))));
        assert!(s.draft.update(saved(0, true)).is_none());
        let pending = s.draft.update(saved(1, true)).expect("valid");
        match action {
            "edit" => s.edit("second"),
            "close" => assert!(s.close()),
            _ => {
                let (new, second) = draft(2);
                s.replace(new);
                s.draft.update(Update::Offers(0, vec![], vec![]));
                assert!(matches!(second.try_recv(),Ok(Command::Words(1,w)) if w=="first"));
                assert_eq!(s.draft.at, 2);
                s.edit("second");
                if action == "swap" {
                    s.swap();
                    assert_eq!(s.draft.at, 1);
                    assert_eq!(s.words, "second");
                }
            }
        }
        assert!(!pending.valid.load(Ordering::Acquire));
        s.draft.delivered(&pending.valid, Outcome::Copied);
        assert_ne!(s.draft.outcome, Outcome::Copied);
        assert_ne!(s.draft.stage, Stage::Wait);
    }
}

/// Equal editor text still needs the credentials added while an incident was suspended.
#[test]
fn resume_and_swap_recheck_unchanged_words() {
    let (a, rx) = draft(1);
    let mut state = State::new(a);
    state.draft.update(Update::Offers(0, vec![], vec![]));
    state.edit("newly private");
    assert!(matches!(rx.try_recv(), Ok(Command::Words(1, _))));
    let (b, _rx_b) = draft(2);
    state.replace(b);
    state.swap();
    assert!(matches!(rx.try_recv(), Ok(Command::Recheck)));
    assert_eq!(state.draft.revision, 1);
    state.close();
    state.resume_words();
    assert!(matches!(rx.try_recv(), Ok(Command::Recheck)));
    assert_eq!(state.draft.revision, 1);
}

/// Reopening must resume collection without replaying the cancelled action.
#[test]
fn a_closed_or_edited_collection_does_not_copy() {
    for close in [true, false] {
        let (d, rx) = draft(1);
        let mut s = State::new(d);
        s.draft.request();
        if close {
            assert!(s.close());
        } else {
            s.edit("changed");
        }
        s.draft.update(Update::Offers(0, vec![], vec![]));
        if !close {
            assert!(matches!(rx.try_recv(), Ok(Command::Words(1, _))));
        }
        s.draft.update(preview(u64::from(!close), false));
        assert!(rx.try_recv().is_err());
        assert_eq!(s.draft.stage, Stage::Ready);
    }
}

/// An edit before capture finishes must not drop the initial list or a later press.
#[test]
fn late_offers_do_not_erase_a_new_request() {
    let (d, rx) = draft(1);
    let mut s = State::new(d);
    s.edit(&"界".repeat(8000));
    s.edit(&"a".repeat(8001));
    s.draft.request();
    s.draft.update(Update::Offers(0, vec![], vec![]));
    assert!(matches!(rx.try_recv(),Ok(Command::Words(1,w)) if w.chars().count()==8000));
    s.draft.update(preview(0, false));
    assert!(s.draft.preview.is_none());
    s.draft.update(preview(1, false));
    assert!(matches!(rx.try_recv(), Ok(Command::Save(1))));
}

/// A failed delivery must allow a retry without losing the text or prematurely claiming success.
#[test]
fn failed_save_partial_copy_and_folder_can_retry() {
    let (d, rx) = draft(1);
    let mut s = State::new(d);
    s.draft.update(Update::Offers(0, vec![], vec![]));
    s.edit("keep");
    s.draft.update(preview(1, false));
    for result in [
        Outcome::Full,
        Outcome::Failed,
        Outcome::Incomplete,
        Outcome::NoFolder,
        Outcome::Shown,
        Outcome::Copied,
    ] {
        s.draft.request();
        match result {
            Outcome::Full => {
                s.draft.update(Update::SaveFailed(1, SaveError::Full));
            }
            Outcome::Failed => {
                s.draft.update(Update::SaveFailed(1, SaveError::Other));
            }
            Outcome::Incomplete => assert!(s.draft.update(saved(1, false)).is_none()),
            _ => {
                let delivery = s.draft.update(saved(1, true)).expect("delivery");
                s.draft.delivered(&delivery.valid, result);
            }
        }
        assert_eq!(s.draft.outcome, result);
        assert_eq!(s.words, "keep");
    }
    assert_eq!(
        rx.try_iter()
            .filter(|cmd| matches!(cmd, Command::Save(1)))
            .count(),
        6
    );
    s.edit("new words");
    assert_eq!(s.draft.outcome, Outcome::Editing);
    s.draft.request();
    s.draft.update(preview(2, false));
    let delivery = s.draft.update(saved(2, true)).expect("delivery");
    s.draft.delivered(&delivery.valid, Outcome::Copied);
    assert!(!s.close());
}

/// Closing a nested surface must not discard the editor underneath it.
#[test]
fn escape_returns_to_the_editor() {
    let mut s = State::new(draft(1).0);
    s.layer = Layer::PreviewPicture(Shot(1));
    assert!(!s.escape());
    assert_eq!(s.layer, Layer::Preview);
    assert!(!s.escape());
    assert_eq!(s.layer, Layer::Editor);
    for layer in [Layer::Picture(Shot(1)), Layer::Preview, Layer::Names] {
        s.layer = layer;
        assert!(!s.escape());
        assert_eq!(s.layer, Layer::Editor);
        assert!(s.escape());
    }
}

/// A selection changes the list once. Switching between included shots leaves it unchanged.
#[test]
fn attachment_order_and_retake_are_revision_bound() {
    let (mut d, rx) = draft(1);
    let make = |i| {
        let shown = crate::media::render_image_bgra(1, 1, vec![0, 0, 0, 255]).expect("image");
        Offer {
            shot: Shot(i),
            title: format!("UNIT_{i}"),
            retake: None,
            picture: Ok(Some(Picture {
                taken_at: 10,
                shown,
                png: Arc::from([1]),
            })),
        }
    };
    d.update(Update::Offers(
        0,
        vec![
            make(1),
            Offer {
                picture: Ok(None),
                ..make(2)
            },
        ],
        vec![Shot(1)],
    ));
    d.request();
    d.select(Shot(2));
    assert_eq!(d.stage, Stage::Collect);
    assert!(matches!(rx.try_recv(),Ok(Command::Include(1,list)) if list==[Shot(1),Shot(2)]));
    d.select(Shot(1));
    assert!(rx.try_recv().is_err());
    d.remove();
    assert_eq!(d.current, Some(Shot(2)));
    assert!(matches!(rx.try_recv(),Ok(Command::Include(2,list)) if list==[Shot(2)]));
    d.remove();
    assert_eq!(d.dropped, Some(Shot(2)));
    assert!(matches!(rx.try_recv(),Ok(Command::Include(3,list)) if list.is_empty()));
    d.select(Shot(2));
    assert!(matches!(rx.try_recv(),Ok(Command::Include(4,list)) if list==[Shot(2)]));
    d.retake();
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Retake(5, Some(Shot(2))))
    ));
    d.update(Update::Offers(4, vec![make(3)], vec![Shot(3)]));
    assert_eq!(d.current, Some(Shot(2)));
    d.update(Update::Offers(5, vec![make(3)], vec![Shot(3)]));
    assert_eq!(d.included, [Shot(3)]);
    let mut changed = make(3).picture.expect("offered").expect("image");
    changed.taken_at = 20;
    d.update(Update::Pictures(4, vec![(Shot(3), changed.clone())]));
    assert_eq!(
        d.offers[0]
            .picture
            .as_ref()
            .expect("offered")
            .as_ref()
            .expect("original")
            .taken_at,
        10
    );
    d.update(Update::Pictures(5, vec![(Shot(3), changed)]));
    assert_eq!(
        d.offers[0]
            .picture
            .as_ref()
            .expect("offered")
            .as_ref()
            .expect("updated")
            .taken_at,
        20
    );
}

/// Closing while the save itself is pending must prevent an old result satisfying the next press.
#[test]
fn reopen_cannot_reuse_an_old_save() {
    let (d, rx) = draft(1);
    let mut s = State::new(d);
    s.draft.update(Update::Offers(0, vec![], vec![]));
    s.draft.update(preview(0, false));
    s.draft.request();
    assert!(matches!(rx.try_recv(), Ok(Command::Save(0))));
    assert!(s.close());
    assert!(matches!(rx.try_recv(),Ok(Command::Include(1,list)) if list.is_empty()));
    s.draft.request();
    s.draft.update(preview(1, false));
    assert!(matches!(rx.try_recv(), Ok(Command::Save(1))));
    assert!(s.draft.update(saved(0, true)).is_none());
    let current = s.draft.update(saved(1, true)).expect("current delivery");
    s.draft.delivered(&current.valid, Outcome::Busy);
    assert_eq!(s.draft.outcome, Outcome::Busy);
    s.draft.request();
    assert!(matches!(rx.try_recv(), Ok(Command::Save(1))));
    s.draft.update(Update::Failed);
    assert!(s.draft.update(saved(1, true)).is_none());
    assert_eq!(s.draft.outcome, Outcome::Failed);
}

/// A stopped producer must allow an immediate retry with the user's original words.
#[test]
fn disconnected_draft_is_replaced_without_losing_words() {
    let (d, _rx) = draft(1);
    let mut s = State::new(d);
    s.edit("reproduce");
    let update = s.draft.receive().expect("disconnect");
    s.draft.update(update);
    assert!(s.draft.failed);
    assert!(s.draft.receive().is_none());
    assert!(s.close());
    let (next, rx) = draft(2);
    s.replace(next);
    s.draft.update(Update::Offers(0, vec![], vec![]));
    assert!(matches!(rx.try_recv(),Ok(Command::Words(1,w)) if w=="reproduce"));
    assert!(s.previous.is_none());
    assert!(!s.draft.failed);
    s.draft.retake();
    assert!(matches!(rx.try_recv(), Ok(Command::Retake(2, None))));
}

/// A successful retry of the original reveal makes New report available without another save.
#[test]
fn retrying_the_first_folder_failure_marks_the_report_shown() {
    let (mut d, _rx) = draft(1);
    d.update(Update::Offers(0, vec![], vec![]));
    d.update(preview(0, false));
    d.request();
    let delivery = d.update(saved(0, true)).expect("delivery");
    d.delivered(&delivery.valid, Outcome::NoFolder);
    d.revealed(7, false);
    assert!(d.folder_failed);
    d.revealed(6, true);
    assert_eq!(d.outcome, Outcome::NoFolder);
    d.revealed(7, true);
    assert_eq!(d.outcome, Outcome::Shown);
    assert!(!d.folder_failed);
}

/// A failed reveal cannot revoke a valid paste or hide New report after reopening on Linux.
#[test]
fn revealing_preserves_copy_and_shown_until_an_edit() {
    for outcome in [Outcome::Copied, Outcome::Shown] {
        let (d, _rx) = draft(1);
        let mut s = State::new(d);
        s.draft.update(Update::Offers(0, vec![], vec![]));
        s.edit("retained text");
        s.draft.update(preview(1, false));
        s.draft.request();
        let delivery = s.draft.update(saved(1, true)).expect("delivery");
        s.draft.delivered(&delivery.valid, outcome);
        s.draft.revealed(7, false);
        assert!(s.draft.folder_failed);
        if outcome == Outcome::Shown {
            assert!(s.close());
            s.resume_words();
            assert_eq!(s.draft.revision, 1);
            assert!(s.draft.saved.is_some());
        }
        assert_eq!(s.draft.outcome, outcome);
        s.edit("changed");
        s.draft.revealed(7, false);
        assert!(!s.draft.folder_failed);
        assert_eq!(s.draft.outcome, Outcome::Editing);
    }
}

/// A stale caption must disappear at once, including while a retake delays the words command.
#[test]
fn pictures_wait_through_edits_retake_and_swap() {
    let (d, _rx) = draft(1);
    let mut s = State::new(d);
    let shot = Shot(1);
    let pic = Picture {
        taken_at: 4,
        png: Arc::from([1]),
        shown: crate::media::render_image_bgra(1, 1, vec![0, 0, 0, 255]).expect("image"),
    };
    let offers = |r| {
        Update::Offers(
            r,
            vec![Offer {
                shot,
                title: "UNIT_01".into(),
                retake: None,
                picture: Ok(Some(pic.clone())),
            }],
            vec![shot],
        )
    };
    let waiting = |state: &State| assert!(matches!(state.draft.offers[0].picture, Ok(None)));
    s.draft.update(offers(0));
    s.edit("first");
    waiting(&s);
    s.draft
        .update(Update::Pictures(1, vec![(shot, pic.clone())]));
    s.draft.retake();
    waiting(&s);
    s.edit("second");
    s.draft.update(offers(2));
    s.draft
        .update(Update::Pictures(2, vec![(shot, pic.clone())]));
    waiting(&s);
    s.draft
        .update(Update::Pictures(3, vec![(shot, pic.clone())]));
    assert!(matches!(s.draft.offers[0].picture, Ok(Some(_))));
    let (other, _other_rx) = draft(2);
    s.replace(other);
    s.edit("third");
    s.swap();
    waiting(&s);
}

/// A failed caption can be discovered one revision before the editor polls the mailbox.
#[test]
fn skipped_offer_cannot_block_a_new_save() {
    let (d, rx) = draft(1);
    let mut s = State::new(d);
    let id = Shot(7);
    s.draft.update(Update::Offers(
        0,
        vec![Offer {
            shot: id,
            title: "A".into(),
            retake: None,
            picture: Ok(None),
        }],
        vec![id],
    ));
    s.edit("changed");
    s.draft.update(Update::Offers(0, vec![], vec![]));
    s.draft.update(Update::Pictures(1, vec![]));
    s.draft.update(preview(1, false));
    s.draft.request();
    assert!(s.draft.included.is_empty() && s.draft.current.is_none());
    assert!(matches!(
        s.draft.offers[0].picture,
        Err(NoPicture::NotReadable)
    ));
    assert!(matches!(rx.try_recv(), Ok(Command::Words(1, _))));
    assert!(matches!(rx.try_recv(), Ok(Command::Save(1))));
}
