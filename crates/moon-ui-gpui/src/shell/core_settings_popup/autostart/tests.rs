//! The AutoStart tab's remember-state box stays read-only (#1525).
//!
//! Read as source text: what must hold is that no control of the tab writes the field and that the
//! box carries no handler — properties of the code, not of one render.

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
