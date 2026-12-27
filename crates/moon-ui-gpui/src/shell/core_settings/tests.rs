//! Unit checks for the core-settings write-address guard, and for where a blacklist reveal is shown.
//!
//! Explicit imports throughout: the parent re-exports `gpui::*`, whose own `test` shadows the
//! built-in attribute and makes `#[test]` expand recursively.

use super::draft::{fmt_hhmm, parse_num};
use super::{GotoAction, core_settings_goto_action, resolve_core_settings_write};

/// Dropping finite filtering or zero normalization changes the draft's wire comparisons.
#[test]
fn numeric_draft_rejects_infinity_and_canonicalizes_zero() {
    assert_eq!(parse_num("inf"), None);
    let zero = parse_num("-0").expect("zero is a valid threshold");
    assert_eq!(zero, 0.0);
    assert!(zero.is_sign_positive());
    assert_eq!(parse_num(" 1,5 "), Some(1.5));
}

/// Wrapping at midnight would change the existing draft formatter's unrestricted hours.
#[test]
fn draft_time_formatter_keeps_hours_beyond_one_day() {
    assert_eq!(fmt_hhmm(1500), "25:00");
}

#[test]
fn a_classic_gear_follows_its_original_process_and_obeys_auto_access() {
    use crate::test_support::fixtures;
    use moon_core::config::WorkspaceMode;
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::a_classic_gear_follows_its_original_process_and_obeys_auto_access"
        ),
        2,
        |backend, cx| {
            backend.update(cx, |b, _| {
                let group = b.config.servers[0].group.clone();
                b.layout
                    .workspace_mode_by_group
                    .insert(group.clone(), WorkspaceMode::Classic);
                b.layout.active_trade_core_by_group.insert(group.clone(), 1);
                b.session.store_mut().ensure(1);
                let target = super::CoreSettingsTarget::capture(b, &group);
                assert_eq!(resolve_core_settings_write(None, b, &group), None);
                assert_eq!(resolve_core_settings_write(target, b, &group), Some(1));
                b.layout.active_trade_core_by_group.insert(group.clone(), 2);
                assert_eq!(b.active_trade_core(&group), Some(2));
                assert_eq!(resolve_core_settings_write(target, b, &group), Some(1));
                b.layout
                    .workspace_mode_by_group
                    .insert(group.clone(), WorkspaceMode::AutoTrading);
                b.layout
                    .auto_workspace_core_by_group
                    .insert(group.clone(), 2);
                assert_eq!(resolve_core_settings_write(target, b, &group), None);
                b.layout
                    .workspace_mode_by_group
                    .insert(group.clone(), WorkspaceMode::Classic);
                b.session.store_mut().remove(1);
                assert_eq!(resolve_core_settings_write(target, b, &group), None);
                b.session.store_mut().ensure(1);
                assert_eq!(resolve_core_settings_write(target, b, &group), None);
            });
        },
    );
}

#[test]
fn goto_action_uses_the_popup_only_for_the_active_core() {
    let target = 2u64;
    let other = 9u64;
    assert_eq!(
        core_settings_goto_action(target, Some(target), true),
        GotoAction::CompactPopup
    );
    assert_eq!(
        core_settings_goto_action(target, Some(other), true),
        GotoAction::ExpertPage
    );
    assert_eq!(
        core_settings_goto_action(target, None, true),
        GotoAction::ExpertPage
    );
    assert_eq!(
        core_settings_goto_action(target, Some(target), false),
        GotoAction::ExpertPage
    );
}

/// The drain must not name either active-core setter. The pin is the function, not the file:
/// other shell code still switches cores for the header.
#[test]
fn drain_does_not_switch_the_active_core() {
    assert_reveal_does_not_switch(
        include_str!("../core_settings.rs"),
        "pub(super) fn drain_core_settings_goto(",
    );
    assert_reveal_does_not_switch(
        include_str!("../../core_expert.rs"),
        "pub(crate) fn open_core_expert_on(",
    );
    assert_reveal_does_not_switch(
        include_str!("../../core_expert/sync.rs"),
        "pub(super) fn select_exact_core(",
    );
    assert_reveal_does_not_switch(
        include_str!("../../core_expert/sync.rs"),
        "pub(super) fn reveal_core_blacklist(",
    );
    assert_reveal_does_not_switch(
        include_str!("../../panels/chart/filter_headers.rs"),
        "pub(super) fn try_open_filter_line(",
    );
}

/// The named function must not call either active-core setter.
///
/// Args:
///     source: Rust source containing the target function.
///     signature: Unique prefix that starts the target function.
fn assert_reveal_does_not_switch(source: &str, signature: &str) {
    let body = braced_body(source, signature);
    assert!(
        !body.contains("set_active_trade_core"),
        "{signature} must not change the active trading core"
    );
    assert!(
        !body.contains("select_auto_workspace_core"),
        "{signature} must not change the auto workspace core"
    );
}

/// Return the brace-balanced body that starts at `signature`.
///
/// Args:
///     source: Rust source containing the target function.
///     signature: Unique prefix that starts the target function.
///
/// Returns:
///     The source slice from `signature` through its matching closing brace.
fn braced_body<'a>(source: &'a str, signature: &str) -> &'a str {
    let start = source
        .find(signature)
        .unwrap_or_else(|| panic!("expected `{signature}` in source"));
    let open = source[start..]
        .find('{')
        .map(|offset| start + offset)
        .unwrap_or_else(|| panic!("expected opening brace after `{signature}`"));
    let mut depth = 0usize;
    for (offset, ch) in source[open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &source[start..=open + offset];
                }
            }
            _ => {}
        }
    }
    panic!("unbalanced brace after `{signature}`");
}

#[test]
fn the_compact_popup_applies_only_its_own_edits_to_the_live_page() {
    use super::draft::popup_edits;
    use moon_core_settings::{FieldMask, SharedConfig, core_config_from_proto};
    let seed = core_config_from_proto(&SharedConfig::default());
    let mut live = seed.clone();
    live.general.take_profit_pct = 11.0;
    live.general.trailing_on = !seed.general.trailing_on;
    live.leverage.fix_lev = 8;
    assert_eq!(
        popup_edits(&seed, &seed, &live),
        (live.clone(), FieldMask::EMPTY)
    );
    let mut draft = seed.clone();
    draft.leverage.fix_lev = 5;
    let (page, mask) = popup_edits(&seed, &draft, &live);
    assert_eq!(mask, FieldMask::EMPTY.with_leverage());
    assert_eq!(page.general, live.general);
    assert_eq!(page.leverage, draft.leverage);
    let mut draft = seed.clone();
    draft.auto_start.stop_trades += 1;
    draft.general.blacklist_text = "XONE,XTWO".into();
    let (page, mask) = popup_edits(&seed, &draft, &live);
    assert_eq!(mask, FieldMask::EMPTY.with_auto_start().with_general());
    assert_eq!(page.general.blacklist_text, "XONE,XTWO");
    assert_eq!(page.general.take_profit_pct, 11.0);
    assert_eq!(page.general.trailing_on, live.general.trailing_on);
    assert_eq!(page.leverage, live.leverage);
    assert_eq!(page.auto_start.stop_trades, draft.auto_start.stop_trades);

    let mut draft = seed.clone();
    draft.leverage.tlg_report = !seed.leverage.tlg_report;
    live.leverage.auto_cross = true;
    live.leverage.lev_control = "250 BTC".into();
    let (page, _) = popup_edits(&seed, &draft, &live);
    let mut expected = live.leverage.clone();
    expected.tlg_report = draft.leverage.tlg_report;
    assert_eq!(page.leverage, expected);
    draft.leverage.auto_isolated = true;
    let (page, _) = popup_edits(&seed, &draft, &live);
    assert!(page.leverage.auto_isolated && !page.leverage.auto_cross);
}

#[test]
fn an_unchanged_page_needs_no_send_and_a_stale_page_cannot_back_an_edit() {
    use crate::test_support::fixtures;
    use moon_core_settings::{SharedConfig, core_config_from_proto};
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::an_unchanged_page_needs_no_send_and_a_stale_page_cannot_back_an_edit"
        ),
        1,
        |backend, cx| {
            let seed = core_config_from_proto(&SharedConfig::default());
            let target = backend.update(cx, |b, _| {
                let store = b.session.store_mut();
                store.ensure(1);
                let data = store.core_mut(1).unwrap();
                data.core_config = Some(seed.clone());
                data.core_config_stale = true;
                super::CoreSettingsTarget::capture(b, "UNIT_01")
            });
            let apply = |draft| {
                super::draft::send_core_config(&backend, "UNIT_01", target, draft, &seed, cx)
            };
            assert!(apply(&seed));
            let mut edited = seed.clone();
            edited.leverage.fix_lev += 1;
            assert!(!apply(&edited));
        },
    );
}

#[test]
fn typing_into_the_blacklist_changes_the_draft_before_blur() {
    use crate::shell::Shell;
    use crate::test_support::fixtures;
    use gpui::{AppContext, px};
    use moon_core_settings::{SharedConfig, core_config_from_proto};
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::typing_into_the_blacklist_changes_the_draft_before_blur"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(2, cx));
                let mut page = core_config_from_proto(&SharedConfig::default());
                page.general.blacklist_text = "XONE".into();
                let mut shell = None;
                let window = app.open_window(gpui::size(px(1900.), px(1000.)), |window, cx| {
                    let view = cx.new(|cx| {
                        Shell::new(
                            backend.clone(),
                            "UNIT_01".into(),
                            None,
                            0.,
                            Default::default(),
                            window,
                            cx,
                        )
                    });
                    shell = Some(view.clone());
                    moon_ui::Root::new(view, window, cx)
                });
                let shell = shell.unwrap();
                let input = app.update(|cx| {
                    window
                        .update(cx, |_, window, cx| {
                            shell.update(cx, |s, cx| {
                                s.core_settings_seed = Some(page.clone());
                                s.core_settings_draft = Some(page);
                                s.core_settings_widgets(window, cx);
                                s.core_settings_editors
                                    .input(super::BLACKLIST_FIELD)
                                    .unwrap()
                            })
                        })
                        .unwrap()
                });
                app.update(|cx| {
                    input.update(cx, |field, cx| {
                        field.sync_value("XONE,XTWO", cx);
                        cx.emit(moon_ui::MoonInputEvent::Change);
                    })
                });
                app.update(|cx| {
                    let state = shell.read(cx);
                    let draft = state.core_settings_draft.as_ref().unwrap();
                    assert_eq!(draft.general.blacklist_text, "XONE,XTWO");
                    assert_eq!(
                        state
                            .core_settings_seed
                            .as_ref()
                            .unwrap()
                            .general
                            .blacklist_text,
                        "XONE"
                    );
                });
            });
        },
    );
}
