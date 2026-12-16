//! The picker in a window, disabled while its list is open.

use gpui::{
    Context, Entity, IntoElement, Modifiers, ParentElement, Render, Styled, VisualTestContext,
    Window, div, px, size,
};
use moon_core::config::{Language, UiThemeMode};
use moon_ui::MoonTheme;

use super::{LanguagePicker, LanguageState, language_state};

/// A window with nothing but the picker, and the languages picked in it.
struct Probe {
    state: Entity<LanguageState>,
    disabled: bool,
    picked: Vec<Language>,
}

impl Render for Probe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().p(px(20.0)).child(LanguagePicker {
            id: "probe",
            state: self.state.clone(),
            current: Language::Ru,
            disabled: self.disabled,
            width: px(200.0),
        })
    }
}

/// The wizard's list is open when Settings takes its draft: a language picked from it then could
/// only end in an error.
#[gpui::test]
fn a_disabled_picker_closes_its_open_list(cx: &mut gpui::TestAppContext) {
    cx.update(|app| {
        let config = crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0);
        MoonTheme::install_config(config, app);
    });
    for disabled in [false, true] {
        let window = cx.open_window(size(px(400.0), px(500.0)), |window, cx| Probe {
            state: language_state(
                Language::Ru,
                |this: &mut Probe, language, _| this.picked.push(language),
                window,
                cx,
            ),
            disabled: false,
            picked: Vec::new(),
        });
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let draw = |visual: &mut VisualTestContext| {
            for _ in 0..3 {
                visual.run_until_parked();
                visual.update(|window, app| {
                    let _ = window.draw(app);
                });
            }
        };
        draw(&mut visual);
        visual.simulate_click(gpui::point(px(60.0), px(32.0)), Modifiers::default());
        draw(&mut visual);
        window
            .update(&mut visual, |probe, _, cx| {
                probe.disabled = disabled;
                cx.notify();
            })
            .unwrap();
        draw(&mut visual);
        // The second row of the list.
        visual.simulate_click(gpui::point(px(60.0), px(90.0)), Modifiers::default());
        draw(&mut visual);
        let picked = window
            .update(&mut visual, |probe, _, _| probe.picked.len())
            .unwrap();
        assert_eq!(picked, usize::from(!disabled), "disabled: {disabled}");
    }
}
