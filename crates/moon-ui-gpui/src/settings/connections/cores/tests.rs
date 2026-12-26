//! The Cores page: list tags, selection, the card's writers, delete only through the dialog, and
//! the layout sweep over the list, the card and the empty state.

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, ScrollHandle, StatefulInteractiveElement, Styled, Window, div, px,
};
use moon_core::config::{
    AppConfig, FeedFlags, Secret, ServerConfig, TotalMode, TransportVersion, WorkspaceMembership,
};
use moon_ui::{MoonColorPickerState, MoonInputState};

use super::super::entries::{
    CoreDot, CoreListRow, CoresModel, ExBlock, GroupBlock, reselect, valid_selection,
};
use super::super::local::LocalCard;
use super::super::page::set_core_group;
use super::super::table::{FEED_TOTAL, feed_count, feed_set, set_core_active, set_for_station};
use super::{CARD_LABEL_W, LIST_SHARE};
use super::{
    CardInputs, CoreAct, CoreAction, CoreCard, ListParts, card_min_w, core_card, cores_empty,
    cores_layout, cores_list, cores_split, deletes, feeds_partial, plain_dot,
};
use crate::backend::key_change::{KeyNotice, KeyTone};
use crate::settings::layout_probe::{ProbeSpec, Probed, sweep};
use moon_core::local_core::State;

/// Synthetic core config.
fn server(name: &str, group: &str) -> ServerConfig {
    ServerConfig {
        id: 1,
        uid: 1,
        name: name.to_string(),
        active: true,
        feed: FeedFlags::default(),
        key: Secret::new(""),
        replacement_key: None,
        endpoint_override: String::new(),
        endpoint_to_station: false,
        group: group.to_string(),
        market: "BTCUSDT".to_string(),
        color: [1, 2, 3],
        synthetic: false,
        chart_bundle: String::new(),
        default_alert_strategy: 0,
        own_trade_config: false,
        strat_slots: None,
        manual_strategy: None,
        trade: None,
        transport: None,
        workspace_membership: WorkspaceMembership::default(),
        total_mode: TotalMode::default(),
    }
}

#[test]
fn the_feed_card_counts_only_effective_switches() {
    let mut feed = FeedFlags::default();
    let before = feed_count(&feed);
    feed.balance = !feed.balance;
    assert_eq!(feed_count(&feed), before);
    feed.arb = !feed.arb;
    assert_eq!(feed_count(&feed), before);
    feed_set(&mut feed, usize::from(FEED_TOTAL - 1), false);
    assert!(!feed.log_delivery);
    assert_eq!(feed_count(&feed), before - 1);
}

/// Catches the amber tag missing on a core that drops a data kind, or shown on one that receives
/// everything. Log delivery counts alongside the local filters.
#[test]
fn the_feeds_tag_shows_only_for_partial_subscriptions() {
    let mut feed = FeedFlags {
        log_delivery: true,
        ..Default::default()
    };
    assert_eq!(feed_count(&feed), FEED_TOTAL);
    assert!(!feeds_partial(feed_count(&feed)));
    feed.log_delivery = false;
    assert_eq!(feed_count(&feed), FEED_TOTAL - 1);
    assert!(
        feeds_partial(feed_count(&feed)),
        "log_delivery off is partial"
    );
    feed.log_delivery = true;
    feed_set(&mut feed, 0, false);
    assert!(feeds_partial(feed_count(&feed)), "a filter off is partial");
}

/// Catches a selection that names a deleted row or a stale key after the rows were rebuilt: the
/// same core keeps the selection, a deleted one hands it to the core that took its place, and a
/// render never keeps a key no row has.
#[test]
fn the_selection_always_names_an_existing_core() {
    let keys = [10, 11, 12];
    // Deleting the selected middle row selects the one that moved into its place.
    assert_eq!(reselect(Some(1), Some(1), &keys[..2]), Some(11));
    // Deleting the selected last row selects the new last.
    assert_eq!(reselect(Some(2), Some(2), &keys[..2]), Some(11));
    // Deleting a row above the selection keeps the same core.
    assert_eq!(reselect(Some(2), Some(0), &[20, 21]), Some(21));
    // A rebuild without deletion keeps the index.
    assert_eq!(reselect(Some(1), None, &[30, 31, 32]), Some(31));
    // Nothing selected falls back to the first row; no rows, no selection.
    assert_eq!(reselect(None, None, &keys), Some(10));
    assert_eq!(reselect(Some(0), Some(0), &[]), None);
    assert_eq!(valid_selection(Some(99), &keys), Some(10));
    assert_eq!(valid_selection(Some(12), &keys), Some(12));
    assert_eq!(valid_selection(Some(12), &[]), None);
}

/// Catches a delete that skips the confirmation: the card's button only asks, and only the
/// dialog's confirm deletes.
#[test]
fn only_the_dialog_confirm_deletes_a_core() {
    assert_eq!(deletes(&CoreAction::AskDelete), None);
    assert_eq!(deletes(&CoreAction::DeleteConfirmed(3)), Some(3));
    assert_eq!(deletes(&CoreAction::Select(3)), None);
}

/// Catches the card's "и для станции" box and the table's cloud glyph drifting onto different
/// fields, and the card's switch not writing `ServerConfig.active`.
#[test]
fn the_card_writes_the_same_fields_as_the_table() {
    let mut s = server("ALPHA", "default");
    assert!(set_for_station(&mut s, true));
    assert!(s.endpoint_to_station);
    assert!(!set_for_station(&mut s, true), "no change, no notify");
    assert!(set_for_station(&mut s, false));
    assert!(!s.endpoint_to_station);

    assert!(set_core_active(&mut s, false));
    assert!(!s.active);
    assert!(set_core_active(&mut s, true));
    assert!(s.active);
}

/// Catches a group change that leaves no group row for the new name.
#[test]
fn moving_a_core_creates_its_group_row() {
    let mut config = AppConfig::headless(vec![server("ALPHA", "default")]);
    assert!(set_core_group(&mut config, 0, " Scalp "));
    assert_eq!(config.servers[0].group, "Scalp");
    assert!(config.groups.iter().any(|g| g.name == "Scalp"));
    assert!(
        !set_core_group(&mut config, 0, "  "),
        "an empty name moves nothing"
    );
    assert!(!set_core_group(&mut config, 5, "x"), "no such core");
}

/// #1061: the group menu's blank row is the unnamed group that cores stored before a name was
/// required. Choosing it must move the core there; otherwise a new core stays in `default` and
/// opens a second window beside the old ones.
#[test]
fn the_blank_group_row_joins_the_unnamed_group() {
    let mut config = AppConfig::headless(vec![server("OLD", ""), server("NEW", "default")]);
    assert!(
        set_core_group(&mut config, 1, ""),
        "the blank row moved nothing"
    );
    assert_eq!(config.servers[1].group, "");
    assert_eq!(config.servers[0].group, "", "the old core was renamed");
    assert!(
        !set_core_group(&mut config, 1, " "),
        "already in the unnamed group, nothing to move"
    );
}

/// A probe host drawing the Cores page body at the probe's body width.
struct Host {
    scroll: ScrollHandle,
    width: f32,
    build: Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>,
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = (self.build)(window, cx);
        div()
            .w(px(self.width))
            .h_full()
            .debug_selector(|| "probe-body".into())
            .child(
                div()
                    .id("probe-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(div().w_full().flex_none().child(content)),
            )
    }
}

impl Probed for Host {
    fn scroll(&self) -> Option<ScrollHandle> {
        Some(self.scroll.clone())
    }
}

/// Synthetic list row.
fn row(key: u64, name: &str, addr: &str, feeds_on: u8, dot: CoreDot) -> CoreListRow {
    CoreListRow {
        row_key: key,
        uid: key,
        draft_index: key as usize,
        core_id: key as _,
        name: name.to_string(),
        addr: addr.to_string(),
        group: String::new(),
        link: String::new(),
        feeds_on,
        active: dot != CoreDot::Off,
        dot,
        compact: false,
    }
}

/// `row` in a group with a chart link.
fn linked(r: CoreListRow, group: &str, link: &str) -> CoreListRow {
    CoreListRow {
        group: group.to_string(),
        link: link.to_string(),
        ..r
    }
}

/// A 30-character core name, the longest the list is built for.
const LONG_NAME: &str = "CORE_A ~ EX-X / SUB 07 / EXTRA";

/// Three groups, eight cores, one with a key the core rejected, one with a 30-character name.
fn model() -> CoresModel {
    let ex = |caption: &str, rows| ExBlock {
        caption: caption.to_string(),
        rows,
    };
    CoresModel {
        groups: vec![
            GroupBlock {
                name: "default".into(),
                active: true,
                icon: 0,
                exchanges: vec![
                    ex(
                        "Binance Futures",
                        vec![
                            linked(
                                row(
                                    0,
                                    "ALPHA ~ EX-X / SUB 07",
                                    "10.0.4.17:3100",
                                    FEED_TOTAL,
                                    CoreDot::Ok,
                                ),
                                "default",
                                "a-chart-link-name-too-long-for-its-column",
                            ),
                            row(
                                1,
                                "ALPHA ~ EX-X / SUB 08",
                                "10.0.4.18:3100",
                                FEED_TOTAL,
                                CoreDot::Ok,
                            ),
                            row(
                                2,
                                "ORION ~ EX-X / SUB 21",
                                "10.0.4.21:3100",
                                FEED_TOTAL - 2,
                                CoreDot::Wait,
                            ),
                        ],
                    ),
                    ex(
                        "Bybit Futures",
                        vec![row(
                            3,
                            "VEGA ~ F-BB / SUB 13",
                            "10.0.5.13:3100",
                            FEED_TOTAL,
                            CoreDot::Bad,
                        )],
                    ),
                ],
            },
            GroupBlock {
                name: "Scalp".into(),
                active: true,
                icon: 0,
                exchanges: vec![ex(
                    "Binance Futures",
                    vec![
                        linked(
                            row(
                                4,
                                "LYRA ~ EX-X / SUB 30",
                                "10.0.6.30:3100",
                                FEED_TOTAL,
                                CoreDot::Ok,
                            ),
                            "Scalp",
                            "BTC-main",
                        ),
                        row(
                            5,
                            "LYRA ~ EX-X / SUB 31",
                            "10.0.6.31:3100",
                            FEED_TOTAL - 1,
                            CoreDot::Off,
                        ),
                        linked(
                            row(7, LONG_NAME, "203.0.113.7:3100", FEED_TOTAL, CoreDot::Ok),
                            "Scalp",
                            "ETH",
                        ),
                    ],
                )],
            },
            GroupBlock {
                name: "Night shift with a long name".into(),
                active: false,
                icon: 0,
                exchanges: vec![ex(
                    "Not identified",
                    vec![row(
                        6,
                        "DRACO ~ S-OK / SUB 02",
                        "",
                        FEED_TOTAL,
                        CoreDot::Unknown,
                    )],
                )],
            },
        ],
        selected: Some(3),
    }
}

/// The rejected-key core's card, every disclosure unfolded.
fn card() -> CoreCard {
    CoreCard {
        draft_index: 3,
        uid: 3,
        name: "VEGA ~ F-BB / SUB 13".into(),
        active: true,
        key_bad: true,
        key_blocked: None,
        // The widest state: an outcome with its reason and every button the notice can carry.
        key_notice: Some(KeyNotice {
            tone: KeyTone::Warn,
            title: rust_i18n::t!("key_change.undecided").to_string(),
            why: rust_i18n::t!("key_change.undecided_why").to_string(),
            to_station: true,
            over: true,
        }),
        addr_note: Some("Address duplicates core ALPHA".into()),
        addr_invalid: false,
        has_override: true,
        for_station: false,
        group: "default".into(),
        groups: vec!["default".into(), "Scalp".into()],
        feeds: [true, true, true, true, true, true, false],
        log_ignored: true,
        proto: Some(TransportVersion::ALL[0]),
        preset: WorkspaceMembership::default(),
        total: TotalMode::default(),
        compact: None,
        // The longest thing the card can say of a core on this computer.
        local: Some(LocalCard {
            seen: Some(Err(
                rust_i18n::t!("local_core.error.out_of_reach").to_string()
            )),
            busy: None,
        }),
    }
}

/// Input states the card binds.
struct Inputs {
    name: Entity<MoonInputState>,
    key: Entity<MoonInputState>,
    address: Entity<MoonInputState>,
    bundle: Entity<MoonInputState>,
    color: Entity<MoonColorPickerState>,
}

fn inputs(window: &mut Window, cx: &mut App) -> Inputs {
    let field = |text: &str, window: &mut Window, cx: &mut App| {
        let text = text.to_string();
        cx.new(|cx| MoonInputState::new(window, cx).default_value(text))
    };
    Inputs {
        name: field("VEGA ~ F-BB / SUB 13", window, cx),
        key: field("synthetic-key", window, cx),
        address: field("10.0.5.13:3100", window, cx),
        bundle: field("", window, cx),
        color: crate::controls::color_picker::shared_color_state([180, 83, 9], window, cx),
    }
}

/// The page body as the live page builds it, from the synthetic model.
fn body(window: &mut Window, cx: &mut App, fields: &Inputs) -> AnyElement {
    body_with_status(
        window,
        cx,
        fields,
        moon_remote::core_new::CoreState::LoginError,
    )
}

/// Draw the production card with a server-reported status, including Ready with a stale reason.
fn body_with_status(
    window: &mut Window,
    cx: &mut App,
    fields: &Inputs,
    state: moon_remote::core_new::CoreState,
) -> AnyElement {
    body_with_card(window, cx, fields, &card(), state)
}

/// Draw the production page around `shown`, the card as the page would build it.
fn body_with_card(
    window: &mut Window,
    cx: &mut App,
    fields: &Inputs,
    shown: &CoreCard,
    state: moon_remote::core_new::CoreState,
) -> AnyElement {
    let size = window.viewport_size();
    let (width, height) = (f32::from(size.width), f32::from(size.height));
    let narrow = crate::settings::nav::nav_hidden(width, cx);
    let content_w = crate::settings::layout_probe::body_box((width, height), cx).0;
    let layout = cores_layout(
        narrow,
        content_w,
        card_min_w(cx),
        crate::design::ui_value(cx, 1.0),
    );
    let act: CoreAct = Rc::new(|_, _, _| {});
    let dot = |r: &CoreListRow, cx: &App| plain_dot(r.dot, cx);
    let icon = |_: &GroupBlock, _: &App| div().w(px(16.0)).h(px(16.0)).into_any_element();
    let parts = ListParts {
        dot: &dot,
        icon: &icon,
    };
    let model = model();
    let list = cores_list(&model, &parts, &act, cx);
    let open = |_: &'static str| true;
    let card = core_card(
        shown,
        &CardInputs {
            name: &fields.name,
            key: &fields.key,
            address: &fields.address,
            bundle: &fields.bundle,
            color: &fields.color,
        },
        plain_dot(CoreDot::Bad, cx),
        Some(&crate::backend::core_cmds::CoreFacts {
            target: "203.0.113.7".into(),
            port: 3302,
            located: None,
            status: Some(moon_remote::core_new::CoreStatus {
                state,
                exchange: "EX-XX".into(),
                exchange_name: "CORE_A".into(),
                has_api_keys: true,
                login_error: "429 Too Many Requests".into(),
                moonproto_enabled: true,
                moonproto_listening: true,
                moonproto_error: String::new(),
                moonproto_port: 3302,
                emulator: None,
            }),
            info: None,
            log: None,
            key: None,
            exchanges: None,
            phases: Default::default(),
            checked_at: None,
            retry_elapsed: None,
            retarget_recovery: false,
            exchange_attempt: 0,
            exchange_switched: None,
            day_log: Default::default(),
            stream_port: None,
        }),
        &open,
        &act,
        cx,
    );
    cores_split(list, Some(card), layout, cx)
}

/// The list, the rejected-key card with both disclosures unfolded, and the empty state stay
/// inside the body, keep list and card apart, wrap their prose uncut and keep the card's footer
/// reachable, in every language at the default and the minimum window.
#[gpui::test]
fn the_cores_page_fits_the_body(cx: &mut gpui::TestAppContext) {
    sweep(
        cx,
        |window, cx: &mut Context<Host>, (width, _)| {
            let fields = inputs(window, cx);
            Host {
                scroll: ScrollHandle::new(),
                width,
                build: Rc::new(move |window, cx| {
                    let act: CoreAct = Rc::new(|_, _, _| {});
                    let add = div().w(px(120.0)).h(px(24.0)).into_any_element();
                    gpui::div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(body(window, cx, &fields))
                        .child(cores_empty(&act, add, cx))
                        .into_any_element()
                }),
            }
        },
        |_| ProbeSpec {
            container: "probe-body",
            inside: vec![
                "cores-list".into(),
                "core-card".into(),
                "core-card-foot".into(),
                "core-card-login-error".into(),
                "core-card-login-retry".into(),
                "core-card-key-row-hint".into(),
                // The widest card row: a card narrower than its controls pushes these out.
                "core-card-key".into(),
                "core-card-paste".into(),
                "core-card-key-change".into(),
                "core-card-key-notice".into(),
                "core-card-key-station".into(),
                "core-card-key-dismiss".into(),
                "cores-empty".into(),
            ],
            // The list's scroll box, not the list: below the breakpoint the list scrolls inside
            // its capped box and its far rows are clipped, not overlapping.
            no_overlap: vec![vec![
                "cores-list-box".into(),
                "core-card".into(),
                "cores-empty".into(),
            ]],
            wraps: vec![(
                "cores-empty-body".into(),
                rust_i18n::t!("conn.empty.body").to_string(),
            )],
            last: Some("cores-empty".into()),
            ..Default::default()
        },
    );
    sweep(
        cx,
        |window, cx: &mut Context<Host>, (width, _)| {
            let fields = inputs(window, cx);
            Host {
                scroll: ScrollHandle::new(),
                width,
                build: Rc::new(move |window, cx| body(window, cx, &fields)),
            }
        },
        |_| ProbeSpec {
            container: "core-card",
            inside: vec![
                "core-card-login-error".into(),
                "core-card-login-retry".into(),
            ],
            wraps: vec![
                (
                    "core-card-login-title".into(),
                    rust_i18n::t!("core_cmds.banner.title").to_string(),
                ),
                (
                    "core-card-login-reason".into(),
                    rust_i18n::t!("core_cmds.banner.reason", reason = "429 Too Many Requests")
                        .to_string(),
                ),
            ],
            ..Default::default()
        },
    );
}

/// Catches the bad-key notice returning as a banner above the fields (issue #1342): an unreadable
/// key flips while the key is typed, and the Key field and its Paste button must keep their place
/// whether the card says so or not, in every language at every swept window size.
#[gpui::test]
fn the_key_field_stays_put_when_the_key_turns_unreadable(cx: &mut gpui::TestAppContext) {
    use crate::settings::layout_probe::{AnchorSpec, SIZES, sweep_anchors};
    sweep_anchors(
        cx,
        &SIZES,
        |window, cx: &mut Context<Host>, (width, _), key_bad| {
            let fields = inputs(window, cx);
            Host {
                scroll: ScrollHandle::new(),
                width,
                build: Rc::new(move |window, cx| {
                    let shown = CoreCard { key_bad, ..card() };
                    body_with_card(
                        window,
                        cx,
                        &fields,
                        &shown,
                        moon_remote::core_new::CoreState::Ready,
                    )
                }),
            }
        },
        &AnchorSpec {
            marker: None,
            anchors: vec!["core-card-key", "core-card-paste"],
        },
    );
}

/// The state of a core on this computer stays on one line beside its button. In a wrapping row it
/// once shrank to a letter wide and pushed the button under the next field.
#[gpui::test]
fn a_local_core_state_keeps_its_line(cx: &mut gpui::TestAppContext) {
    cx.update(moon_ui::init);
    for language in moon_core::config::Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        for state in [State::Stopped, State::NotListening, State::Listening] {
            let handle = cx.open_window(gpui::size(px(460.0), px(900.0)), |window, cx| {
                let fields = inputs(window, cx);
                Host {
                    scroll: ScrollHandle::new(),
                    width: 460.0,
                    build: Rc::new(move |window, cx| {
                        let shown = CoreCard {
                            local: Some(LocalCard {
                                seen: Some(Ok(state)),
                                busy: None,
                            }),
                            ..card()
                        };
                        let ready = moon_remote::core_new::CoreState::Ready;
                        body_with_card(window, cx, &fields, &shown, ready)
                    }),
                }
            });
            let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
            visual.update(|window, cx| {
                let _ = window.draw(cx);
            });
            let text = visual.debug_bounds("core-card-local-state").unwrap();
            assert!(
                text.size.width > text.size.height,
                "{language:?}/{state:?}: {text:?}"
            );
        }
    }
}

/// A cached error reason must not keep the red banner visible after the status becomes Ready.
#[gpui::test]
fn ready_core_has_no_login_error_banner(cx: &mut gpui::TestAppContext) {
    cx.update(moon_ui::init);
    let _locale = crate::test_locale::force("en");
    let handle = cx.open_window(gpui::size(px(860.0), px(620.0)), |window, cx| {
        let fields = inputs(window, cx);
        Host {
            scroll: ScrollHandle::new(),
            width: 860.0,
            build: Rc::new(move |window, cx| {
                body_with_status(window, cx, &fields, moon_remote::core_new::CoreState::Ready)
            }),
        }
    });
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(visual.debug_bounds("core-card").is_some());
    assert!(visual.debug_bounds("core-card-login-error").is_none());
    // An open disclosure must yield to a key or address error, never stack two notes.
    for id in ["core-card-key-row", "core-card-addr-row"] {
        let hint = crate::settings::layout_probe::leak(format!("{id}-hint"));
        let help = crate::settings::layout_probe::leak(format!("{id}-more-text"));
        assert!(visual.debug_bounds(hint).is_some());
        assert!(visual.debug_bounds(help).is_none());
    }
    assert!(visual.debug_bounds("core-card-login-retry").is_none());
}

/// Catches the mockup's split regressing in a wide window: the list squeezed to a narrow column
/// that truncates every address, or the card's fields pinned to the far right with a hole after
/// the label. The list takes [`LIST_SHARE`] of the content, each address shows in full, and the
/// key field starts right after the card's label column.
#[gpui::test]
fn a_wide_cores_page_follows_the_mockup_split(cx: &mut gpui::TestAppContext) {
    cx.update(moon_ui::init);
    let _locale = crate::test_locale::force("ru");
    let size = (1600.0_f32, 900.0_f32);
    let window = cx.open_window(gpui::size(px(size.0), px(size.1)), |window, cx| {
        let (width, _) = crate::settings::layout_probe::body_box(size, cx);
        let fields = inputs(window, cx);
        Host {
            scroll: ScrollHandle::new(),
            width,
            build: Rc::new(move |window, cx| body(window, cx, &fields)),
        }
    });
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    for _ in 0..3 {
        visual.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }
    let get = |visual: &mut gpui::VisualTestContext, sel: &'static str| {
        visual
            .debug_bounds(sel)
            .unwrap_or_else(|| panic!("{sel} was not laid out"))
    };
    let body_w = f32::from(get(&mut visual, "probe-body").size.width);
    let list_w = f32::from(get(&mut visual, "cores-list-box").size.width);
    assert!(
        (list_w - body_w * LIST_SHARE).abs() < 1.0,
        "list {list_w} of {body_w}"
    );

    for key in [1_u64, 2, 3] {
        let sel = crate::settings::layout_probe::leak(format!("cores-addr-{key}"));
        let addr = get(&mut visual, sel);
        let text = model()
            .groups
            .iter()
            .flat_map(|g| g.exchanges.iter())
            .flat_map(|e| e.rows.iter())
            .find(|r| r.row_key == key)
            .map(|r| r.addr.clone())
            .expect("synthetic row");
        let need = visual.update(|_, cx| crate::design::mono_body_text_width(cx, &text, 400.0));
        assert!(
            f32::from(addr.size.width) + 0.5 >= need,
            "address {key} is cut: {} < {need}",
            f32::from(addr.size.width)
        );
    }

    let card = get(&mut visual, "core-card");
    let key = get(&mut visual, "core-card-key");
    // Card padding 14, label column, row gap 16, plus a pixel of border.
    let lead = visual.update(|_, cx| crate::design::ui_value(cx, 14.0 + CARD_LABEL_W + 16.0)) + 2.0;
    let offset = f32::from(key.origin.x - card.origin.x);
    assert!(offset <= lead, "key field starts {offset} px into the card");
}

/// Opening field help must not stack it with a permanent caption or show a navigation
/// path. A short group explanation still belongs under the field and fits on one line
/// whenever the measured text fits the control column.
#[gpui::test]
fn core_fields_show_one_short_note_only_on_demand(cx: &mut gpui::TestAppContext) {
    use crate::settings::layout_probe::{SIZES, body_box, leak};
    cx.update(moon_ui::init);
    for language in moon_core::config::Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        for size in SIZES.into_iter().chain([(1600.0, 900.0)]) {
            let window = cx.open_window(gpui::size(px(size.0), px(size.1)), |window, cx| {
                let (width, _) = body_box(size, cx);
                let fields = inputs(window, cx);
                Host {
                    scroll: ScrollHandle::new(),
                    width,
                    build: Rc::new(move |window, cx| {
                        let shown = CoreCard {
                            key_bad: false,
                            addr_note: None,
                            ..card()
                        };
                        let act: CoreAct = Rc::new(|_, _, _| {});
                        let field = || div().w_full().h(px(24.0)).into_any_element();
                        moon_ui::v_flex()
                            .w_full()
                            .child(super::select_rows(field(), field(), true, &act, cx))
                            .child(body_with_card(
                                window,
                                cx,
                                &fields,
                                &shown,
                                moon_remote::core_new::CoreState::Ready,
                            ))
                            .into_any_element()
                    }),
                }
            });
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            for _ in 0..3 {
                visual.update(|window, cx| {
                    let _ = window.draw(cx);
                });
            }
            let at = format!("{} at {}x{}", language.code(), size.0, size.1);
            for (id, key) in [
                ("conn-market-src", "conn.market_src.more"),
                ("core-card-key-row", "conn.tip.key"),
                ("core-card-addr-row", "conn.card.addr_more"),
                ("core-card-group", "conn.tip.group"),
                ("core-card-bundle", "conn.tip.bundle"),
                ("core-card-proto", "conn.tip.proto"),
                ("core-card-preset-row", "conn.tip.preset"),
                ("core-card-total", "conn.tip.total"),
            ] {
                assert!(
                    visual
                        .debug_bounds(leak(format!("{id}-more-text")))
                        .is_some(),
                    "{id} ({at})"
                );
                assert!(
                    visual.debug_bounds(leak(format!("{id}-hint"))).is_none(),
                    "{id} ({at})"
                );
                assert!(!rust_i18n::t!(key).contains('→'), "{key} ({at})");
            }
            for id in ["conn-core-sort", "core-card-color"] {
                assert!(
                    visual.debug_bounds(leak(format!("{id}-label"))).is_some(),
                    "{at}"
                );
                assert!(
                    visual.debug_bounds(leak(format!("{id}-hint"))).is_none(),
                    "{at}"
                );
            }
            assert!(!rust_i18n::t!("conn.tip.reports").contains('→'), "{at}");
            assert!(!crate::settings::Tab::Cores.desc().contains('→'), "{at}");
            let label = visual
                .debug_bounds(leak("core-card-group-label".into()))
                .unwrap_or_else(|| panic!("group label was not laid out ({at})"));
            let hint = visual
                .debug_bounds(leak("core-card-group-more-text".into()))
                .unwrap_or_else(|| panic!("group hint was not laid out ({at})"));
            assert!(
                hint.origin.x >= label.right(),
                "the group hint starts under the label column ({at})"
            );
            let text = rust_i18n::t!("conn.tip.group").to_string();
            let (text_w, line) = visual.update(|_, cx| {
                (
                    crate::design::ui_caption_text_width(cx, &text, 400.0),
                    f32::from(crate::design::line_px(cx, 12.0)),
                )
            });
            let box_w = f32::from(hint.size.width);
            if text_w <= box_w {
                assert!(
                    f32::from(hint.size.height) < 2.0 * line,
                    "the group hint wraps although it fits {box_w} px: {} tall ({at})",
                    f32::from(hint.size.height)
                );
            }
        }
    }
}

/// Catches the list's columns colliding: a long core name pushing the group, chart-link and
/// address cells aside, a cell spilling over its neighbour or out of the list, or a column caption
/// clipped — in every language, at every swept size and at a default and a wide window.
///
/// Breaks on: the name cell losing `min_w_0`/`flex_1` (the 30-character name then shoves the
/// columns right), a caption wider than its measured column, or the list too narrow for the
/// fixed columns beside the card.
#[gpui::test]
fn the_core_list_columns_fit_without_overlap(cx: &mut gpui::TestAppContext) {
    use crate::settings::layout_probe::{SIZES, body_box, leak};
    cx.update(moon_ui::init);
    for language in moon_core::config::Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        for size in SIZES.into_iter().chain([(1280.0, 800.0), (1600.0, 900.0)]) {
            let window = cx.open_window(gpui::size(px(size.0), px(size.1)), |window, cx| {
                let (width, _) = body_box(size, cx);
                let fields = inputs(window, cx);
                Host {
                    scroll: ScrollHandle::new(),
                    width,
                    build: Rc::new(move |window, cx| body(window, cx, &fields)),
                }
            });
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            for _ in 0..3 {
                visual.update(|window, cx| {
                    let _ = window.draw(cx);
                });
            }
            let at = format!("{} at {}x{}", language.code(), size.0, size.1);
            let get = |visual: &mut gpui::VisualTestContext, sel: String| {
                visual
                    .debug_bounds(leak(sel.clone()))
                    .unwrap_or_else(|| panic!("{sel} was not laid out ({at})"))
            };
            let list = get(&mut visual, "cores-list".into());
            for key in [0_u64, 4, 7] {
                let cells = [
                    get(&mut visual, format!("cores-name-{key}")),
                    get(&mut visual, format!("cores-cell-group-{key}")),
                    get(&mut visual, format!("cores-cell-link-{key}")),
                    get(&mut visual, format!("cores-addr-{key}")),
                ];
                for pair in cells.windows(2) {
                    assert!(
                        pair[0].right() <= pair[1].origin.x,
                        "row {key}: a cell overlaps the next one ({at})"
                    );
                }
                for cell in &cells {
                    assert!(
                        cell.origin.x >= list.origin.x && cell.right() <= list.right(),
                        "row {key}: a cell leaves the list ({at})"
                    );
                    assert!(
                        f32::from(cell.size.width) > 0.0,
                        "row {key}: a cell collapsed ({at})"
                    );
                }
            }
            let long = get(&mut visual, "cores-name-7".into());
            let short = get(&mut visual, "cores-name-4".into());
            assert!(
                (long.right() - short.right()).abs() < px(0.5),
                "the 30-character name pushes the columns ({at})"
            );
            let group = get(&mut visual, "cores-cell-group-7".into());
            let head = get(&mut visual, "cores-head-group".into());
            assert!(
                (head.origin.x - group.origin.x).abs() < px(0.5),
                "the group caption is not over its column ({at})"
            );
            for (sel, key, col) in [
                ("cores-head-name", "conn.list.col_name", None),
                (
                    "cores-head-group",
                    "conn.list.col_group",
                    Some("cores-cell-group-7"),
                ),
                (
                    "cores-head-link",
                    "conn.list.col_link",
                    Some("cores-cell-link-7"),
                ),
                (
                    "cores-head-addr",
                    "conn.list.col_addr",
                    Some("cores-addr-7"),
                ),
            ] {
                let caption = get(&mut visual, sel.into());
                let text = rust_i18n::t!(key).to_string();
                let need = visual.update(|_, cx| {
                    crate::design::ui_text_width_zoomed(cx, &text, super::HEAD_TEXT, 400.0, false)
                });
                assert!(
                    f32::from(caption.size.width) + 0.5 >= need,
                    "caption {sel} is cut ({at})"
                );
                if let Some(col) = col {
                    let cell = get(&mut visual, col.into());
                    assert!(
                        caption.right() <= cell.right() + px(0.5),
                        "caption {sel} is wider than its column ({at})"
                    );
                }
            }
        }
    }
}

/// Reverting the card's field column to a literal width must fail: every accounting choice,
/// every language, both font steps, shows whole at the column's width.
#[gpui::test]
fn accounting_choices_show_whole_in_the_field_column(cx: &mut gpui::TestAppContext) {
    use moon_ui::{MoonButtonSize, MoonDropdown};

    crate::controls::trigger_fit::probe::every_locale(
        cx,
        |_, cx| {
            let mut col = div().flex().flex_col();
            for (ix, m) in TotalMode::ALL.into_iter().enumerate() {
                let w = super::field_col_w(cx);
                col = col.child(
                    div()
                        .flex_none()
                        .debug_selector(move || format!("total-{ix}"))
                        .child(
                            MoonDropdown::new(gpui::SharedString::from(format!(
                                "probe-total-{ix}"
                            )))
                            .label(super::total_label(m))
                            .trigger_caret(true)
                            .trigger_size(MoonButtonSize::density(cx))
                            .fit_trigger_width(w, w),
                        ),
                );
            }
            col.into_any_element()
        },
        |frame| {
            for (ix, m) in TotalMode::ALL.into_iter().enumerate() {
                frame.assert_holds(&format!("total-{ix}"), &super::total_label(m));
            }
        },
    );
}

/// A Windows core on this computer is a service without a window and takes the Compact switch from
/// nowhere: its card offers none. A core elsewhere says nothing of its system and keeps it.
/// Mutation: drop the filter, and the button that only earns a refusal comes back.
#[test]
fn a_windows_core_on_this_computer_offers_no_compact_switch() {
    let switch = Some(super::CompactSwitch {
        on: false,
        supported: true,
    });
    assert_eq!(super::compact_offered(switch, false), switch);
    let here = super::compact_offered(switch, true);
    if cfg!(windows) {
        assert_eq!(here, None);
    } else {
        assert_eq!(here, switch);
    }
}
