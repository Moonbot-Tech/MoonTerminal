//! Real mounted drawing clusters in four differently cached rows.

use super::*;
use crate::{
    chart_tabs::tests::cut_paint,
    chrome::controls::{Facts, facts},
};
use std::time::Duration;

/// Resolve a moved face separately from the native chart's own repaint observer.
fn inputs(t: &Terminal, place: &PlaceId) -> Facts {
    t.backend.read_with(&t.cx, |_, cx| {
        let host = ControlHost {
            window: t.window.into(),
            group: GROUP,
            row: &BarId::Header,
            host: BarId::Header.as_str(),
            place: place.as_str(),
            count: None,
            tab: None,
        };
        facts(controls::FIGURES, &host, &t.backend, cx).expect("a stable picker")
    })
}

/// No forced redraw here. The chart observes the picker before its tab signature check,
/// while the panel may need the trailing comparison after a burst.
fn check(t: &mut Terminal, v: &mut VisualTestContext, slots: &[Bounds<Pixels>], lit: bool) {
    t.cx.executor().advance_clock(Duration::from_millis(251));
    frames(t, v);
    assert_eq!(t.backend.read_with(&t.cx, |b, _| b.cut_armed()), lit);
    let paints = cut_paint::take();
    for slot in slots {
        let last = paints
            .iter()
            .rev()
            .find(|(b, _)| slot.contains(&b.center()));
        assert_eq!(
            last.map(|(_, active)| *active),
            Some(lit),
            "{slot:?} in {paints:?}"
        );
    }
}

/// A plain tool key and Escape both put Cut down, even with no change of chart or market.
/// A preview press, on the other hand, must never take it in hand.
#[test]
fn the_cut_tool_repaints_in_every_row_and_stays_silent_while_editing() {
    run(
        concat!(
            module_path!(),
            "::the_cut_tool_repaints_in_every_row_and_stays_silent_while_editing"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let _clock = fixtures::freeze_clock(0);
            seed(t);
            v.simulate_resize(size(px(2800.), px(1000.)));
            v.update(|w, _| w.activate_window());
            let mut rows = empty();
            let places = [
                BarId::Header,
                BarId::Trading,
                BarId::Chart,
                BarId::Panel(PANEL.into()),
            ]
            .map(|row| {
                let place = append(&mut rows, &row, controls::FIGURES);
                (row, place)
            });
            install(t, &rows);
            dock(t, PresetMode::Manual, 760.);
            cut_paint::take();
            let slots = places
                .each_ref()
                .map(|(row, id)| painted(t, v, row, id).expect("picker"));
            let before = cut_paint::take();
            let targets = slots.map(|slot| {
                let (face, lit) = before
                    .iter()
                    .rev()
                    .find(|(b, _)| slot.contains(&b.center()))
                    .unwrap_or_else(|| panic!("no cut button in {slot:?}: {before:?}"));
                assert!(!lit);
                face.center()
            });
            let input = &places[0].1;
            let old = inputs(t, input);
            lock(t, v, true);
            for at in targets {
                v.simulate_click(at, Modifiers::none());
                frames(t, v);
                assert!(!t.backend.read_with(&t.cx, |b, _| b.cut_armed()));
            }
            lock(t, v, false);
            assert!(inputs(t, input) == old);
            for (i, at) in targets.into_iter().enumerate() {
                let prior = inputs(t, input);
                cut_paint::take();
                v.simulate_click(at, Modifiers::none());
                check(t, v, &slots, true);
                assert!(inputs(t, input) != prior);
                if i % 2 == 0 {
                    v.simulate_keystrokes("escape");
                    check(t, v, &slots, false);
                    assert!(inputs(t, input) == prior);
                } else {
                    let next = t.backend.read_with(&t.cx, |b, _| b.next_fig_tool());
                    v.simulate_keystrokes("alt-d");
                    check(t, v, &slots, false);
                    assert_eq!(t.backend.read_with(&t.cx, |b, _| b.fig_tool), next);
                }
            }
        },
    );
}
