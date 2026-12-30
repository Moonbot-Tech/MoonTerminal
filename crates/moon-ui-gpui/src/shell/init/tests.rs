//! Submit the real inline preset fields and exercise the window's keyboard dispatch.
//! Native clear colour of the group window in headless tests.

use crate::{shell::presets::tests::terminal::Terminal, test_support::fixtures};
use gpui::{Focusable, VisualTestContext};
use moon_core::config::{GroupConfig, WorkspaceMode};

const GROUP: &str = "UNIT_01";

impl super::Shell {
    /// The headless platform discards native clear calls. Inspect the host's retained value.
    pub(crate) fn retained_ground(&self) -> crate::design::FacetGround {
        self.ground
    }
}

/// Check the first key after submission without another click, a focus transfer by the
/// fixture, or a run of idle frames that could repair a lost dispatch path.
fn submit(test: &str, sell: bool, bound_enter: bool) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            let mut app = Terminal::app();
            let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
            backend.update(&mut app, |b, cx| {
                b.layout
                    .workspace_mode_by_group
                    .insert(GROUP.into(), WorkspaceMode::Classic);
                b.layout.active_trade_core_by_group.insert(GROUP.into(), 1);
                b.presets.group_mut(GROUP);
                b.config.groups = vec![GroupConfig::new(GROUP)];
                if bound_enter {
                    b.config.hotkeys.order_size[2] = "enter".into();
                }
                b.edit_lite(GROUP, |cfg| cfg.on = false, cx);
            });
            let mut t = Terminal::open(app, backend, GROUP, [1800., 900.], None);
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            let selected = |t: &Terminal| {
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP).1)
            };
            v.simulate_keystrokes("f2");
            assert_eq!(
                selected(&t),
                1,
                "the shortcut was not active before editing"
            );
            t.act(|s, w, cx| s.open_preset_edit(1, sell, w, cx));
            let field = t.with_shell(|s, w, cx| {
                let input = if sell { &s.sell_input } else { &s.size_input };
                let focus = input.read(cx).focus_handle(cx);
                assert!(focus.is_focused(w));
                focus
            });
            v.simulate_input("37");
            v.simulate_keystrokes("enter");
            let returned = t.with_shell(|s, w, cx| {
                assert!(s.size_edit.is_none() && s.sell_edit.is_none());
                let b = s.backend.read(cx);
                let edited = if sell {
                    b.write_aligned_group_exit(GROUP).fixed_sell_pcts[1]
                } else {
                    b.write_aligned_order_sizes(GROUP).0[1]
                };
                assert_eq!(edited, 37.);
                !field.is_focused(w)
            });
            assert_eq!(selected(&t), 1, "the submit key also selected a size");
            v.simulate_frame();
            if bound_enter {
                v.simulate_keystrokes("enter");
                assert_eq!(selected(&t), 2, "the next Enter lost its binding");
            } else {
                v.simulate_keystrokes("f6");
                assert_eq!(selected(&t), 5, "F6 did not reach the shell after Enter");
            }
            assert!(
                returned,
                "the permanent field retained focus after submission"
            );
        });
    });
}

/// F6 must work immediately after submitting a size.
#[test]
fn enter_in_a_size_returns_the_next_function_key_to_the_shell() {
    submit(
        concat!(
            module_path!(),
            "::enter_in_a_size_returns_the_next_function_key_to_the_shell"
        ),
        false,
        false,
    );
}

/// A sell percentage commits on Enter and releases the same keyboard route.
#[test]
fn enter_in_a_sell_slot_returns_the_next_function_key_to_the_shell() {
    submit(
        concat!(
            module_path!(),
            "::enter_in_a_sell_slot_returns_the_next_function_key_to_the_shell"
        ),
        true,
        false,
    );
}

/// The Enter that ends editing must not also select B3.
#[test]
fn only_the_submitting_enter_is_consumed_by_the_size_input() {
    submit(
        concat!(
            module_path!(),
            "::only_the_submitting_enter_is_consumed_by_the_size_input"
        ),
        false,
        true,
    );
}

/// After S2 accepts its text, a second Enter must still select B3.
#[test]
fn only_the_submitting_enter_is_consumed_by_the_sell_input() {
    submit(
        concat!(
            module_path!(),
            "::only_the_submitting_enter_is_consumed_by_the_sell_input"
        ),
        true,
        true,
    );
}
