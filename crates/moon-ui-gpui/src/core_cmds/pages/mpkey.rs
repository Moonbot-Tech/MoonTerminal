//! Connection-key disclosure and replacement; neither puts a key into persistent view state.

use super::*;

/// Reveal only after the backend supplies a key, and expose a separate forget action.
pub(super) fn build(facts: &CoreFacts, view: &ViewState) -> Page {
    let mut page = Page::new(Kind::Secret, title(view.cmd))
        .block(Block::Text(t!("core_cmds.mpkey.sub").to_string()))
        .block(Block::Secret);
    if matches!(phase(facts, view), CmdPhase::Running { .. }) {
        page.body.push(Block::State(
            Tone::Run,
            t!("core_cmds.service.running").to_string(),
            String::new(),
        ));
    }
    push_change(&mut page, view);
    if view.confirm == Some(Confirm::ChangeKey) {
        page.body.push(Block::Confirm {
            danger: true,
            title: t!("key_change.confirm").to_string(),
            why: t!("key_change.confirm_why").to_string(),
            buttons: vec![
                Button::new("key_change.do", Action::Confirm).danger(),
                Button::new("core_cmds.common.cancel", Action::CancelConfirm),
            ],
        });
    } else {
        page.body.push(Block::Buttons(vec![
            Button::new("key_change.button", Action::ChangeKey).enabled(view.key_blocked.is_none()),
        ]));
        // A change under way already says so above.
        let open = view.key_notice.as_ref().is_some_and(|notice| !notice.over);
        if let Some(reason) = view.key_blocked.as_ref().filter(|_| !open) {
            page.body.push(Block::Text(reason.clone()));
        }
    }
    page
}

/// How the key change stands, with what the user can do about it.
pub(super) fn push_change(page: &mut Page, view: &ViewState) {
    let Some(notice) = &view.key_notice else {
        return;
    };
    let tone = match notice.tone {
        KeyTone::Busy => Tone::Run,
        KeyTone::Ok => Tone::Ok,
        KeyTone::Warn => Tone::Warn,
    };
    page.body
        .push(Block::State(tone, notice.title.clone(), notice.why.clone()));
    let mut buttons = Vec::new();
    if notice.to_station {
        buttons.push(Button::new("key_change.to_station", Action::KeyToStation).primary());
    }
    if notice.over {
        buttons.push(Button::new("key_change.dismiss", Action::KeyDismiss));
    }
    if !buttons.is_empty() {
        page.body.push(Block::Buttons(buttons));
    }
}
