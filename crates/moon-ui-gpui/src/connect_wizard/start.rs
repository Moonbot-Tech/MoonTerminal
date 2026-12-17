//! The start screen: what the wizard is going to do. Two variants — no core yet, where it opened
//! by itself, and cores already there, where the user opened it.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonBadge, MoonButton, MoonCheckbox, MoonPalette, MoonSelect, MoonSelectableCard, MoonTone,
    h_flex, rgba_from, v_flex,
};
use rust_i18n::t;

use super::render::{Screen, note};
use super::{Branch, ConnectWizardView};
use crate::controls::language_picker::LanguagePicker;
use crate::controls::marks::{System, system_logo};
use crate::design;

impl ConnectWizardView {
    pub(super) fn start_screen(&mut self, cx: &mut Context<Self>) -> Screen {
        self.sync_look(cx);
        let cores = self.backend.read(cx).config.servers.len();
        let first_run = cores == 0;
        let shown = self.backend.read(cx).local_core_offered();
        // A card this computer cannot use recommends nothing and is picked by nobody.
        let offered = shown && self.backend.read(cx).local_core_unfit().is_none();
        let here = self.choice == Branch::Local;
        let installs = matches!(self.choice, Branch::Local | Branch::NewCore);
        let refused = installs && self.eula.is_none() && !self.eula_ticked;
        let mut screen = if first_run {
            Screen::new(t!("connect_wizard.start.first_title")).sub(if offered {
                t!("connect_wizard.local.first_sub")
            } else {
                t!("connect_wizard.start.first_sub")
            })
        } else {
            Screen::new(t!("connect_wizard.start.title"))
                .sub(t!("connect_wizard.start.sub", n = cores))
        };
        let demo_toggle = self.demo_toggle(cx);
        let archive_choice = self.archive_choice(cx);
        screen = screen.child(self.look_row(cx));
        if shown {
            screen = screen.child(self.local_option(cx));
        }
        screen = screen
            .child(
                self.option(
                    Branch::NewCore,
                    t!("connect_wizard.start.new_title").to_string(),
                    t!("connect_wizard.start.new_desc").to_string(),
                    // With a core on this computer offered, that card is the one picked already.
                    (first_run && !offered).then(|| {
                        (
                            t!("connect_wizard.start.recommended").to_string(),
                            MoonTone::Positive,
                        )
                    }),
                    cx,
                )
                .child(demo_toggle)
                .child(archive_choice),
            )
            .child(self.option(
                Branch::ByKey,
                t!("connect_wizard.start.connect_title").to_string(),
                t!("connect_wizard.start.connect_desc").to_string(),
                None,
                cx,
            ));
        // There is nothing to move while no core is connected.
        if !first_run {
            screen = screen.child(self.option(
                Branch::Move,
                t!("connect_wizard.start.move_title").to_string(),
                t!("connect_wizard.start.move_desc").to_string(),
                None,
                cx,
            ));
        }
        screen = screen.child(self.eula_block(installs, cx));
        #[cfg(windows)]
        {
            screen = screen.child(self.download_block(first_run, cx));
        }
        if refused {
            // Beside the button it explains: in a small window the agreement is below the fold.
            screen = screen.right(note(t!("connect_wizard.eula.first"), cx));
        }
        screen
            .left(
                MoonButton::new("cw-later")
                    .size(design::CONTROL_TIER)
                    .label(if first_run {
                        t!("connect_wizard.later").to_string()
                    } else {
                        t!("connect_wizard.cancel").to_string()
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
                    .render(),
            )
            .right(
                MoonButton::new("cw-next")
                    .primary()
                    .size(design::CONTROL_TIER)
                    .disabled(refused)
                    .label(if here {
                        t!("connect_wizard.local.install").to_string()
                    } else {
                        t!("connect_wizard.next").to_string()
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.next_from_start(cx)))
                    .render(),
            )
    }

    /// The language and theme pickers: the first screen a newcomer sees has to be readable.
    fn look_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // An open Settings window owns both while it holds a draft.
        let in_settings = self.backend.read(cx).preview.is_some();
        let picker = |label: String, select: AnyElement, cx: &App| {
            h_flex()
                .items_center()
                .gap(design::ui_px(cx, 6.0))
                .child(note(label, cx))
                .child(select)
        };
        h_flex()
            .flex_wrap()
            .gap(design::ui_px(cx, 14.0))
            .child(picker(
                t!("connect_wizard.start.language").to_string(),
                LanguagePicker {
                    id: "cw-start-language",
                    state: self.language.clone(),
                    current: self.backend.read(cx).config.language,
                    disabled: in_settings,
                    width: design::font_w_px(cx, 170.0),
                }
                .into_any_element(),
                cx,
            ))
            .child(picker(
                t!("connect_wizard.start.theme").to_string(),
                div()
                    .w(design::font_w_px(cx, 170.0))
                    .child(
                        MoonSelect::new(&self.theme)
                            .id("cw-start-theme")
                            .disabled(in_settings)
                            .menu_width(design::font_w(cx, 170.0)),
                    )
                    .into_any_element(),
                cx,
            ))
            .when(in_settings, |row| {
                row.child(note(t!("connect_wizard.start.look_in_settings"), cx))
            })
    }

    /// The demo tick inside the new-core card, with what it means under it. Ticking it picks the
    /// card as well: the tick says nothing for any other way to connect. While an install is
    /// under way the tick shows that install's kind and cannot be changed: it would change
    /// nothing about a core that is already on its way. An install that is over no longer holds it.
    fn demo_toggle(&self, cx: &mut Context<Self>) -> AnyElement {
        let live = self
            .backend
            .read(cx)
            .core_new
            .as_ref()
            .filter(|job| !job.phase.ended())
            .map(|job| job.demo);
        demo_tick(
            MoonCheckbox::new("cw-opt-new-demo")
                .checked(live.unwrap_or(self.demo))
                .disabled(live.is_some())
                .on_change(cx.listener(|this, on: &bool, _, cx| {
                    this.demo = *on;
                    if *on {
                        this.archive = None;
                    }
                    this.choice = Branch::NewCore;
                    cx.notify();
                })),
            t!("connect_wizard.start.demo_desc").to_string(),
            cx,
        )
        .into_any_element()
    }

    /// The settings archive inside the new-core card: a button that picks the file, and what it
    /// means under it — or the picked file's name with a button that drops it. Picking a file
    /// picks the card. Like the demo tick it cannot change while an install is under way.
    fn archive_choice(&self, cx: &mut Context<Self>) -> AnyElement {
        let live = self
            .backend
            .read(cx)
            .core_new
            .as_ref()
            .is_some_and(|job| !job.phase.ended());
        let picked = self.archive.as_ref().map(|path| {
            path.file_name().map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            )
        });
        let mut row = h_flex()
            .flex_wrap()
            .items_center()
            .gap(design::ui_px(cx, 6.0))
            .child(
                MoonButton::new("cw-opt-new-archive")
                    .ghost()
                    .disabled(live)
                    .label(t!("connect_wizard.start.archive").to_string())
                    .on_click(cx.listener(|this, _, window, cx| this.browse_archive(window, cx)))
                    .render(),
            );
        if picked.is_some() && !live {
            row = row.child(
                MoonButton::new("cw-opt-new-archive-clear")
                    .ghost()
                    .label(t!("connect_wizard.start.archive_clear").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.archive = None;
                        cx.notify();
                    }))
                    .render(),
            );
        }
        let description = match picked {
            Some(file) => t!("connect_wizard.start.archive_picked", file = file),
            None => t!("connect_wizard.start.archive_desc"),
        };
        v_flex()
            .pt(design::ui_px(cx, 8.0))
            .gap(design::ui_px(cx, 2.0))
            .child(row)
            .child(note(description.to_string(), cx))
            .into_any_element()
    }

    /// One way to connect a core, as a card the user picks. The card is returned as itself, so a
    /// caller can put a control of its own under the title and description.
    pub(super) fn option(
        &self,
        branch: Branch,
        title: String,
        description: String,
        badge: Option<(String, MoonTone)>,
        cx: &mut Context<Self>,
    ) -> MoonSelectableCard {
        // The system the new core runs on, where the card means one.
        let system = match branch {
            Branch::Local => Some(System::here()),
            Branch::NewCore | Branch::Move => Some(System::Linux),
            Branch::Attach | Branch::ByKey | Branch::Login => None,
        };
        let id = match branch {
            Branch::Local => "cw-opt-local",
            Branch::NewCore => "cw-opt-new",
            Branch::ByKey => "cw-opt-key",
            Branch::Move => "cw-opt-move",
            // Neither has a card: the question of the by-key branch and a core's card lead there.
            Branch::Attach | Branch::Login => "cw-opt-none",
        };
        MoonSelectableCard::new(id)
            .selected(self.choice == branch)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.choice = branch;
                cx.notify();
            }))
            .child(option_body(system, title, description, badge, cx))
    }
}

/// The demo tick, labelled, with its `description` under it — the block under a card's own text.
///
/// The tick sits in a row of its own so that it is only as wide as its box and label. Put
/// straight into the column it stretches across the card, and a click meant to pick the card —
/// anywhere on that line — turns the demo on instead.
pub(super) fn demo_tick(
    tick: MoonCheckbox,
    description: String,
    cx: &App,
) -> impl IntoElement + use<> {
    v_flex()
        .pt(design::ui_px(cx, 8.0))
        .gap(design::ui_px(cx, 2.0))
        .child(
            h_flex().child(
                div()
                    .debug_selector(|| "cw-demo-tick".into())
                    .child(tick.label(t!("connect_wizard.start.demo").to_string())),
            ),
        )
        .child(note(description, cx))
}

/// A card's title with the logo of its `system`, its badge and its description.
pub(super) fn option_body(
    system: Option<System>,
    title: String,
    description: String,
    badge: Option<(String, MoonTone)>,
    cx: &App,
) -> impl IntoElement {
    v_flex()
        .gap(design::ui_px(cx, 4.0))
        .child(
            h_flex()
                .flex_wrap()
                .items_center()
                .gap(design::ui_px(cx, 8.0))
                .children(system.map(|system| system_logo(system, cx)))
                .child(
                    div()
                        .debug_selector(|| "cw-option-title".into())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgba_from(MoonPalette::active(cx).text, 1.0))
                        .child(title),
                )
                .children(badge.map(|(label, tone)| MoonBadge::new(label).tone(tone).render())),
        )
        .child(note(description, cx).debug_selector(|| "cw-option-description".into()))
}

#[cfg(test)]
mod tests;
