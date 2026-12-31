//! New Long / New Short with the pointer over the live panel, up to the order that would be sent.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, ParentElement as _, Pixels, Point, Render, Styled as _, VisualTestContext,
    Window, div, point, prelude::FluentBuilder as _, px, size,
};
use moon_core::config::{BookKind, GestureSlot, KeySlot, MouseGestureBinding, Placement};
use moon_core::session::CoreId;

use super::super::adapter::{BookState, BooksViewModel, OrderTarget};
use super::super::alignment::Band;
use super::super::pointer::HOVERED;
use super::super::{ExchangeBooksPanel, picker};
use super::{bounds, draw};
use crate::Backend;
use crate::hotkeys::WARNED;
use crate::panels::chart::BookOrderSent;
use crate::test_support::fixtures::{self, in_own_data_dir};

mod window_look;

const GROUP: &str = "UNIT_01";
/// The Main chart is on another core than the fixture's only book, which is core 2.
const MAIN: (CoreId, &str) = (1, "MAIN-1");

/// What reaches the order dispatch: the address, the side, the price and the amount.
#[derive(Clone, Debug, PartialEq)]
struct Sent {
    core: CoreId,
    market: String,
    short: bool,
    price: f64,
    size: Option<f64>,
}

/// The two ends of the panel's order path that need a connected core. Everything between the
/// pointer and the dispatch is the production code.
pub(in crate::panels::exchange_books) struct Bench {
    /// What the live read of the destination answers.
    pub(in crate::panels::exchange_books) current: RefCell<Option<OrderTarget>>,
    orders: Rc<RefCell<Vec<Sent>>>,
}

impl Bench {
    /// Stand in for the send to the core.
    pub(in crate::panels::exchange_books) fn record(
        &self,
        target: &OrderTarget,
        price: f64,
        intent: Placement,
    ) -> BookOrderSent {
        let Placement::AtPrice {
            short,
            pending: false,
        } = intent
        else {
            panic!("expected a plain limit, got {intent:?}");
        };
        self.orders.borrow_mut().push(Sent {
            core: target.core,
            market: target.market.clone(),
            short,
            price,
            size: target.size_fixture(),
        });
        BookOrderSent {
            placed: true,
            refusal: None,
        }
    }
}

/// The panel in the left part of a window, with room beside it and an optional popup on top.
struct Host {
    panel: Option<gpui::AnyView>,
    popup: bool,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .relative()
            .children(
                self.panel
                    .clone()
                    .map(|panel| div().w(px(420.)).h_full().child(panel)),
            )
            .when(self.popup, |root| {
                root.child(div().absolute().inset_0().occlude())
            })
    }
}

/// Where the panel is drawn.
enum Place {
    /// With no header but its own.
    Alone,
    /// The only tab of a real dock.
    Dock,
    /// The real detached window.
    Window,
    /// Use the native root hierarchy so interception can find this panel.
    Direct,
}

/// One open window with the panel, and what its keys did.
struct Stand {
    visual: VisualTestContext,
    backend: Entity<Backend>,
    host: Entity<Host>,
    panel: gpui::WeakEntity<ExchangeBooksPanel>,
    orders: Rc<RefCell<Vec<Sent>>>,
}

impl Stand {
    /// Draw `books` in the real panel and put the pointer in its window.
    fn open(app: &gpui::TestAppContext, backend: &Entity<Backend>, books: BooksViewModel) -> Self {
        Self::open_in(Place::Alone, app, backend, books)
    }

    /// The same in one of the places the panel lives in.
    fn open_in(
        place: Place,
        app: &gpui::TestAppContext,
        backend: &Entity<Backend>,
        books: BooksViewModel,
    ) -> Self {
        let mut app = app.clone();
        let orders = Rc::<RefCell<Vec<Sent>>>::default();
        let bench = Bench {
            current: RefCell::new(
                books
                    .columns
                    .first()
                    .and_then(|column| column.depth_binding())
                    .map(|target| target.as_ref().clone()),
            ),
            orders: orders.clone(),
        };
        let mut parts = None;
        let window = app.open_window(size(px(640.), px(570.)), |window, cx| {
            let kind = cx.new(|_| None);
            let panel = cx.new(|cx| {
                let mut panel =
                    ExchangeBooksPanel::reader(backend.downgrade(), GROUP.into(), kind, cx);
                panel.model = books;
                panel.bench = Some(bench);
                panel
            });
            let content: gpui::AnyView = match place {
                Place::Alone => panel.clone().into(),
                Place::Dock => {
                    let dock = cx.new(|cx| moon_ui::DockArea::new("keys", None, window, cx));
                    dock.update(cx, |dock, cx| {
                        let item = moon_ui::DockItem::Panel(Rc::new(panel.clone()));
                        dock.set_center(item, window, cx);
                    });
                    dock.into()
                }
                Place::Window | Place::Direct => cx
                    .new(|cx| {
                        crate::window::detached::DetachedWindow::new(
                            backend.clone(),
                            GROUP.into(),
                            "ExchangeBooks".into(),
                            |_, _| crate::panels::registry::DetachedContent {
                                view: panel.clone().into(),
                                widths_reset: None,
                            },
                            window,
                            cx,
                        )
                    })
                    .into(),
            };
            let host = cx.new(|_| Host {
                panel: Some(content.clone()),
                popup: false,
            });
            parts = Some((host.clone(), panel.downgrade()));
            let view = if matches!(place, Place::Direct) {
                content
            } else {
                host.into()
            };
            moon_ui::Root::new(view, window, cx).bordered(false)
        });
        if matches!(place, Place::Direct) {
            app.update(|cx| {
                backend.update(cx, |b, _| {
                    b.detached_panel_windows
                        .insert((GROUP.into(), "ExchangeBooks".into()), window);
                })
            });
        }
        let (host, panel) = parts.expect("the window was built");
        let mut stand = Self {
            visual: VisualTestContext::from_window(window.into(), &app),
            backend: backend.clone(),
            host,
            panel,
            orders,
        };
        // The panel learns its width from the first frame.
        for _ in 0..3 {
            draw(&mut stand.visual);
            stand.visual.simulate_frame();
        }
        draw(&mut stand.visual);
        stand.hover_window(true);
        stand
    }

    /// The headless platform reports no hover of its own.
    fn hover_window(&mut self, inside: bool) {
        let id = self
            .visual
            .update(|window, _| window.window_handle().window_id());
        HOVERED.set(inside.then_some(id));
    }

    fn point_at(&mut self, at: Point<Pixels>) {
        self.visual
            .simulate_mouse_move(at, None, gpui::Modifiers::none());
        // GPUI stops reporting hover while the keyboard is in use, as it is for any key.
        self.visual.simulate_keystrokes("f13");
    }

    fn point_at_element(&mut self, name: &'static str) {
        let at = bounds(&mut self.visual, name).center();
        self.point_at(at);
    }

    /// Press the key in this window. Returns the orders and the words it put on screen.
    fn press(&mut self, short: bool) -> (Vec<Sent>, Vec<String>) {
        let backend = self.backend.clone();
        WARNED.take();
        let spent = self.visual.update(|window, cx| {
            let main = crate::hotkeys::WindowTarget::Market((MAIN.0, MAIN.1.to_string()));
            crate::hotkeys::new_long(&backend, short, main, GROUP, window, cx)
        });
        assert!(spent, "the press went on to other bindings");
        (self.orders.take(), WARNED.take())
    }

    /// The gesture bound to the same side, on the same spot.
    fn click(&mut self, short: bool, at: Point<Pixels>) -> Vec<Sent> {
        let button = if short {
            MouseButton::Right
        } else {
            MouseButton::Left
        };
        for click_count in [1, 2] {
            self.visual.simulate_event(MouseDownEvent {
                button,
                position: at,
                click_count,
                ..Default::default()
            });
            self.visual
                .simulate_mouse_up(at, button, gpui::Modifiers::none());
        }
        self.orders.take()
    }

    /// Start the next case with no status or click history.
    fn settle(&mut self) {
        let panel = self.panel.upgrade().expect("panel");
        self.visual.update(|_, cx| {
            panel.update(cx, |panel, cx| {
                panel.click.reset();
                panel.last_press = None;
                for column in &mut panel.model.columns {
                    column.queued = None;
                }
                cx.notify();
            })
        });
        draw(&mut self.visual);
    }

    /// Nothing leaves for any core, and the reason is this panel's own.
    fn refuses(&mut self, case: &str, reason: &str) {
        for short in [false, true] {
            let (orders, said) = self.press(short);
            assert_eq!(orders, [], "{case}");
            assert_eq!(said.len(), 1, "{case}: {said:?}");
            assert!(said[0].contains(reason), "{case}: {said:?}");
            assert!(!said[0].contains(MAIN.1), "{case}: {said:?}");
        }
    }

    /// The key does what it does away from the panel: the crossing entry on the Main chart. Its
    /// core is outside the empty test workspace, so the entry stops there and names the market.
    fn goes_to_main(&mut self, case: &str) {
        for short in [false, true] {
            let (orders, said) = self.press(short);
            assert_eq!(orders, [], "{case}");
            assert!(
                matches!(said.as_slice(), [text] if text.contains(MAIN.1)),
                "{case}: {said:?}"
            );
        }
    }
}

/// Run `check` over a headless app whose click gestures mirror the two keys.
fn with_app(check: impl FnOnce(&gpui::TestAppContext, &Entity<Backend>) + Send + 'static) {
    fixtures::on_visual_stack(|| {
        let _locale = crate::test_locale::force("en");
        let app = fixtures::visual_app();
        app.update(moon_ui::init);
        let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
        app.update(|cx| {
            backend.update(cx, |b, _| {
                b.session.store_mut().ensure(2);
                for (slot, gesture) in [
                    (KeySlot::NewLong, MouseGestureBinding::LeftDouble),
                    (KeySlot::NewShort, MouseGestureBinding::RightDouble),
                ] {
                    b.config
                        .hotkeys
                        .set_gesture(GestureSlot::ForKey(slot), gesture);
                }
            })
        });
        check(&app, &backend);
    });
}

fn depth(mut books: BooksViewModel) -> BooksViewModel {
    books.apply_kind(BookKind::Bars, &Default::default());
    books
}

/// A bid row, an ask row and the empty tick of the spread, on the ladder and on the depth.
#[test]
fn a_key_over_a_row_places_the_order_of_a_click_there() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::a_key_over_a_row_places_the_order_of_a_click_there"
        ),
        || {
            with_app(|app, backend| {
                let routed = BooksViewModel::routed_fixture;
                for (books, rows) in [
                    (
                        routed(14),
                        [
                            ("books-row-2-629", 629.),
                            ("books-row-2-630", 630.),
                            ("books-row-2-631", 631.),
                        ],
                    ),
                    (
                        depth(routed(14)),
                        [
                            ("books-depth-row-2-629", 629.),
                            ("books-depth-row-2-630", 630.),
                            ("books-depth-row-2-631", 631.),
                        ],
                    ),
                ] {
                    let mut stand = Stand::open(app, backend, books);
                    for (row, price) in rows {
                        for short in [false, true] {
                            let at = bounds(&mut stand.visual, row).center();
                            stand.point_at(at);
                            let (orders, said) = stand.press(short);
                            let expected = Sent {
                                core: 2,
                                market: "XALPHA-2".into(),
                                short,
                                price,
                                size: Some(50.),
                            };
                            assert_eq!(orders, [expected], "{row}");
                            assert_eq!(said, Vec::<String>::new(), "{row}");
                            // Neither a repeated key nor a mouse click waits for an order update.
                            draw(&mut stand.visual);
                            assert!(stand.visual.debug_bounds("books-status-2").is_some());
                            let (again, said) = stand.press(short);
                            assert_eq!(again, orders, "{row}");
                            assert!(said.is_empty(), "{row}");
                            assert_eq!(stand.click(short, at), orders, "{row}");
                            stand.settle();
                        }
                    }
                }
            });
        },
    );
}

/// A book aligned to the chart has no row elements, only a canvas of native ticks.
#[test]
fn a_key_over_the_aligned_depth_takes_the_native_tick() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::a_key_over_the_aligned_depth_takes_the_native_tick"
        ),
        || {
            with_app(|app, backend| {
                let axis = moon_chart::price_level::PriceRows {
                    top: 80.,
                    bottom: 480.,
                    view_price0: 620.,
                    price_to_px: 20.,
                };
                let band = Band {
                    axis,
                    scale: 1.,
                    min_row_px: 17.,
                    top: 0.,
                    bottom: 0.,
                };
                let books = depth(BooksViewModel::aligned_fixture(band));
                let mut stand = Stand::open(app, backend, books);
                let x = bounds(&mut stand.visual, "books-depth-2").center().x;
                for short in [false, true] {
                    let at = point(x, px(axis.row(633., 0.)));
                    stand.point_at(at);
                    let (orders, _) = stand.press(short);
                    assert_eq!(orders.len(), 1);
                    assert_eq!((orders[0].price, orders[0].short), (633., short));
                    stand.settle();
                    assert_eq!(stand.click(short, at), orders);
                    stand.settle();
                }
            });
        },
    );
}

/// The destination is read again at the press, as for a click.
#[test]
fn a_key_on_a_moved_price_sends_nothing() {
    in_own_data_dir(
        concat!(module_path!(), "::a_key_on_a_moved_price_sends_nothing"),
        || {
            with_app(|app, backend| {
                let mut stand = Stand::open(app, backend, BooksViewModel::routed_fixture(14));
                stand.point_at_element("books-row-2-629");
                let panel = stand.panel.upgrade().expect("panel");
                stand.visual.update(|_, cx| {
                    let panel = panel.read(cx);
                    let bench = panel.bench.as_ref().expect("bench");
                    bench
                        .current
                        .borrow_mut()
                        .as_mut()
                        .expect("target")
                        .col_tick = 2.;
                });
                stand.refuses("moved", "Price moved");
            });
        },
    );
}

/// Every place of the panel without an order keeps the key and names the reason.
#[test]
fn a_key_where_no_order_can_go_never_reaches_the_main_chart() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::a_key_where_no_order_can_go_never_reaches_the_main_chart"
        ),
        || {
            with_app(|app, backend| {
                let state = |edit: fn(&mut BooksViewModel)| {
                    let mut books = BooksViewModel::routed_fixture(14);
                    edit(&mut books);
                    books
                };
                let row = "books-row-2-629";
                let message = "books-empty-2";
                for (case, books, spot, reason) in [
                    (
                        "view only",
                        BooksViewModel::viewed_fixture(14),
                        row,
                        "view only",
                    ),
                    (
                        "view only depth",
                        depth(BooksViewModel::viewed_fixture(14)),
                        "books-depth-row-2-629",
                        "view only",
                    ),
                    (
                        "quiet",
                        state(|books| books.columns[0].state_fixture(BookState::Quiet)),
                        row,
                        "No updates",
                    ),
                    (
                        "offline",
                        state(|books| books.columns[0].selected.connected = false),
                        row,
                        "Offline",
                    ),
                    (
                        "empty",
                        state(|books| books.columns[0].state_fixture(BookState::Empty)),
                        message,
                        "No orders",
                    ),
                    (
                        "loading",
                        state(|books| books.columns[0].state_fixture(BookState::Loading)),
                        message,
                        "Loading",
                    ),
                    (
                        "column header",
                        BooksViewModel::routed_fixture(14),
                        "books-head-2",
                        "No price",
                    ),
                    (
                        "own header",
                        BooksViewModel::routed_fixture(14),
                        "books-switch",
                        "No price",
                    ),
                    (
                        "gear",
                        BooksViewModel::routed_fixture(14),
                        "book-gear",
                        "No price",
                    ),
                    (
                        "no books",
                        super::model(super::Case::NoChart),
                        "books-state-title",
                        "Open a market",
                    ),
                ] {
                    let mut stand = Stand::open(app, backend, books);
                    stand.point_at_element(spot);
                    stand.refuses(case, reason);
                }

                let mut stand = Stand::open(app, backend, BooksViewModel::routed_fixture(14));
                let strip = bounds(&mut stand.visual, "books-strip");
                stand.point_at(point(strip.center().x, strip.bottom() - px(2.)));
                stand.refuses("below the rows", "No price");

                let panel = stand.panel.upgrade().expect("panel");
                stand.visual.update(|window, cx| {
                    let menu = panel.read(cx).menu.clone();
                    menu.update(cx, |menu, cx| menu.open(false, window, cx));
                });
                draw(&mut stand.visual);
                draw(&mut stand.visual);
                let popup = bounds(&mut stand.visual, "book-venues:popup");
                for at in [popup.center(), popup.origin + point(px(3.), px(3.))] {
                    stand.point_at(at);
                    stand.refuses("exchange menu", "No price");
                }

                let mut stand = Stand::open(app, backend, BooksViewModel::routed_fixture(14));
                let panel = stand.panel.upgrade().expect("panel");
                let row = bounds(&mut stand.visual, row).center();
                // Opened at the panel's edge, the menu reaches past it.
                let at = point(px(400.), row.y);
                stand.visual.update(|window, cx| {
                    let opened = picker::open(
                        vec![(2, "CORE_B".into()), (8, "CORE_H".into())],
                        2,
                        at,
                        |_, _| {},
                        window,
                        cx,
                    );
                    panel.update(cx, |panel, _| panel.picker = opened);
                });
                draw(&mut stand.visual);
                let popup = bounds(&mut stand.visual, "exchange-books-cores:menu:popup");
                assert!(popup.right() > px(430.));
                for at in [popup.center(), popup.origin + point(px(2.), px(2.)), row] {
                    stand.point_at(at);
                    stand.refuses("core menu", "No price");
                }
                stand.point_at(point(px(600.), popup.top() - px(40.)));
                stand.goes_to_main("beside the core menu");
            });
        },
    );
}

/// Open the real detached host with a known price and a keyboard binding for it.
fn pointed_book(app: &gpui::TestAppContext, backend: &Entity<Backend>) -> (Stand, Point<Pixels>) {
    let mut stand = Stand::open_in(
        Place::Window,
        app,
        backend,
        BooksViewModel::routed_fixture(14),
    );
    app.update(|cx| backend.update(cx, |b, _| b.config.hotkeys.new_long = "f9".into()));
    let at = bounds(&mut stand.visual, "books-row-2-629").center();
    stand.point_at(at);
    (stand, at)
}

/// On macOS focus supplies the hover answer. A move beyond the active window or
/// a move off the rows in a different active window must leave no book price.
#[test]
fn a_move_outside_or_in_another_window_releases_the_book_price() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::a_move_outside_or_in_another_window_releases_the_book_price"
        ),
        || {
            with_app(|app, backend| {
                let (mut stand, at) = pointed_book(app, backend);
                stand.visual.simulate_keystrokes("f9");
                let first = stand.orders.take();
                assert_eq!(first.len(), 1);
                assert_eq!(
                    (first[0].core, first[0].price, first[0].short),
                    (2, 629., false)
                );
                stand.settle();

                stand.point_at(point(px(-10.), at.y));
                stand.visual.simulate_keystrokes("f9");
                assert_eq!(stand.orders.take(), [], "outside the active window");

                stand.point_at(at);
                let (mut other, _) = pointed_book(app, backend);
                other.point_at(point(px(600.), at.y));
                other.visual.simulate_keystrokes("f9");
                assert_eq!(stand.orders.take(), [], "the first window is inactive");
                assert_eq!(other.orders.take(), [], "beside the second book");

                other.point_at_element("books-row-2-631");
                other.visual.simulate_keystrokes("f9");
                let sent = other.orders.take();
                assert_eq!(sent.len(), 1);
                assert_eq!(sent[0].price, 631.);
                assert_eq!(stand.orders.take(), [], "the other book owns the key");

                // This covers a fresh move on return. Activation by keyboard
                // alone leaves the old coordinates intact in the inactive window.
                stand.hover_window(true);
                stand.point_at(at);
                stand.visual.simulate_keystrokes("f9");
                assert_eq!(stand.orders.take(), first);
            });
        },
    );
}

/// Exercise the explicit exit guard in isolation. Normal and floating AppKit
/// windows have no tracking area that would supply this event on focus loss.
#[test]
fn an_explicit_exit_blocks_the_book_until_a_local_move() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::an_explicit_exit_blocks_the_book_until_a_local_move"
        ),
        || {
            with_app(|app, backend| {
                let (mut stand, at) = pointed_book(app, backend);
                stand.visual.simulate_event(gpui::MouseExitEvent {
                    position: at,
                    ..Default::default()
                });
                stand.visual.simulate_keystrokes("f9");
                assert_eq!(stand.orders.take(), [], "explicit exit without a move");
                let (mut other, _) = pointed_book(app, backend);
                other.point_at_element("books-row-2-631");
                other.visual.simulate_keystrokes("f9");
                let sent = other.orders.take();
                assert_eq!(sent.len(), 1);
                assert_eq!(sent[0].price, 631.);
                stand.hover_window(true);
                draw(&mut stand.visual);
                stand.visual.simulate_keystrokes("f9");
                assert_eq!(stand.orders.take(), [], "a remote move cannot undo an exit");

                stand.point_at(at);
                stand.visual.simulate_keystrokes("f9");
                let sent = stand.orders.take();
                assert_eq!(sent.len(), 1);
                assert_eq!(sent[0].price, 629.);
            });
        },
    );
}

/// A panel that is not under the pointer owns no key, however recently it was.
#[test]
fn a_key_off_the_panel_keeps_its_old_target() {
    in_own_data_dir(
        concat!(module_path!(), "::a_key_off_the_panel_keeps_its_old_target"),
        || {
            with_app(|app, backend| {
                let row = "books-row-2-629";
                let mut stand = Stand::open(app, backend, BooksViewModel::routed_fixture(14));
                let home = bounds(&mut stand.visual, row).center();

                stand.point_at(home);
                stand.point_at(point(px(600.), home.y));
                stand.goes_to_main("beside the panel");

                stand.point_at(home);
                stand.hover_window(false);
                stand.goes_to_main("the pointer left the window");
                stand.hover_window(true);

                // No mouse event follows a popup that opens under a resting pointer.
                for popup in [true, false] {
                    let host = stand.host.clone();
                    stand.visual.update(|_, cx| {
                        host.update(cx, |host, cx| {
                            host.popup = popup;
                            cx.notify();
                        })
                    });
                    draw(&mut stand.visual);
                    if popup {
                        stand.goes_to_main("a popup covers the panel");
                    } else {
                        assert_eq!(stand.press(false).0.len(), 1, "the popup closed");
                        stand.settle();
                    }
                }

                // The pointer decides, whichever window holds the keyboard.
                let mut other = Stand::open(app, backend, BooksViewModel::routed_fixture(14));
                other.point_at(point(px(600.), home.y));
                stand.hover_window(true);
                other.press(true);
                let sent = stand.orders.take();
                assert_eq!(sent.len(), 1, "the key arrived at another window");
                assert!(sent[0].short);
                stand.settle();
                other.hover_window(true);
                assert_eq!(stand.press(false).0, [], "the pointer is in another window");
                assert_eq!(other.orders.take(), []);
                stand.hover_window(true);

                let panel = stand.panel.upgrade().expect("panel");
                stand.visual.update(|_, cx| {
                    panel.update(cx, |panel, _| panel.gate.set_active(false));
                });
                stand.goes_to_main("a hidden tab");
                stand.visual.update(|_, cx| {
                    panel.update(cx, |panel, _| panel.gate.set_active(true));
                });
                assert_eq!(stand.press(false).0.len(), 1, "the tab is back");
                drop(panel);

                let host = stand.host.clone();
                stand.visual.update(|_, cx| {
                    host.update(cx, |host, cx| {
                        host.panel = None;
                        cx.notify();
                    })
                });
                draw(&mut stand.visual);
                stand.goes_to_main("the panel is closed");
            });
        },
    );
}

/// The dock draws the panel's header: the tab, the free space, the gaps and the buttons there
/// take no order either.
#[test]
fn a_key_over_the_dock_header_sends_nothing() {
    in_own_data_dir(
        concat!(module_path!(), "::a_key_over_the_dock_header_sends_nothing"),
        || {
            with_app(|app, backend| {
                let books = BooksViewModel::routed_fixture(14);
                let mut stand = Stand::open_in(Place::Dock, app, backend, books);
                let body = bounds(&mut stand.visual, "books-root");
                let gear = bounds(&mut stand.visual, "book-gear");
                assert!(gear.bottom() <= body.top(), "the dock draws the header");
                for x in (4..420).step_by(8) {
                    stand.point_at(point(px(x as f32), gear.center().y));
                    stand.refuses(&format!("header at {x}"), "No price");
                }
                stand.point_at(point(px(600.), gear.center().y));
                stand.goes_to_main("beside the header");

                stand.point_at(gear.center());
                let host = stand.host.clone();
                stand.visual.update(|_, cx| {
                    host.update(cx, |host, cx| {
                        host.popup = true;
                        cx.notify();
                    })
                });
                draw(&mut stand.visual);
                stand.goes_to_main("a popup covers the header");
                stand.visual.update(|_, cx| {
                    host.update(cx, |host, cx| {
                        host.popup = false;
                        cx.notify();
                    })
                });
                draw(&mut stand.visual);

                stand.point_at_element("books-row-2-629");
                let (orders, _) = stand.press(false);
                assert_eq!(orders.len(), 1);
                assert_eq!((orders[0].core, orders[0].price), (2, 629.));
            });
        },
    );
}

/// The panel's own window has no other hotkey root, and it answers before anything is clicked.
#[test]
fn the_bound_key_works_in_the_panels_own_window() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::the_bound_key_works_in_the_panels_own_window"
        ),
        || {
            with_app(|app, backend| {
                let books = BooksViewModel::routed_fixture(14);
                let mut stand = Stand::open_in(Place::Window, app, backend, books);
                stand.visual.update(|_, cx| {
                    backend.update(cx, |b, _| {
                        b.config.hotkeys.new_long = "f9".into();
                        b.config.hotkeys.new_short = "shift".into();
                    })
                });
                stand.point_at_element("books-row-2-629");
                WARNED.take();
                stand.visual.simulate_keystrokes("f9");
                let orders = stand.orders.take();
                assert_eq!(orders.len(), 1);
                assert_eq!((orders[0].price, orders[0].short), (629., false));
                stand.settle();

                // A held key repeats at the system rate.
                stand.visual.simulate_event(gpui::KeyDownEvent {
                    keystroke: gpui::Keystroke::parse("f9").expect("key"),
                    is_held: true,
                    prefer_character_input: false,
                });
                assert_eq!(stand.orders.take(), []);

                let shift = gpui::Modifiers::shift();
                let none = gpui::Modifiers::none();
                for modifiers in [none, shift, none] {
                    stand.visual.simulate_modifiers_change(modifiers);
                }
                let orders = stand.orders.take();
                assert_eq!(orders.len(), 1);
                assert_eq!((orders[0].price, orders[0].short), (629., true));
                stand.settle();

                stand.point_at_element("books-head-2");
                stand.visual.simulate_keystrokes("f9");
                assert_eq!(stand.orders.take(), []);
                let said = WARNED.take();
                assert!(
                    matches!(said.as_slice(), [text] if text.contains("No price")),
                    "{said:?}"
                );
                // Shift held for a click is a part of the gesture.
                let head = bounds(&mut stand.visual, "books-head-2").center();
                stand.visual.simulate_modifiers_change(shift);
                stand
                    .visual
                    .simulate_mouse_down(head, MouseButton::Middle, shift);
                stand.visual.simulate_modifiers_change(none);
                assert_eq!(WARNED.take(), Vec::<String>::new());

                // The title is the panel's header here, for a press of the group window too.
                stand.point_at(point(px(100.), px(17.)));
                stand.refuses("title", "No price");
                stand.visual.simulate_keystrokes("f9");
                assert_eq!(stand.orders.take(), []);
                assert_eq!(WARNED.take().len(), 1);

                // The keys do not end when the focus leaves the panel, as a click on the title makes
                // it do. Elsewhere than on Windows that click starts a window move, which a test
                // window does not have.
                stand.visual.update(|window, _| window.blur());
                draw(&mut stand.visual);
                stand.point_at_element("books-row-2-629");
                stand.visual.simulate_keystrokes("f9");
                assert_eq!(stand.orders.take().len(), 1, "without the focus");
                if cfg!(target_os = "windows") {
                    stand.settle();
                    let title = point(px(100.), px(17.));
                    stand.visual.simulate_click(title, gpui::Modifiers::none());
                    draw(&mut stand.visual);
                    stand.point_at_element("books-row-2-629");
                    stand.visual.simulate_keystrokes("f9");
                    assert_eq!(stand.orders.take().len(), 1, "after the title");
                }
            });
        },
    );
}

/// The clicks that follow a closed coin list may land while the row waits for fresh data and takes no
/// press. Leaving them unseen dates the chain by its first press, and the next click trades.
#[test]
fn a_quiet_row_still_sees_the_clicks_after_a_closed_list() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::a_quiet_row_still_sees_the_clicks_after_a_closed_list"
        ),
        || {
            with_app(|app, backend| {
                let books = BooksViewModel::routed_fixture(14);
                let mut stand = Stand::open_in(Place::Window, app, backend, books);
                let row = bounds(&mut stand.visual, "books-row-2-629").center();
                let panel = stand.panel.upgrade().expect("panel");
                stand.visual.update(|_, cx| {
                    panel.update(cx, |panel, cx| {
                        for column in &mut panel.model.columns {
                            column.state_fixture(BookState::Quiet);
                        }
                        cx.notify();
                    })
                });
                draw(&mut stand.visual);
                // Recent enough for any double-click interval, whose Windows minimum is 200 ms.
                let closed = moon_chart::paint::now_unix_ms() - 20.;
                let near = |window: &Window| {
                    let (x, y) = crate::panels::chart::screen_pos(window, row);
                    (x + 3., y)
                };
                stand.visual.update(|window, cx| {
                    let pos = near(window);
                    backend.update(cx, |b, _| b.close_marks.list_closed(closed, pos));
                });
                stand
                    .visual
                    .simulate_mouse_down(row, MouseButton::Middle, gpui::Modifiers::none());
                stand.visual.update(|window, cx| {
                    let (at_ms, at) = backend.read(cx).close_marks.list_mark().expect("a mark");
                    assert!(at_ms > closed, "the click went unseen");
                    assert_eq!(at, crate::panels::chart::screen_pos(window, row));
                });

                // The mark of a chart's × follows such a click as well.
                stand.visual.update(|window, cx| {
                    let (x, y) = crate::panels::chart::screen_pos(window, row);
                    backend.update(cx, |b, _| {
                        b.close_marks = Default::default();
                        b.close_marks.chart_closed(closed, (x + 6., y));
                    });
                });
                stand
                    .visual
                    .simulate_mouse_down(row, MouseButton::Middle, gpui::Modifiers::none());
                stand.visual.update(|window, cx| {
                    let (x, y) = crate::panels::chart::screen_pos(window, row);
                    let mut marks = backend.read(cx).close_marks;
                    let now = moon_chart::paint::now_unix_ms();
                    assert!(marks.refuse(now, (x - 6., y)), "the × lost the chain");
                });
                assert_eq!(stand.orders.take(), []);
            });
        },
    );
}

/// Reading the covered Main chart instead of the tab on screen must fail: the panel would show, and
/// take orders for, a coin nobody sees.
#[test]
fn the_panel_shows_the_coin_of_the_tab_on_screen() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::the_panel_shows_the_coin_of_the_tab_on_screen"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let app = fixtures::visual_app();
                let backend = app.update(|cx| fixtures::backend_with_cores(3, cx));
                let main = Some((MAIN.0, MAIN.1.to_string()));
                let panel = app.update(|cx| {
                    backend.update(cx, |b, _| b.initialize_main_chart_target(GROUP, main));
                    let kind = cx.new(|_| None);
                    cx.new(|cx| {
                        ExchangeBooksPanel::reader(backend.downgrade(), GROUP.into(), kind, cx)
                    })
                });
                let shows = |chart: (CoreId, &str)| {
                    app.update(|cx| {
                        panel.update(cx, |panel, cx| {
                            panel.poll(cx);
                            !panel.catalog.target_changed(Some(chart))
                        })
                    })
                };
                assert!(shows(MAIN));
                for rested in [(2, "XALPHAUSDT"), (3, "XBETAUSDT")] {
                    app.update(|cx| {
                        backend.update(cx, |b, _| {
                            let tab = crate::backend::TabCharts {
                                keys: crate::hotkeys::WindowTarget::SeveralCharts,
                                books: Some((rested.0, rested.1.to_string())),
                            };
                            b.set_tab_charts(GROUP, tab);
                        })
                    });
                    assert!(shows(rested), "{rested:?}");
                    assert!(!shows(MAIN), "{rested:?}");
                }
            });
        },
    );
}

/// Stopping the chord before Books sees it must never commit a tap on release.
#[test]
fn report_chord_interrupts_only_the_pending_tap() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::report_chord_interrupts_only_the_pending_tap"
        ),
        || {
            with_app(|app, backend| {
                let mut stand = Stand::open_in(
                    Place::Direct,
                    app,
                    backend,
                    BooksViewModel::routed_fixture(14),
                );
                let reports = Rc::new(std::cell::Cell::new(0));
                let seen = reports.clone();
                stand.visual.update(|_, cx| {
                    backend.update(cx, |b, _| {
                        b.config.hotkeys.new_long = "ctrl".into();
                        b.config.hotkeys.report_problem = "ctrl-f9".into();
                    });
                    crate::problem_report::front::intercept(
                        backend,
                        move |_, _, _| {
                            seen.set(seen.get() + 1);
                            true
                        },
                        cx,
                    );
                });
                stand.point_at_element("books-row-2-629");
                let none = gpui::Modifiers::none();
                let ctrl = gpui::Modifiers::control();
                stand.visual.simulate_modifiers_change(none);
                stand.visual.simulate_modifiers_change(ctrl);
                stand.visual.simulate_keystrokes("ctrl-f9");
                stand.visual.simulate_modifiers_change(none);
                assert_eq!(reports.get(), 1);
                assert_eq!(stand.orders.take(), []);
                stand.visual.simulate_modifiers_change(ctrl);
                stand.visual.simulate_modifiers_change(none);
                let orders = stand.orders.take();
                assert_eq!(orders.len(), 1);
                assert_eq!((orders[0].price, orders[0].short), (629., false));
            });
        },
    );
}
