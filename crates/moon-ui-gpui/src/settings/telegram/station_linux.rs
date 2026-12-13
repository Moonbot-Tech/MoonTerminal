//! The station server's own Linux packages on the Station overview: what the last check found,
//! "Update Linux" behind a confirmation, the night switch with its hour, and the journal of what
//! happened. The state comes with every read of the station (the helper's `status`, kept in
//! `BotState::linux`); the actions are station jobs (`Job::LinuxUpdate`, `Job::LinuxAuto`), and
//! each job's end reads the station again, so the card shows what the server did.

use gpui::prelude::FluentBuilder as _;
use gpui::*;
use jiff::tz::TimeZone;
use moon_core::station_api::linux::{LinuxOwner, LinuxPhase, LinuxUpdate};
use moon_remote::ssh::Target;
use moon_ui::{
    MoonButton, MoonButtonSize, MoonButtonVariant, MoonCheckbox, MoonDropdown, MoonGroupBox,
    MoonPalette, h_flex, rgba_from, v_flex,
};
use rust_i18n::t;

use super::super::SettingsView;
use crate::backend::station::job::Job;
use crate::design;
use crate::panels::{RadioMark, radio_items};

/// The state line's colour, as the Core status panel colours a core's Linux line: red for a
/// failure, amber while something critical waits or an installation runs, the text colour
/// otherwise.
pub(super) fn state_color(linux: &LinuxUpdate, p: MoonPalette) -> u32 {
    if linux.phase == LinuxPhase::Failed || !linux.check_error.is_empty() {
        p.red
    } else if linux.busy() || (linux.owner == LinuxOwner::Station && linux.critical > 0) {
        p.amber
    } else {
        p.text
    }
}

/// A server time in the terminal's display zone, day and minute.
fn when(at: i64, zone: &TimeZone) -> String {
    moon_core::util::display_time::at(at, zone)
        .map(|at| at.strftime("%d.%m %H:%M").to_string())
        .unwrap_or_default()
}

/// The muted line under the state: when the last check finished, and a failure's own words.
pub(super) fn checked_note(linux: &LinuxUpdate, zone: &TimeZone) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(at) = linux.checked {
        parts.push(t!("telegram.server.linux_checked", at = when(at, zone)).to_string());
    }
    let why = match linux.phase {
        LinuxPhase::Failed => linux.detail.as_str(),
        _ => linux.check_error.as_str(),
    };
    if !why.is_empty() {
        parts.push(t!("station.detail", detail = why).to_string());
    }
    (!parts.is_empty()).then(|| parts.join("\n"))
}

/// The journal, newest first: its time in the terminal's zone and what happened.
pub(super) fn journal_lines(linux: &LinuxUpdate, zone: &TimeZone) -> Vec<String> {
    linux
        .events
        .iter()
        .rev()
        .map(|event| {
            format!(
                "{} — {}",
                when(event.at, zone),
                moon_tg::linux_event_text(event)
            )
        })
        .collect()
}

/// What the confirmation says before "Update Linux": what is installed, and that the station is
/// away while the server reboots.
pub(super) fn confirm_body(linux: &LinuxUpdate) -> String {
    let what = match linux.count {
        Some(count) if count > 0 => {
            t!("telegram.server.linux_confirm_count", count = count).to_string()
        }
        _ => t!("telegram.server.linux_confirm_reboot_only").to_string(),
    };
    format!("{what}\n\n{}", t!("telegram.server.linux_confirm_away"))
}

impl SettingsView {
    /// The overview's Linux card, once the station was read; `None` before, and from a helper
    /// that keeps no Linux state.
    pub(super) fn station_linux_block(
        &self,
        target: &Target,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let backend = self.backend.read(cx);
        let linux = backend.station.bot.as_ref()?.linux.clone()?;
        let busy = backend.station.busy();
        let zone = moon_core::util::display_time::zone_or_utc(backend.header_clock_zone());
        let p = MoonPalette::active(cx);
        let state_color = state_color(&linux, p);
        let mut section = MoonGroupBox::new("station-linux")
            .child(crate::settings::common::group_title(
                t!("telegram.server.linux_section").to_string(),
                cx,
            ))
            .padding(14.0)
            .gap(10.0)
            .child(
                div()
                    .debug_selector(|| "station-linux-state".into())
                    .text_color(rgba_from(state_color, 1.0))
                    .child(moon_tg::linux_line(&linux)),
            );
        if let Some(note) = checked_note(&linux, &zone) {
            section = section.child(
                crate::settings::common::cap_prose(div(), cx)
                    .debug_selector(|| "station-linux-note".into())
                    .text_color(rgba_from(p.text_muted, 1.0))
                    .child(note),
            );
        }
        match linux.owner {
            LinuxOwner::Station => {}
            LinuxOwner::Moonbot => {
                return Some(
                    section
                        .child(self.server_bot_hint("telegram.server.linux_moonbot_hint", cx))
                        .into_any_element(),
                );
            }
            LinuxOwner::None => return Some(section.into_any_element()),
        }
        let section = section
            .child(self.station_linux_actions(target, &linux, busy, cx))
            .child(self.station_linux_switch(target, &linux, busy, cx));
        let lines = journal_lines(&linux, &zone);
        let section = match lines.is_empty() {
            true => section,
            false => section.child(self.more_note(
                "station-linux-journal",
                vec![(String::new(), lines.join("\n"))],
                cx,
            )),
        };
        Some(section.into_any_element())
    }

    /// "Update Linux": offered by the helper's own rule ([`LinuxUpdate::startable`]), primary
    /// while something critical waits, behind a confirmation that says the station goes away
    /// for the reboot. The job carries the revision this card shows.
    fn station_linux_actions(
        &self,
        target: &Target,
        linux: &LinuxUpdate,
        busy: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let target = target.clone();
        let revision = linux.revision;
        let body = confirm_body(linux);
        let button = MoonButton::new("station-linux-update")
            .size(design::CONTROL_TIER)
            .label(t!("telegram.server.linux_update").to_string())
            .disabled(busy || !linux.startable())
            .when(linux.critical > 0, |b| b.primary())
            .on_click(cx.listener(move |_, _, window, cx| {
                let view = cx.entity().downgrade();
                // The dialog starts the installation at most once.
                let job = std::cell::Cell::new(Some(Job::LinuxUpdate {
                    target: target.clone(),
                    revision,
                }));
                super::confirm_danger(
                    window,
                    cx,
                    format!("{}?", t!("telegram.server.linux_update")),
                    body.clone(),
                    t!("telegram.server.linux_update_confirm").to_string(),
                    std::rc::Rc::new(move |_, app| {
                        let Some(job) = job.take() else {
                            return;
                        };
                        let _ = view.update(app, |this, cx| this.server_bot_run(Ok(job), cx));
                    }),
                );
            }))
            .render();
        h_flex()
            .debug_selector(|| "station-linux-actions".into())
            .w_full()
            .min_w_0()
            .flex_wrap()
            .gap(design::ui_px(cx, 8.0))
            .child(button)
            .into_any_element()
    }

    /// The night switch and its hour: critical updates installed at that hour of the server's
    /// clock, the server rebooted when they need it. Both go to the server as one job.
    fn station_linux_switch(
        &self,
        target: &Target,
        linux: &LinuxUpdate,
        busy: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let label = t!("telegram.server.linux_auto").to_string();
        let hour = linux.hour;
        let switch_target = target.clone();
        let switch = MoonCheckbox::new("station-linux-auto")
            .checked(linux.auto)
            .disabled(busy || linux.busy())
            .label(label.clone())
            .on_change(cx.listener(move |this, on: &bool, _, cx| {
                let job = Job::LinuxAuto {
                    target: switch_target.clone(),
                    on: *on,
                    hour,
                };
                this.server_bot_run(Ok(job), cx);
            }));
        let caption = t!("telegram.server.linux_auto_hint", zone = linux.zone).to_string();
        let view = cx.entity().downgrade();
        let hour_target = target.clone();
        let options: Vec<_> = (0u8..24)
            .map(|h| {
                (
                    usize::from(h),
                    SharedString::from(format!("station-linux-hour-{h}")),
                    SharedString::from(format!("{h:02}:00")),
                )
            })
            .collect();
        let items = radio_items(
            options,
            usize::from(hour),
            RadioMark::Check,
            move |app, row: usize| {
                let Ok(picked) = u8::try_from(row) else {
                    return;
                };
                let job = Job::LinuxAuto {
                    target: hour_target.clone(),
                    on: true,
                    hour: picked,
                };
                let _ = view.update(app, |this, cx| this.server_bot_run(Ok(job), cx));
            },
        );
        let picker = MoonDropdown::new("station-linux-hour")
            .label(SharedString::from(format!("{hour:02}:00")))
            .trigger_caret(true)
            .trigger_caret_end(true)
            .trigger_variant(MoonButtonVariant::Soft)
            .trigger_size(MoonButtonSize::density(cx))
            .trigger_width(design::font_w(cx, 80.0))
            .fit_menu_width(80.0, 200.0)
            .disabled(busy || linux.busy() || !linux.auto)
            .items(items);
        v_flex()
            .debug_selector(|| "station-linux-switch".into())
            .w_full()
            .min_w_0()
            .gap(design::ui_px(cx, 6.0))
            .child(crate::settings::common::checkbox_with_caption(
                "station-linux-auto",
                &label,
                switch,
                caption,
                cx,
            ))
            .child(
                h_flex()
                    .items_center()
                    .gap(design::ui_px(cx, 8.0))
                    .child(
                        div()
                            .text_size(design::t_body(cx))
                            .text_color(rgba_from(MoonPalette::active(cx).text_muted, 1.0))
                            .child(t!("telegram.server.linux_hour").to_string()),
                    )
                    .child(picker),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
