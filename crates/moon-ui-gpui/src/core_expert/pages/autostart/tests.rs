//! The expert AutoStart page's four core-owned boxes stay read-only: remember-state (#1525) and the
//! three startup boxes, Start, Auto-detect and Strategies, which the core turns on at every start.
//!
//! Read as source text: what must hold is that no control of the page writes those fields and that
//! the boxes are drawn dead — properties of the code, not of one render.

/// The page's own source.
const SOURCE: &str = include_str!("../autostart.rs");

/// No control of the page stages remember-state. A core serving this terminal clears it at every
/// start and after every compact settings command, so a value staged here would go out on OK and
/// be undone moments later.
#[test]
fn no_control_of_the_page_writes_remember_state() {
    assert!(
        !SOURCE.contains("remember_state ="),
        "the expert AutoStart page stages remember-state again; the core clears it (#1525)"
    );
}

/// The box is drawn disabled through `flag`'s `enabled` argument, with a setter that writes
/// nothing, and explains itself on hover.
#[test]
fn remember_box_is_disabled_writes_nothing_and_has_a_tooltip() {
    let body = fn_body(SOURCE, "fn remember_state_row(");
    // Whitespace dropped, so the check survives rustfmt re-wrapping the call.
    let call: String = body[body
        .find("\"exp-as-remember\"")
        .expect("the row must draw the exp-as-remember box")..]
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    assert!(
        call.contains("checked,false,view,|_,_|{}"),
        "the box must be drawn with enabled = false and a setter that writes nothing"
    );
    assert!(
        body.contains("core_settings.as_remember_locked"),
        "the box must carry the tooltip that says why it is locked"
    );
    let page = fn_body(SOURCE, "pub(super) fn body(");
    assert!(
        page.contains("remember_state_row(a.remember_state, view)"),
        "the page must draw the read-only row with the core's value"
    );
}

/// No control of the page stages Start, Auto-detect or Strategies. A core serving this terminal
/// turns all three on at every start, so a value staged here would promise a startup it never does.
#[test]
fn no_control_of_the_page_writes_the_startup_boxes() {
    for field in [
        "auto_start.auto_start =",
        "auto_start.auto_detect_on =",
        "auto_start.strategies_on =",
    ] {
        assert!(
            !SOURCE.contains(field),
            "the expert AutoStart page stages `{field}` again; the core sets it itself at startup"
        );
    }
}

/// The three startup boxes are drawn through `flag` with `enabled = false` and a setter that writes
/// nothing, under one tooltip, and the page draws them from the core's values.
#[test]
fn startup_boxes_are_disabled_write_nothing_and_have_a_tooltip() {
    let body = fn_body(SOURCE, "fn startup_boxes_row(");
    // Whitespace dropped, so the checks survive rustfmt re-wrapping the calls.
    let flat: String = body.chars().filter(|ch| !ch.is_whitespace()).collect();
    for (id, value) in [
        ("\"exp-as-start\"", "start"),
        ("\"exp-as-detect\"", "detect"),
        ("\"exp-as-strats\"", "strategies"),
    ] {
        let call = &flat[flat
            .find(id)
            .unwrap_or_else(|| panic!("the row must draw the {id} box"))..];
        assert!(
            call.contains(&format!("{value},false,view,|_,_|{{}}")),
            "the {id} box must be drawn with enabled = false and a setter that writes nothing"
        );
    }
    assert!(
        body.contains("core_settings.as_startup_locked"),
        "the row must carry the tooltip that says why it is locked"
    );
    let page: String = fn_body(SOURCE, "pub(super) fn body(")
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    assert!(
        // No closing paren: rustfmt leaves a trailing comma once it splits the call.
        page.contains("startup_boxes_row(a.auto_start,a.auto_detect_on,a.strategies_on,view,cx"),
        "the page must draw the read-only row with the core's values"
    );
}

/// The text of the function declared by `signature`, from its opening brace to the matching close.
fn fn_body<'a>(source: &'a str, signature: &str) -> &'a str {
    let start = source
        .find(signature)
        .unwrap_or_else(|| panic!("expected `{signature}` in the expert AutoStart page"));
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
