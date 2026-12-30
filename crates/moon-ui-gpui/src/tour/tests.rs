use moon_core::config::tour::TourCfg;

use super::steps::STEPS;
use super::{Dir, Tour, skip, starts_after_wizard};
use crate::backend::bars::BarLayout;
use crate::connect_wizard::WizardOrigin;

/// The startup wizard of a profile that never had a core starts the tour on close, until «Don't
/// show again» is ticked. The startup wizard of a profile that removed all its cores does not, nor
/// does the wizard an established trader opens from Settings, a move or a login.
#[test]
fn only_a_newcomers_startup_wizard_starts_the_tour() {
    let off = TourCfg {
        disabled: true,
        ..TourCfg::default()
    };
    let newcomer = WizardOrigin::at_startup(true);
    assert!(starts_after_wizard(newcomer, None));
    assert!(!starts_after_wizard(newcomer, Some(&off)));
    assert!(!starts_after_wizard(WizardOrigin::at_startup(false), None));
    assert!(!starts_after_wizard(WizardOrigin::User, None));
    assert!(!starts_after_wizard(
        WizardOrigin::User,
        Some(&TourCfg::default())
    ));
}

/// Walking back past an absent first step turns forward instead of ending the tour: the operator
/// came from a later step, which is still there.
#[test]
fn back_past_an_absent_first_step_turns_forward() {
    assert_eq!(skip(0, Dir::Back, 10), Some((1, Dir::Forward)));
    assert_eq!(skip(3, Dir::Back, 10), Some((2, Dir::Back)));
}

/// Skipping forward past the last step ends the tour rather than wrapping to the first.
#[test]
fn forward_past_the_last_step_ends_the_tour() {
    assert_eq!(skip(9, Dir::Forward, 10), None);
    assert_eq!(skip(0, Dir::Back, 1), None);
}

/// The step keys are data, not `t!` literals, so the locale contract cannot see them: a step that
/// names a key missing from a language would draw the bare key there.
#[test]
fn every_step_key_is_in_every_language() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales");
    for lang in ["ru", "en", "es", "uk", "tr", "pt", "vi", "zh"] {
        let path = root.join(lang).join(format!("tour.{lang}.yml"));
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("{}: {err}", path.display()));
        let keys: Vec<&str> = text
            .lines()
            .filter_map(|line| line.split_once(':').map(|(key, _)| key.trim()))
            .collect();
        for step in [Tour::Newcomer, Tour::Screener]
            .iter()
            .flat_map(|t| t.steps())
        {
            for key in [step.title, step.text] {
                assert!(keys.contains(&key), "{lang}: missing {key}");
            }
        }
    }
}

/// Skip hidden coin search before a reveal can expose it. Even a legacy hide setting
/// must leave the workspace selector reachable on the way back.
#[test]
fn preset_skips_hidden_controls_in_both_directions() {
    use crate::chrome::lite::LiteControl;
    let mode = LiteControl::WorkspaceMode;
    let search = LiteControl::ChartCoinSearch;
    let step = STEPS
        .iter()
        .position(|s| s.target == super::TourTarget::Lite(search))
        .expect("coin search");
    let mut cfg = moon_core::config::LiteCfg {
        on: true,
        ..Default::default()
    };
    cfg.set_shown(mode.key(), mode.lite_default(), false);
    cfg.set_shown(search.key(), search.lite_default(), false);
    let rows = BarLayout::inherited(Some(&cfg), 0);
    assert_eq!(
        super::visible_step(&STEPS, step, Dir::Back, Some(&rows), None),
        Some((step - 1, Dir::Back))
    );
    assert_eq!(
        super::visible_step(&STEPS, step, Dir::Forward, Some(&rows), None),
        Some((step + 1, Dir::Forward))
    );
    cfg.set_shown(search.key(), search.lite_default(), true);
    let rows = BarLayout::inherited(Some(&cfg), 0);
    assert_eq!(
        super::visible_step(&STEPS, step, Dir::Forward, Some(&rows), None),
        Some((step, Dir::Forward))
    );
}

/// Ordinals and the final button must follow the same filtered steps as navigation.
#[test]
fn p3_fix_progress_uses_visible_steps() {
    use crate::chrome::lite::LiteControl;
    let mut cfg = moon_core::config::LiteCfg {
        on: true,
        ..Default::default()
    };
    cfg.set_shown(
        LiteControl::Settings.key(),
        LiteControl::Settings.lite_default(),
        false,
    );
    cfg.set_shown(
        LiteControl::Screener.key(),
        LiteControl::Screener.lite_default(),
        true,
    );
    let rows = BarLayout::inherited(Some(&cfg), 0);
    let (n, total) = super::progress(&STEPS, STEPS.len() - 2, Some(&rows), None);
    assert_eq!(n, total);
    assert!(total < STEPS.len());
    let first = super::visible_step(&STEPS, 1, Dir::Forward, Some(&rows), None)
        .expect("second visible")
        .0;
    assert_eq!(super::progress(&STEPS, first, Some(&rows), None).0, 2);
    let view = include_str!("view.rs");
    assert!(!view.contains("step + 1 == STEPS.len()"));
    assert!(!view.contains("m = STEPS.len()"));
}

/// Read the overlay's published geometry and progress without disturbing any cached child.
pub(crate) fn anchor(
    window: &gpui::Window,
    cx: &gpui::App,
) -> (Option<gpui::Bounds<gpui::Pixels>>, (usize, usize)) {
    let shown = super::shown(window, cx).expect("open tour");
    (shown.bounds, shown.progress)
}
