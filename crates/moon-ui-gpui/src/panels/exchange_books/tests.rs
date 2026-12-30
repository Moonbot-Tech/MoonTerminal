//! Exchange book eligibility and native layout in both palettes, with synthetic fixtures only.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    App, Bounds, Context, IntoElement, Modifiers, Pixels, Render, ScrollHandle, TestAppContext,
    VisualTestContext, Window, point, px, size,
};
use moon_core::config::{CoreSortMode, Language, UiThemeMode};
use moon_core::feed::{ConnStatus, ExchangeId};
use moon_core::session::CoreId;
use moon_core::venue::CoreVenue;
use moon_ui::MoonTheme;
use rust_i18n::t;

use super::access::CoreAccess;
use super::adapter::{BookState, BooksViewModel, Grid, Instrument, select_columns, venue_key};
use super::columns::{ChartMarket, CoreFacts, Exclusion, Listing, PanelState, build_columns};
use super::grid::{self, BookLevel};
use super::{eligibility_fingerprint, header, menu::Menu, observe_eligibility, venues, view};
use crate::design;
use crate::test_support::fixtures::PanelFixture;

mod copies;
pub(super) mod keys;

mod leak_fixture;
#[cfg(windows)]
mod snapshot;

/// Order-table activity must not rebuild the fleet. A disconnection or a new incarnation of
/// the same core must still invalidate the selection, even if another notify arrives first.
#[test]
fn backend_notifies_only_dirty_the_catalog_on_eligibility_changes() {
    let mut fleet = PanelFixture::new(2, 0, 0, 0, 0);
    let venues = HashMap::new();
    let fingerprint = |fleet: &PanelFixture| {
        eligibility_fingerprint(
            &fleet.config,
            &fleet.store,
            &venues,
            &fleet.sessions[0].group,
            |_| true,
        )
    };
    let mut previous = fingerprint(&fleet);
    let mut dirty = false;
    for _ in 0..2 {
        fleet.store.core_mut(2).expect("consumer").orders_table_rev += 1;
        observe_eligibility(&mut previous, fingerprint(&fleet), &mut dirty);
        assert!(!dirty);
    }
    fleet.store.core_mut(2).expect("consumer").status = ConnStatus::Disconnected;
    observe_eligibility(&mut previous, fingerprint(&fleet), &mut dirty);
    assert!(dirty);
    observe_eligibility(&mut previous, fingerprint(&fleet), &mut dirty);
    assert!(dirty, "a repeated notify must preserve a pending wake");
    dirty = false;
    observe_eligibility(&mut previous, fingerprint(&fleet), &mut dirty);
    assert!(
        !dirty,
        "the same disconnect cannot schedule a second rebuild"
    );
    fleet.store.remove(2);
    fleet.store.ensure(2);
    fleet.store.core_mut(2).expect("replacement").status = ConnStatus::Disconnected;
    observe_eligibility(&mut previous, fingerprint(&fleet), &mut dirty);
    assert!(dirty, "the same id can refer to a replacement core");
}

/// A divider must land on a displayed row, including when a bucket spans multiple ticks.
#[test]
fn exchange_books_spread_divider_follows_the_display_grid() {
    for step in [1, 4, 10] {
        for (ask, expected) in [(11, 10), (12, 10), (13, 11), (14, 11)] {
            let levels = [
                BookLevel {
                    price: (10 * step) as f64,
                    qty: 1.,
                    ask: false,
                },
                BookLevel {
                    price: (ask * step) as f64,
                    qty: 1.,
                    ask: true,
                },
            ];
            let rows = grid::align(&levels, 1., 1., step, 8..=15, None);
            assert_eq!(view::below_mid(&rows), Some(expected * step));
        }
    }
}

/// A cheap readiness-only signature would freeze the selected amount or picker order.
#[test]
fn eligibility_tracks_order_inputs_and_core_order() {
    let mut fleet = PanelFixture::new(2, 0, 0, 0, 0);
    let group = &fleet.sessions[0].group;
    let mut venues = HashMap::new();
    let signature =
        |config: &moon_core::config::AppConfig, venues: &HashMap<CoreId, CoreVenue>, priced| {
            eligibility_fingerprint(config, &fleet.store, venues, group, |_| priced)
        };
    let config = &mut fleet.config;
    let trade = &mut config.group_mut(group).trade;
    trade.order_size_sel = 0;
    trade.order_sizes_usd[0] = 100.0;
    let initial = signature(config, &venues, true);
    config.group_mut(group).trade.order_sizes_usd[1] = 250.0;
    assert_eq!(signature(config, &venues, true), initial);
    config.group_mut(group).trade.order_sizes_usd[0] = 125.0;
    let edited = signature(config, &venues, true);
    assert_ne!(edited, initial);
    config.group_mut(group).trade.order_size_sel = 1;
    let shared = signature(config, &venues, true);
    assert_ne!(shared, edited);
    let mut own = config.group_mut(group).trade.clone();
    own.order_sizes_usd[1] = 50.0;
    config.servers[1].trade = Some(own);
    assert_eq!(signature(config, &venues, true), shared);
    config.servers[1].own_trade_config = true;
    let overridden = signature(config, &venues, true);
    assert_ne!(overridden, shared);
    assert_ne!(signature(config, &venues, false), overridden);
    config.core_sort = CoreSortMode::AddedNewest;
    let sorted = signature(config, &venues, true);
    assert_ne!(sorted, overridden);
    config.servers[1].name = "UNIT_02".into();
    let renamed = signature(config, &venues, true);
    assert_ne!(renamed, sorted);
    venues.insert(2, CoreVenue::from_id(ExchangeId::new(3)));
    assert_ne!(signature(config, &venues, true), renamed);
}

/// A new spelling must not rebuild the roster, but a different DEX on the same platform must.
#[test]
fn eligibility_tracks_venue_identity_independently_of_captions() {
    let fleet = PanelFixture::new(2, 0, 0, 0, 0);
    let fingerprint = |venue| {
        eligibility_fingerprint(
            &fleet.config,
            &fleet.store,
            &HashMap::from([(2, venue)]),
            &fleet.sessions[0].group,
            |_| true,
        )
    };
    // An unknown platform retains the supplied caption, unlike a directory entry.
    let first = CoreVenue::identify(200, "UNIT_A", Some("XALPHA"));
    let renamed = CoreVenue::identify(200, "UNIT_A", Some("XBETA"));
    assert_ne!(first, renamed, "the fixture needs distinct captions");
    let identity = CoreVenue::from_id(first.id);
    let baseline = fingerprint(first);
    assert_eq!(fingerprint(renamed), baseline);
    assert_eq!(fingerprint(identity), baseline);
    assert_ne!(
        fingerprint(CoreVenue::identify(200, "UNIT_B", Some("XALPHA"))),
        baseline
    );
    assert_ne!(
        fingerprint(CoreVenue::identify(201, "UNIT_A", Some("XALPHA"))),
        baseline
    );
}

/// Independent mockup states. The seventh other core shares the first book in Many.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    #[cfg(windows)]
    Routed,
    Two,
    Three,
    Unlisted,
    Loading,
    Empty,
    Offline,
    Quiet,
    Placing,
    OwnSize,
    Many,
    OneCore,
    SameMarket,
    HiddenByMode,
    NoneFit,
    NoChart,
    WaitingForChart,
}

const CASES: [Case; 16] = [
    Case::Two,
    Case::Three,
    Case::Unlisted,
    Case::Loading,
    Case::Empty,
    Case::Offline,
    Case::Quiet,
    Case::Placing,
    Case::OwnSize,
    Case::Many,
    Case::OneCore,
    Case::SameMarket,
    Case::HiddenByMode,
    Case::NoneFit,
    Case::NoChart,
    Case::WaitingForChart,
];
const HEIGHT: f32 = 537.0;
const TALL_HEIGHT: f32 = 999.0;
const PAIR: &str = "XALPHA-USDT";

/// A one-tick spread, a shifted spread, then a coarse book with blank odd ticks.
fn levels(index: usize, grid: Grid) -> Vec<super::grid::GridRow> {
    let rows = grid.rows();
    let center = i64::midpoint(*rows.start(), *rows.end()) + [0, 1, -1, 0, 2, -1][index];
    let coarse = index == 2;
    let levels: Vec<_> = rows
        .filter(|&row| row != center && (!coarse || row % 2 == 0))
        .map(|row| {
            let price = row as f64 * grid.tick;
            let thousands = 20 + (row * 173 + index as i64 * 97) % 380;
            BookLevel {
                price,
                qty: thousands as f64 * 1000.0 / price,
                ask: row > center,
            }
        })
        .collect();
    let tick = if coarse { 2.0 * grid.tick } else { grid.tick };
    grid::align(&levels, tick, grid.tick, grid.step, grid.rows(), Some(1.0))
}

/// Use the production column selection and price alignment with no backend or trading session.
fn model(case: Case) -> BooksViewModel {
    if case == Case::HiddenByMode {
        let mut hidden = model(Case::Three);
        hidden.state = PanelState::HiddenByMode;
        hidden.columns.clear();
        for row in &mut hidden.chooser.rows {
            row.availability = venues::Availability::Hidden;
        }
        return hidden;
    }
    let state = match case {
        Case::NoChart => PanelState::NoChart,
        Case::WaitingForChart => PanelState::Loading,
        Case::OneCore => PanelState::OneCore,
        Case::SameMarket => PanelState::AllAtCharts,
        Case::NoneFit => PanelState::NoneFit {
            excluded: vec![
                ("CORE_B".into(), Exclusion::Scale),
                ("CORE_C".into(), Exclusion::Quote),
                ("CORE_D".into(), Exclusion::Workspace),
                ("CORE_E".into(), Exclusion::Instrument),
            ],
        },
        _ => PanelState::Columns,
    };
    if state != PanelState::Columns {
        return BooksViewModel {
            state,
            ..Default::default()
        };
    }
    let chart = ChartMarket {
        core: 1,
        venue: venue_key(&CoreVenue::from_id(ExchangeId::new(4))),
        coin: "XALPHA".into(),
        quote: "USDT".into(),
    };
    let count = match case {
        Case::Two => 2,
        Case::Many => 7,
        _ => 3,
    };
    let mut venues = HashMap::new();
    let mut facts = Vec::new();
    for (index, (code, name)) in [
        (3, "CORE_B"),
        (2, "CORE_C"),
        (7, "CORE_D"),
        (15, "CORE_E"),
        (9, "CORE_F"),
        (11, "CORE_G_WITH_A_LONG_NAME"),
        (3, "CORE_H"),
    ]
    .into_iter()
    .take(count)
    .enumerate()
    {
        let core = index as CoreId + 2;
        let venue = CoreVenue::from_id(ExchangeId::new(code));
        let listing = match (case, index) {
            (Case::Unlisted, 1) => Listing::NotListed,
            (Case::Loading, 2) => Listing::Loading,
            _ => Listing::Listed {
                market: PAIR.to_owned(),
                coin: chart.coin.clone(),
                quote: chart.quote.clone(),
            },
        };
        let own = index == 0 && matches!(case, Case::OwnSize | Case::Many | Case::Placing);
        facts.push(CoreFacts {
            core,
            name: name.into(),
            order: index,
            venue: venue_key(&venue),
            connected: (case, index) != (Case::Offline, 1),
            access: CoreAccess::Trade,
            listing,
            size_usdt: Some(if own { 100.0 } else { 250.0 }),
        });
        venues.insert(core, venue);
    }
    let at_charts = HashSet::from([chart.venue.clone()]);
    let (specs, state) = build_columns(&chart, &facts, &at_charts);
    let mut columns = select_columns(&specs, &facts, &HashMap::new(), &venues);
    let roster = venues::roster(Some(&chart), &facts, &specs, &at_charts, &venues, |_| false);
    let instrument = Instrument {
        host: None,
        chart,
        market: PAIR.into(),
    };
    let grid = Grid::resolve(&instrument, None, Some(0.0001), Some(0.063), 14).expect("price grid");
    for (index, column) in columns.iter_mut().enumerate() {
        if matches!(column.selected.listing, Listing::Listed { .. }) {
            column.rows = levels(index, grid);
            if case == Case::Many {
                let tick = if index == 2 {
                    2.0 * grid.tick
                } else {
                    grid.tick
                };
                column.bind_fixture(&instrument, grid, tick);
            }
        }
    }
    match case {
        Case::Quiet => columns[1].state_fixture(BookState::Quiet),
        Case::Empty => columns[2].state_fixture(BookState::Empty),
        _ => {}
    }
    let first = columns.first_mut().expect("fixture has another exchange");
    if case == Case::Placing {
        first.queued = Some((1, std::time::Instant::now()));
    }
    BooksViewModel {
        chooser: venues::Chooser::project(&roster, None),
        venues: roster,
        pair: PAIR.into(),
        depth_theme: None,
        size: Some(250.0),
        grid: Some(grid),
        instrument: Some(instrument),
        columns,
        state,
    }
}

/// Render the real panel content and record its actionable controls without a terminal backend.
struct Probe {
    selector: Option<(
        gpui::Entity<Option<moon_core::config::BookKind>>,
        UiThemeMode,
        f32,
    )>,
    books: BooksViewModel,
    controls: Option<(gpui::Entity<Menu>, bool)>,
    scroll: ScrollHandle,
    pressed: Rc<Cell<Option<(CoreId, i64)>>>,
    picked: Rc<Cell<Option<CoreId>>>,
    connect: Rc<Cell<bool>>,
}

impl Probe {
    /// Each state starts with its first exchange at the left edge.
    fn new(case: Case) -> Self {
        Self::with_books(model(case))
    }

    /// Use the same price window as the live timer after layout.
    fn routed(cx: &App) -> Self {
        Self::with_books(BooksViewModel::routed_fixture(view::half_rows_for_height(
            px(TALL_HEIGHT - 20.),
            cx,
        )))
    }

    /// Exercise the actual dock and detached control rows on a synthetic set of venues.
    fn with_controls(
        width: f32,
        detached: bool,
        mode: UiThemeMode,
        cx: &mut Context<Self>,
    ) -> Self {
        use gpui::AppContext;
        let mut probe = Self::new(Case::Three);
        for (code, availability) in [
            (4, venues::Availability::Chart),
            (15, venues::Availability::Unlisted),
        ] {
            let venue = CoreVenue::from_id(ExchangeId::new(code));
            probe.books.venues.push(venues::VenueRow {
                key: venue_key(&venue),
                venue,
                names: vec![],
                availability,
            });
        }
        probe.books.project(None);
        probe.selector = Some((cx.new(|_| None), mode, width));
        let menu = cx.new(|cx| {
            let mut menu = Menu::new(cx);
            menu.list = probe.books.chooser.clone();
            menu
        });
        probe.controls = Some((menu, detached));
        probe
    }

    /// The mockup and the routed depth stand share one set of interaction probes.
    fn with_books(books: BooksViewModel) -> Self {
        Self {
            controls: None,
            selector: None,
            books,
            scroll: ScrollHandle::new(),
            pressed: Rc::default(),
            picked: Rc::default(),
            connect: Rc::default(),
        }
    }
}

impl gpui::EventEmitter<moon_ui::PanelEvent> for Probe {}

impl moon_ui::Panel for Probe {
    /// The actual MoonUI tab must reserve the same controls as the live books panel.
    fn panel_name(&self) -> &'static str {
        "ExchangeBooks"
    }

    /// The overflow list and tab take the actual translated name.
    fn tab_name(&self, cx: &App) -> Option<gpui::SharedString> {
        Some(header::tab_name(self.selector.as_ref()?.2, cx))
    }

    /// Exercise the native detach and close buttons even at minimum width.
    fn detachable(&self, _: &App) -> bool {
        true
    }

    /// Apply the same dock chrome budget as the live panel.
    fn zoomable(&self, cx: &App) -> bool {
        self.selector
            .as_ref()
            .is_some_and(|(_, _, w)| header::zoom_fits(*w, cx))
    }

    /// Use the same toolbar assembly and style entity as the standalone fixture.
    fn toolbar_buttons(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Vec<gpui::AnyElement>> {
        let (menu, _) = self.controls.as_ref()?;
        let (kind, _, width) = self.selector.as_ref()?;
        let selected = kind.read(cx).unwrap_or(moon_core::config::BookKind::Ladder);
        let plan = header::Header::measure(&self.books, *width, false, cx);
        Some(plan.toolbar(
            &self.books.pair,
            header::switch(kind, selected),
            menu.clone(),
            &Default::default(),
            cx,
        ))
    }
}

/// A real tab strip exercises MoonUI's overflow, detach, zoom and close controls.
struct Host(gpui::Entity<Probe>);

impl Render for Host {
    /// MoonUI owns the one-pixel border on either side of the panel body.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use gpui::{ParentElement, Styled};
        let probe = self.0.read(cx);
        if matches!(probe.controls, Some((_, false)))
            && let Some((_, _, width)) = &probe.selector
        {
            gpui::div()
                .w(px(*width + 2.))
                .h_full()
                .child(moon_ui::TabPanel::new(
                    "book-dock",
                    vec![Rc::new(self.0.clone())],
                ))
                .into_any_element()
        } else {
            self.0.clone().into_any_element()
        }
    }
}

impl Render for Probe {
    /// Keep synthetic input isolated from all live handlers.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pressed = self.pressed.clone();
        let picked = self.picked.clone();
        let connect = self.connect.clone();
        if let Some((kind, mode, _)) = &self.selector {
            self.books.apply_kind(
                kind.read(cx).unwrap_or(moon_core::config::BookKind::Ladder),
                moon_core::config::ChartThemeSet::default().for_mode(*mode),
            );
        }
        let width = self
            .selector
            .as_ref()
            .map_or_else(|| f32::from(window.viewport_size().width), |(_, _, w)| *w);
        let detached = self
            .controls
            .as_ref()
            .is_some_and(|(_, detached)| *detached);
        let menu = self.controls.as_ref().map(|(menu, _)| menu.clone());
        let choose = self.books.state.offers_chooser();
        let body = view::books(
            &self.books,
            (&self.scroll, width, detached),
            &Default::default(),
            move |binding, _, _, _| pressed.set(Some((binding.target.core, binding.price_ticks))),
            move |core, _, _, _| picked.set(Some(core)),
            move |_, window, cx| {
                connect.set(true);
                if choose && let Some(menu) = &menu {
                    menu.update(cx, |menu, cx| menu.open(false, window, cx));
                }
            },
            window,
            cx,
        );
        use gpui::{ParentElement, Styled};
        let mut root = moon_ui::v_flex().h_full().w(px(width));
        if let Some((kind, _, width)) = &self.selector {
            let selected = kind.read(cx).unwrap_or(moon_core::config::BookKind::Ladder);
            if let Some((menu, detached)) = &self.controls {
                if *detached {
                    let plan = header::Header::measure(&self.books, *width, true, cx);
                    root = root.child(plan.line(
                        &self.books.pair,
                        header::switch(kind, selected),
                        menu.clone(),
                        cx,
                    ));
                }
            } else {
                root = root.child(header::switch(kind, selected));
            }
        }
        if self.controls.is_none() && !self.books.pair.is_empty() {
            let header = header::Header::measure(&self.books, 600., true, cx);
            root = root.child(
                header
                    .facts(&self.books.pair, cx)
                    .h(design::micro_control_h(cx))
                    .flex_none()
                    .w_full(),
            );
        }
        root.child(gpui::div().w_full().flex_1().min_h_0().child(body))
    }
}

/// Removing a selector or failing to render the named state must fail the probe.
fn bounds(visual: &mut VisualTestContext, name: &'static str) -> Bounds<Pixels> {
    visual
        .debug_bounds(name)
        .unwrap_or_else(|| panic!("missing {name}"))
}

/// Check actual boxes, including children that could be clipped by an overflow mask.
fn inside(parent: Bounds<Pixels>, child: Bounds<Pixels>) {
    assert!(
        child.size.width > px(0.0)
            && child.size.height > px(0.0)
            && child.origin.x >= parent.origin.x
            && child.origin.y >= parent.origin.y
            && child.right() <= parent.right()
            && child.bottom() <= parent.bottom(),
        "{child:?} outside {parent:?}"
    );
}

/// Compare the box against untruncated advances at the mockup font size.
fn fits(
    visual: &mut VisualTestContext,
    id: &'static str,
    text: &str,
    font: f32,
    mono: bool,
) -> Bounds<Pixels> {
    let rect = bounds(visual, id);
    let width = visual.update(|_, cx| design::ui_text_width_zoomed(cx, text, font, 400.0, mono));
    assert!(
        f32::from(rect.size.width) + 0.5 >= width && rect.size.height <= px(20.0),
        "{id} needs {width}px on one line, got {rect:?}"
    );
    rect
}

/// Verify two separate header lines and preserve full amounts even next to a core selector.
fn check_header(visual: &mut VisualTestContext, column: Bounds<Pixels>, ids: [&'static str; 3]) {
    let [head, title, detail] = ids.map(|id| bounds(visual, id));
    inside(column, head);
    inside(head, title);
    inside(head, detail);
    assert_eq!(head.size.height, px(36.0));
    assert!(title.size.height <= px(14.0) && detail.size.height <= px(20.0));
    assert!(title.bottom() <= detail.origin.y, "header lines overlap");
}

/// A split narrower than the normal minimum still shows one complete, actionable venue.
fn check_short_host(visual: &mut VisualTestContext, pressed: &Cell<Option<(CoreId, i64)>>) {
    visual.simulate_resize(size(px(112.0), px(220.0)));
    draw(visual);
    let root = bounds(visual, "books-root");
    assert!(visual.debug_bounds("books-prices").is_none());
    let first = bounds(visual, "books-col-2");
    assert_eq!(root.size.width, px(112.0));
    let strip = bounds(visual, "books-strip");
    assert_eq!(strip.size.width, root.size.width);
    assert_eq!(first.origin.x, root.origin.x);
    assert_eq!(first.right(), root.right());
    assert_eq!(first.size.width, px(112.0));
    let y = bounds(visual, "books-row-2-626").center().y;
    assert!(y > bounds(visual, "books-head-2").bottom() && y < strip.bottom());
    visual.simulate_click(point(strip.center().x, y), Modifiers::default());
    assert_eq!(pressed.take(), Some((2, 626)));
}

/// Draw both the moving content and the overlay that consumes its measured scroll range.
fn draw(visual: &mut VisualTestContext) {
    visual.update(|window, app| {
        window.refresh();
        let _ = window.draw(app);
    });
}

/// Two standard venue columns fit without a price rail.
const TWO_BOOKS: f32 = 264.;

/// Hidden venues use the chooser even when no columns survive filtering.
#[gpui::test]
fn live5_hidden_books_offer_the_chooser(cx: &mut TestAppContext) {
    use gpui::AppContext;
    let _locale = crate::test_locale::force("ru");
    cx.update(moon_ui::init);
    let win = cx.open_window(size(px(398.), px(420.)), |_, cx| {
        Host(cx.new(|cx| {
            let mut probe = Probe::with_controls(396., false, UiThemeMode::Light, cx);
            probe.books = model(Case::HiddenByMode);
            let menu = &probe.controls.as_ref().expect("menu").0;
            menu.update(cx, |m, _| m.list = probe.books.chooser.clone());
            probe
        }))
    });
    let visual = &mut VisualTestContext::from_window(win.into(), cx);
    draw(visual);
    let (title, hint) = view::empty_message(&model(Case::HiddenByMode)).expect("hidden state");
    let hint = hint.expect("mode help");
    assert_eq!(title, t!("exchange_books.hidden_by_mode").to_string());
    assert_eq!(hint, t!("exchange_books.hidden_by_mode_help").to_string());
    assert!(!title.contains("XALPHA") && !title.contains('→'));
    assert!(visual.debug_bounds("books-state-hint").is_some());
    let button = bounds(visual, "books-connect");
    visual.simulate_click(button.center(), Modifiers::none());
    draw(visual);
    visual.simulate_frame();
    visual.simulate_frame();
    assert!(visual.debug_bounds("book-venue-hint").is_some());
    visual.update(|window, _| window.remove_window());
}

/// Empty states must show their own text and expose the connect button only for one core.
fn check_state(visual: &mut VisualTestContext, case: Case, connect: &Cell<bool>) {
    let root = bounds(visual, "books-root");
    if case == Case::HiddenByMode {
        let (title, hint) = view::empty_message(&model(case)).expect("hidden state");
        let hint = hint.expect("mode help");
        assert!(visual.debug_bounds("books-state-hint").is_some());
        assert!(!title.contains("XALPHA") && !title.contains('→'));
        let line = fits(visual, "books-state-title", &title, 12., false);
        let detail = fits(visual, "books-state-hint", &hint, 12., false);
        let button = bounds(visual, "books-connect");
        inside(root, line);
        inside(root, detail);
        inside(root, button);
        assert!(line.bottom() <= detail.origin.y && detail.bottom() <= button.top());
        visual.simulate_click(button.center(), Modifiers::none());
        assert!(connect.get());
        return;
    }
    let (title, hint) = match case {
        Case::OneCore => (t!("exchange_books.one_core"), None),
        Case::NoneFit => (
            t!("exchange_books.none_fit"),
            Some(t!("exchange_books.none_fit_help")),
        ),
        Case::SameMarket => (t!("exchange_books.all_at_charts"), None),
        Case::NoChart => (t!("exchange_books.no_chart"), None),
        Case::WaitingForChart => (t!("exchange_books.loading"), None),
        _ => panic!("missing book columns for {case:?}"),
    };
    let line = fits(visual, "books-state-title", &title, 12.0, false);
    inside(root, line);
    if let Some(hint) = hint {
        let detail = fits(visual, "books-state-hint", &hint, 12.0, false);
        inside(root, detail);
        assert!(line.bottom() <= detail.origin.y);
    }
    if case == Case::OneCore {
        let button = bounds(visual, "books-connect");
        inside(root, button);
        let width = visual
            .update(|_, cx| design::ui_body_text_width(cx, &t!("exchange_books.connect"), 500.0));
        assert!(button.size.width >= px(width) && line.bottom() <= button.origin.y);
        visual.simulate_click(button.center(), Modifiers::default());
        assert!(connect.get(), "connect button did not reach its callback");
    } else {
        assert!(visual.debug_bounds("books-connect").is_none());
    }
}

/// A changed spread on another exchange must not shift the row under the same price.
fn check_rows(visual: &mut VisualTestContext, case: Case) {
    let row = bounds(visual, "books-row-2-626");
    assert_eq!(row.size.height, px(17.0));
    let first_mid = bounds(visual, "books-mid-2");
    assert_eq!(
        first_mid.origin.y,
        bounds(visual, "books-row-2-629").origin.y
    );
    if case == Case::Unlisted {
        let empty = fits(
            visual,
            "books-empty-3",
            &t!("exchange_books.unlisted"),
            12.0,
            false,
        );
        let second = bounds(visual, "books-col-3");
        inside(second, empty);
        assert!(visual.debug_bounds("books-empty-pair-3").is_none());
        assert!(visual.debug_bounds("books-row-3-626").is_none());
    } else {
        let second_mid = bounds(visual, "books-mid-3");
        assert_eq!(
            second_mid.origin.y,
            bounds(visual, "books-row-3-630").origin.y
        );
        assert_eq!(first_mid.origin.y - second_mid.origin.y, px(17.0));
        assert_eq!(bounds(visual, "books-row-3-626").origin.y, row.origin.y);
    }
    assert!(
        visual.debug_bounds("books-bar-2-630").is_none(),
        "spread filled"
    );
    let bar = bounds(visual, "books-bar-2-626");
    inside(row, bar);
    assert_eq!(bar.origin.x, row.origin.x);
    assert_eq!(bar.size.height, px(15.0));
    // An auto-sized truncating child can have a positive width but show only an ellipsis.
    let ask = fits(visual, "books-value-2-634", "262 k", 11.0, true);
    inside(bounds(visual, "books-row-2-634"), ask);
    assert_eq!(ask.origin.x, row.origin.x + px(6.0));
    assert_eq!(ask.right(), row.right() - px(6.0));
    let value = fits(visual, "books-value-2-626", "398 k", 11.0, true);
    inside(row, value);
    assert_eq!(value.origin.x, row.origin.x + px(6.0));
    assert_eq!(
        row.right() - value.right(),
        px(6.0),
        "amount must be right aligned"
    );
}

/// Confirm the actual second-line content and click the real picker, not its parent column.
fn check_detail(visual: &mut VisualTestContext, case: Case, picked: &Cell<Option<CoreId>>) {
    let detail = bounds(visual, "books-detail-2");
    if case == Case::Placing {
        let text = t!("exchange_books.placing");
        let status = fits(visual, "books-status-2", &text, 10.0, false);
        inside(bounds(visual, "books-head-2"), status);
        assert!(status.bottom() <= detail.top());
    }
    let name = fits(visual, "books-name-2", "CORE_B", 10.0, true);
    inside(detail, name);
    if matches!(case, Case::OwnSize | Case::Many | Case::Placing) {
        let size = fits(visual, "books-suffix-2", "· 100 USDT", 10.0, false);
        inside(detail, size);
        assert!(name.right() <= size.origin.x && name.origin.y < size.bottom());
    }
    if case == Case::Many {
        assert!(
            name.size.width >= px(56.0),
            "picker must also fit its caret and padding"
        );
        visual.simulate_click(name.center(), Modifiers::default());
        assert_eq!(picked.get(), Some(2), "the menu must target this column");
    }
    if matches!(case, Case::Offline | Case::Quiet) {
        let name = fits(visual, "books-name-3", "CORE_C", 10.0, true);
        let reason = if case == Case::Quiet {
            t!("exchange_books.quiet")
        } else {
            t!("exchange_books.offline")
        };
        let offline = fits(visual, "books-suffix-3", &reason, 10.0, false);
        inside(bounds(visual, "books-detail-3"), offline);
        assert!(name.right() <= offline.origin.x);
    }
}

/// Move the actual scroll handle through the production viewport and inspect the new frame.
fn check_scroll(
    visual: &mut VisualTestContext,
    case: Case,
    scroll: &ScrollHandle,
    pressed: &Cell<Option<(CoreId, i64)>>,
) {
    let strip = bounds(visual, "books-strip");
    let max = scroll.max_offset().x;
    let columns = match case {
        Case::Two => 2,
        Case::Many => 6,
        _ => 3,
    };
    assert_eq!(
        max,
        px((columns - 2) as f32 * 132.0),
        "{case:?} horizontal range"
    );
    if columns == 2 {
        return;
    }
    if case == Case::Many {
        let row = bounds(visual, "books-row-2-626");
        visual.simulate_click(row.center(), Modifiers::default());
        assert_eq!(pressed.take(), Some((2, 626)));
        scroll.set_offset(point(-px(66.0), px(0.0)));
        draw(visual);
        // Halfway through a thumb movement the strip snaps forward to a whole pair.
        assert_eq!(scroll.offset().x, -px(132.));
        for (x, expected) in [(strip.left() + px(20.), 3), (strip.right() - px(20.), 4)] {
            visual.simulate_click(point(x, row.center().y), Modifiers::default());
            assert_eq!(pressed.take(), Some((expected, 626)));
        }
    }
    scroll.set_offset(point(-px(132.0), px(0.0)));
    draw(visual);
    assert_eq!(bounds(visual, "books-strip"), strip);
    let second = bounds(visual, "books-col-3");
    let third = bounds(visual, "books-col-4");
    assert_eq!(second.origin.x, strip.origin.x);
    assert_eq!(third.origin.x, second.right());
    inside(strip, third);
    check_header(
        visual,
        third,
        ["books-head-4", "books-title-4", "books-detail-4"],
    );
    if matches!(case, Case::Loading | Case::Empty) {
        let reason = if case == Case::Empty {
            t!("exchange_books.no_orders")
        } else {
            t!("exchange_books.loading")
        };
        inside(third, fits(visual, "books-empty-4", &reason, 12.0, false));
        assert!(visual.debug_bounds("books-row-4-627").is_none());
    } else {
        assert!(
            visual.debug_bounds("books-value-4-627").is_none(),
            "coarse tick filled"
        );
        assert!(visual.debug_bounds("books-value-4-626").is_some());
        assert_eq!(
            bounds(visual, "books-row-4-627").origin.y,
            bounds(visual, "books-row-2-627").origin.y
        );
    }
    if case == Case::Many {
        scroll.set_offset(point(-max, px(0.0)));
        draw(visual);
        let penultimate = bounds(visual, "books-col-6");
        let last = bounds(visual, "books-col-7");
        assert_eq!(bounds(visual, "books-strip"), strip);
        assert_eq!(penultimate.origin.x, strip.origin.x);
        assert_eq!(penultimate.right(), last.origin.x);
        assert_eq!(last.right(), strip.right());
        inside(last, bounds(visual, "books-name-7"));
        scroll.set_offset(point(px(0.0), px(0.0)));
        check_short_host(visual, pressed);
    }
}

/// A full frame at the measured lower bound must show the market header and two whole venues.
fn check_case(cx: &mut TestAppContext, case: Case, width: f32, order: &str) {
    let probe = Probe::new(case);
    let pressed = probe.pressed.clone();
    let picked = probe.picked.clone();
    let connect = probe.connect.clone();
    let scroll = probe.scroll.clone();
    let width = if probe.books.columns.is_empty() {
        width.max(400.)
    } else {
        width
    };
    let window = cx.open_window(size(px(width), px(HEIGHT + 20.)), |_, _| probe);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    draw(visual);
    let root = bounds(visual, "books-root");
    assert_eq!(root.size.width, px(width));
    if visual.debug_bounds("books-strip").is_none() {
        check_state(visual, case, &connect);
    } else {
        assert!(visual.debug_bounds("books-prices").is_none());
        let header = bounds(visual, "books-market");
        let strip = bounds(visual, "books-strip");
        let first = bounds(visual, "books-col-2");
        let second = bounds(visual, "books-col-3");
        assert!(header.bottom() <= strip.top());
        inside(root, strip);
        inside(strip, first);
        inside(strip, second);
        assert_eq!(header.size.height, px(20.0));
        let pair = fits(visual, "books-pair", PAIR, 11.0, true);
        let size = fits(visual, "books-order-size", order, 10.0, true);
        inside(header, pair);
        inside(header, size);
        assert!(pair.right() <= size.left());
        assert_eq!(strip.size.width, px(264.0));
        assert_eq!(root.left(), strip.origin.x);
        assert_eq!(strip.origin.x, first.origin.x);
        assert_eq!(first.size.width, px(132.0));
        assert_eq!(first.right(), second.origin.x);
        assert_eq!(second.right(), strip.right());
        check_header(
            visual,
            first,
            ["books-head-2", "books-title-2", "books-detail-2"],
        );
        check_header(
            visual,
            second,
            ["books-head-3", "books-title-3", "books-detail-3"],
        );
        check_rows(visual, case);
        check_detail(visual, case, &picked);
        check_scroll(visual, case, &scroll, &pressed);
    }
    visual.update(|window, _| window.remove_window());
}

/// A coin missing from the whole venue removes just its column, never the editable tick.
#[test]
fn absent_coin_keeps_the_row_and_can_leave_no_other_market() {
    let mut books = model(Case::Unlisted);
    books.project(None);
    assert_eq!(
        books.visible().map(|c| c.selected.core).collect::<Vec<_>>(),
        [2, 4]
    );
    assert_eq!(books.chooser.rows.len(), 3);
    assert_eq!(books.chooser.count(), Some((2, 3)));
    for row in &mut books.venues {
        row.availability = venues::Availability::Unlisted;
    }
    books.project(None);
    assert_eq!(books.state, PanelState::Nowhere);
    assert_eq!(books.chooser.count(), Some((0, 3)));
}

/// Hiding every column releases the feeds while preserving selection and order feedback.
#[test]
fn all_off_keeps_the_books_for_feedback_but_no_subscriptions() {
    let mut books = model(Case::Placing);
    let mut prefs = books.chooser.prefs.clone();
    prefs.off = prefs.order.clone();
    assert_eq!(books.desired().len(), 3);
    books.project(Some(&prefs));
    assert_eq!(books.state, PanelState::AllOff);
    assert!(books.desired().is_empty());
    assert!(books.columns[0].queued.is_some());
    assert_eq!(books.chooser.count(), Some((0, 3)));
}

/// Price labels must not take horizontal space away from venue columns.
#[test]
fn factory_exchange_books_have_no_price_rail() {
    crate::test_support::fixtures::on_visual_stack(|| {
        let _locale = crate::test_locale::force("en");
        let mut cx = TestAppContext::single();
        cx.update(moon_ui::init);
        let window = cx.open_window(size(px(396.), px(HEIGHT)), |_, _| Probe::new(Case::Three));
        let visual = &mut VisualTestContext::from_window(window.into(), &cx);
        draw(visual);
        assert!(visual.debug_bounds("books-prices").is_none());
        assert_eq!(bounds(visual, "books-col-2").left(), px(0.));
        assert_eq!(bounds(visual, "books-col-4").right(), px(396.));
        visual.update(|window, _| window.remove_window());
        cx.quit();
    });
}

/// A wide saved split divides spare space equally without a blank tail past the last venue.
fn check_wide_columns(cx: &mut TestAppContext) {
    let probe = Probe::new(Case::Two);
    let window = cx.open_window(size(px(680.), px(HEIGHT + 20.)), |_, _| probe);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    draw(visual);
    let strip = bounds(visual, "books-strip");
    let first = bounds(visual, "books-col-2");
    let second = bounds(visual, "books-col-3");
    assert_eq!(strip.left(), first.left());
    assert_eq!(first.right(), second.left());
    assert_eq!(second.right(), strip.right());
    assert!((first.size.width - second.size.width).abs() <= px(1.));
    visual.update(|window, _| window.remove_window());
}

/// Escape and keyboard selection restore the actual trigger, including across a new core id.
#[test]
fn picker_returns_to_the_same_venue_after_changing_core() {
    use gpui::AppContext as _;
    crate::test_support::fixtures::on_visual_stack(|| {
        let _locale = crate::test_locale::force("en");
        let mut cx = TestAppContext::single();
        cx.update(moon_ui::init);
        let probe = cx.new(|_| Probe::new(Case::Many));
        let picked = cx.update(|app| probe.read(app).picked.clone());
        let win = cx.open_window(size(px(520.), px(450.)), |window, cx| {
            moon_ui::Root::new(probe.clone(), window, cx).bordered(false)
        });
        let visual = &mut VisualTestContext::from_window(win.into(), &cx);
        draw(visual);
        let position = bounds(visual, "books-name-2").center();
        visual.simulate_click(position, Modifiers::none());
        assert_eq!(picked.take(), Some(2));
        for (command, expected) in [("escape", 2), ("down enter", 8)] {
            visual.update(|window, app| {
                let probe = probe.clone();
                super::picker::open(
                    vec![(2, "CORE_B".into()), (8, "CORE_H".into())],
                    2,
                    position,
                    move |core, app| {
                        probe.update(app, |probe, cx| {
                            probe.books.columns[0].selected.core = core;
                            cx.notify();
                        })
                    },
                    window,
                    app,
                );
            });
            draw(visual);
            bounds(visual, "exchange-books-cores:menu:popup");
            visual.simulate_keystrokes(command);
            draw(visual);
            assert!(
                visual
                    .debug_bounds("exchange-books-cores:menu:popup")
                    .is_none()
            );
            if expected == 8 {
                visual.simulate_event(gpui::KeyUpEvent {
                    keystroke: gpui::Keystroke::parse("enter").expect("enter"),
                });
                assert_eq!(picked.take(), None, "selection release reopened the picker");
            }
            visual.simulate_keystrokes("enter");
            visual.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse("enter").expect("enter"),
            });
            assert_eq!(picked.take(), Some(expected));
        }
        visual.update(|window, _| window.remove_window());
        cx.quit();
    });
}

/// A valid large preset must leave room for both the core chooser and the entire amount.
fn check_long_override(cx: &mut TestAppContext) {
    let mut probe = Probe::new(Case::Many);
    probe.books.columns[0].selected.size_usdt = Some(88_888.888_888_88);
    let picked = probe.picked.clone();
    let window = cx.open_window(size(px(480.0), px(HEIGHT + 20.)), |_, _| probe);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    draw(visual);
    let first = bounds(visual, "books-col-2");
    inside(bounds(visual, "books-strip"), first);
    let name = bounds(visual, "books-name-2");
    let amount = fits(
        visual,
        "books-suffix-2",
        "· 88888.88888888 USDT",
        10.0,
        false,
    );
    inside(first, name);
    inside(first, amount);
    assert!(name.size.width >= px(56.0) && name.right() <= amount.origin.x);
    assert_eq!(first.right(), bounds(visual, "books-col-3").origin.x);
    visual.simulate_click(name.center(), Modifiers::default());
    assert_eq!(picked.take(), Some(2));
    visual.update(|window, _| window.remove_window());
}

/// A connection warning outranks an enqueue notice and leaves the picker available.
fn check_result_header(cx: &mut TestAppContext) {
    for quiet in [false, true] {
        check_result_beside_warning(cx, quiet);
    }
}

/// A lost core and a book that stopped changing share the slot, each with its own words.
fn check_result_beside_warning(cx: &mut TestAppContext, quiet: bool) {
    let reason = if quiet {
        t!("exchange_books.quiet")
    } else {
        t!("exchange_books.offline")
    };
    let mut probe = Probe::new(Case::Many);
    let first = &mut probe.books.columns[0];
    first.queued = Some((1, std::time::Instant::now()));
    first.selected.connected = quiet;
    if quiet {
        first.state_fixture(BookState::Quiet);
    }
    let picked = probe.picked.clone();
    let window = cx.open_window(size(px(420.0), px(85.0)), |_, _| probe);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    draw(visual);
    let header = bounds(visual, "books-head-2");
    let title = bounds(visual, "books-title-2");
    let offline = fits(visual, "books-offline-2", &reason, 10.0, false);
    let name = fits(visual, "books-name-2", "CORE_B", 10.0, true);
    assert!(visual.debug_bounds("books-status-2").is_none());
    inside(bounds(visual, "books-root"), header);
    inside(header, title);
    inside(header, offline);
    inside(header, name);
    assert!(title.right() <= offline.origin.x && offline.bottom() <= name.origin.y);
    visual.simulate_click(name.center(), Modifiers::default());
    assert_eq!(picked.take(), Some(2));
    visual.update(|window, _| window.remove_window());
}

/// The eye stays whole beside the venue name at the narrowest column, also next to the
/// connection warning. Only the name yields, and only what those two need.
fn check_view_only_header(cx: &mut TestAppContext) {
    for (width, offline) in [(112., false), (112., true), (264., false), (264., true)] {
        let mut probe = Probe::new(Case::Many);
        for column in &mut probe.books.columns {
            column.selected.access = CoreAccess::View;
            column.selected.size_usdt = None;
        }
        let first = &mut probe.books.columns[0];
        first.selected.connected = !offline;
        let caption =
            moon_core::venue::caption::venue_label(&first.venue, &view::market_kind).to_string();
        let window = cx.open_window(size(px(width), px(HEIGHT + 20.)), |_, _| probe);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        draw(visual);
        let head = bounds(visual, "books-head-2");
        let title = bounds(visual, "books-title-2");
        let eye = bounds(visual, "books-view-only-2");
        inside(head, title);
        inside(head, eye);
        let column = bounds(visual, "books-col-2");
        check_header(
            visual,
            column,
            ["books-head-2", "books-title-2", "books-detail-2"],
        );
        // The icon and its inset to the right.
        assert_eq!(eye.size.width, px(20.), "{width} {offline}");
        assert_eq!(title.right(), eye.left(), "the eye belongs to the name");
        assert!(eye.bottom() <= bounds(visual, "books-detail-2").top());
        let mut room = head.right() - head.left() - eye.size.width;
        let runs = [gpui::TextRun {
            len: caption.len(),
            font: gpui::Font {
                weight: gpui::FontWeight::SEMIBOLD,
                ..gpui::font(design::ui_font())
            },
            ..gpui::TextRun::default()
        }];
        let text = visual.update(|window, cx| {
            window
                .text_system()
                .shape_line(caption.clone().into(), design::t_caption(cx), &runs, None)
                .width
        }) + px(12.);
        // A long translation gives way to the name. The dimmed book still says it is offline.
        assert!(
            title.size.width >= text.min(px(48.)),
            "{caption}: {title:?}"
        );
        let warned = visual.debug_bounds("books-offline-2").is_some();
        if width == 264. && *rust_i18n::locale() == *"en" {
            assert_eq!(
                warned, offline,
                "a short warning has room at the usual width"
            );
        }
        if warned {
            let warning = fits(
                visual,
                "books-offline-2",
                &t!("exchange_books.offline"),
                10.0,
                false,
            );
            inside(head, warning);
            assert!(eye.right() <= warning.left());
            room -= warning.size.width;
        }
        assert!(
            title.size.width + px(1.) >= text.min(room),
            "{caption}: {title:?} has {room:?}"
        );
        assert!(
            visual.debug_bounds("books-suffix-2").is_none(),
            "a viewed core has no order amount"
        );
        visual.update(|window, _| window.remove_window());
    }
}

/// Clicks on the live-sampled book of a view-only core reach no handler, on the ladder and
/// on the depth. The same presses on a tradable core do.
#[test]
fn view_only_book_ignores_every_press() {
    crate::test_support::fixtures::on_visual_stack(check_view_only_presses);
}

/// Exercise the native view with enough stack for a cold dictionary on Windows.
fn check_view_only_presses() {
    let _guard = crate::test_locale::force("en");
    let mut cx = TestAppContext::single();
    cx.update(moon_ui::init);
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0),
            app,
        )
    });
    for depth in [false, true] {
        for viewed in [false, true] {
            let mut books = if viewed {
                BooksViewModel::viewed_fixture(14)
            } else {
                BooksViewModel::routed_fixture(14)
            };
            if depth {
                books.apply_kind(
                    moon_core::config::BookKind::Bars,
                    moon_core::config::ChartThemeSet::default().for_mode(UiThemeMode::Light),
                );
            }
            let probe = Probe::with_books(books);
            let pressed = probe.pressed.clone();
            let window = cx.open_window(size(px(420.0), px(HEIGHT + 20.)), |_, _| probe);
            let visual = &mut VisualTestContext::from_window(window.into(), &cx);
            draw(visual);
            draw(visual);
            let row = bounds(
                visual,
                if depth {
                    "books-depth-row-2-630"
                } else {
                    "books-row-2-630"
                },
            );
            for button in [
                gpui::MouseButton::Left,
                gpui::MouseButton::Middle,
                gpui::MouseButton::Right,
            ] {
                visual.simulate_mouse_down(row.center(), button, Modifiers::none());
                visual.simulate_mouse_up(row.center(), button, Modifiers::none());
                assert_eq!(
                    pressed.take(),
                    (!viewed).then_some((2, 630)),
                    "depth={depth} {button:?}"
                );
            }
            assert_eq!(visual.debug_bounds("books-view-only-2").is_some(), viewed);
            visual.update(|window, _| window.remove_window());
        }
    }
    cx.quit();
}

/// A local row's tooltip keeps the exact native precision without an always-visible price column.
fn check_wide_price(cx: &mut TestAppContext) {
    let mut probe = Probe::new(Case::Two);
    let instrument = probe.books.instrument.as_ref().expect("chart");
    let grid = Grid::resolve(
        instrument,
        None,
        Some(0.000001),
        Some(1_234_567_890.123_456),
        14,
    )
    .expect("fine price grid");
    probe.books.grid = Some(grid);
    for (index, column) in probe.books.columns.iter_mut().enumerate() {
        column.rows = levels(index, grid);
    }
    let clock = cx.background_executor.clone();
    let window = cx.open_window(size(px(420.0), px(HEIGHT + 20.)), |_, _| probe);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    draw(visual);
    assert!(visual.debug_bounds("books-prices").is_none());
    let row = bounds(visual, "books-row-2-1234567890123456");
    visual.simulate_mouse_move(row.center(), None, Modifiers::none());
    draw(visual);
    clock.advance_clock(std::time::Duration::from_millis(900));
    draw(visual);
    bounds(visual, "value-tooltip:1234567890.123456");
    visual.update(|window, _| window.remove_window());
}

/// Every recognized order uses the live band, including a market gesture after a pan.
#[test]
fn exchange_books_reject_changed_axes_before_dispatch() {
    let press = include_str!("panel.rs")
        .split_once("fn press(")
        .expect("handler")
        .1;
    let (guard, dispatch) = press.split_once("match intent {").expect("dispatch");
    assert!(!guard.contains("=> target.band"));
    assert!(guard.contains("live.current_target("));
    assert!(guard.contains("binding.stale_target(current.as_ref())"));
    assert!(guard.contains("exchange_books.price_moved"));
    assert!(dispatch.contains("warn_in_active_window") && dispatch.contains("stop_propagation"));
}

/// The panel may be destroyed without a dock removal event during a layout replacement.
#[gpui::test]
fn exchange_books_release_relinquishes_the_band(cx: &mut TestAppContext) {
    use super::{ExchangeBooksPanel, alignment::Band};
    use gpui::AppContext;
    let insets = cx.new(|_| None::<[f32; 2]>);
    let kind = cx.new(|_| None);
    let panel = cx.new(|cx| {
        ExchangeBooksPanel::reader(gpui::WeakEntity::new_invalid(), "A".into(), kind, cx)
    });
    let band = Band {
        axis: moon_chart::price_level::PriceRows {
            top: 32.,
            bottom: 300.,
            view_price0: 100.,
            price_to_px: 1.,
        },
        scale: 1.,
        min_row_px: 17.,
        top: -8.,
        bottom: -5.,
    };
    panel.update(cx, |panel, cx| {
        let old = cx.new(|_| None::<[f32; 2]>);
        panel.reserve_inset(band, &old, |insets, gaps, _| *insets = gaps, cx);
        assert_eq!(*old.read(cx), Some([8., 5.]));
        panel.reserve_inset(band, &insets, |insets, gaps, _| *insets = gaps, cx);
        assert_eq!(*old.read(cx), None);
    });
    let retained = panel.clone();
    drop(panel);
    assert_eq!(cx.update(|app| *insets.read(app)), Some([8., 5.]));
    cx.update(|_| drop(retained));
    assert_eq!(cx.update(|app| *insets.read(app)), None);
}

/// GPUI requests a new frame for every queued callback, even on an idle market.
#[test]
fn exchange_books_plot_callback_does_not_schedule_itself() {
    let callback = include_str!("alignment.rs")
        .split_once("window.on_next_frame(")
        .expect("deferred plot sample")
        .1
        .split_once("fn stop_tracking(")
        .expect("end of sample")
        .0;
    assert!(!callback.contains(".track_plot("));
    assert!(!callback.contains(".on_next_frame("));
}

/// The local canvas, the hit boxes and the price actually clicked must agree at geometry zoom.
fn check_scaled_depth(cx: &mut TestAppContext) {
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.)
                .with_ui_scale(1.25),
            app,
        )
    });
    let mut probe = Probe::with_books(BooksViewModel::routed_fixture(14));
    probe.books.depth_theme = Some(Default::default());
    let painted = probe.books.columns[0].depth.painted_axis.clone();
    let pressed = probe.pressed.clone();
    let window = cx.open_window(size(px(540.), px(570.)), |_, _| probe);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    draw(visual);
    let plot = bounds(visual, "books-depth-2");
    let axis = painted.get().expect("painted depth");
    for (price, name) in [
        (622, "books-depth-row-2-622"),
        (638, "books-depth-row-2-638"),
    ] {
        let y = plot.top() + px(axis.row(price as f32, 0.));
        let center = bounds(visual, name).center().y;
        assert!((y - center).abs() <= px(1.), "{price}: {y:?} vs {center:?}");
        visual.simulate_click(point(plot.center().x, y), Modifiers::default());
        assert_eq!(pressed.take(), Some((2, price)));
    }
    visual.update(|window, _| window.remove_window());
}

/// Offset device coordinates, fractional content zoom, panning and a coarsened grid.
#[test]
fn exchange_books_track_chart_pixels_and_clicks() {
    crate::test_support::fixtures::on_visual_stack(|| {
        let _locale = crate::test_locale::force("en");
        let mut cx = TestAppContext::single();
        cx.update(moon_ui::init);
        cx.update(|app| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.),
                app,
            )
        });
        for (zoom, bottom_price) in [(33., 619.), (8., 604.)] {
            let mut view = moon_chart::view::ChartView::new(0.);
            view.px_per_price = zoom;
            view.render_center = bottom_price + 345. / zoom;
            let plot = moon_chart::view::Rect {
                x: 0.,
                y: 105.,
                w: 600.,
                h: 690.,
            };
            let uniform =
                crate::chartdx::view::view_gpu(&view, plot, [1600., 900.], 1., Default::default());
            let axis = moon_chart::price_level::PriceRows {
                top: plot.y,
                bottom: plot.y + plot.h,
                view_price0: uniform.view_price0,
                price_to_px: uniform.price_to_px,
            };
            let slot = Bounds::new(point(px(-405.), px(70.)), size(px(400.), px(490.)));
            let header = cx.update(|app| design::micro_control_h(app));
            let strip = Bounds::new(point(px(0.), header), size(px(420.), px(550.) - header));
            let band = cx.update(|app| {
                assert!(super::alignment::Band::beside(strip, strip, axis, 1.5, app).is_none());
                super::alignment::Band::beside(slot, strip, axis, 1.5, app).expect("adjacent")
            });
            let books = BooksViewModel::aligned_fixture(band);
            let probe = Probe::with_books(books);
            let pressed = probe.pressed.clone();
            let window = cx.open_window(size(px(420.), px(550.)), |_, _| probe);
            let visual = &mut VisualTestContext::from_window(window.into(), &cx);
            draw(visual);
            let plot = bounds(visual, "books-plot-2");
            assert_eq!(plot.top(), px(70.));
            // The first complete bucket above the edge is 620 at native pitch and
            // 608 on the four-tick grid. Keep the whole bucket and exclude its clipped neighbor.
            let (whole, clipped) = if zoom == 33. {
                ("books-row-2-620", "books-row-2-619")
            } else {
                ("books-row-2-608", "books-row-2-604")
            };
            let row = bounds(visual, whole);
            assert!(
                row.bottom() <= plot.bottom() && plot.bottom() - row.bottom() < row.size.height
            );
            assert!(visual.debug_bounds(clipped).is_none());
            assert_eq!(plot.bottom(), px(530.));
            let y = axis.row(636., 0.) / 1.5;
            {
                assert!(visual.debug_bounds("books-prices").is_none());
                let name = "books-row-2-636";
                let row = bounds(visual, name);
                assert!(
                    (f32::from(row.center().y) - y).abs() <= 1.,
                    "{row:?} vs {y}"
                );
            }
            visual.simulate_click(point(plot.center().x, px(y)), Modifiers::default());
            assert_eq!(pressed.take(), Some((2, 636)));
            window
                .update(&mut *visual, |probe, _, cx| {
                    probe.books.depth_theme = Some(Default::default());
                    cx.notify();
                })
                .expect("switch view");
            draw(visual);
            assert!(visual.debug_bounds("books-value-2-636").is_none());
            let depth = bounds(visual, "books-depth-2");
            assert_eq!(depth, plot);
            let y = axis.row(633., 0.) / 1.5;
            visual.simulate_click(point(depth.center().x, px(y)), Modifiers::default());
            assert_eq!(pressed.take(), Some((2, 633)));
            visual.update(|window, _| window.remove_window());
        }
        check_scaled_depth(&mut cx);
        cx.quit();
    });
}

/// A book that ends before its chart must also reject the next clipped tick.
#[test]
fn exchange_books_short_band_has_a_whole_last_row() {
    let band = super::alignment::Band {
        axis: moon_chart::price_level::PriceRows {
            top: 0.,
            bottom: 400.,
            view_price0: 620.,
            price_to_px: 20.,
        },
        scale: 1.,
        min_row_px: 17.,
        top: 0.,
        bottom: -16.,
    };
    let books = BooksViewModel::aligned_fixture(band);
    let grid = books.grid.expect("grid");
    let last = books.columns[0]
        .rows
        .iter()
        .filter(|r| grid.full_row(r.price_ticks))
        .map(|r| r.price_ticks)
        .min()
        .expect("last whole row");
    assert_eq!(last, 622);
    assert!((364. ..=384.).contains(&(band.y(last as f64) + 10.)));
}

/// A continuous canvas has no row elements. Clip the complete native tick at the viewport edge.
#[gpui::test]
fn regression_depth_tick_requires_both_edges(cx: &mut TestAppContext) {
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.),
            app,
        )
    });
    let top = cx.update(|app| f32::from(design::micro_control_h(app)) + view::HEADER_H);
    let band = super::alignment::Band {
        axis: moon_chart::price_level::PriceRows {
            top,
            bottom: top + 400.,
            view_price0: 620.,
            price_to_px: 20.,
        },
        scale: 1.,
        min_row_px: 17.,
        top: 0.,
        bottom: -16.,
    };
    let mut probe = Probe::with_books(BooksViewModel::aligned_fixture(band));
    probe.books.depth_theme = Some(Default::default());
    let pressed = probe.pressed.clone();
    let window = cx.open_window(size(px(420.), px(top + 392.)), |_, _| probe);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    draw(visual);
    let plot = bounds(visual, "books-depth-2");
    for (tick, expected) in [(622, Some((2, 622))), (621, None)] {
        let y = px(top + band.y(tick as f64));
        assert!(y < plot.bottom());
        visual.simulate_click(point(plot.center().x, y), Modifiers::none());
        assert_eq!(pressed.take(), expected);
    }
}

/// A centered book without a neighboring chart fits five whole rows in a 100px body.
#[gpui::test]
fn exchange_books_unaligned_ladder_fits_whole_rows(cx: &mut TestAppContext) {
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.),
            app,
        )
    });
    let half = cx.update(|app| view::half_rows_for_height(px(144.), app));
    let probe = Probe::with_books(BooksViewModel::routed_fixture(half));
    let window = cx.open_window(size(px(420.), px(164.)), |_, _| probe);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    draw(visual);
    let plot = bounds(visual, "books-plot-2");
    let last = bounds(visual, "books-row-2-628");
    assert!(last.bottom() <= plot.bottom() && plot.bottom() - last.bottom() < px(17.));
    assert!(visual.debug_bounds("books-row-2-627").is_none());
}

/// Put a real book directly under the workspace track with a scrollable list below it.
struct OverflowProbe {
    book: gpui::Entity<Probe>,
    workspace: ScrollHandle,
    list: ScrollHandle,
}

impl Render for OverflowProbe {
    /// Force workspace overflow independently of either child.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use gpui::{div, prelude::*};
        let dock = moon_ui::v_flex()
            .size_full()
            .child(
                div()
                    .w_full()
                    .h(px(180.))
                    .flex_none()
                    .child(self.book.clone()),
            )
            .child(
                div()
                    .id("nested-list")
                    .overflow_y_scroll()
                    .track_scroll(&self.list)
                    .w_full()
                    .h(px(100.))
                    .flex_none()
                    .child(div().h(px(600.)).w_full().flex_none()),
            );
        moon_ui::v_flex()
            .size_full()
            .child(crate::shell::workspace_stack(
                div(),
                dock,
                div(),
                &self.workspace,
                window,
                cx,
            ))
    }
}

/// The synthetic destination and native tick a press would have reached.
type ProbePress = Rc<Cell<Option<(CoreId, i64)>>>;

/// Drive the real hit stack without an order sender.
fn overflow_probe(
    cx: &mut TestAppContext,
) -> (VisualTestContext, ScrollHandle, ScrollHandle, ProbePress) {
    use gpui::AppContext;
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.),
            app,
        )
    });
    let workspace = ScrollHandle::new();
    let list = ScrollHandle::new();
    let probe = Probe::with_books(BooksViewModel::routed_fixture(3));
    let pressed = probe.pressed.clone();
    let window = cx.open_window(size(px(180.), px(210.)), |_, cx| OverflowProbe {
        book: cx.new(|_| probe),
        workspace: workspace.clone(),
        list: list.clone(),
    });
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    draw(&mut visual);
    draw(&mut visual);
    assert!(workspace.max_offset().y > px(60.));
    (visual, workspace, list, pressed)
}

/// Neither a scrollbar thumb nor its track may pass a middle press to the price beneath.
#[gpui::test]
fn regression_workspace_track_owns_middle_press(cx: &mut TestAppContext) {
    let (mut visual, workspace, _, pressed) = overflow_probe(cx);
    let row = bounds(&mut visual, "books-row-2-630");
    let x = workspace.bounds().right() - px(4.);
    assert!(row.right() > x);
    for (x, expected) in [(row.center().x, Some((2, 630))), (x, None)] {
        let position = point(x, row.center().y);
        visual.simulate_mouse_down(position, gpui::MouseButton::Middle, Modifiers::control());
        visual.simulate_mouse_up(position, gpui::MouseButton::Middle, Modifiers::control());
        assert_eq!(pressed.take(), expected);
    }
}

/// A numerically different origin may still be the same painted edge after a scroll.
#[test]
fn fractional_header_edges_compare_in_device_pixels() {
    let clip = Bounds::new(point(px(10.4), px(0.)), size(px(132.), px(300.)));
    let mut head = Bounds::new(point(px(10.39999), px(0.)), size(px(131.), px(36.)));
    assert!(view::whole_header(&head, &clip, 1.25));
    head.origin.x -= px(0.8);
    assert!(!view::whole_header(&head, &clip, 1.25));
}

/// Scrolling only part of the header away is already unsafe.
#[gpui::test]
fn regression_book_requires_visible_header(cx: &mut TestAppContext) {
    let (mut visual, workspace, _, pressed) = overflow_probe(cx);
    let top = bounds(&mut visual, "books-head-2").top();
    for offset in [top + px(1.), top + px(40.), px(0.)] {
        workspace.set_offset(point(px(0.), -offset));
        draw(&mut visual);
        let row = bounds(&mut visual, "books-row-2-630");
        inside(workspace.bounds(), row);
        visual.simulate_click(row.center(), Modifiers::none());
        assert_eq!(pressed.take(), (offset == px(0.)).then_some((2, 630)));
    }
}

/// A wheel event belongs to the panel, including when its content reaches an edge.
#[gpui::test]
fn regression_inner_list_does_not_scroll_workspace(cx: &mut TestAppContext) {
    let (mut visual, workspace, list, _) = overflow_probe(cx);
    visual.simulate_event(gpui::ScrollWheelEvent {
        position: point(px(50.), px(195.)),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-35.))),
        ..Default::default()
    });
    draw(&mut visual);
    assert!(list.offset().y < px(0.));
    assert_eq!(workspace.offset().y, px(0.));
}

/// Exercise a real docked book under the stacked group header at maximum zoom.
struct ShortGroup {
    host: gpui::Entity<Host>,
    scroll: ScrollHandle,
}

impl Render for ShortGroup {
    /// Include the toolbar, strip and footer in the same vertical budget as the dock.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use gpui::{ParentElement, Styled, div};
        let toolbar = div().w_full().h(px(design::toolbar_height(cx))).flex_none();
        let status = div()
            .w_full()
            .h(design::fit_h_px(cx, design::STATUS_H, 13., 4.5))
            .flex_none();
        let dock = moon_ui::v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(div().h(px(32.)).flex_none())
            .child(div().flex_1().min_h_0().w_full().child(self.host.clone()))
            .child(div().h(px(118.)).flex_none());
        moon_ui::v_flex()
            .size_full()
            .child(div().h(px(2. * design::header_height(cx))).flex_none())
            .child(crate::shell::workspace_stack(
                toolbar,
                dock,
                status,
                &self.scroll,
                window,
                cx,
            ))
    }
}

/// A short group must expose an actionable price together with its entire venue header.
#[gpui::test]
fn exchange_books_reachable_at_maximum_group_zoom(cx: &mut TestAppContext) {
    use gpui::AppContext;
    let _locale = crate::test_locale::force("en");
    cx.update(moon_ui::init);
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.),
            app,
        )
    });
    let scroll = ScrollHandle::new();
    let pressed = Rc::new(Cell::new(None));
    let window = cx.open_window(size(px(260.), px(170.)), |_, cx| {
        let probe = cx.new(|cx| {
            let mut probe = Probe::with_controls(132., false, UiThemeMode::Light, cx);
            probe.books = BooksViewModel::routed_fixture(2);
            probe.pressed = pressed.clone();
            probe
        });
        ShortGroup {
            host: cx.new(|_| Host(probe)),
            scroll: scroll.clone(),
        }
    });
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    draw(visual);
    let header = bounds(visual, "books-head-2");
    scroll.set_offset(point(px(0.), scroll.bounds().top() - header.top()));
    draw(visual);
    draw(visual);
    inside(scroll.bounds(), bounds(visual, "books-head-2"));
    let price = bounds(visual, "books-row-2-630");
    assert!(
        price.top() >= px(70.) && price.bottom() <= px(170.),
        "{price:?}"
    );
    visual.simulate_click(price.center(), Modifiers::none());
    assert_eq!(pressed.take(), Some((2, 630)));
    visual.update(|window, _| window.remove_window());
}

/// An offline warning in the body leaves the ordinary amount beside the core.
#[gpui::test]
fn empty_offline_size_stays_beside_core(cx: &mut TestAppContext) {
    let _locale = crate::test_locale::force("en");
    cx.update(moon_ui::init);
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.),
            app,
        )
    });
    let mut probe = Probe::new(Case::OwnSize);
    let column = &mut probe.books.columns[0];
    column.selected.connected = false;
    column.rows.clear();
    let window = cx.open_window(size(px(840.), px(600.)), |_, _| probe);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    draw(visual);
    let name = bounds(visual, "books-name-2");
    let amount = bounds(visual, "books-suffix-2");
    assert_eq!(amount.left() - name.right(), px(4.));
    visual.update(|window, _| window.remove_window());
}

/// Until the next sample, a detached grid keeps its first price against the header.
/// A 100px body fits five 17px rows and must not expose the sixth as a hit target.
#[gpui::test]
fn exchange_books_detached_resize_keeps_whole_top_anchored_rows(cx: &mut TestAppContext) {
    let _locale = crate::test_locale::force("en");
    cx.update(moon_ui::init);
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.),
            app,
        )
    });
    for (kind, first, last, clipped) in [
        (
            moon_core::config::BookKind::Ladder,
            "books-row-2-644",
            "books-row-2-640",
            "books-row-2-639",
        ),
        (
            moon_core::config::BookKind::Bars,
            "books-depth-row-2-644",
            "books-depth-row-2-640",
            "books-depth-row-2-639",
        ),
    ] {
        let pressed = Rc::new(Cell::new(None));
        let window = cx.open_window(size(px(680.), px(600.)), |_, cx| {
            use gpui::AppContext;
            let mut probe = Probe::with_controls(680., true, UiThemeMode::Light, cx);
            probe.books = BooksViewModel::routed_fixture(14);
            probe.pressed = pressed.clone();
            probe.selector = Some((cx.new(|_| Some(kind)), UiThemeMode::Light, 680.));
            probe
        });
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        draw(visual);
        let top = bounds(visual, "books-head-2").bottom();
        let x = bounds(visual, first).center().x;
        visual.simulate_resize(size(px(680.), top + px(108.)));
        visual.simulate_mouse_down(
            point(x, top + px(97.)),
            gpui::MouseButton::Left,
            Modifiers::none(),
        );
        assert_eq!(pressed.take(), None, "clipped price on first frame");
        visual.simulate_mouse_up(
            point(x, top + px(97.)),
            gpui::MouseButton::Left,
            Modifiers::none(),
        );
        draw(visual);
        let bottom = bounds(visual, "books-col-2").bottom();
        assert_eq!(bottom - top, px(100.));
        assert_eq!(bounds(visual, first).top(), top);
        let last = bounds(visual, last);
        assert_eq!(bottom - last.bottom(), px(15.));
        assert!(visual.debug_bounds(clipped).is_none());
        visual.simulate_click(last.center(), Modifiers::default());
        assert_eq!(pressed.take(), Some((2, 640)));
        visual.simulate_click(
            point(last.center().x, bottom - px(3.)),
            Modifiers::default(),
        );
        assert_eq!(pressed.take(), None);
        visual.update(|window, _| window.remove_window());
    }
}

/// A tall dock should show depth on both sides all the way from header to scrollbar.
#[test]
fn routed_book_fills_a_tall_dock_on_both_sides() {
    crate::test_support::fixtures::on_visual_stack(check_routed_book);
}

/// Exercise the native view with enough stack for a cold dictionary on Windows.
fn check_routed_book() {
    let _guard = crate::test_locale::force("en");
    let mut cx = TestAppContext::single();
    cx.update(moon_ui::init);
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0),
            app,
        )
    });
    let probe = cx.update(|app| Probe::routed(app));
    let scroll = probe.scroll.clone();
    let window = cx.open_window(size(px(420.0), px(TALL_HEIGHT)), |_, _| probe);
    let visual = &mut VisualTestContext::from_window(window.into(), &cx);
    draw(visual);
    let top = bounds(visual, "books-head-2").bottom();
    let bottom = bounds(visual, "books-col-2").bottom();
    assert_eq!(visual.update(|_, cx| view::half_rows(&scroll, cx)), 27);
    assert_eq!(bottom, px(TALL_HEIGHT - 8.0));
    let ask = visual.debug_bounds("books-value-2-633");
    let bid = visual.debug_bounds("books-value-2-629");
    assert!(ask.is_some() && bid.is_some(), "ask {ask:?}, bid {bid:?}");
    assert_eq!(
        bounds(visual, "books-mid-2").origin.y,
        bounds(visual, "books-row-2-629").origin.y
    );
    for (row, value, edge) in [
        ("books-row-2-657", "books-value-2-657", top),
        ("books-row-2-603", "books-value-2-603", bottom - px(17.0)),
    ] {
        assert_eq!(bounds(visual, row).origin.y, edge);
        inside(bounds(visual, row), bounds(visual, value));
    }
    visual.simulate_resize(size(px(420.0), px(240.0)));
    draw(visual);
    let half_rows = visual.update(|_, cx| view::half_rows(&scroll, cx));
    let resized = BooksViewModel::routed_fixture(half_rows);
    assert_eq!(resized.grid.expect("short ladder").rows(), 626..=634);
    visual.update(|window, _| window.remove_window());
    cx.quit();
}

/// Pointer and keyboard toggle the same persisted choice in both directions.
fn check_switch(cx: &mut TestAppContext, mode: UiThemeMode, width: f32) {
    use gpui::AppContext;
    use moon_core::config::BookKind;
    let mut probe = cx.update(|app| Probe::routed(app));
    let style = cx.new(|_| None);
    probe.selector = Some((style.clone(), mode, width));
    let window = cx.open_window(size(px(width), px(HEIGHT + 20.)), |_, _| probe);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    draw(visual);
    let toggle = bounds(visual, "books-switch");
    assert!(toggle.right() <= px(width) && toggle.bottom() <= bounds(visual, "books-root").top());
    assert!(visual.debug_bounds("books-depth-2").is_none());
    visual.update(|window, app| window.focus_next(app));
    for (key, expected) in [("enter", BookKind::Bars), ("space", BookKind::Ladder)] {
        draw(visual);
        visual.simulate_keystrokes(key);
        visual.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse(key).expect("key"),
        });
        draw(visual);
        assert_eq!(visual.update(|_, app| *style.read(app)), Some(expected));
    }
    visual.simulate_click(toggle.center(), Modifiers::default());
    draw(visual);
    assert_eq!(
        visual.update(|_, app| *style.read(app)),
        Some(BookKind::Bars)
    );
    let saved =
        super::ExchangeBooksPanel::saved_state("GROUP_A", visual.update(|_, app| *style.read(app)));
    assert_eq!(
        super::ExchangeBooksPanel::initial_kind(Some(&saved.info), &[], "GROUP_A"),
        Some(BookKind::Bars)
    );
    if width > 112. {
        bounds(visual, "books-depth-2");
        assert!(visual.debug_bounds("books-value-2-633").is_none());
    }
    visual.simulate_click(toggle.center(), Modifiers::default());
    draw(visual);
    assert_eq!(
        visual.update(|_, app| *style.read(app)),
        Some(BookKind::Ladder)
    );
    if width > 112. {
        bounds(visual, "books-value-2-633");
        assert!(visual.debug_bounds("books-depth-2").is_none());
    }
    visual.update(|window, _| window.remove_window());
}

/// A style change must not consume any plot height or push the chooser off the header.
#[gpui::test]
fn live5_books_style_is_in_the_header(cx: &mut TestAppContext) {
    use gpui::AppContext;
    let _locale = crate::test_locale::force("ru");
    cx.update(moon_ui::init);
    let win = cx.open_window(size(px(398.), px(420.)), |_, cx| {
        Host(cx.new(|cx| Probe::with_controls(396., false, UiThemeMode::Light, cx)))
    });
    let visual = &mut VisualTestContext::from_window(win.into(), cx);
    draw(visual);
    let gear = bounds(visual, "book-gear");
    let toggle = bounds(visual, "books-switch");
    assert!(toggle.right() <= gear.left() && toggle.center().y == gear.center().y);
    let gap = bounds(visual, "books-strip").top() - bounds(visual, "book-dock:tab-host:0").bottom();
    assert!((px(0.)..=px(4.)).contains(&gap), "{gap:?}");
    visual.update(|window, _| window.remove_window());
}

/// The tab host is unshrinkable, but its parent clips it before the overflow trigger.
#[gpui::test]
fn live5_books_tab_has_room_for_its_text(cx: &mut TestAppContext) {
    use gpui::AppContext;
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.),
            app,
        )
    });
    for language in Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        for width in [
            super::ExchangeBooksPanel::MIN_WIDTH,
            256.,
            284.,
            360.,
            398.,
            420.,
            580.,
        ] {
            let win = cx.open_window(size(px(width), px(420.)), |_, cx| {
                Host(cx.new(|cx| {
                    let mut probe = Probe::with_controls(width - 2., false, UiThemeMode::Light, cx);
                    probe.books.pair = "XALPHA-USDT".into();
                    probe.books.size = Some(2500.);
                    probe
                }))
            });
            let visual = &mut VisualTestContext::from_window(win.into(), cx);
            draw(visual);
            let host = bounds(visual, "book-dock:tab-host:0");
            let first = visual
                .debug_bounds("books-pair")
                .unwrap_or_else(|| bounds(visual, "books-switch"));
            let label = visual.update(|_, app| header::tab_name(width - 2., app));
            if language.code() == "ru" || width >= 398. {
                assert_eq!(label.as_ref(), t!("dock.tab.exchange_books").as_ref());
            }
            let label = label.to_uppercase();
            let advance = visual.update(|window, _| {
                let run = gpui::TextRun {
                    len: label.len(),
                    font: gpui::Font {
                        weight: gpui::FontWeight::SEMIBOLD,
                        ..gpui::font(design::mono())
                    },
                    ..Default::default()
                };
                f32::from(
                    window
                        .text_system()
                        .shape_line(label.clone().into(), px(13.), &[run], None)
                        .width,
                )
            });
            // Eight pixels of inset at each end, a 20px trigger and two 4px gaps.
            let visible = host.right().min(first.left() - px(28.)) - host.left();
            assert!(
                visible + px(1.) >= px(advance + 16.),
                "{label} @ {width}: {advance} {host:?} {first:?}"
            );
            visual.update(|window, _| window.remove_window());
        }
    }
}

/// The active tab must not disappear behind the overflow trigger at the factory width.
#[gpui::test]
fn live4_book_title_precedes_market_extras(cx: &mut TestAppContext) {
    use gpui::AppContext;
    let _locale = crate::test_locale::force("ru");
    cx.update(moon_ui::init);
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.),
            app,
        )
    });
    for width in [398., 420.] {
        let win = cx.open_window(size(px(width), px(420.)), |_, cx| {
            Host(cx.new(|cx| {
                let mut probe = Probe::with_controls(width - 2., false, UiThemeMode::Light, cx);
                probe.books.pair = "SYMBOL-USDT".into();
                probe.books.size = Some(2500.);
                probe
            }))
        });
        let visual = &mut VisualTestContext::from_window(win.into(), cx);
        draw(visual);
        let title = bounds(visual, "book-dock:tab-host:0");
        let gear = bounds(visual, "book-gear");
        let first = visual.debug_bounds("books-pair").unwrap_or(gear);
        assert!(
            title.right() + px(20.) <= first.left(),
            "{width} {title:?} {first:?}"
        );
        visual.update(|window, _| window.remove_window());
    }
}

/// A single toolbar row must leave the entire body available to the book strip.
fn check_controls(cx: &mut TestAppContext, mode: UiThemeMode, width: f32, detached: bool) {
    let win = cx.open_window(size(px(width), px(420.)), |_, cx| {
        use gpui::AppContext;
        Host(cx.new(|cx| {
            Probe::with_controls(
                if detached { width } else { width - 2. },
                detached,
                mode,
                cx,
            )
        }))
    });
    let visual = &mut VisualTestContext::from_window(win.into(), cx);
    draw(visual);
    let strip = bounds(visual, "books-strip");
    let left = bounds(visual, "books-switch");
    let gear = bounds(visual, "book-gear");
    assert!(
        left.left() >= px(0.) && left.right() <= gear.left() && gear.right() <= px(width),
        "{width} {detached} {mode:?} {left:?} {gear:?}"
    );
    assert_eq!(left.center().y, gear.center().y);
    assert!(strip.top() >= gear.bottom() && strip.top() - gear.bottom() < px(10.));
    if !detached {
        // Two trailing Xs controls and their gaps must remain inside the host.
        assert!(gear.right() + px(48.) <= px(width), "{width} {gear:?}");
        assert_eq!(strip.size.width, px(width - 2.));
    }
    if detached {
        assert!(gear.left() - left.right() <= px(10.));
        assert_eq!(
            bounds(visual, "books-row-2-644").top(),
            bounds(visual, "books-head-2").bottom()
        );
    }
    if let Some(pair) = visual.debug_bounds("books-pair") {
        assert!(pair.left() >= px(0.) && pair.right() <= left.left());
        if let Some(order) = visual.debug_bounds("books-order-size") {
            assert!(pair.right() <= order.left() || pair.bottom() <= order.top());
            if pair.bottom() > order.top() {
                let dot = bounds(visual, "books-separator");
                assert!(pair.right() <= dot.left() && dot.right() <= order.left());
            }
            assert!(order.right() <= left.left() || order.bottom() <= left.top());
        }
    }
    let columns = ["books-col-2", "books-col-3", "books-col-4"].map(|id| bounds(visual, id));
    for col in columns {
        let share = strip.size.width / if width == 420. { 3. } else { 1. };
        assert!((col.size.width - share).abs() <= px(1.));
    }
    assert_eq!(columns[0].left(), strip.left());
    assert_eq!(columns[0].right(), columns[1].left());
    assert_eq!(columns[1].right(), columns[2].left());
    assert_eq!(
        columns[if width == 420. { 2 } else { 0 }].right(),
        strip.right()
    );
    visual.update(|window, _| window.remove_window());
}

/// A price-like prefix is worse than no label. Check both the constrained absence and the
/// natural rendered width of a full amount in real dock and detached headers at 200%.
#[test]
fn preset_look_books_order_amount_is_whole_or_absent() {
    use gpui::AppContext as _;
    crate::test_support::fixtures::on_visual_stack(|| {
        crate::test_locale::warm();
        let mut cx = TestAppContext::single();
        cx.update(moon_ui::init);
        let mode = UiThemeMode::Obsidian;
        for language in Language::ALL {
            let _guard = crate::test_locale::force(language.code());
            for detached in [false, true] {
                let mut visible = Vec::new();
                for width in [190., 320., 460., 900.] {
                    let win = cx.open_window(size(px(width * 2.), px(840.)), |window, cx| {
                        MoonTheme::set_window_config(
                            window,
                            Some(crate::startup::moon_theme_config_for_presentation(mode, 2.)),
                            cx,
                        );
                        Host(cx.new(|c| {
                            let mut probe = Probe::with_controls(
                                if detached { width } else { width - 2. },
                                detached,
                                mode,
                                c,
                            );
                            probe.books.pair = "SYMBOL-USDT".into();
                            probe.books.size = Some(250.);
                            probe
                        }))
                    });
                    let v = &mut VisualTestContext::from_window(win.into(), &cx);
                    draw(v);
                    assert_eq!(v.update(|w, _| w.content_zoom()), 2.);
                    let amount = v.debug_bounds("books-order-size");
                    visible.push(amount.is_some());
                    if let Some(amount) = amount {
                        let short = t!("exchange_books.order", size = "250").to_string();
                        let full = t!("exchange_books.order", size = view::order_size(Some(250.)))
                            .to_string();
                        let expected = if width == 900. { &full } else { &short };
                        let measured = v.update(|_, c| {
                            design::ui_text_width_zoomed(
                                c,
                                expected,
                                design::BODY_TEXT - 4.,
                                400.,
                                true,
                            )
                        });
                        assert!(
                            amount.size.width.as_f32() + 0.5 >= measured,
                            "{expected} in {amount:?}"
                        );
                        inside(bounds(v, "books-market"), amount);
                        assert!(amount.right() <= bounds(v, "books-switch").left());
                    }
                    v.update(|w, _| w.remove_window());
                }
                assert_eq!(visible.first(), Some(&false));
                assert_eq!(visible.last(), Some(&true));
            }
        }
        cx.quit();
    });
}

/// The dictionary and both presentation themes must be installed before any localized frame.
fn run_layout() {
    crate::test_locale::warm();
    let mut cx = TestAppContext::single();
    cx.update(moon_ui::init);
    for mode in [
        UiThemeMode::Light,
        UiThemeMode::Dark,
        UiThemeMode::Graphite,
        UiThemeMode::Obsidian,
        UiThemeMode::LightExperimental,
        UiThemeMode::DarkExperimental,
    ] {
        cx.update(|app| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(mode, 1.0),
                app,
            )
        });
        for language in Language::ALL {
            let _guard = crate::test_locale::force(language.code());
            let order = t!("exchange_books.order", size = "250 USDT").to_string();
            let width = TWO_BOOKS;
            for width in [super::ExchangeBooksPanel::MIN_WIDTH, 420.] {
                check_controls(&mut cx, mode, width, false);
            }
            check_controls(&mut cx, mode, 420., true);
            check_switch(&mut cx, mode, 112.);
            check_switch(&mut cx, mode, width);
            check_wide_columns(&mut cx);
            if !matches!(mode, UiThemeMode::Light | UiThemeMode::Dark) {
                continue;
            }
            for case in CASES {
                check_case(&mut cx, case, width, &order);
            }
            check_wide_price(&mut cx);
            check_long_override(&mut cx);
            check_result_header(&mut cx);
            check_view_only_header(&mut cx);
        }
    }
    cx.quit();
}

/// Moving the market header into the scroller or replacing fixed rows with wrapping lines
/// would misalign a click and its price. Exercise the real render path in every mockup state.
#[test]
fn books_fit_two_columns_and_scroll_in_every_locale() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(run_layout)
        .expect("layout thread")
        .join()
        .expect("books layout");
    #[cfg(windows)]
    snapshot::capture_if_requested();
}
