//! Standalone scoped Report window opened from Analytics and from the shared coin menu's strategy
//! and coin entries.

use super::*;

/// Height of the standalone Report title bar.
pub(super) const REPORT_HEADER_H: f32 = 34.0;
const REPORT_WINDOW_W: f32 = 1640.0;
const REPORT_WINDOW_H: f32 = 1100.0;
const REPORT_WINDOW_TOP: f32 = 180.0;
const REPORT_WINDOW_MARGIN: f32 = 24.0;
const REPORT_WINDOW_MIN_W: f32 = 900.0;
const REPORT_WINDOW_MIN_H: f32 = 520.0;

/// Track independent Report windows by handle so a closed window stops adding an offset.
#[derive(Default)]
struct MultiCoinWindows(Vec<AnyWindowHandle>);

impl gpui::Global for MultiCoinWindows {}

/// Only the reusable Report window owns the persisted bounds.
fn persists_report_bounds(subject: &ReportScopeSubject) -> bool {
    !matches!(subject, ReportScopeSubject::Coins { .. })
}

/// Offset each independent Report by 24 pixels, keeping its title bar reachable.
fn cascade_report_bounds(
    mut bounds: Bounds<Pixels>,
    visible: Option<Bounds<Pixels>>,
    already_open: usize,
) -> Bounds<Pixels> {
    let offset = px(REPORT_WINDOW_MARGIN * (already_open + 1) as f32);
    bounds.origin.x += offset;
    bounds.origin.y += offset;
    if let Some(visible) = visible {
        let title_reach = px(2.0 * REPORT_WINDOW_MARGIN);
        bounds.origin.x = bounds.origin.x.min(visible.right() - title_reach);
        bounds.origin.y = bounds.origin.y.min(visible.bottom() - title_reach);
    }
    bounds
}

/// Fit the requested large Report window inside one display's usable desktop.
///
/// Args:
///     visible: Selected display bounds excluding taskbar or dock areas.
///
/// Returns:
///     Global initial window bounds, or the preferred primary-screen fallback.
fn initial_report_bounds(visible: Option<Bounds<Pixels>>) -> Bounds<Pixels> {
    let Some(visible) = visible else {
        return Bounds {
            origin: point(px(120.0), px(REPORT_WINDOW_TOP)),
            size: size(px(REPORT_WINDOW_W), px(REPORT_WINDOW_H)),
        };
    };

    let width =
        REPORT_WINDOW_W.min((f32::from(visible.size.width) - 2.0 * REPORT_WINDOW_MARGIN).max(1.0));
    let height =
        REPORT_WINDOW_H.min((f32::from(visible.size.height) - 2.0 * REPORT_WINDOW_MARGIN).max(1.0));
    let spare_y = (f32::from(visible.size.height) - height).max(0.0);
    let edge_y = REPORT_WINDOW_MARGIN.min(spare_y / 2.0);
    let min_y = f32::from(visible.origin.y) + edge_y;
    let max_y = f32::from(visible.origin.y) + f32::from(visible.size.height) - height - edge_y;
    let y = (f32::from(visible.origin.y) + REPORT_WINDOW_TOP).clamp(min_y, max_y);

    Bounds {
        origin: point(
            px(f32::from(visible.origin.x) + (f32::from(visible.size.width) - width) / 2.0),
            px(y),
        ),
        size: size(px(width), px(height)),
    }
}

/// Restore saved Report geometry inside the selected display's current usable desktop.
///
/// Exact bounds survive while safe. Resolution, DPI, or work-area changes clamp an oversized or
/// edge-crossing rectangle without discarding the user's retained placement. Unusable dimensions
/// fall back to the normal large initial geometry.
///
/// Args:
///     saved: Last persisted standalone Report rectangle.
///     visible: Selected fallback display bounds.
///     saved_rect_is_visible: Whether the saved rectangle covers any attached display.
///
/// Returns:
///     Reachable saved bounds clamped to the current display, or safe initial bounds.
fn restored_report_bounds(
    saved: Option<moon_core::config::GeomRect>,
    visible: Option<Bounds<Pixels>>,
    saved_rect_is_visible: bool,
) -> Bounds<Pixels> {
    let fallback = initial_report_bounds(visible);
    let Some(saved) = saved.filter(|_| saved_rect_is_visible) else {
        return fallback;
    };
    let minimum_width = REPORT_WINDOW_MIN_W.min(f32::from(fallback.size.width));
    let minimum_height = REPORT_WINDOW_MIN_H.min(f32::from(fallback.size.height));
    let saved_width = saved.w as f32;
    let saved_height = saved.h as f32;
    if saved_width < minimum_width || saved_height < minimum_height {
        return fallback;
    }
    let Some(visible) = visible else {
        return Bounds {
            origin: point(px(saved.x as f32), px(saved.y as f32)),
            size: size(px(saved_width), px(saved_height)),
        };
    };

    let visible_x = f32::from(visible.origin.x);
    let visible_y = f32::from(visible.origin.y);
    let width = saved_width.min(f32::from(visible.size.width));
    let height = saved_height.min(f32::from(visible.size.height));
    let max_x = visible_x + f32::from(visible.size.width) - width;
    let max_y = visible_y + f32::from(visible.size.height) - height;
    Bounds {
        origin: point(
            px((saved.x as f32).clamp(visible_x, max_x)),
            px((saved.y as f32).clamp(visible_y, max_y)),
        ),
        size: size(px(width), px(height)),
    }
}

/// Build the Report title bar with width reset and native window controls.
///
/// Under the Facet skin the bar paints no fill, so the window backdrop shows through it, and its
/// bottom border becomes a rule that fades toward the window edges.
///
/// Args:
///     p: Active MoonUI palette.
///     table_state: Retained table state reset by the header action.
///     title: Localized Report title with an optional sole-core suffix.
///     cx: Application context used for responsive sizing.
///
/// Returns:
///     The standalone Report header element.
pub(super) fn report_header(
    p: MoonPalette,
    table_state: &Entity<MoonDataTableState>,
    title: String,
    cx: &App,
) -> impl IntoElement {
    h_flex()
        .id("report-window-header")
        .relative()
        .flex_none()
        .w_full()
        .h(design::fit_h_px(cx, REPORT_HEADER_H, 13.0, 10.5))
        .items_center()
        .gap(design::ui_px(cx, 8.0))
        .pl(design::ui_px(cx, design::titlebar_leading_inset()))
        .pr(design::ui_px(cx, 6.0))
        .border_b_1()
        .border_color(rgb(p.border))
        // Facet skin: the bar paints no fill, so the window backdrop's top light shows through,
        // and its bottom border becomes a rule that fades toward the window edges.
        .when(!design::is_facet(cx), |this| this.bg(rgb(p.shell_high)))
        .when(design::is_facet(cx), |this| {
            design::facet_bottom_rule(this, design::facet_ink(p, design::FACET_CHROME_RULE))
        })
        .child(
            MoonWindowFrame::tool("report-titlebar-title", 0.0)
                .title_cluster(title, cx)
                .h_full()
                .flex_1()
                .min_w_0(),
        )
        .child(crate::persistence::table_persist::reset_button(
            "report-reset-widths-window",
            table_state,
        ))
        .when(design::show_custom_window_controls(), |this| {
            this.child(
                MoonWindowFrame::tool("report-window-frame-visual", 0.0)
                    .controls(moon_ui::MoonWindowFrameControls::MinimizeMaximizeClose)
                    .header_height(REPORT_HEADER_H)
                    .show_controls(true)
                    .visual_controls(cx),
            )
        })
}

/// Build the standalone visual title, appending a resolved sole selected core.
///
/// Empty selection means all cores and therefore never implies a sole choice, even when only one
/// core is currently connected. Multi-selection and stale unresolved identities keep the base
/// title unchanged.
///
/// Args:
///     selected: Explicitly selected core identities; empty means All.
///     cores: Resolved core identities and display names.
///
/// Returns:
///     Localized base title with the resolved sole-core suffix when applicable.
pub(super) fn report_title(
    selected: &std::collections::HashSet<u64>,
    cores: &[(u64, String)],
) -> String {
    let base = crate::persistence::panel_meta::panel_title("Report").to_string();
    if selected.len() != 1 {
        return base;
    }
    let uid = selected.iter().next().copied();
    cores
        .iter()
        .find(|(core_uid, _)| Some(*core_uid) == uid)
        .map_or(base.clone(), |(_, name)| format!("{base} — {name}"))
}

/// Build the standalone title for one exact subject: a strategy name or a coin.
pub(super) fn scoped_report_title(subject: &str) -> String {
    format!(
        "{} — {subject}",
        crate::persistence::panel_meta::panel_title("Report")
    )
}

impl ReportPanel {
    /// Resolve the one exact strategy named by the current selection.
    fn selected_strategy_name(&self) -> Option<&str> {
        self.selected_strategies.as_ref().and_then(|selected| {
            if selected.len() != 1 {
                return None;
            }
            let key = selected.iter().next()?;
            self.strategies
                .iter()
                .find(|strategy| strategy.key == *key)
                .map(|strategy| strategy.name.as_str())
        })
    }

    /// Resolve the subject the standalone title names, if any.
    ///
    /// One exact strategy wins; otherwise a coin-scoped window names its coin while the coin
    /// field still holds exactly the text the scope seeded. `None` leaves the core title.
    fn standalone_title_subject(&self) -> Option<String> {
        self.selected_strategy_name()
            .map(str::to_owned)
            .or_else(|| {
                self.scoped_coin
                    .as_deref()
                    .filter(|seeded| *seeded == self.coin_query)
                    .map(|seeded| {
                        self.exact_coins
                            .as_deref()
                            .map_or_else(|| seeded.trim().to_string(), plural_scope_title)
                    })
            })
    }

    /// Resolve the visible title from the same exact strategy or coin selection as the query.
    pub(super) fn standalone_title(&self) -> String {
        self.standalone_title_subject().map_or_else(
            || report_title(&self.sel_cores, &self.cores),
            |subject| scoped_report_title(&subject),
        )
    }

    /// Queue native and locale-tracked title updates after a standalone filter edit.
    ///
    /// Deferral is required because the strategy callback runs while this window is already being
    /// updated; the captured selection makes a later locale switch rebuild the same new title.
    pub(super) fn sync_standalone_window_title(&self, cx: &mut Context<Self>) {
        if !self.standalone {
            return;
        }
        let Some(handle) = self.standalone_window else {
            return;
        };
        let title = self.standalone_title();
        let subject = self.standalone_title_subject();
        let title_coins = self
            .scoped_coin
            .as_deref()
            .filter(|seeded| *seeded == self.coin_query && self.selected_strategy_name().is_none())
            .and_then(|_| self.exact_coins.clone());
        let selected = self.sel_cores.clone();
        let cores = self.cores.clone();
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, app| {
                window.set_window_title(&title);
                crate::window::titles::retitle(
                    handle,
                    move |_| {
                        if let Some(coins) = &title_coins {
                            return scoped_report_title(&plural_scope_title(coins));
                        }
                        subject
                            .as_deref()
                            .map_or_else(|| report_title(&selected, &cores), scoped_report_title)
                    },
                    app,
                );
            });
        });
    }
}

/// Open a new multi-coin Report or retarget the singleton used for individual subjects.
///
/// Args:
///     backend: Shared backend holding singleton handles.
///     scope: Exact replacement Report scope.
///     owner: Optional owner window: Analytics, or the window whose coin menu was clicked.
///     owner_display: Owner display fallback for placement.
///     cx: Application context used to update or create the window.
///
/// Returns:
///     Nothing; window creation failures leave the existing application state usable.
pub fn open_scoped(
    backend: Entity<Backend>,
    scope: ReportScope,
    owner: Option<AnyWindowHandle>,
    owner_display: Option<DisplayId>,
    cx: &mut App,
) {
    // A bulk action can start in the singleton itself, so its destination must be independent.
    let singleton = persists_report_bounds(&scope.subject);
    let existing = if singleton {
        let backend = backend.read(cx);
        (backend.report_window, backend.report_window_view.clone())
    } else {
        (None, None)
    };
    if let (Some(handle), Some(view)) = existing {
        let next = scope.clone();
        let title_text = scoped_report_title(&next.title_subject());
        let title_subject = next.title_subject();
        if handle
            .update(cx, |_, window, app| {
                let updated = view
                    .update(app, |panel, panel_cx| {
                        panel.apply_scope(next, window, panel_cx);
                    })
                    .is_ok();
                if updated {
                    window.set_window_title(&title_text);
                    crate::window::titles::retitle(
                        handle.into(),
                        move |_| scoped_report_title(&title_subject),
                        app,
                    );
                    window.activate_window();
                }
                updated
            })
            .is_ok_and(|updated| updated)
        {
            return;
        }
    }

    let group = report_group_for_core(&backend, scope.core_uid(), cx);
    let saved = backend.read(cx).layout.report_window;
    let saved_rect = saved.map(|geometry| Bounds {
        origin: point(px(geometry.x as f32), px(geometry.y as f32)),
        size: size(px(geometry.w as f32), px(geometry.h as f32)),
    });
    // Report judges its saved rectangle here, before `restored_report_bounds` CLAMPS it into the
    // visible area below: a rectangle on no display is replaced by the initial geometry rather
    // than clamped onto an edge. Judged by the area covered, like the display choice below: a
    // corner a few pixels past a monitor's edge is still a window on that monitor, not a reason
    // to forget where the user put it.
    let saved_rect_is_visible = saved_rect
        .is_some_and(|rect| crate::window::windowing::most_covered_display_id(rect, cx).is_some());
    let display_id = crate::window::windowing::saved_or_owner_display_id(
        saved.and_then(|geometry| geometry.display_uuid),
        saved_rect,
        owner,
        owner_display,
        cx,
    );
    let display = display_id
        .and_then(|display_id| cx.find_display(display_id))
        .or_else(|| cx.primary_display());
    let visible = display.as_ref().map(|display| display.visible_bounds());
    let zoom = moon_ui::MoonTheme::content_zoom(cx);
    let minimum = size(
        px(REPORT_WINDOW_MIN_W * zoom),
        px(REPORT_WINDOW_MIN_H * zoom),
    );
    // Saved Reports retain their own recovery rules, including the fallback for a lost display.
    let mut bounds = if saved.is_some() {
        restored_report_bounds(saved, visible, saved_rect_is_visible)
    } else {
        crate::window::windowing::ToolWindow::Report.bounds(None, visible, || None, minimum)
    };
    if !singleton {
        let live = cx.windows();
        let windows = cx.default_global::<MultiCoinWindows>();
        windows.0.retain(|handle| live.contains(handle));
        // Leave the first unsaved Report centred. Other Reports need distinct title bars.
        if saved.is_some() || !windows.0.is_empty() {
            bounds = cascade_report_bounds(bounds, visible, windows.0.len());
        }
    }
    let title_scope = scope.clone();
    let title = move |_: &App| scoped_report_title(&title_scope.title_subject());
    let mut options = crate::window::windowing::tool_window_options(
        title(cx),
        crate::window::windowing::restored_window_bounds(saved.filter(|_| singleton), bounds),
        Some(minimum),
        owner,
    );
    options.display_id = display.map(|display| display.id());
    let backend_for_window = backend.clone();
    let open_span = crate::diag::stall::span(crate::diag::stall::StallKind::Open, "report");
    let opened = cx.open_window(options, move |window, cx| {
        crate::window::windowing::configure_shell_clear_color(window, cx);
        let panel = cx.new(|cx| {
            ReportPanel::new_with_scope(backend_for_window.clone(), group, Some(scope), window, cx)
        });
        panel.update(cx, |panel, panel_cx| {
            panel.mark_standalone(window, singleton, panel_cx)
        });
        if singleton {
            backend_for_window.update(cx, |backend, _| {
                backend.report_window_view = Some(panel.downgrade());
            });
        }
        cx.new(|cx| {
            crate::window::windowing::frame(
                Root::new(panel, window, cx)
                    .background_policy(moon_ui::MoonBackgroundPolicy::Opaque),
            )
        })
    });
    drop(open_span);
    match opened {
        Ok(handle) => {
            if singleton {
                backend.update(cx, |backend, _| {
                    backend.report_window = Some(handle);
                });
            } else {
                cx.default_global::<MultiCoinWindows>()
                    .0
                    .push(handle.into());
            }
            crate::window::titles::track(handle.into(), owner.is_some(), title, cx);
            crate::window::windowing::activate_new_window(handle.into(), cx);
        }
        Err(error) => log::warn!("report window could not be opened: {error:#}"),
    }
}

#[cfg(test)]
mod tests;
