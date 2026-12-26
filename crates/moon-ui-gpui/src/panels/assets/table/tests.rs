//! Regression tests for Assets table columns, wallet selection, and Market Sell scope checks.

// Explicit imports, NOT `use super::*`: the parent re-exports `gpui::*`, which carries its
// own `test` and shadows the built-in attribute — `#[test]` then expands recursively.
use super::{
    AssetsScope, assets_columns, market_sell_core_is_authorized, resolve_bottom_wallet_core,
};
use crate::panels::assets::balances::CoreAgg;
use crate::panels::assets::columns::AssetCol;
use moon_core::config::TotalMode;
use moon_core::session::{BalanceState, CoreId};

/// A deleted cached core must yield to the first listed core, while a filtered-out Classic pick
/// remains authoritative. Restoring the unconditional cached-key read would keep the header and
/// refresh action on a dead core; checking only listed aggregates would mislabel retained wallets.
#[test]
fn wallet_core_falls_back_when_the_remembered_core_is_gone() {
    let listed = [core_agg(2), core_agg(3)];
    let scope = vec![
        (1, "Retained".to_string()),
        (2, "First listed".to_string()),
        (3, "Other".to_string()),
    ];

    assert_eq!(
        resolve_bottom_wallet_core(Some(1), &listed, &scope),
        Some(1),
        "a known Classic core stays selected even when its row is filtered out"
    );

    let after_removal = &scope[1..];
    assert_eq!(
        resolve_bottom_wallet_core(Some(1), &listed, after_removal),
        Some(2),
        "once core 1 is gone, the first listed core takes over"
    );
    assert_eq!(
        resolve_bottom_wallet_core(Some(9), &listed, &scope),
        Some(2),
        "a cached id absent from both lookups is not a known core"
    );
    assert_eq!(resolve_bottom_wallet_core(None, &listed, &scope), Some(2));
    assert_eq!(resolve_bottom_wallet_core(Some(1), &[], &[]), None);
}

/// A fixed name beside the idle mark used to cut the last digits off the amount.
#[gpui::test]
fn roster_keeps_wallet_amount_whole(cx: &mut gpui::TestAppContext) {
    use super::AssetsView;
    use crate::design;
    use gpui::{IntoElement, Styled, px};
    use moon_ui::MoonPalette;
    for (width, length, suffix) in [(240.0, 25, "12"), (240.0, 36, "32"), (420.0, 36, "12")] {
        let layout = std::rc::Rc::new(std::cell::RefCell::new(gpui::TextLayout::default()));
        let painted = layout.clone();
        crate::controls::trigger_fit::probe::at_width(
            cx,
            width,
            move |_, app| {
                let mut agg = core_agg(1);
                agg.name = format!("CORE_{}{suffix}", "X".repeat(length - 7));
                agg.state = BalanceState::Live;
                agg.free = 1234.56;
                agg.total = 7890.12;
                let p = MoonPalette::active(app);
                let sizes = AssetsView::roster_widths_for(
                    std::iter::once((&agg, Some("XALPHA 275.81".into()))),
                    app,
                );
                let marker =
                    AssetsView::idle_label(1, "XALPHA 275.81".into(), "tip".into(), p, app);
                let name = gpui::StyledText::new(agg.name.clone());
                painted.replace(name.layout().clone());
                let scale = design::font_scale(app);
                let anchor = sizes.visible_base(super::roster_width::MIN_BASE_W, scale);
                assert!((anchor * scale - f32::from(sizes.minimum)).abs() < 0.1);
                let moved = super::roster_width::dragged(anchor, 10.0, 11.0, scale).expect("drag");
                assert!((moved * scale - f32::from(sizes.minimum) - 1.0).abs() < 0.1);
                AssetsView::roster_line(&agg, name, Some(marker), p, app)
                    .min_w(sizes.minimum)
                    .font_family(design::mono())
                    .text_size(design::t_body(app))
                    .into_any_element()
            },
            |frame| {
                let name = frame.bounds("asset-roster-name");
                let shown = layout.borrow().text();
                assert!(
                    shown.starts_with('C') && shown.ends_with(suffix),
                    "{} {shown}",
                    frame.at
                );
                let mark = frame.bounds("asset-roster-idle");
                let tail = frame.measure(|app| design::mono_body_text_width(app, "0000…00", 400.0));
                assert!(name.size.width + px(0.5) >= px(tail), "{}", frame.at);
                let needed = frame
                    .measure(|app| design::mono_caption_text_width(app, "XALPHA 275.81", 400.0));
                assert!(mark.size.width + px(0.5) >= px(needed), "{}", frame.at);
                assert!(name.right() <= mark.origin.x);
                let figure = frame.bounds("asset-roster-figure");
                assert!(mark.right() <= figure.origin.x);
                frame.assert_inside("asset-roster-figure", "asset-roster-line");
                frame.assert_inside("asset-roster-idle", "asset-roster-line");
            },
        );
    }
}

/// A wide roster must leave the selected wallet usable even in a narrow dock.
#[gpui::test]
fn roster_wraps_before_wallets_disappear(cx: &mut gpui::TestAppContext) {
    use gpui::{IntoElement, ParentElement, Styled, div, px};
    for width in [460.0, 1000.0] {
        crate::controls::trigger_fit::probe::at_width(
            cx,
            width,
            |_, app| {
                let pane = || div().absolute().size_full().into_any_element();
                moon_ui::v_flex()
                    .w_full()
                    .h(px(220.0))
                    .child(super::wallet_panes(pane(), pane(), 355.4, px(380.0), app))
                    .into_any_element()
            },
            |frame| {
                let left = frame.bounds("asset-roster-pane");
                let right = frame.bounds("asset-wallet-pane");
                assert!(right.size.width >= px(180.0) && right.right() <= px(width + 0.5));
                assert!(left.size.height >= px(100.0) && right.size.height >= px(100.0));
                if width < 500.0 {
                    assert!(left.bottom() <= right.origin.y);
                } else {
                    assert!(left.right() <= right.origin.x);
                }
            },
        );
    }
}

/// Build the minimal aggregate needed to exercise wallet-core resolution.
fn core_agg(id: CoreId) -> CoreAgg {
    CoreAgg {
        id,
        name: format!("Core {id}"),
        free: 0.0,
        total: 0.0,
        state: BalanceState::Awaiting,
        reading: Default::default(),
        merge: None,
        mode: TotalMode::Auto,
    }
}

/// Pins `.no_grow()` on the actions column of
/// `panels/assets/table.rs::assets_columns`. The plausible edit: someone adds or reorders a
/// column and rewrites the builder without carrying the call over. The title-less
/// button column would rejoin the auto-width pool, claim a share of every viewport wider than
/// the column sum, and visibly push coin/qty/value apart again — the spread this pins shut.
#[test]
fn the_title_less_actions_column_never_stretches() {
    let _locale = crate::test_locale::force("en");
    let columns = assets_columns(&AssetCol::ALL);
    let actions = columns
        .iter()
        .find(|c| c.key == "actions")
        .expect("the Assets table must offer an actions column");

    assert!(
        actions.no_grow,
        "the actions column holds two fixed-width buttons and no title, so it must stay out \
         of the auto-width pool"
    );
    assert!(
        actions.title.is_empty(),
        "the button column carries no header caption; its name exists only in the field selector"
    );
}

/// A bare ticker width loses the SELL mark and order count even in the full-width dock.
#[gpui::test]
fn dock_assets_coin_holds_icon_sale_and_order_count(cx: &mut gpui::TestAppContext) {
    use crate::controls::trigger_fit::probe;
    probe::at_width(
        cx,
        2131.0,
        |_, app| crate::panels::common::tests::dock_table(assets_columns(&AssetCol::ALL), app),
        |frame| {
            let width = frame.bounds("moon-table-cell-0-1-content").size.width;
            let need = frame.measure(|app| {
                14.0 + 3.0 * 4.0
                    + crate::design::mono_body_text_width(app, "XALPHA", 500.0)
                    + crate::design::mono_caption_text_width(app, "SELL12", 600.0)
            });
            assert!(
                f32::from(width) >= need,
                "{width:?} < {need} at {}",
                frame.at
            );
            frame.assert_inside("moon-table-cell-0-6", "dock-table");
        },
    );
}

/// Sale status is a ticker mark. Only table selection may tint the whole row.
#[test]
fn dock_assets_sales_do_not_select_rows() {
    let source = include_str!("../table.rs");
    let row = source
        .split_once("fn assets_row(")
        .unwrap()
        .1
        .split_once("fn pnl_cell(")
        .unwrap()
        .0;
    assert!(!row.contains(".selected("));
    assert!(source.contains(".when(on_sale,") && source.contains("MoonText::new(\"SELL\")"));
}

/// Keep the transfer target visible without a tutorial, and leave unavailable actions blank.
#[test]
fn dock_assets_wallet_header_and_missing_action_are_quiet() {
    let _locale = crate::test_locale::force("ru");
    let source = include_str!("../table.rs");
    let unavailable = source
        .split_once("fn actions_cell(")
        .unwrap()
        .1
        .split_once("let core = e.core")
        .unwrap()
        .0;
    assert!(!unavailable.contains(".child(\"–\")"));
    assert!(!source.contains(".child(t!(\"assets.wallets_hint\")"));
    assert_eq!(rust_i18n::t!("assets.wallets"), "Кошельки");
}

/// The table renders exactly the chosen fields, in canonical order, with nothing appended.
///
/// The plausible edit: restoring the old unconditional `push` of the action column after it became
/// a selectable field. The row builder emits one cell per VISIBLE field, so an extra column would
/// leave the table with more columns than cells.
#[test]
fn the_columns_follow_the_selected_fields_exactly() {
    let _locale = crate::test_locale::force("en");
    let columns = assets_columns(&[AssetCol::Coin, AssetCol::Pnl]);
    let keys: Vec<&str> = columns.iter().map(|c| c.key.as_ref()).collect();
    assert_eq!(keys, vec!["coin", "pnl"]);
}

/// `table.rs:market_sell_core_is_authorized` must reject a group dialog after navigation removes
/// its captured core, while the explicitly global Assets window keeps its prior authority.
///
/// Mutation: treat every confirmation as global or test only whether the current scope is nonempty.
/// The stale dialog could then sell on core 7 while Auto shows core 9.
#[test]
fn stale_market_sell_dialog_cannot_target_the_previous_auto_core() {
    let group = AssetsScope::Group("desk".to_string());
    let global = AssetsScope::All;

    assert!(market_sell_core_is_authorized(&group, Some(&[7]), 7));
    assert!(!market_sell_core_is_authorized(&group, Some(&[9]), 7));
    assert!(!market_sell_core_is_authorized(&group, None, 7));
    assert!(market_sell_core_is_authorized(&global, None, 7));
}

/// The Market Sell Yes callback must re-read and validate effective scope before either command.
///
/// Mutation: bypass the helper in the dialog callback. The pure decision test remains green, but
/// this wiring assertion reddens before a stale confirmation can submit the sell.
#[test]
fn market_sell_yes_revalidates_scope_before_dispatch() {
    let source = include_str!("../table.rs");
    let callback = source
        .split_once("MoonButton::new(\"assets-msell-yes\")")
        .expect("Market Sell Yes callback must exist")
        .1;
    let scope_read = callback
        .find("let effective_scope = this.effective_scope(b);")
        .expect("Yes must re-read current effective scope");
    let authority = callback
        .find("market_sell_core_is_authorized(")
        .expect("Yes must validate the captured core");
    // Matched WITHOUT the `b.session` prefix: rustfmt breaks a deeply indented call across lines,
    // and this test pins dispatch ORDER, not the receiver's formatting.
    let position = callback
        .find(".market_sell_position(")
        .expect("position sell command must remain reachable");
    let token = callback
        .find(".market_sell_token(")
        .expect("token sell command must remain reachable");

    assert!(scope_read < authority && authority < position && authority < token);
}

/// A spot sale must send a live price it read at dispatch, never a zero and never the rendered one.
///
/// Mutation: go back to `price=0`, or carry `e.row.price` into the confirmation. The zero is what
/// made the core invent `quantity=499.99999` for a 0.005 BTC holding, and a wallet-derived row
/// prices in USDT rather than in the market's quote (2026-09-03).
#[test]
fn a_spot_market_sell_reads_a_live_price_before_dispatch() {
    let source = include_str!("../table.rs");
    let callback = source
        .split_once("MoonButton::new(\"assets-msell-yes\")")
        .expect("Market Sell Yes callback must exist")
        .1;
    let live = callback
        .find("super::spot_order::live_price(")
        .expect("Yes must re-read the live quote price");
    let token = callback
        .find(".market_sell_token(")
        .expect("token sell command must remain reachable");

    assert!(live < token, "the live price must be read before dispatch");
    let call = &callback[token..];
    assert!(
        call.contains("qty, price)") || call.contains("qty,\n") && call.contains("price,"),
        "the token sale must carry the held quantity and the freshly read price"
    );
}

/// The Order button is Moonbot's row button, forked on the row the way the exe forks on the
/// engine (#615): a POSITION row dispatches the LIMIT close of the whole position, a SPOT holding
/// opens the order window in SELL mode.
///
/// Mutation A: the stub comes back — a button that logs and sends nothing, which the user reads as
/// "the command does not arrive" and presses again. Mutation B: `market_sell_position` is reused,
/// which fills at market instead of leaving a limit where the price is now. Mutation C: the spot
/// fork is dropped, and a holding without a position sends a close-position command the core has
/// nothing to act on.
#[test]
fn the_order_button_limit_closes_a_position_and_opens_the_sell_window_on_spot() {
    let source = include_str!("../table.rs");
    let button = source
        .split_once("MoonButton::new(order_id)")
        .expect("the Order button must exist")
        .1;
    let handler = button
        .split_once(".on_click(")
        .expect("the Order button must have a click handler")
        .1;
    let handler = handler
        .split_once(".render()")
        .expect("the handler ends before render")
        .0;

    let spot = handler
        .find("if let Some(holding) = spot_qty {")
        .expect("the spot fork must key on the holding quantity");
    let window = handler
        .find("super::spot_order::open_spot_order(")
        .expect("a spot holding opens the sell window");
    let close = handler
        .find("limit_close(b, core, &market)")
        .expect("a position sends the limit close of the whole position");
    assert!(
        spot < window && window < close,
        "the spot fork returns before the position command"
    );
    assert!(
        !handler.contains("market_sell_position") && !handler.contains("(stub)"),
        "Order is neither the market close nor a placeholder"
    );
    assert!(
        handler.contains("push_notification("),
        "the position press must answer with a toast; the order itself lands in another panel"
    );
}

/// Regression target (reported 2026-12-04): the core answers the Order button's close with a new
/// limit whose stop-loss is OFF, so a position that had a stop lost it until it closed. The stop is
/// queued BEFORE the close goes out — queued after, the core's new order could already be in the
/// store and be taken for an order that existed before the press — and a close that failed to send
/// takes its queued stops back, or they would wait for an unrelated order.
///
/// Mutation A: the carry call is dropped and the position is left without its stop again.
/// Mutation B: it moves below the close. Mutation C: the close loses this click's stop receipts.
#[test]
fn the_order_button_carries_the_positions_stop_onto_the_cores_close() {
    let source = include_str!("../table.rs");
    let handler = source
        .split_once("fn limit_close(")
        .expect("shared limit close")
        .1;
    let carry = handler
        .find("b.queue_position_stop_carry(core, market)")
        .expect("the position's stop must be queued for the core's new order");
    let close = handler
        .find(".limit_close_position(core, market.to_string(), carried)")
        .expect("a position sends the limit close of the whole position");
    assert!(carry < close, "the stop is queued before the close is sent");
}

/// Dropping `common.rs:refit_on_resize` must fail: see the Orders test of the same name.
#[gpui::test]
fn a_first_start_fits_the_columns_to_the_tab(cx: &mut gpui::TestAppContext) {
    let _locale = crate::test_locale::force("en");
    crate::panels::common::tests::assert_first_start(
        cx,
        assets_columns(&AssetCol::ALL),
        &Default::default(),
        &[1_902.0, 1_552.0, 1_700.0],
    );
}

/// Selling while stopped can restart the whole account even if the sale fails. A running
/// core in passive mode does not undergo this transition.
#[test]
fn sale_warns_before_starting_a_stopped_core() {
    use moon_core::session::CoreRunState;
    let mut run = CoreRunState::default();
    assert!(!super::needs_start_warning(run));
    run.online = true;
    assert!(super::needs_start_warning(run));
    run.started = Some(false);
    run.started_confirmed = true;
    assert!(super::needs_start_warning(run));
    run.started = Some(true);
    run.auto_detect = Some(false);
    assert!(!super::needs_start_warning(run));
}

/// Draw both confirmation paths with a disconnected test backend and no order channel.
#[test]
fn the_restart_warning_fits_above_the_confirm_button() {
    use crate::test_support::fixtures;
    use gpui::{AppContext as _, VisualTestContext, px, size};
    use moon_ui::MoonWindowExt as _;
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::the_restart_warning_fits_above_the_confirm_button"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("ru");
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
                app.update(|cx| {
                    backend.update(cx, |b, _| {
                        let store = b.session.store_mut();
                        store.ensure(7);
                        store.core_mut(7).unwrap().status = moon_core::feed::ConnStatus::Ready;
                    })
                });
                let mut panel = None;
                let window = app.open_window(size(px(820.), px(600.)), |window, cx| {
                    let view = cx.new(|cx| {
                        super::AssetsView::new(
                            backend.clone(),
                            AssetsScope::All,
                            true,
                            false,
                            window,
                            cx,
                        )
                    });
                    panel = Some(view.clone());
                    moon_ui::Root::new(view, window, cx)
                });
                let mut visual = VisualTestContext::from_window(window.into(), &app);
                let view = panel.unwrap();
                for spot in [false, true] {
                    visual.update(|window, cx| {
                        if spot {
                            super::super::spot_order::open_spot_order(
                                view.clone(),
                                7,
                                "COINUSDT".into(),
                                "COIN".into(),
                                super::super::collect::SpotAmount::Wallet(3.0),
                                window,
                                cx,
                            );
                        } else {
                            super::open_market_sell_confirm(
                                view.clone(),
                                7,
                                "COINUSDT".into(),
                                super::Sale::LimitClose,
                                "COIN".into(),
                                window,
                                cx,
                            );
                        }
                    });
                    for _ in 0..3 {
                        visual.update(|window, cx| {
                            window.refresh();
                            let _ = window.draw(cx);
                        });
                        visual.simulate_frame();
                    }
                    let warning = visual
                        .debug_bounds("assets-start-warning")
                        .expect("warning");
                    let actions = visual.debug_bounds("assets-sale-actions").expect("actions");
                    assert!(
                        warning.size.height > px(24.) && warning.bottom() <= actions.top(),
                        "{warning:?} {actions:?}"
                    );
                    assert!(actions.bottom() <= px(600.));
                    visual.update(|window, cx| window.close_dialog(cx));
                }
            })
        },
    );
}
