//! A figure has a single keyboard selection even when several chart windows are open.

use gpui::Modifiers;

use super::*;

/// A click selects the real local HLine. Its alert travels through the same
/// command channel as alerts created from the settings panel.
fn select(t: &mut Terminal, owner: WindowHandle<Root>, core: u64) -> u64 {
    let at = detached::chart_at(t, owner, core, CHART);
    let id = t.backend.read_with(&t.cx, |b, cx| {
        let chart = b.hovered_chart.as_ref().unwrap().upgrade().unwrap();
        chart.read(cx).add_line_at_cursor(cx)
    });
    visual(t, owner).simulate_click(at, Modifiers::none());
    t.settle();
    t.backend.read_with(&t.cx, |b, _| {
        assert_eq!(b.fig_selected, Some((core, CHART.to_owned(), id)));
        assert!(b.figures.borrow().is_local(core, CHART, id));
    });
    id
}

/// Try both the selection-only and priority-ordered key paths over three
/// distinct targets. Neither arming nor disarming may escape through a peer.
fn protected(t: &mut Terminal, own: WindowHandle<Root>, peer: WindowHandle<Root>) {
    edit(t, own, true);
    for location in ["editor", "other chart", "other header"] {
        match location {
            "editor" => hover(t, own),
            "other chart" => {
                detached::chart_at(t, peer, 11, CHART);
            }
            _ => {
                hover(t, peer);
                assert!(t.backend.read_with(&t.cx, |b, _| b.hovered_chart.is_none()));
            }
        }
        inert(t, |t| {
            for slot in [KeySlot::FigAlert, KeySlot::FigDelete] {
                bind(t, slot, BINDING);
                assert!(key(t, peer, BINDING, false), "{slot:?} over {location}");
            }
        });
        assert_eq!(
            t.backend.read_with(&t.cx, |b, _| b.fig_selected_host),
            Some(own.into())
        );
    }
    edit(t, own, false);
}

/// An edit temporarily vetoes keys on its selection, even with no chart under the pointer.
#[test]
fn selected_figure_keeps_its_window_across_edits() {
    run(
        concat!(
            module_path!(),
            "::selected_figure_keeps_its_window_across_edits"
        ),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            let id = select(t, own, 1);
            protected(t, own, peer);
            bind(t, KeySlot::FigAlert, BINDING);
            assert!(key(t, peer, BINDING, false));
            accepted(1, CHART, "ChartAlertUpsert");
            assert!(t.backend.read_with(&t.cx, |b, _| {
                b.figures.borrow().get(1, CHART, id).unwrap().alert
            }));
            protected(t, own, peer);
            bind(t, KeySlot::FigDelete, BINDING);
            assert!(key(t, peer, BINDING, false));
            accepted(1, CHART, "ChartAlertDelete");
            t.backend.read_with(&t.cx, |b, _| {
                assert!(b.fig_selected.is_none() && b.fig_selected_host.is_none());
                assert!(b.figures.borrow().get(1, CHART, id).is_none());
            });
        },
    );
}

/// A selection in the unedited peer remains usable, except while a press
/// is physically addressed to the editor.
#[test]
fn peer_figure_alert_follows_the_real_pointer() {
    run(
        concat!(
            module_path!(),
            "::peer_figure_alert_follows_the_real_pointer"
        ),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            select(t, peer, 11);
            hover(t, peer);
            bind(t, KeySlot::FigAlert, BINDING);
            edit(t, own, true);
            hover(t, own);
            inert(t, |t| assert!(key(t, peer, BINDING, false)));
            hover(t, peer);
            assert!(key(t, peer, BINDING, false));
            accepted(11, CHART, "ChartAlertUpsert");
            assert!(key(t, peer, BINDING, false));
            accepted(11, CHART, "ChartAlertDelete");
        },
    );
}
