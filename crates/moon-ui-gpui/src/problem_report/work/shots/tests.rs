//! A cached child must be measured again after a later client's capture ends.
use super::{RestoreLayouts, Ui, covers};
use crate::test_support::fixtures;
use gpui::{
    AnyView, AppContext, Context, Entity, IntoElement, ParentElement, Render, StyleRefinement,
    Styled, Window, div, px, size,
};
use std::{cell::Cell, rc::Rc};

/// Stand in for a column whose width is fixed only during the capture.
struct Column(Rc<Cell<bool>>);

impl Render for Column {
    /// Observe layout, not just paint. A cached view can reuse a previous layout.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0.set(covers::active());
        div().size_full()
    }
}

/// Leave a cache boundary between the client redraw and the affected child.
struct Client(Entity<Column>);

impl Render for Client {
    /// Match the cached dock subtree of an otherwise idle client.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            AnyView::from(self.0.clone()).cached(StyleRefinement::default().w(px(100.)).h(px(50.))),
        )
    }
}

/// A and B have already finished when they redraw while C is armed. Even dropping the
/// reader with the last guard outstanding must restore both caches, without user input.
#[test]
fn last_guard_restores_other_cached_clients() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::last_guard_restores_other_cached_clients"),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let ui = app.update(|cx| {
                    let backend = fixtures::backend_with_cores(1, cx);
                    Ui::new(backend, Default::default(), cx)
                });
                let covered = [(); 3].map(|_| Rc::new(Cell::new(false)));
                let clients = covered.clone().map(|seen| {
                    app.open_window(size(px(400.), px(200.)), |_, cx| {
                        Client(cx.new(|_| Column(seen)))
                    })
                });
                for client in clients {
                    app.update_window(client.into(), |_, w, cx| {
                        let _ = w.draw(cx);
                    })
                    .unwrap();
                }
                let restore = RestoreLayouts(&ui);
                for client in &clients[..2] {
                    app.update_window((*client).into(), |_, w, cx| {
                        let guard = covers::arm(w, cx).unwrap();
                        let _ = w.draw(cx);
                        // No root stamp in this probe. A refused capture still invalidates its client.
                        assert_eq!(
                            guard.take_union(w, cx).unwrap_err(),
                            covers::Refusal::MissingFrame
                        );
                    })
                    .unwrap();
                }
                let last = clients[2];
                ui.post(move |local, cx| {
                    local.armed = Some(
                        last.update(cx, |_, w, cx| covers::arm(w, cx).unwrap())
                            .unwrap(),
                    );
                });
                app.run_until_parked();
                assert!(covers::active());
                for client in clients {
                    app.update_window(client.into(), |_, w, cx| {
                        w.refresh();
                        let _ = w.draw(cx);
                    })
                    .unwrap();
                }
                assert!(covered.iter().all(|flag| flag.get()));
                drop(restore);
                drop(ui);
                app.run_until_parked();
                assert!(!covers::active());
                for client in clients {
                    app.update_window(client.into(), |_, w, cx| {
                        let _ = w.draw(cx);
                    })
                    .unwrap();
                }
                assert!(
                    covered.iter().all(|flag| !flag.get()),
                    "covered layout was reused"
                );
                app.quit();
            });
        },
    );
}
