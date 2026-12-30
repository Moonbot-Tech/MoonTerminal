//! Replayed paint must never bypass the cover recorder for a new frame.

use super::*;
use moon_core::config::WorkspaceMode;

/// Select the Auto overview so neither core can be mistaken for a selected header label.
fn auto_rail(window: &mut Window, cx: &mut App) -> Surface {
    let backend = fixtures::backend_with_cores(2, cx);
    let group = "UNIT_01";
    backend.update(cx, |b, _| {
        b.opening_group_windows.insert(group.into());
        b.layout
            .workspace_mode_by_group
            .insert(group.into(), WorkspaceMode::AutoTrading);
        *b.session.store_mut() = fixtures::core_store(2, 0, 0, 2, 0);
    });
    let shell = cx.new(|cx| {
        crate::shell::Shell::new(
            backend.clone(),
            group.into(),
            None,
            0.,
            Default::default(),
            window,
            cx,
        )
    });
    backend.update(cx, |b, _| {
        b.opening_group_windows.remove(group);
        b.group_windows.insert(
            group.into(),
            window.window_handle().downcast().expect("group root"),
        );
    });
    Surface::Shell(shell)
}

/// A cached panel reuses its exact ink. A live region must also prove a fresh receipt.
#[derive(Clone, Copy)]
enum Check {
    Union,
    Fresh,
}

/// Two steady draws precede capture. Check each armed frame on its own, without refreshing
/// between them, then verify the next ordinary frame against the original private ink.
fn consecutive(
    check: Check,
    build: impl FnOnce(&mut Window, &mut App) -> Surface,
    tokens: &[&str],
) {
    crate::test_locale::warm();
    let (mut app, glyphs) = recorder(1.);
    let handle = app
        .open_window(size(px(2400.), px(740.)), |window, cx| {
            let surface = build(window, cx);
            let host = cx.new(|_| surface);
            cx.new(|cx| {
                crate::window::windowing::frame(Root::new(host, window, cx).bordered(false))
            })
        })
        .expect("headless client");
    let (before, frames, after) = app
        .update_window(handle.into(), |_, window, cx| {
            let draw = |window: &mut Window, cx: &mut App| {
                let _ = window.draw(cx);
                window.render_to_image().expect("record scene");
                glyphs.take()
            };
            let _ = window.draw(cx);
            let before = draw(window, cx);
            let capture = arm(window, cx).expect("one active capture");
            let first = Draw {
                glyphs: draw(window, cx),
                plates: map::frame_plates(matches!(check, Check::Union)),
            };
            let second = draw(window, cx);
            let map = capture.take_union(window, cx).expect("two stamped draws");
            assert_eq!(map.frames.len(), 2);
            let second = Draw {
                glyphs: second,
                plates: map.plates,
            };
            let after = draw(window, cx);
            window.remove_window();
            (before, [first, second], after)
        })
        .expect("render");
    app.run_until_parked();
    app.advance_clock(std::time::Duration::from_secs(5));
    app.run_until_parked();

    for &token in tokens {
        let visible = |g: &&Glyph| g.text.contains(token);
        let original: Vec<_> = before.iter().filter(visible).collect();
        assert!(!original.is_empty(), "ordinary scene omitted {token}");
        for (index, frame) in frames.iter().enumerate() {
            let mut ink = frame.glyphs.iter().filter(visible).peekable();
            assert!(ink.peek().is_some(), "armed frame {index} omitted {token}");
            for g in ink {
                assert!(frame.covers(g), "armed frame {index} exposed {g:?}");
            }
        }
        assert_eq!(
            after.iter().filter(visible).collect::<Vec<_>>(),
            original,
            "restoring {token}"
        );
    }
}

/// Exercise both the selected balance and the toolbar's custom order size.
fn main_window(check: Check) {
    consecutive(
        check,
        |window, cx| Surface::Shell(shell::fixture('A', window, cx).0),
        &["CORE_A", "SET_A", "825.0", "1 237.5 USDT", "731"],
    );
}

/// Check the full union without discarding any rectangles between draws.
#[test]
fn header_and_toolbar_union_covers_both_armed_frames() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::header_and_toolbar_union_covers_both_armed_frames"
        ),
        || {
            fixtures::on_visual_stack(|| main_window(Check::Union));
        },
    );
}

/// A replay of the rail may reuse ink only if its original rectangles still cover both rows.
#[test]
fn auto_rail_union_covers_both_armed_frames() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::auto_rail_union_covers_both_armed_frames"),
        || {
            fixtures::on_visual_stack(|| {
                consecutive(Check::Union, auto_rail, &["CORE_A", "CORE_B"])
            });
        },
    );
}

/// Require fresh header and toolbar receipts even when previous ink could have been reused.
#[test]
fn header_and_toolbar_record_each_armed_frame() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::header_and_toolbar_record_each_armed_frame"
        ),
        || {
            fixtures::on_visual_stack(|| main_window(Check::Fresh));
        },
    );
}

/// Both rows of the virtual Auto rail remain independently protected.
#[test]
fn auto_rail_records_each_armed_frame() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::auto_rail_records_each_armed_frame"),
        || {
            fixtures::on_visual_stack(|| {
                consecutive(Check::Fresh, auto_rail, &["CORE_A", "CORE_B"])
            });
        },
    );
}

/// The bare table must record fresh visible cells on both draws. PanelView caches the
/// entire panel and replays its exact pixels, so also check both draws with the real union.
#[test]
fn report_cells_record_each_armed_frame() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::report_cells_record_each_armed_frame"),
        || {
            fixtures::on_visual_stack(|| {
                for check in [Check::Union, Check::Fresh] {
                    consecutive(
                        check,
                        |window, cx| {
                            let backend = super::super::tests::dock_backend(false, cx);
                            let view = cx.new(|cx| {
                                crate::panels::ReportPanel::new(
                                    backend,
                                    "UNIT_01".into(),
                                    window,
                                    cx,
                                )
                            });
                            view.set_active(true, window, cx);
                            report::seed(view.clone(), 'A', cx);
                            match check {
                                Check::Union => Surface::Dock(Rc::new(view)),
                                Check::Fresh => Surface::View(view.into()),
                            }
                        },
                        &["FILE_", "REF_", "EXTRA_", "37.25"],
                    );
                }
            });
        },
    );
}
