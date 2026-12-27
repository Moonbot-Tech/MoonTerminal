//! The AutoStart tab's four core-owned boxes stay read-only: remember-state (#1525) and the three
//! startup boxes, Start, Auto-detect and Strategies, which the core turns on at every start.
//!
//! Read as source text: what must hold is that no control of the tab writes those fields and that
//! the boxes carry no handler — properties of the code, not of one render.

/// The tab's own source.
const SOURCE: &str = include_str!("../autostart.rs");

/// No control of the tab stages remember-state. A core serving this terminal clears it at every
/// start and after every compact settings command, so a value staged here would go out on OK and
/// be undone moments later.
#[test]
fn no_control_of_the_tab_writes_remember_state() {
    assert!(
        !SOURCE.contains("remember_state ="),
        "the AutoStart tab stages remember-state again; the core clears it (#1525)"
    );
}

/// The box is drawn disabled, with no change handler, and explains itself on hover.
#[test]
fn remember_box_is_disabled_has_no_handler_and_a_tooltip() {
    let body = fn_body(SOURCE, "fn remember_state_row(");
    assert!(body.contains(".disabled(true)"), "the box must be disabled");
    assert!(
        !body.contains("on_change"),
        "the box must carry no change handler"
    );
    assert!(
        body.contains("core_settings.as_remember_locked"),
        "the box must carry the tooltip that says why it is locked"
    );
    let tab = fn_body(SOURCE, "pub(super) fn autostart_tab(");
    assert!(
        tab.contains("remember_state_row(s.remember_state)"),
        "the tab must draw the read-only row with the core's value"
    );
}

/// No control of the tab stages Start, Auto-detect or Strategies. A core serving this terminal
/// turns all three on at every start, so a value staged here would promise a startup it never does.
#[test]
fn no_control_of_the_tab_writes_the_startup_boxes() {
    for field in [
        "auto_start.auto_start =",
        "auto_start.auto_detect_on =",
        "auto_start.strategies_on =",
    ] {
        assert!(
            !SOURCE.contains(field),
            "the AutoStart tab stages `{field}` again; the core sets it itself at startup"
        );
    }
}

/// The three startup boxes are drawn disabled, with no change handler, under one tooltip, and the
/// tab draws them from the core's values.
#[test]
fn startup_boxes_are_disabled_have_no_handler_and_a_tooltip() {
    let body = fn_body(SOURCE, "fn startup_boxes_row(");
    assert!(
        body.contains(".disabled(true)"),
        "the boxes must be disabled"
    );
    assert!(
        !body.contains("on_change"),
        "the boxes must carry no change handler"
    );
    assert!(
        body.contains("core_settings.as_startup_locked"),
        "the row must carry the tooltip that says why it is locked"
    );
    for id in ["\"as-start\"", "\"as-detect\"", "\"as-strats\""] {
        assert!(body.contains(id), "the row must draw the {id} box");
    }
    let tab: String = fn_body(SOURCE, "pub(super) fn autostart_tab(")
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    assert!(
        // No closing paren: rustfmt leaves a trailing comma once it splits the call.
        tab.contains("startup_boxes_row(s.auto_start,s.auto_detect_on,s.strategies_on,cx"),
        "the tab must draw the read-only row with the core's values"
    );
}

/// The text of the function declared by `signature`, from its opening brace to the matching close.
fn fn_body<'a>(source: &'a str, signature: &str) -> &'a str {
    let start = source
        .find(signature)
        .unwrap_or_else(|| panic!("expected `{signature}` in the AutoStart tab"));
    let open = start
        + source[start..]
            .find('{')
            .unwrap_or_else(|| panic!("expected an opening brace after `{signature}`"));
    let mut depth = 0usize;
    for (offset, ch) in source[open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &source[open..=open + offset];
                }
            }
            _ => {}
        }
    }
    panic!("unbalanced braces after `{signature}`");
}

#[test]
fn autostart_counts_round_like_the_expert_page() {
    use moon_core_settings::{SharedConfig, core_config_from_proto};
    let mut page = core_config_from_proto(&SharedConfig::default());
    let (_, _, set, _) = super::field_specs(&page)
        .into_iter()
        .find(|(id, ..)| *id == "as-loss-trades")
        .unwrap();
    set(&mut page, "5,7");
    assert_eq!(page.auto_start.stop_trades, 6);
    set(&mut page, "5");
    assert_eq!(page.auto_start.stop_trades, 5);
}
