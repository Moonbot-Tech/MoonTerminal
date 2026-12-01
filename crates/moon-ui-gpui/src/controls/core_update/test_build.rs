//! The latest-test-build button beside the named-build field.
//!
//! MoonBot 7.73 N8+ checks its publisher for the latest test build of its own platform at startup
//! and hourly (moonproto `settings().test_update`). The named-update prompts used to be free text
//! only, because the terminal never learned which builds exist; this offers the build each core
//! found as a button that FILLS the field with its install name. The press itself stays the
//! prompt's own Done or Yes, so the scope, the single confirm and the update queue are exactly
//! those of a typed name.

use gpui::*;
use moon_core::feed::{CoreTestBuild, CoreTestBuildStatus};
use moon_core::session::CoreId;
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonInputState, MoonPalette, MoonSize, h_flex, v_flex,
};
use rust_i18n::t;

use crate::Backend;
use crate::design::{self, moon};

/// One advertised test build, as the button draws and fills it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OfferedBuild {
    /// Button text, as moonproto spells it: `7.73 N8`.
    pub(crate) display: String,
    /// What the field receives, as moonproto spells it: `MoonBot-N8`.
    pub(crate) install_name: String,
}

/// What a scope's cores report about their latest test build, folded for one prompt.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TestBuildOffer {
    /// Distinct builds at least one core of the scope can take (`CoreTestBuildVersion::offered_to`:
    /// not already on it, not on a higher version, version known), in scope order. Usually
    /// one; two only when the scope mixes platforms whose publishers advertise different builds.
    pub(crate) builds: Vec<OfferedBuild>,
    /// The first failed check's text. A failed check is never "no test build", so it is drawn
    /// even when an earlier result still offers a build.
    pub(crate) failed: Option<String>,
    /// A check is running and nothing has been found yet.
    pub(crate) checking: bool,
}

/// Fold each core's discovery against the build it runs.
///
/// A build is offered when at least one core advertises it and can take it
/// ([`moon_core::feed::CoreTestBuildVersion::offered_to`]): not a core already on it, not a core
/// on a higher version, and not a core whose version is unknown. Cores that reported nothing add
/// nothing.
///
/// Args:
///     cores: Per core of the scope: its discovery, its reported version and its build letter.
///
/// Returns:
///     The offer the prompt draws.
pub(crate) fn fold_offer<'a>(
    cores: impl IntoIterator<Item = (Option<&'a CoreTestBuild>, Option<u32>, Option<&'a str>)>,
) -> TestBuildOffer {
    let mut offer = TestBuildOffer::default();
    let mut any_checking = false;
    for (build, version, suffix) in cores {
        let Some(build) = build else {
            continue;
        };
        match build.status {
            CoreTestBuildStatus::Checking => any_checking = true,
            CoreTestBuildStatus::Failed if offer.failed.is_none() => {
                offer.failed = Some(build.error.trim().to_string());
            }
            _ => {}
        }
        let Some(latest) = build.latest.as_ref() else {
            continue;
        };
        if !latest.offered_to(version, suffix) {
            continue;
        }
        if offer
            .builds
            .iter()
            .all(|known| known.install_name != latest.install_name)
        {
            offer.builds.push(OfferedBuild {
                display: latest.display.clone(),
                install_name: latest.install_name.clone(),
            });
        }
    }
    offer.checking = any_checking && offer.builds.is_empty();
    offer
}

/// Read the scope's cores from the store and fold their discovery.
///
/// Called on every render of the prompt, not once at open: a prompt opened while a core is still
/// checking has to show the build when the check lands. The scope is a handful of cores, so the
/// fold costs nothing next to the dialog's own layout.
///
/// Args:
///     backend: Shared terminal state holding the store.
///     cores: The prompt's target cores.
///     cx: Application context used to read the backend.
///
/// Returns:
///     The offer for this scope.
pub(crate) fn test_build_offer(
    backend: &Entity<Backend>,
    cores: &[CoreId],
    cx: &App,
) -> TestBuildOffer {
    let b = backend.read(cx);
    let store = b.session.store();
    fold_offer(cores.iter().filter_map(|core| {
        let state = store.core(*core)?;
        Some((
            state.core_test_build.as_ref(),
            state.server_version,
            state.server_version_suffix.as_deref(),
        ))
    }))
}

/// The row under the field: a button per offered build, then the failed or checking note.
///
/// Args:
///     offer: What the scope's cores reported.
///     input: The prompt's own field, which a press fills.
///     p: Active Moon palette.
///     cx: Application context used for the text tiers.
///
/// Returns:
///     The row, or `None` when there is nothing to offer or report.
pub(crate) fn test_build_row(
    offer: &TestBuildOffer,
    input: &Entity<MoonInputState>,
    p: MoonPalette,
    cx: &App,
) -> Option<AnyElement> {
    if offer.builds.is_empty() && offer.failed.is_none() && !offer.checking {
        return None;
    }
    let buttons = (!offer.builds.is_empty()).then(|| {
        h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(
                div()
                    .text_size(design::t_caption(cx))
                    .text_color(moon(p.text_muted))
                    .child(t!("core_update.test_build.latest").to_string()),
            )
            .children(offer.builds.iter().map(|build| {
                let field = input.clone();
                let name = build.install_name.clone();
                MoonButton::new(SharedString::from(format!(
                    "core-update-test-build-{}",
                    build.install_name
                )))
                .variant(MoonButtonVariant::Soft)
                .size(MoonSize::Xs)
                .label(build.display.clone())
                .tooltip(t!("core_update.test_build.fill_tip", name = name).to_string())
                .on_click(move |_, window, cx| {
                    let name = name.clone();
                    field.update(cx, |state, cx| {
                        state.set_value(name, window, cx);
                        state.focus(window, cx);
                    });
                })
                .render()
            }))
    });
    let note = match (&offer.failed, offer.checking) {
        (Some(error), _) => Some((
            if error.is_empty() {
                t!("core_update.test_build.failed_bare").to_string()
            } else {
                t!("core_update.test_build.failed", error = error).to_string()
            },
            p.amber,
        )),
        (None, true) => Some((
            t!("core_update.test_build.checking").to_string(),
            p.text_muted,
        )),
        (None, false) => None,
    };
    Some(
        v_flex()
            .w_full()
            .gap_1()
            .children(buttons)
            .children(note.map(|(text, color)| {
                div()
                    .text_size(design::t_caption(cx))
                    .text_color(moon(color))
                    .child(text)
            }))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests;
