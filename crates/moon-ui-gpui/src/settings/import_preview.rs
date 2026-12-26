//! MoonBot settings import preview overlay.
//! The overlay has Loading, Error, and Ready states. Parsing and planning run on the background
//! executor so large clipboard buffers do not block the UI. Ready groups terminal, hotkey, chart,
//! group-local, command, warning, and unsupported items; offers per-item selection, light/dark color
//! swatches, and target-core selection; and applies selected local items to the draft through
//! `apply_local`. Save later persists the draft to disk.

use std::collections::HashSet;

use gpui::*;
use moon_ui::{
    MoonButton, MoonCheckbox, MoonPalette, MoonScrollableElement, StyledExt, h_flex, rgba_from,
    v_flex,
};
use rust_i18n::t;

use super::{SettingsView, badges, interface, lines};
use crate::design;
use moon_core::config::moonbot_import::plan::SettingChange;
use moon_core::config::moonbot_import::{self, MoonBotImportPlan, PlanContext};

mod wording;

/// Completed import plan and current user selection.
pub(super) struct ImportReady {
    plan: MoonBotImportPlan,
    /// Selected item IDs; initially all changed local items, excluding no-op matches.
    selected: HashSet<String>,
    /// Per-core targets as `(ServerConfig.id, name, selected)`.
    ///
    /// Initially selects only the first active core in canonical order, or the first core if none
    /// is active, so group-local settings are not silently applied to every window group.
    cores: Vec<(u64, String, bool)>,
}

/// State of an open import preview.
// `Ready` owns the import plan for the open dialog. Boxing it allocates on that cold path only
// after every match site changes, which is a wider edit than this lint.
#[allow(clippy::large_enum_variant)]
pub(super) enum ImportState {
    /// The clipboard passed the MoonBot sniff and is being parsed and planned in the background.
    Loading,
    /// Parsing failed; the error string is displayed in the overlay.
    Error(String),
    /// The plan is ready for selection and application.
    Ready(ImportReady),
}

impl SettingsView {
    fn import_ready(&self) -> Option<&ImportReady> {
        match self.import.as_ref()? {
            ImportState::Ready(r) => Some(r),
            _ => None,
        }
    }

    /// Start MoonBot import from clipboard text.
    ///
    /// A quick sniff rejects unrelated text into the status line without opening the overlay.
    /// Recognized input enters Loading while parsing and planning run on the background executor,
    /// then transitions to Ready or Error.
    pub(super) fn start_moonbot_import(&mut self, cx: &mut Context<Self>) {
        if matches!(self.import, Some(ImportState::Loading)) {
            return; // An import is already in flight.
        }
        let Some(text) = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|t| !t.trim().is_empty())
        else {
            self.import = Some(ImportState::Error(t!("import.clipboard_empty").to_string()));
            cx.notify();
            return;
        };
        // Check for the MBSC marker without decoding; unrelated clipboard text only updates status.
        if !text.contains("MBSC") {
            self.import = Some(ImportState::Error(
                moonbot_import::ImportError::NotFound.to_string(),
            ));
            cx.notify();
            return;
        }
        self.status = None;
        self.import = Some(ImportState::Loading);
        cx.notify();

        // Clone the draft slices needed by the pure `build_plan` function into the background task.
        let (hotkeys, theme, orders, ui_light, cores) = {
            let b = self.backend.read(cx);
            let d = b.preview.as_ref().unwrap_or(&b.config);
            // Rank first, then choose the default target from canonical order so group-local
            // imports initially address the same top-row core the user sees.
            let order = moon_core::session::core_order::CoreOrder::new(d);
            let mut ranked: Vec<&moon_core::config::ServerConfig> = d.servers.iter().collect();
            order.sort_by(&mut ranked, |s| s.id);
            let first_active = ranked
                .iter()
                .copied()
                .find(|s| s.active)
                .or_else(|| ranked.first().copied());
            let first_active_id = first_active.map(|s| s.id);
            (
                d.hotkeys.clone(),
                d.theme.clone(),
                d.orders.clone(),
                d.ui_theme_mode.is_light(),
                ranked
                    .iter()
                    .map(|s| (s.id, s.name.clone(), Some(s.id) == first_active_id))
                    .collect::<Vec<(u64, String, bool)>>(),
            )
        };
        cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            let result = executor
                .spawn(async move {
                    let mb = moonbot_import::parse_clipboard(&text)?;
                    let plan = moonbot_import::plan::build_plan(
                        &mb,
                        &PlanContext {
                            hotkeys: &hotkeys,
                            theme: &theme,
                            orders: &orders,
                            ui_theme_light: ui_light,
                        },
                    );
                    Ok::<_, moonbot_import::ImportError>(plan)
                })
                .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    // Do not resurrect the preview if the settings window closed during loading.
                    if !matches!(this.import, Some(ImportState::Loading)) {
                        return;
                    }
                    this.import = Some(match result {
                        Ok(plan) => {
                            // Initially select only real changes. Matching `same` items remain
                            // visible but unchecked because applying them is a no-op.
                            let selected = plan
                                .local_items()
                                .filter(|c| !c.same)
                                .map(|c| c.id.clone())
                                .collect();
                            ImportState::Ready(ImportReady {
                                plan,
                                selected,
                                cores,
                            })
                        }
                        Err(e) => ImportState::Error(e.to_string()),
                    });
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// Apply selected local items to the draft, rebuild dependent editor state, and report count.
    ///
    /// `apply_local` updates the draft; Save persists it to disk later.
    fn apply_moonbot_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ImportState::Ready(state)) = self.import.take() else {
            self.import = None;
            return;
        };
        let core_ids: Vec<u64> = state
            .cores
            .iter()
            .filter(|(_, _, on)| *on)
            .map(|(id, _, _)| *id)
            .collect();
        let theme_selected = state.selected.contains("ui.theme_mode");
        let applied = self.backend.update(cx, |b, bcx| {
            let p = b.preview.as_mut()?;
            let out = moonbot_import::apply_local(p, &state.plan, &state.selected, &core_ids);
            for id in &out.unknown_ids {
                log::warn!("moonbot import: неизвестный id пункта «{id}» — пропущен");
            }
            // Install a selected UI-theme change immediately, matching the General tab's theme
            // selector, so the palette changes before Save. Chart colors need no special call
            // because windows read
            // the draft every frame.
            if out.applied > 0 && theme_selected {
                crate::install_moon_theme_for_config(p, bcx);
            }
            if out.applied > 0 {
                bcx.notify();
            }
            (!out.ambiguous_target).then_some(out.applied)
        });
        let Some(applied) = applied else {
            self.import = Some(ImportState::Error(
                t!("import.save_connections").to_string(),
            ));
            cx.notify();
            return;
        };
        // Rebuild the editors initialized from the draft. Badges belongs here for the same reason
        // Interface and Lines do, and it was the one missing: `badges::entry_color` snapshots the
        // LIVE colour set into each picker's initial colour while its write closure resolves the
        // set again at write time, so an import that changes sets would leave every picker showing
        // the old colour and then write that stale value into the new set on the next edit.
        if applied > 0 {
            self.iface = interface::build(&self.backend, window, cx);
            self.lines = lines::build(&self.backend, window, cx);
            self.badges = badges::build(&self.backend, window, cx);
            // The theme dropdown carries its own selection and does not re-read the draft on
            // render, so an import that moved the mode has to move the control too. Without this
            // the General tab lists the old theme while the window is already painted in the new
            // one. Import is the only path that writes this field behind the selector's back --
            // `paste_tab` cannot reach it.
            let imported_mode = {
                let b = self.backend.read(cx);
                b.preview.as_ref().unwrap_or(&b.config).ui_theme_mode
            };
            self.theme_mode.update(cx, |state, _| {
                state.set_selected_value(&imported_mode);
            });
        }
        self.status = Some((
            super::StatusMsg::Text(t!("import.applied", n = applied).to_string()),
            false,
        ));
        cx.notify();
    }

    /// Render the import preview over the settings body while `import` is open.
    pub(super) fn import_overlay(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let state = self.import.as_ref()?;
        let p = MoonPalette::active(cx);
        let backdrop = || {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba_from(p.shadow, 0.72))
                .occlude()
        };

        // Render Loading as an Analytics-style status card and Error as a dismissible card.
        match state {
            ImportState::Loading => {
                return Some(
                    backdrop()
                        .child(
                            h_flex()
                                .px(design::ui_px(cx, 14.0))
                                .py(design::ui_px(cx, 7.0))
                                .rounded(design::ui_px(cx, 6.0))
                                .bg(rgba_from(p.panel_high, 1.0))
                                .border_1()
                                .border_color(rgba_from(p.border, 1.0))
                                .text_size(design::t_body(cx))
                                .text_color(rgba_from(p.text_soft, 1.0))
                                .child(t!("import.loading").to_string()),
                        )
                        .into_any_element(),
                );
            }
            ImportState::Error(e) => {
                let card = v_flex()
                    .w(design::font_w_px(cx, 520.0))
                    .gap(design::ui_px(cx, 10.0))
                    .p(design::ui_px(cx, 14.0))
                    .rounded(design::r_container(cx))
                    .border_1()
                    .border_color(rgba_from(p.border, 1.0))
                    .bg(rgba_from(p.shell, 1.0))
                    .occlude()
                    .child(
                        div()
                            .font_bold()
                            .text_size(design::t_title(cx))
                            .child(t!("import.title").to_string()),
                    )
                    .child(div().text_color(rgba_from(p.red, 1.0)).child(e.clone()))
                    .child(
                        MoonButton::new("import-close")
                            .variant(moon_ui::MoonButtonVariant::Neutral)
                            .label(t!("import.cancel").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.import = None;
                                cx.notify();
                            }))
                            .render(),
                    );
                return Some(backdrop().child(card).into_any_element());
            }
            ImportState::Ready(_) => {}
        }
        let state = self.import_ready()?;

        let mut card = v_flex()
            .w(design::font_w_px(cx, 760.0))
            // Use a fixed 88% height rather than `max_h`: the scrollable flex body needs a
            // deterministic parent height or it collapses to zero under automatic sizing.
            .h(relative(0.88))
            .gap(design::ui_px(cx, 8.0))
            .p(design::ui_px(cx, 14.0))
            .rounded(design::r_container(cx))
            .border_1()
            .border_color(rgba_from(p.border, 1.0))
            // Use an opaque background plus `occlude` so the tab beneath neither shows through nor
            // receives clicks.
            .bg(rgba_from(p.shell, 1.0))
            .occlude()
            .child(
                div()
                    .font_bold()
                    .text_size(design::t_title(cx))
                    .child(t!("import.title").to_string()),
            );

        // Build the scrollable body from item groups.
        let mut body = v_flex().gap(design::ui_px(cx, 10.0)).w_full();
        if state.plan.is_empty() {
            body = body.child(
                div()
                    .text_color(rgba_from(p.text_soft, 1.0))
                    .child(t!("import.nothing").to_string()),
            );
        }
        body = body
            .children(self.import_group(cx, "import.group.terminal", &state.plan.terminal, p))
            .children(self.hotkeys_group(cx, &state.plan, p))
            .children(self.chart_columns(cx, &state.plan.chart, p))
            .children(self.import_group(
                cx,
                "import.group.window_group",
                &state.plan.group_items,
                p,
            ));

        // Core checkboxes select the unique window groups that receive group-local items.
        if !state.plan.group_items.is_empty() {
            let all_on = state.cores.iter().all(|(_, _, on)| *on);
            let mut row = h_flex()
                .flex_wrap()
                .gap(design::ui_px(cx, 10.0))
                .child(
                    div()
                        .text_color(rgba_from(p.text_soft, 1.0))
                        .child(t!("import.core_targets").to_string()),
                )
                // The All checkbox toggles every target at once.
                .child(
                    MoonCheckbox::new("imp-core-all")
                        .checked(all_on)
                        .label(t!("import.all_cores").to_string())
                        .on_change(cx.listener(|this, ch: &bool, _, cx| {
                            if let Some(ImportState::Ready(st)) = this.import.as_mut() {
                                let v = *ch;
                                for c in st.cores.iter_mut() {
                                    c.2 = v;
                                }
                                cx.notify();
                            }
                        })),
                );
            for (idx, (_, name, on)) in state.cores.iter().enumerate() {
                row = row.child(
                    MoonCheckbox::new(SharedString::from(format!("imp-core-{idx}")))
                        .checked(*on)
                        .label(name.clone())
                        .on_change(cx.listener(move |this, ch: &bool, _, cx| {
                            if let Some(ImportState::Ready(st)) = this.import.as_mut()
                                && let Some(c) = st.cores.get_mut(idx)
                            {
                                c.2 = *ch;
                                cx.notify();
                            }
                        })),
                );
            }
            body = body.child(row);
        }

        // Show warnings and unsupported items with their reasons.
        for w in &state.plan.warnings {
            body = body.child(
                div()
                    .text_color(rgba_from(p.yellow, 1.0))
                    .child(wording::warning(w)),
            );
        }
        if !state.plan.unsupported.is_empty() {
            let mut group = v_flex().gap_0p5().child(
                div()
                    .font_bold()
                    .child(t!("import.group.unsupported").to_string()),
            );
            for u in &state.plan.unsupported {
                group = group.child(
                    div()
                        // `u.name` is a raw config key or path (`[buy] color = ...`), a value the
                        // user matches against their own file, so this line keeps the data face
                        // even though the reason after it reads as prose.
                        .font_family(design::mono())
                        .text_size(design::t_caption(cx))
                        .text_color(rgba_from(p.text_muted, 1.0))
                        .child(format!(
                            "{} — {}",
                            wording::caption(&u.name),
                            wording::reason(&u.reason)
                        )),
                );
            }
            body = body.child(group);
        }

        // The outer `flex_1 + min_h(0)` consumes the card's remaining height, while the inner
        // `size_full` owns the scrollbar. Without both layers, Scrollable breaks height layout.
        card = card.child(
            div().flex_1().min_h(px(0.0)).w_full().child(
                div()
                    .id("import-preview-body")
                    .size_full()
                    .child(body)
                    .overflow_y_scrollbar(),
            ),
        );

        // Separate the Apply/Cancel footer from the body with a top border.
        card = card.child(
            h_flex()
                .gap(design::ui_px(cx, 8.0))
                .pt(design::ui_px(cx, 8.0))
                .border_t_1()
                .border_color(rgba_from(p.border, 1.0))
                .child(
                    MoonButton::new("import-apply")
                        .primary()
                        .label(t!("import.apply").to_string())
                        .on_click(cx.listener(|this, _, w, cx| this.apply_moonbot_import(w, cx)))
                        .render(),
                )
                .child(
                    MoonButton::new("import-cancel")
                        .variant(moon_ui::MoonButtonVariant::Neutral)
                        .label(t!("import.cancel").to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.import = None;
                            cx.notify();
                        }))
                        .render(),
                ),
        );

        Some(backdrop().child(card).into_any_element())
    }

    /// Render an item's checkbox and values, resolving main TP against the current target groups.
    ///
    /// Args:
    ///     cx: View context used to read the draft configuration and selected target cores.
    ///     item: Planned setting whose label and values are rendered.
    ///     p: Active palette used by the value element.
    ///
    /// Returns:
    ///     One wrapped checkbox-and-value row for the import preview.
    fn change_row(&self, cx: &Context<Self>, item: &SettingChange, p: MoonPalette) -> AnyElement {
        let mut resolved;
        let item = if matches!(
            item.value,
            moonbot_import::plan::PlannedValue::TakeProfitMode(_)
        ) {
            let targets = self
                .import_ready()
                .map(|state| {
                    state
                        .cores
                        .iter()
                        .filter(|(_, _, on)| *on)
                        .map(|(id, _, _)| *id)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let backend = self.backend.read(cx);
            let cfg = backend.preview.as_ref().unwrap_or(&backend.config);
            resolved = item.clone();
            resolved.new = moonbot_import::apply::group_item_preview(cfg, item, &targets);
            &resolved
        } else {
            item
        };
        let state_checked = self
            .import_ready()
            .is_some_and(|st| st.selected.contains(&item.id));
        let id = item.id.clone();
        h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(design::ui_px(cx, 6.0))
            .child(
                MoonCheckbox::new(SharedString::from(format!("imp-{}", item.id)))
                    .checked(state_checked)
                    .label(wording::caption(&item.label))
                    .on_change(cx.listener(move |this, ch: &bool, _, cx| {
                        if let Some(ImportState::Ready(st)) = this.import.as_mut() {
                            if *ch {
                                st.selected.insert(id.clone());
                            } else {
                                st.selected.remove(&id);
                            }
                            cx.notify();
                        }
                    })),
            )
            .child(value_el(item, p, cx))
            .into_any_element()
    }

    /// Render a titled Terminal or Core group of single-line setting changes.
    fn import_group(
        &self,
        cx: &Context<Self>,
        title_key: &'static str,
        items: &[SettingChange],
        p: MoonPalette,
    ) -> Option<AnyElement> {
        if items.is_empty() {
            return None;
        }
        let mut group = v_flex()
            .gap_0p5()
            .child(div().font_bold().child(t!(title_key).to_string()));
        for item in items {
            group = group.child(self.change_row(cx, item, p));
        }
        Some(group.into_any_element())
    }

    /// The keyboard rows the selected hotkey items would leave dead, as `(row title, caption)`.
    ///
    /// The import has no clash check by design, so a key it brings can take another row's binding
    /// — Moonbot's Cancel Buy on the key this layout gave «Новый Long». This says so
    /// before Apply, with the Hotkeys page's own verdict: the selected hotkey items are written
    /// into a copy of the draft through the import's own `apply_local`, and the page's clash index
    /// compares that copy with the draft. Nothing here decides a clash on its own.
    fn import_shadows(
        &self,
        cx: &Context<Self>,
        plan: &moon_core::config::moonbot_import::MoonBotImportPlan,
    ) -> Vec<(String, String)> {
        let Some(state) = self.import_ready() else {
            return Vec::new();
        };
        let picked: HashSet<String> = plan
            .hotkeys
            .iter()
            .filter(|item| !item.same && state.selected.contains(&item.id))
            .map(|item| item.id.clone())
            .collect();
        if picked.is_empty() {
            return Vec::new();
        }
        let b = self.backend.read(cx);
        let draft = b.preview.as_ref().unwrap_or(&b.config);
        let mut after = draft.clone();
        moonbot_import::apply_local(&mut after, plan, &picked, &[]);
        super::hotkeys::newly_shadowed_keys(&draft.hotkeys, &after.hotkeys)
    }

    /// Render mapped hotkeys, including unchanged matches, plus unsupported reasons, the rows the
    /// selected keys would leave dead, and the MoonBot empty-slot summary.
    fn hotkeys_group(
        &self,
        cx: &Context<Self>,
        plan: &moon_core::config::moonbot_import::MoonBotImportPlan,
        p: MoonPalette,
    ) -> Option<AnyElement> {
        if plan.hotkeys.is_empty() && plan.unsupported_hotkeys.is_empty() {
            return None;
        }
        let mut group = v_flex().gap_0p5().child(
            div()
                .font_bold()
                .child(t!("import.group.hotkeys").to_string()),
        );
        for item in &plan.hotkeys {
            group = group.child(self.change_row(cx, item, p));
        }
        for (row, text) in self.import_shadows(cx, plan) {
            group = group.child(
                div()
                    .text_size(design::t_caption(cx))
                    .text_color(rgba_from(p.red_text, 1.0))
                    .child(t!("hotkeys.clash.after_import", row = row, text = text).to_string()),
            );
        }
        if plan.hotkeys_empty > 0 {
            group = group.child(
                div()
                    .text_size(design::t_caption(cx))
                    .text_color(rgba_from(p.text_muted, 1.0))
                    .child(t!("import.hotkeys_empty_note", n = plan.hotkeys_empty).to_string()),
            );
        }
        if !plan.unsupported_hotkeys.is_empty() {
            group = group.child(
                div()
                    .text_color(rgba_from(p.text_soft, 1.0))
                    .child(t!("import.not_transferred_label").to_string()),
            );
            for u in &plan.unsupported_hotkeys {
                group = group.child(
                    div()
                        .text_size(design::t_caption(cx))
                        .text_color(rgba_from(p.text_muted, 1.0))
                        .child(format!(
                            "{} — {}",
                            wording::caption(&u.name),
                            wording::reason(&u.reason)
                        )),
                );
            }
        }
        Some(group.into_any_element())
    }

    /// Render Chart and Lines colors in Light and Dark columns selected by item ID suffix.
    fn chart_columns(
        &self,
        cx: &Context<Self>,
        items: &[SettingChange],
        p: MoonPalette,
    ) -> Option<AnyElement> {
        if items.is_empty() {
            return None;
        }
        let column = |title_key: &'static str, side: &str| -> AnyElement {
            let mut col = v_flex().flex_1().min_w(px(0.0)).gap_0p5().child(
                div()
                    .text_color(rgba_from(p.text_soft, 1.0))
                    .child(t!(title_key).to_string()),
            );
            for item in items.iter().filter(|c| c.id.ends_with(side)) {
                col = col.child(self.change_row(cx, item, p));
            }
            col.into_any_element()
        };
        Some(
            v_flex()
                .gap_0p5()
                .child(
                    div()
                        .font_bold()
                        .child(t!("import.group.chart").to_string()),
                )
                .child(
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap(design::ui_px(cx, 18.0))
                        .child(column("import.col_light", ".light"))
                        .child(column("import.col_dark", ".dark")),
                )
                .into_any_element(),
        )
    }
}

/// Render color values as current-to-new swatches and other values as muted text.
///
/// A matching `same` item shows one value with a match marker instead of an arrow.
fn value_el(item: &SettingChange, p: MoonPalette, cx: &Context<SettingsView>) -> AnyElement {
    use moon_core::config::moonbot_import::plan::PlannedValue;
    let muted = |s: String| {
        div()
            // These are the OLD and NEW values of one setting, drawn side by side with an arrow
            // between them so the user can compare them before overwriting a config. That is the
            // definition of data here, so they keep the mono face the flipped Settings root would
            // otherwise take away.
            .font_family(design::mono())
            .text_size(design::t_caption(cx))
            .text_color(rgba_from(p.text_muted, 1.0))
            .child(s)
    };
    if let PlannedValue::Rgb(new_rgb) = item.value {
        let swatch = |rgb: [u8; 3]| {
            div()
                .w(design::ui_px(cx, 14.0))
                .h(design::ui_px(cx, 14.0))
                .rounded(px(3.0))
                .border_1()
                .border_color(rgba_from(p.border, 1.0))
                .bg(gpui::rgb(u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]])))
        };
        let mut row = h_flex().items_center().gap(design::ui_px(cx, 4.0));
        if item.same {
            return row
                .child(swatch(new_rgb))
                .child(muted(format!("· {}", t!("import.same"))))
                .into_any_element();
        }
        if let Some(cur) = hex_to_rgb(&wording::preview_value(&item.current)) {
            row = row.child(swatch(cur));
        }
        return row
            .child(muted("→".into()))
            .child(swatch(new_rgb))
            .into_any_element();
    }
    if item.same {
        return muted(format!(
            "{} · {}",
            wording::preview_value(&item.new),
            t!("import.same")
        ))
        .into_any_element();
    }
    muted(format!(
        "{} → {}",
        wording::preview_value(&item.current),
        wording::preview_value(&item.new)
    ))
    .into_any_element()
}

/// Parse the `#RRGGBB` format produced by `plan::rgb_hex` into RGB bytes.
fn hex_to_rgb(s: &str) -> Option<[u8; 3]> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}
