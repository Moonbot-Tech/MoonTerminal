//! Placement checks for short and offset displays.
use super::{Draft, Origin, Press, Slot, front, place, restart};
use gpui::{Bounds, TestAppContext, point, px, size};

/// A high zoom must not put the bottom action below the status bar on a secondary display.
#[test]
fn placement_reserves_the_entry() {
    for zoom in [1., 2.] {
        let work = Bounds {
            origin: point(px(-1094.), px(10.)),
            size: size(px(1094.), px(606.)),
        };
        let rect = place(work, work, false, zoom);
        assert!(rect.left() >= work.left() && rect.top() >= work.top() + px(6.));
        assert!(
            rect.right() <= work.right() && rect.bottom() <= work.bottom() - px(24. * zoom + 8.)
        );
        assert_eq!(place(work, work, true, zoom).center(), work.center());
    }
}

/// Retry keeps the attached object and the earlier incident even after a worker failure.
#[test]
fn retry_preserves_deal_and_crash() {
    use moon_core::problem_report::input::{Order, Trade};
    let work = || super::super::model::Work {
        commands: std::sync::mpsc::channel().0,
        updates: crate::problem_report::model::updates().1,
    };
    for automatic in [false, true] {
        let origin = if automatic {
            Origin::Crash { at: 123 }
        } else {
            Origin::Deal {
                trade: Trade {
                    order: Order {
                        uid: 7,
                        task: Some(12),
                        ..Default::default()
                    },
                    newrecid: Some(91),
                    report_uid: None,
                    opened: Some(43),
                    closed: Some(86),
                    offset_secs: None,
                },
                display: Default::default(),
            }
        };
        let mut old = Draft::new(
            456,
            Some(front::LocalFault {
                name: "UNIT_01".into(),
                elapsed_ms: None,
                retrying: false,
            }),
            automatic,
            work(),
        );
        old.source = Some(Press {
            at: 456,
            pressed: std::time::Instant::now(),
            origin,
            core: Some(7),
            coin: Some("XALPHA".into()),
            from: None,
        });
        old.fail();
        let new = restart(&old, true, None, |press| {
            assert_eq!(press.core, Some(7));
            assert_eq!(press.coin.as_deref(), Some("XALPHA"));
            match press.origin {
                Origin::Crash { at } if automatic => assert_eq!(at, 123),
                Origin::Deal { trade, .. } if !automatic => assert_eq!(trade.newrecid, Some(91)),
                _ => panic!("missing original subject"),
            }
            work()
        });
        assert_eq!(new.local_fault, old.local_fault);
        assert_eq!(new.automatic, automatic);
        assert!(!new.failed);
        let blank = restart(&old, false, None, |press| {
            assert!(matches!(press.origin, Origin::StatusBar));
            work()
        });
        assert!(!blank.automatic && blank.local_fault.is_none());
    }
}

/// A delayed notification must protect a closed draft, but never override a later receipt.
#[test]
fn reversed_receipts_and_delayed_probes_keep_the_latest_folder() {
    let mut slot = Slot::default();
    slot.closed();
    assert!(slot.accept(1, 21, 7));
    slot.probing = Some(1);
    assert!(slot.accept(3, 23, 9));
    assert!(!slot.checked(1, false));
    assert!(!slot.accept(2, 22, 8));
    assert_eq!(slot.receipt, Some((23, 9)));
    slot.probing = Some(3);
    assert!(slot.checked(3, false));
    assert!(!slot.accept(1, 21, 7));
    assert_eq!(slot.receipt, None);
}

/// A short detached window cannot force the prompt and action off screen.
#[test]
fn short_callers_use_free_monitor_height() {
    let work = Bounds {
        origin: point(px(-1094.), px(-600.)),
        size: size(px(1094.), px(606.)),
    };
    let caller = Bounds {
        origin: point(px(-980.), px(-710.)),
        size: size(px(320.), px(220.)),
    };
    for zoom in [1., 2.] {
        let placed = place(work, caller, false, zoom);
        assert!(placed.size.height >= px(220. * zoom));
        assert!(placed.top() >= work.top() && placed.bottom() <= work.bottom());
    }
}

/// Rebuilding the SVG on every idle render or retaining the old palette breaks this check.
#[test]
fn status_reuses_the_icon_until_its_tint_changes() {
    let first = front::icon(1);
    assert!(std::sync::Arc::ptr_eq(&first, &front::icon(1)));
    assert!(!std::sync::Arc::ptr_eq(&first, &front::icon(2)));
}

/// The highlight starts before capture finishes and ends on native close.
#[gpui::test]
fn entry_follows_open_and_close(cx: &mut TestAppContext) {
    cx.update(|app| {
        assert!(!front::is_open(app));
        app.set_global(Slot {
            opening: true,
            ..Default::default()
        });
        assert!(front::is_open(app));
        app.global_mut::<Slot>().closed();
        assert!(!front::is_open(app));
    });
}
