//! Static action-authority regressions for group-owned chart panels.

mod window_look;

use std::rc::Rc;

use super::settings_sig::ChartSettingsSig;
use moon_core::{
    config::{ChartGraphicsCfg, ChartLabelsCfg, ChartTheme, OrdersStyleSet},
    market::CandleViewCfg,
};

impl super::ChartPanel {
    /// Inspect the unheld pulse fed to the engine by its numbered stack.
    pub(crate) fn transient_arrival(&self) -> Option<(std::time::Instant, [f32; 4])> {
        self.chart.transient_arrival()
    }

    /// Let the stack test verify the actual retained stroke after the tab has been drawn.
    pub(crate) fn held_arrival(&self) -> Option<(std::time::Instant, [f32; 4])> {
        self.chart.held_arrival()
    }

    /// Draw an alert-capable line exactly under the simulated cursor so a plain
    /// chart press, including the production hit test, owns the selection.
    pub(crate) fn add_line_at_cursor(&self, cx: &gpui::App) -> u64 {
        use moon_core::figures::{DrawStyle, Figure, FigureKind, Proj as _, tools::HLine};
        let pos = self.input.cursor.expect("chart cursor");
        let pane = self.chart_gesture_pane_at(pos).expect("chart space");
        let (core, market) = self.fig_pane_key(pane).unwrap();
        let price = self
            .pane_map(pane)
            .expect("published chart")
            .node_at(pos)
            .price;
        self.backend.read(cx).figures.borrow_mut().add(
            core,
            &market,
            Figure::new(
                FigureKind::HLine(HLine { price }),
                DrawStyle::default(),
                crate::test_support::fixtures::EPOCH_MS as f64,
            ),
        )
    }

    /// Drive the same CPU preparation that a presentable GPU surface requests.
    pub(crate) fn frame_price(&mut self) -> Option<f64> {
        let _ = self.chart.prepare_frame_for_tests(gpui::GpuFrameInfo {
            now: std::time::Instant::now(),
            bounds: gpui::Bounds {
                origin: gpui::point(gpui::px(0.), gpui::px(0.)),
                size: gpui::size(gpui::px(860.), gpui::px(500.)),
            },
            scale_factor: 1.,
            content_zoom: 1.,
            presentable: true,
        });
        self.chart.last_price()
    }

    /// Observe the panel-local toggle independently of the session command recorder.
    pub(crate) fn eye_for(&self, core: u64, market: &str, cx: &gpui::App) -> bool {
        self.auto_figures_shown(
            self.backend
                .read(cx)
                .layout
                .auto_figures_for(self.default_kind),
            &(core, market.into()),
        )
    }

    /// Render the live history badges without needing a GPU chart or a locked database.
    pub(crate) fn history_badges(failed: bool) -> gpui::AnyElement {
        use super::report_trades::ReportTradesStatus as Status;
        use gpui::{IntoElement, ParentElement, Styled};
        use moon_core::db::FailKind;
        let states = if failed {
            [
                Status::Failed(FailKind::Busy),
                Status::Failed(FailKind::ReplicaAccessDenied),
            ]
        } else {
            [Status::Loading, Status::NotReady]
        };
        moon_ui::v_flex()
            .items_start()
            .children(states.into_iter().filter_map(Status::badge))
            .into_any_element()
    }

    /// How the last press this chart received counts for its trading gestures: `Some(0)` is one it
    /// refused, `None` means that no press reached it.
    pub(crate) fn last_press_count(&self) -> Option<usize> {
        self.click_series.last_count()
    }
}

/// Removing a dispatch-time `workspace_action_allows_core` guard from `trade.rs`, `render.rs`, or
/// `render_input.rs` must fail: a stale chart could trade or navigate a core other than the Auto
/// rail selection.
#[test]
fn every_chart_command_and_navigation_path_revalidates_auto_authority() {
    let trade = include_str!("trade.rs");
    for command in [
        "manual chart order blocked",
        "chart start-cross cancel",
        "hotkey cancel hovered order failed",
        "hotkey split hovered order failed",
        "manual chart move line:",
    ] {
        let command_at = trade
            .find(command)
            .unwrap_or_else(|| panic!("missing chart action marker: {command}"));
        let prefix = &trade[..command_at];
        assert!(
            prefix
                .rfind("workspace_action_allows_core")
                .is_some_and(|guard_at| command_at - guard_at < 2_500),
            "{command} must follow a nearby live workspace-authority guard"
        );
    }
    let menu = trade
        .split("pub(super) fn try_open_order_menu(")
        .nth(1)
        .and_then(|tail| tail.split("pub fn cancel_hovered_order(").next())
        .expect("chart order-menu producer must remain present");
    assert!(
        menu.find("workspace_action_allowed").unwrap()
            < menu
                .find("workspace_group: self.workspace_group.clone()")
                .unwrap(),
        "the chart menu must validate before carrying group authority into delayed callbacks"
    );

    // The market buttons are placed where the caption layout reserved room for them, so their
    // callback fires a frame after the rectangle was published — and the rail guard has to hold on
    // that path just the same. It is the LAST gate: the rail can have moved to another core between
    // the frame that laid the button out and the press.
    let actions = include_str!("market_actions.rs");
    let dispatch = actions
        .split("fn dispatch_market_action(")
        .nth(1)
        .expect("chart market-action dispatch must remain present");
    let guard = dispatch
        .find("workspace_action_allows_core(group, core)")
        .expect("the dispatch must revalidate the workspace rail");
    for command in ["cancel_market_buys", "toggle_panic_sell", "set_temp_ban"] {
        assert!(
            guard
                < dispatch
                    .find(command)
                    .unwrap_or_else(|| panic!("{command} must be dispatched from one place")),
            "{command} must revalidate the workspace rail before dispatch"
        );
    }

    let input = include_str!("render_input.rs");
    let navigation = input
        .split("if let Some((core, market)) = this.input.pending_to_main.take()")
        .nth(1)
        .and_then(|tail| tail.split("if input_changed || opened_to_main").next())
        .expect("AddToChart-to-Main navigation callback must remain present");
    assert!(
        navigation.find("workspace_action_allows_core").unwrap()
            < navigation.find("open_on_main").unwrap(),
        "old chart navigation must not bypass the Auto rail"
    );
}

/// Removing the group argument from `main_stack.rs` or `add_stack.rs` must fail: chart callbacks
/// would become explicitly unscoped and the live guards above would always allow stale cores.
#[test]
fn chart_stacks_pass_their_workspace_group_into_every_panel() {
    let main = include_str!("../../chart_tabs/main_stack/open.rs");
    let add = include_str!("../../chart_tabs/add_stack.rs");
    assert!(main.contains(
        "ChartPanel::new_main(\n                backend,\n                Some(workspace_group),"
    ));
    // Matched without the argument list's layout: the call has since grown a parameter and been
    // wrapped, and pinning its formatting would make this test fail on `cargo fmt` rather than on
    // the thing it guards — the group travelling into the panel.
    assert!(add.contains("ChartPanel::new_addto("));
    let call = add
        .split("ChartPanel::new_addto(")
        .nth(1)
        .expect("the AddToChart panel constructor must remain present");
    let args = call.split(')').next().unwrap_or_default();
    assert!(
        args.contains("workspace_group"),
        "AddToChart panels must be constructed with their workspace group: {args:?}"
    );
}

/// Signature equality must compare report-axis revisions and global book widths.
///
/// Dropping that comparison leaves an idle chart asleep after a core's clock offset is measured,
/// so its closed-trade arrows continue to use stale timestamps until an unrelated repaint.
/// The book width rides in the effective chart graphics: comparing that struct is what wakes a
/// quiet chart whose kind default was widened from another window.
#[test]
fn chart_settings_signature_changes_when_the_report_axis_changes() {
    let identity = ChartSettingsSig {
        presentation: Default::default(),
        theme: ChartTheme::default(),
        orders: OrdersStyleSet::default(),
        follow: false,
        live_scope: moon_core::config::LiveScope::default(),
        live_resume_gen: 0,
        chart_graphics: ChartGraphicsCfg::default(),
        candle_view: CandleViewCfg::default(),
        chart_labels: Rc::new(ChartLabelsCfg::default()),
        report_axis_rev: 0,
    };
    let offset = ChartSettingsSig {
        report_axis_rev: 1,
        ..identity.clone()
    };

    assert!(
        identity != offset,
        "a newly measured core offset must wake an idle chart"
    );
    let wider_book = ChartSettingsSig {
        chart_graphics: ChartGraphicsCfg {
            book_width_px: 340.0,
            ..ChartGraphicsCfg::default()
        },
        ..identity.clone()
    };
    assert!(
        identity != wider_book,
        "a book width edit must wake an idle chart"
    );
}

/// Pins the ORDER the three mouse-down handlers offer a press to their layers.
///
/// The order IS the behaviour: whoever is asked first takes the press, and every "my gesture
/// stopped working" report on this chart traces back to a layer that moved. Nothing else records
/// it — not a type, not a test — so a refactor that regroups these blocks changes what a click
/// does with a green build.
///
/// Plausible breakage: lifting the figure-delete gesture above `try_fig_click` would let a
/// left-bound delete eat the modifier press that draws and grabs figures.
#[test]
fn mouse_down_handlers_offer_a_press_to_their_layers_in_a_fixed_order() {
    let input = include_str!("render_input.rs");
    let handler = |name: &str| {
        input
            .split(&format!("pub(super) fn {name}("))
            .nth(1)
            .unwrap_or_else(|| panic!("missing handler: {name}"))
            .split("\npub(super) fn ")
            .next()
            .expect("handler body")
            .to_string()
    };
    // Each list is the layers of ONE handler, in the order that handler must ask them.
    for (name, layers) in [
        (
            "mouse_down_left",
            vec![
                "try_toggle_strategy_filters",
                "try_open_filter_line",
                "try_open_arb_venue",
                // Before figures and trading: the tool in hand owns the press over the plot, and a
                // mark begun on an order line must not move the order.
                "try_start_cut",
                "try_fig_click",
                "fig_delete_press",
                "try_action_click",
                "try_place_order_click",
                "try_move_orders_click",
                "try_cancel_order_click",
                "grab_order_line",
                // Last: it takes only a press that would otherwise have panned, so a Shift press
                // on an order line still grabs it and a key half on Shift still fires.
                "try_start_ruler",
            ],
        ),
        (
            "mouse_down_right",
            vec![
                "try_open_arb_venue",
                "try_open_volume_menu",
                "fig_delete_press",
                "try_action_click",
                "try_open_figure_menu",
                "try_move_orders_click",
                "try_open_order_menu",
                // Last, under both menus — and left out of this list until 10.09.2026, which is how
                // the settings page came to caption a working right-button placement gesture "the
                // right button places no orders".
                "try_place_order_click",
            ],
        ),
        (
            "mouse_down_middle",
            vec![
                "fig_delete_press",
                "try_action_click",
                "try_place_order_click",
                "try_move_orders_click",
                "sync_x_scale_window",
            ],
        ),
        (
            "mouse_down_side",
            vec![
                "fig_delete_press",
                "try_action_click",
                "try_place_order_click",
                "try_move_orders_click",
            ],
        ),
    ] {
        let body = handler(name);
        let mut at = 0usize;
        for layer in layers {
            let found = body[at..]
                .find(layer)
                .unwrap_or_else(|| panic!("{name} no longer offers the press to {layer}"));
            at += found + layer.len();
        }
    }
}

#[test]
fn hidden_axis_notify_stays_off_until_a_visible_change_clears_the_floor() {
    use std::time::{Duration, Instant};

    let now = Instant::now();
    let floor = Duration::from_millis(250);
    let aged = now.checked_sub(floor).expect("floor fits in the clock");
    let change = |visible, last, sig: Option<u64>| {
        super::chart_axis_change(visible, 1, last, now, floor, || sig.expect("early read"))
    };
    assert_eq!(change(false, None, None), None);
    assert_eq!(change(true, None, Some(2)), Some(2));
    assert_eq!(change(true, None, Some(1)), None);
    assert_eq!(change(true, Some(now), None), None);
    assert_eq!(change(true, Some(aged), Some(2)), Some(2));
}
