//! Auto rail row rendering and the shared dock host.

use super::*;

/// Separator between the rail summary's three rendered segments.
///
/// Must match `workspace.summary`'s own spacing byte for byte (space, U+00B7 MIDDLE DOT, space):
/// the tooltip still renders that original one-string value, so a mismatch would put two
/// different-looking separators on screen at once.
pub(super) const SUMMARY_SEP: &str = " · ";

/// Render the absolute-fill host used by both Classic and Auto around the one DockArea.
///
/// Args:
///     dock: Shared group dock entity.
///
/// Returns:
///     Full-height flexible clipped body that does not create another dock or panel instance. The
///     explicit cross-axis height is required because MoonUI's horizontal flex centers children
///     and the absolute DockArea child contributes no intrinsic height of its own.
pub(super) fn dock_host(dock: Entity<moon_ui::DockArea>) -> Div {
    div()
        .relative()
        .flex_1()
        .h_full()
        .w_full()
        .min_h_0()
        .overflow_hidden()
        .child(
            div()
                .absolute()
                .top_0()
                .right_0()
                .bottom_0()
                .left_0()
                .child(dock),
        )
}

/// Render one virtualized Overview, group, or configured-core row.
///
/// Args:
///     item: Flattened roster item.
///     density: Current responsive rail rung.
///     run: Slots and exchange-heading preference resolved once per rail render.
///     p: Active Moon palette.
///     backend: Shared state used by click actions.
///     current_group: Group window that owns this rail.
///     cx: Application context used for scaled geometry and callbacks.
///
/// Returns:
///     Complete fixed-height row with localized status and tooltip behavior.
pub(super) fn render_rail_item(
    item: RailItem,
    density: WorkspaceRailDensity,
    run: RailRun,
    p: MoonPalette,
    backend: Entity<Backend>,
    current_group: String,
    cx: &mut App,
) -> AnyElement {
    match item {
        RailItem::Overview { selected } => {
            let label = t!("workspace.overview").to_string();
            let tooltip = t!("workspace.overview_tip", group = current_group.clone()).to_string();
            let visible = match density {
                WorkspaceRailDensity::Icon => label.chars().next().unwrap_or('?').to_string(),
                WorkspaceRailDensity::Full | WorkspaceRailDensity::Compact => label,
            };
            let click_backend = backend.clone();
            let click_group = current_group.clone();
            rail_row_base("workspace-overview", selected, true, 9.0, 7.0, p, cx)
                // This row is a MODE, not a core: it aggregates every core at once, while every
                // row below it selects exactly one. Weight, a step up in size and a rule beneath
                // separate it from the list it sits on top of, without giving it a surface of its
                // own — the rail already reads as one recessed pane. ONE step up, not `t_title`:
                // the virtual list's row height is fixed and does not track the legacy font-delta
                // channel, so a three-step jump clips its own text at the top of that channel's
                // range.
                .text_size(design::t_body_lg(cx))
                .font_weight(FontWeight::SEMIBOLD)
                .border_b_1()
                .border_color(rgb(p.border_soft))
                // Facet skin: that rule fades toward the rail's edges.
                .when(design::is_facet(cx), |row| {
                    design::facet_bottom_rule(row, design::facet_ink(p, design::FACET_PANEL_RULE))
                })
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .justify_center()
                        .gap(design::ui_px(cx, 7.0))
                        .child(design::status_dot_sized(p.accent, 7.0, cx))
                        .child(div().min_w_0().truncate().child(visible)),
                )
                .tooltip(crate::panels::common::text_tooltip(tooltip))
                .on_click(move |_, _, cx| {
                    click_backend.update(cx, |backend, backend_cx| {
                        backend.select_auto_workspace_core(&click_group, None, backend_cx);
                    });
                })
                .into_any_element()
        }
        RailItem::Server {
            id,
            label,
            short,
            section,
            cores,
            fold,
        } => {
            let compact_label = match density {
                WorkspaceRailDensity::Icon => short.to_string(),
                WorkspaceRailDensity::Full | WorkspaceRailDensity::Compact => label.to_string(),
            };
            let hidden = cores.len();
            let controls = heading_controls(run, density, section, cores, &backend, p, cx);
            render_heading(
                id,
                HeadingLevel::Server,
                controls,
                None,
                Some(crate::problem_report::covers::covered_whole(compact_label)),
                label.to_string(),
                HeadingToggle {
                    fold,
                    hidden,
                    backend,
                },
                density,
                p,
                cx,
            )
        }
        RailItem::Exchange {
            id,
            venue,
            logo,
            section,
            cores,
            nested,
            fold,
        } => {
            let label = crate::controls::venue_section_label(venue.as_ref());
            let tooltip = label.clone();
            let compact_label = match density {
                WorkspaceRailDensity::Icon if logo.is_none() => {
                    Some(label.chars().next().unwrap_or('?').to_string())
                }
                WorkspaceRailDensity::Icon => None,
                WorkspaceRailDensity::Full | WorkspaceRailDensity::Compact => Some(label),
            };
            let hidden = cores.len();
            let controls = heading_controls(run, density, section, cores, &backend, p, cx);
            let level = if nested {
                HeadingLevel::NestedExchange
            } else {
                HeadingLevel::Exchange
            };
            render_heading(
                id,
                level,
                controls,
                logo,
                compact_label.map(|text| {
                    crate::problem_report::covers::covered_if(
                        venue
                            .as_ref()
                            .is_some_and(crate::problem_report::covers::private_venue),
                        text,
                    )
                }),
                tooltip,
                HeadingToggle {
                    fold,
                    hidden,
                    backend,
                },
                density,
                p,
                cx,
            )
        }
        RailItem::Core {
            row,
            is_last_in_section,
            cores,
            nested,
        } => {
            let status = workspace_status_text(row.status);
            let tooltip = workspace_core_tooltip(&row);
            let dot = workspace_status_color(row.status, p);
            let name = match density {
                WorkspaceRailDensity::Icon => row.name.chars().next().unwrap_or('?').to_string(),
                WorkspaceRailDensity::Full | WorkspaceRailDensity::Compact => row.name.clone(),
            };
            let metrics = core_rail_metrics(density);
            // Enlarges for every status the summary's `problem` count includes (`Unavailable` as
            // well as `Problem`, see `workspace.rs`'s roster tally), so a counted row is always
            // findable. Colour still separates severity: `Unavailable` keeps `p.amber` and
            // `Problem` keeps the danger colour via `workspace_status_color`, untouched below —
            // only the pill's danger treatment stays `Problem`-only.
            let dot_size = if matches!(
                row.status,
                WorkspaceCoreStatus::Unavailable | WorkspaceCoreStatus::Problem
            ) {
                metrics.dot_size + design::RAIL_PROBLEM_DOT_STEP
            } else {
                metrics.dot_size
            };
            let vertical_stem = div()
                .absolute()
                .left_0()
                .top_0()
                .w(px(1.0))
                .bg(rgb(p.border_soft))
                .when(is_last_in_section, |stem| stem.h(design::ui_px(cx, 14.5)))
                .when(!is_last_in_section, |stem| stem.bottom_0());
            let scope = RunScope {
                key: RunKey::Core(row.core),
                cores,
                reserve: run.slots,
                // A row that is not Ready shows its CONNECTION dot in the status slot (below), so
                // it offers no runtime status of its own there — and therefore no restart button
                // either.
                offers: RunSlots {
                    status: run.slots.status && row.status == WorkspaceCoreStatus::Ready,
                    ..run.slots
                },
            };
            let ready = row.status == WorkspaceCoreStatus::Ready;
            let mut content = h_flex()
                .size_full()
                .min_w_0()
                .gap(design::ui_px(cx, metrics.gap))
                // One connector's width in, so the stem hangs under the nested exchange heading's
                // caption rather than under the server heading's.
                .when(nested, |content| {
                    content.child(
                        div()
                            .flex_none()
                            .w(design::ui_px(cx, metrics.connector_width)),
                    )
                })
                .child(
                    div()
                        .relative()
                        .flex_none()
                        .h_full()
                        .w(design::ui_px(cx, metrics.connector_width))
                        .child(vertical_stem)
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .top(design::ui_px(cx, 14.5))
                                .w(design::ui_px(cx, metrics.connector_elbow_width))
                                .h(px(1.0))
                                .bg(rgb(p.border_soft)),
                        ),
                );
            if run.slots.status {
                // The rail's own connection colour outranks the runtime dot: "cannot reach the
                // core" is the fact a stopped-runtime dot would otherwise hide, and it keeps its
                // enlarged Problem size.
                let connection = (!ready)
                    .then(|| design::status_dot_sized(dot, dot_size, cx).into_any_element());
                content =
                    content.children(run_cell_with_status(&scope, connection, &backend, p, cx));
            } else {
                content = content.child(design::status_dot_sized(dot, dot_size, cx));
                content = content.children(run_cell(&scope, &backend, p, cx));
            }
            let name = crate::problem_report::covers::covered_name(
                crate::problem_report::covers::Alias::Core(row.core),
                name,
            );
            content = content.child(div().flex_1().min_w_0().truncate().child(name));
            if workspace_status_label_visible(row.status, density) {
                // The pill stays `Problem`-only, deliberately narrower than the dot above: it is
                // the danger treatment, and `Unavailable` is not danger — it already gets its own
                // plain label below via `workspace_status_label_visible`. Do not widen this back to
                // match the dot; the two signals answer different questions on purpose.
                //
                // `AnyElement` boxing here is load-bearing, not incidental: `rail_problem_pill` now
                // returns `MoonBadge` (`impl IntoElement`) while the other arm returns `Div` — the
                // two arms genuinely differ in type, so this is where the divergence gets erased.
                let label_child: AnyElement = if row.status == WorkspaceCoreStatus::Problem {
                    rail_problem_pill(status, p).into_any_element()
                } else {
                    div()
                        .flex_none()
                        .text_size(design::t_caption(cx))
                        .text_color(rgb(p.text_muted))
                        .child(status)
                        .into_any_element()
                };
                content = content.child(label_child);
            }
            let action = crate::workspace::plan_workspace_navigation(&current_group, &row);
            let selectable = action.is_some();
            let row_id = format!("workspace-core-{}", row.core);
            let mut root = rail_row_base(
                row_id,
                row.selected,
                selectable,
                metrics.horizontal_padding,
                metrics.gap,
                p,
                cx,
            )
            .child(content)
            .tooltip(crate::panels::common::tooltip_face(
                tooltip,
                false,
                Some(440.0),
            ));
            if let Some(action) = action {
                root = root.on_click(move |_, _, cx| {
                    execute_workspace_navigation(&backend, action.clone(), cx);
                });
            }
            root.into_any_element()
        }
    }
}

/// Where a group heading sits in the rail's hierarchy, which decides how it is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HeadingLevel {
    /// A machine heading of the server grouping: the outermost level.
    Server,
    /// An exchange heading at the top level, as the rail drew every heading before server grouping.
    Exchange,
    /// An exchange heading inside a server block.
    NestedExchange,
}

/// The run cell a group heading carries for every core under it, when the preference allows.
///
/// Args:
///     run: Slots and the heading-controls preference resolved once per rail render.
///     density: Current responsive rail rung; Icon has no room for the buttons.
///     section: The heading's position among the drawn headings — the cell's stable identity.
///     cores: Every core under the heading.
///     backend: Shared state the buttons command.
///     p: Active Moon palette.
///     cx: Application context.
///
/// Returns:
///     The cell, or `None` when the preference is off, the rail is at Icon density, or nothing
///     sits under the heading.
fn heading_controls(
    run: RailRun,
    density: WorkspaceRailDensity,
    section: usize,
    cores: Rc<[CoreId]>,
    backend: &Entity<Backend>,
    p: MoonPalette,
    cx: &mut App,
) -> Option<AnyElement> {
    (run.exchange_controls && density != WorkspaceRailDensity::Icon && !cores.is_empty())
        .then_some(RunScope {
            key: RunKey::Section(section),
            cores,
            reserve: run.slots,
            offers: run.slots,
        })
        .and_then(|scope| run_cell(&scope, backend, p, cx))
}

/// What a heading's fold click needs, handed over by both heading arms.
struct HeadingToggle {
    /// The heading's fold state and its two marks.
    fold: HeadingFold,
    /// How many cores sit under the heading, for the folded tooltip.
    hidden: usize,
    /// Shared state the click writes the fold into.
    backend: Entity<Backend>,
}

/// Render one group heading — a machine or an exchange — in its fixed-height virtual row.
///
/// The whole heading is the fold target, at every density: at Icon width the caret does not fit,
/// and the heading still has to fold there. The run buttons it may carry stop their own clicks, so
/// pressing one never folds; the fold never touches the selected core or the Overview selection.
///
/// Args:
///     id: Element identity, keyed on the group's identity and never on its caption: an id built
///         from rendered text changes with the locale and with a core build's spelling, which makes
///         GPUI treat the same heading as a different element and drop its hover and tooltip state.
///     level: Where the heading sits in the hierarchy.
///     controls: The run cell for every core under the heading, if any.
///     logo: The exchange's logo, if any.
///     label: Visible caption, `None` when the logo stands in for it at Icon density.
///     tooltip: Full caption shown on hover.
///     toggle: The fold state, its marks, and the state the click writes to.
///     density: Current responsive rail rung.
///     p: Active Moon palette.
///     cx: Application context used for scaled geometry.
///
/// Returns:
///     The complete heading row.
#[allow(clippy::too_many_arguments)] // One call per heading kind; a struct would only rename them.
fn render_heading(
    id: SharedString,
    level: HeadingLevel,
    controls: Option<AnyElement>,
    logo: Option<Arc<RenderImage>>,
    label: Option<AnyElement>,
    tooltip: String,
    toggle: HeadingToggle,
    density: WorkspaceRailDensity,
    p: MoonPalette,
    cx: &mut App,
) -> AnyElement {
    let HeadingToggle {
        fold,
        hidden,
        backend,
    } = toggle;
    let nested = level == HeadingLevel::NestedExchange;
    // The gap is paid out of this 30-unit cell (`design::RAIL_SECTION_GAP`), which is why it is 6
    // and not 8: at font +6 the caption line box is ~18 px, leaving room inside the remaining 23
    // units. The outer element stays transparent so the rail's own `p.gutter` shows through as the
    // section gap; the inner row alone paints the solid one-step-up background, so the heading
    // itself reads as elevated, not the gap above it.
    //
    // A nested exchange heading is a sub-heading of the server above it: no gap, no fill of its
    // own, and indented by one connector so it reads as part of that server's block.
    //
    // Facet skin: the rail is unfilled, so a top-level heading is lit instead of stepped up — a
    // sheen from its top edge in place of the solid fill, over a rule that fades toward the rail's
    // edges.
    let facet = design::is_facet(cx);
    let indent = if nested {
        8.0 + core_rail_metrics(density).connector_width
    } else {
        8.0
    };
    let text_color = match level {
        // The outer level reads one step stronger than the exchange headings it contains.
        HeadingLevel::Server => p.text_soft,
        HeadingLevel::Exchange | HeadingLevel::NestedExchange => p.text_muted,
    };
    // A passive caret: the heading owns the click. Icon width has no room for it.
    let caret = (density != WorkspaceRailDensity::Icon).then(|| {
        MoonDisclosure::glyph(!fold.folded)
            .size(design::DISCLOSURE_GLYPH_MARKER)
            .box_size(design::DISCLOSURE_BOX)
            .color(text_color)
    });
    // Mark (a): the enlarged dot a hidden problem row would have drawn, in its colour.
    let problem_dot = fold.problem.map(|status| {
        design::status_dot_sized(
            workspace_status_color(status, p),
            core_rail_metrics(density).dot_size + design::RAIL_PROBLEM_DOT_STEP,
            cx,
        )
    });
    // Mark (b): the selected row's own highlight, carried up onto the heading that hides it. Under
    // the content, over the heading's fill, so both read.
    let selected_tint = fold.selected.then(|| {
        div()
            .absolute()
            .top_0()
            .right_0()
            .bottom_0()
            .left_0()
            .bg(design::moon_alpha(
                p.accent,
                design::RAIL_ROW_SELECTED_ALPHA,
            ))
    });
    let folded = fold.folded;
    let problem = fold.problem.is_some();
    let selected = fold.selected;
    let key = fold.key;
    div()
        .id(id)
        .size_full()
        .min_w_0()
        .when(!nested, |row| {
            row.pt(design::ui_px(cx, design::RAIL_SECTION_GAP))
        })
        .child(
            // The fold target is the heading itself, not the outer cell: the outer one also holds
            // the transparent section gap above a top-level heading, and empty space must not fold
            // anything or light the heading up.
            h_flex()
                .id("fold")
                .cursor_pointer()
                .hover(move |heading| heading.text_color(rgb(p.text)))
                .on_click(move |_, _, cx| {
                    backend.update(cx, |backend, backend_cx| {
                        backend.toggle_auto_workspace_rail_fold(&key, backend_cx);
                    });
                })
                .relative()
                .flex_1()
                .h_full()
                .items_center()
                .gap(design::ui_px(cx, 6.0))
                .pr(design::ui_px(cx, 8.0))
                .pl(design::ui_px(cx, indent))
                .min_w_0()
                .text_size(design::t_caption(cx))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(text_color))
                .when(!nested, |heading| {
                    heading
                        .bg(rgb(p.panel_high))
                        .border_b_1()
                        .border_color(rgb(p.border_soft))
                })
                .when(facet && !nested, |heading| {
                    design::facet_bottom_rule(
                        heading.bg(design::facet_sheen(p, design::FACET_SECTION_SHEEN)),
                        design::facet_ink(p, design::FACET_PANEL_RULE),
                    )
                })
                .children(selected_tint)
                .children(caret)
                .children(controls)
                .when_some(logo, |row, logo| {
                    row.child(
                        img(logo)
                            .flex_none()
                            .w(design::ui_px(cx, 13.0))
                            .h(design::ui_px(cx, 13.0))
                            .rounded(design::ui_px(cx, 2.0)),
                    )
                })
                .when_some(label, |row, label| {
                    row.child(div().min_w_0().truncate().child(label))
                })
                .children(problem_dot),
        )
        .tooltip(move |window, cx| {
            let text = heading_tooltip(&tooltip, folded, hidden, problem, selected);
            crate::panels::common::text_tooltip(text)(window, cx)
        })
        .into_any_element()
}

/// Compose a heading's tooltip: its caption, what a click does, and what a fold is hiding.
///
/// Built only when the tooltip opens, never on the per-frame row path.
///
/// Args:
///     caption: The heading's full caption.
///     folded: Whether its rows are hidden.
///     hidden: How many cores sit under it.
///     problem: While folded, whether a hidden core is one the summary counts as a problem.
///     selected: While folded, whether the selected core is hidden under it.
///
/// Returns:
///     One line per fact, the caption first.
fn heading_tooltip(
    caption: &str,
    folded: bool,
    hidden: usize,
    problem: bool,
    selected: bool,
) -> String {
    let mut lines = vec![caption.to_string()];
    lines.push(if folded {
        t!("workspace.fold.expand_tip", n = hidden).to_string()
    } else {
        t!("workspace.fold.collapse_tip").to_string()
    });
    if problem {
        lines.push(t!("workspace.fold.problem_tip").to_string());
    }
    if selected {
        lines.push(t!("workspace.fold.selected_tip").to_string());
    }
    lines.join("\n")
}
