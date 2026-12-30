//! Drive the real frame callbacks and foreground executor with no native window or live service.

use super::*;
use gpui::{Empty, TestAppContext, VisualTestContext};
use moon_core::problem_report::input::Origin;
use std::sync::mpsc;

/// Deliver a synced crash offer through the normal visible-group check, without a watchdog.
pub(in crate::problem_report) fn ready_crash(
    app: &mut App,
    handle: AnyWindowHandle,
    open: impl FnOnce(Press, &mut Window, &mut App),
) {
    let (send, receiver) = mpsc::channel();
    let mut offers = Offers {
        receiver: Some(receiver),
        pending: false,
    };
    assert!(
        send.send(Report::Ready(Box::new(Origin::Crash { at: 5 })))
            .is_ok()
    );
    offers.poll(
        app,
        |_| vec![handle],
        |_| Some(false),
        |_| panic!("visible group deferred"),
        open,
    );
    assert!(offers.receiver.is_none());
}

/// Keep each opening's messages independent of other GPUI tests in this process.
fn guard() -> (Rc<Guard>, Receiver<ReportAction>) {
    let (send, receive) = mpsc::channel();
    (
        Guard::new(move |action| send.send(action).unwrap()),
        receive,
    )
}

/// A report's initial scene exists before the platform presents a frame.
fn mount(cx: &mut TestAppContext, guard: &Rc<Guard>) -> VisualTestContext {
    let handle = cx.add_window(|_, _| Empty);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, app| guard.opened(window, app));
    visual.run_until_parked();
    visual
}

/// A quick collector cannot pre-acknowledge the first draw. A slow one remains guarded.
#[gpui::test]
fn paint_and_draft_have_separate_receipts(cx: &mut TestAppContext) {
    for quick in [true, false] {
        let (guard, messages) = guard();
        let mut visual = mount(cx, &guard);
        if quick {
            guard.complete();
        }
        assert!(messages.try_recv().is_err());
        visual.simulate_frame();
        assert!(messages.try_recv().is_err());
        visual.simulate_frame();
        assert_eq!(messages.try_recv().unwrap(), ReportAction::Painted);
        if !quick {
            assert!(messages.try_recv().is_err());
            guard.complete();
        }
        assert_eq!(messages.try_recv().unwrap(), ReportAction::Release);
        Guard::unmount(&mut Some(guard));
        assert!(messages.try_recv().is_err());
    }
}

/// A stale frame must not acknowledge a report closed before presentation.
#[gpui::test]
fn close_or_failed_open_only_releases(cx: &mut TestAppContext) {
    for failed in [false, true] {
        let (guard, messages) = guard();
        let mut visual = (!failed).then(|| mount(cx, &guard));
        if let Some(visual) = &mut visual {
            visual.simulate_frame();
        }
        Guard::unmount(&mut Some(guard));
        if let Some(visual) = &mut visual {
            visual.simulate_frame();
        }
        assert_eq!(
            messages.try_iter().collect::<Vec<_>>(),
            [ReportAction::Release]
        );
    }
}

/// A hidden window can present its first frame after the disk guard has expired.
#[gpui::test]
fn bound_releases_even_without_a_frame(cx: &mut TestAppContext) {
    for visible in [false, true] {
        let (guard, messages) = guard();
        let mut visual = mount(cx, &guard);
        if visible {
            visual.simulate_frame();
            visual.simulate_frame();
            assert_eq!(messages.try_recv().unwrap(), ReportAction::Painted);
        } else {
            guard.complete();
        }
        visual.executor().advance_clock(Duration::from_secs(29));
        visual.run_until_parked();
        assert!(messages.try_recv().is_err());
        visual.executor().advance_clock(Duration::from_secs(1));
        visual.run_until_parked();
        assert_eq!(
            messages.try_recv().unwrap(),
            if visible {
                ReportAction::Release
            } else {
                ReportAction::Timeout
            }
        );
        assert!(messages.try_recv().is_err());
        visual.simulate_frame();
        assert!(messages.try_recv().is_err());
        visual.simulate_frame();
        if !visible {
            assert_eq!(messages.try_recv().unwrap(), ReportAction::Painted);
            assert_eq!(messages.try_recv().unwrap(), ReportAction::Release);
        }
        assert!(messages.try_recv().is_err());
    }
}

/// Every lost host must release and wait for a new synced guard without polling disk.
#[gpui::test]
fn a_ready_offer_can_lose_the_host_repeatedly(cx: &mut TestAppContext) {
    let handle = cx.add_window(|_, _| Empty).into();
    let (send, receiver) = mpsc::channel();
    let mut offers = Offers {
        receiver: Some(receiver),
        pending: false,
    };
    let (request, actions) = mpsc::channel();
    let opens = Cell::new(0);
    let mut tick = |present: bool, minimized: bool| {
        cx.update(|app| {
            offers.poll(
                app,
                |_| if present { vec![handle] } else { Vec::new() },
                |_| Some(minimized),
                |a| request.send(a).unwrap(),
                |press, _, _| {
                    assert!(matches!(press.origin, Origin::Crash { at: 5 }));
                    opens.set(opens.get() + 1);
                },
            )
        });
    };
    for present in [true, false, true] {
        assert!(send.send(Report::Pending).is_ok());
        tick(false, false);
        tick(true, true);
        assert!(actions.try_recv().is_err());
        tick(true, false);
        assert_eq!(actions.try_recv().unwrap(), ReportAction::Prepare);
        assert!(
            send.send(Report::Ready(Box::new(Origin::Crash { at: 5 })))
                .is_ok()
        );
        tick(present, true);
        assert_eq!(actions.try_recv().unwrap(), ReportAction::Defer);
        tick(false, false);
        assert!(actions.try_recv().is_err());
        assert_eq!(opens.get(), 0);
    }
    assert!(send.send(Report::Pending).is_ok());
    tick(true, false);
    assert_eq!(actions.try_recv().unwrap(), ReportAction::Prepare);
    assert!(
        send.send(Report::Ready(Box::new(Origin::Crash { at: 5 })))
            .is_ok()
    );
    tick(true, false);
    tick(true, false);
    assert_eq!(opens.get(), 1);
    assert!(actions.try_recv().is_err());
}
