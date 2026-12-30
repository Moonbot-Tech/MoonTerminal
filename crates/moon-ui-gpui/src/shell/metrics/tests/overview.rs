//! A chart can own the displayed order parameters while the group remains the edit target.

use super::*;
use crate::{controls::toolbar::ToolbarProbe, shell::presets::tests::copies};
use moon_core::feed::ClientSettingsEdit;

/// Dropping the hover in Overview would advertise editable group values for a private order.
#[test]
fn overview_follows_the_hovered_order_without_enabling_a_mismatched_strip() {
    run(
        concat!(
            module_path!(),
            "::overview_follows_the_hovered_order_without_enabling_a_mismatched_strip"
        ),
        |t, v| {
            t.cx.update(|app| app.set_global(ToolbarProbe::default()));
            t.backend.update(&mut t.cx, |b, _| {
                *b.session.store_mut() = fixtures::core_store(2, 0, 0, 0, 0);
                copies::seed_markets(b, 2);
                b.set_order_size_sel(GROUP, 0);
                b.set_order_size_value(GROUP, 0, 100.);
                b.set_core_own_trade(2, true);
                b.manual_mut().set_order_size_value(GROUP, Some(2), 0, 500.);
                assert!(b.manual_mut().edit_group_exit(
                    GROUP,
                    Some(2),
                    ClientSettingsEdit::SetFixedSellPct { slot: 1, pct: 3. },
                ));
                let data = b.session.store_mut().core_mut(2).unwrap();
                data.schema = Some(Default::default());
                let mut row = fixtures::strategy_row(0);
                row.kind_ordinal = crate::backend::MANUAL_STRATEGY_KIND;
                row.fields.push(("SellPrice".into(), "7".into()));
                data.strategies = vec![row];
                assert_eq!(b.set_manual_strat(2, true, 1), 1);
                b.layout
                    .workspace_mode_by_group
                    .insert(GROUP.into(), WorkspaceMode::AutoTrading);
                b.layout.auto_workspace_core_by_group.remove(GROUP);
                assert_eq!(b.active_trade_core(GROUP), Some(1));
                assert_eq!(b.prospective_order_usd(2), Some(500.));
                assert!(b.manual().strategy_owns_sell(2));
            });
            let chart = crate::chart_tabs::tests::pointer_target::detached_root(
                &mut t.cx,
                t.backend.clone(),
                &[(2, "XALPHAUSDT")],
            );
            let mut pointer = VisualTestContext::from_window(chart.into(), &t.cx);
            let centre = pointer.update(|w, _| w.viewport_size().center());
            pointer.simulate_mouse_move(centre, None, Modifiers::none());
            t.backend.read_with(&t.cx, |b, app| {
                let hovered = b.hovered_chart.as_ref().unwrap().upgrade().unwrap();
                let panel = hovered.read(app);
                assert_eq!(panel.target_at_cursor(), Some((2, "XALPHAUSDT".into())));
                assert_eq!(panel.active_target(), panel.target_at_cursor());
            });
            for placed in [false, true] {
                if placed {
                    let mut rows = bars::derive(&|_| true, 6, 6);
                    place(
                        &mut rows,
                        Source::Move(PlaceId("trading.size_buttons".into())),
                        BarId::Trading,
                        0,
                    );
                    t.backend.update(&mut t.cx, |b, cx| {
                        assert!(b.install_bars(GROUP, PresetMode::Auto, Some(rows), cx));
                    });
                }
                t.settle();
                let row = v.update(|_, app| app.global::<ToolbarProbe>().drawn.take().unwrap());
                assert_eq!(row.sizes[0], 500., "wrong chart order size");
                assert_eq!(row.sell[0], 3.);
                assert_eq!(row.tp, "7.00%", "strategy owns the take profit");
                assert_eq!(row.leverage, None);
                let strip = bounds(v, "toolbar-size-caption");
                v.simulate_click(
                    point(strip.right() - px(12.), strip.center().y),
                    Modifiers::none(),
                );
                t.settle();
                t.backend.read_with(&t.cx, |b, _| {
                    assert_eq!(b.write_aligned_order_sizes(GROUP).1, 0);
                    assert_eq!(b.effective_order_size_state(GROUP, Some(2)).1, 0);
                });
            }
        },
    );
}
