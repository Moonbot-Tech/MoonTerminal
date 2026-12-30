//! MoonTree headings helpers.

use super::*;
use crate::problem_report::covers::{Alias, covered_name, covered_whole};

/// Render a clickable core, folder, or Deleted heading in the strategy tree.
///
/// Actual folders also receive the context menu assembled inside this function. The disclosure
/// glyph remains passive because the enclosing row handles interaction.
///
/// Args:
///     view: Strategies view updated by row interactions.
///     row_id: The node's own tree id, used verbatim as this row's `ElementId`.
///     expanded: Whether the heading's children are visible.
///     selected: Whether to draw the selected-folder highlight.
///     checked: Summary of covered strategies; ignored by a row that addresses no folder.
///     indent: Leading indentation for the tree depth.
///     label: Heading caption, counters excluded — they render in their own trailing column.
///     counts: The row's trailing counter column and its tooltip.
///     columns: Measured counter and status widths shared by the tree.
///     color: Heading text color.
///     weight: Heading font weight.
///     target: Core, folder, or Deleted collection toggled by the row.
///     engine: The core's confirmed global strategy engine; only a core heading draws it, as the
///         status pill at the row's start.
///     badge: A mark about what the row is — the core root's Compact badge — or `None`.
///     hidden_badge: Whether the badge's explanation moves to the counters' tooltip.
///     step: Local unscaled text-size step read from the tree's own preference.
///     app: Application context used for palette and sizing tokens.
///
/// Returns:
///     The complete interactive tree row.
#[allow(clippy::too_many_arguments)]
pub(super) fn core_folder_row(
    view: &Entity<StrategiesView>,
    row_id: SharedString,
    expanded: bool,
    selected: bool,
    checked: bool,
    indent: Pixels,
    label: String,
    counts: RowCounts,
    keys: Option<moon_core::feed::trigger_keys::CoreSummary>,
    columns: &HeadingColumns,
    color: u32,
    weight: f32,
    target: ToggleTarget,
    fill: FolderFill,
    engine: Option<bool>,
    badge: Option<AnyElement>,
    hidden_badge: bool,
    step: f32,
    app: &App,
) -> AnyElement {
    let p = MoonPalette::active(app);
    // Every heading at once, so the counter column stays one column across cores and folders.
    let compact = compact_headings(view.read(app).tree_width());
    let tip = if hidden_badge {
        SharedString::from(format!(
            "{} · {}",
            counts.tip,
            rust_i18n::t!("common.compact_badge_tip")
        ))
    } else {
        counts.tip.clone()
    };
    // In this core/folder row type, only actual folders receive the egui-style context menu for
    // rename, copy, paste, create, and delete; core and Deleted headings do not.
    // The bulk checkbox stages this row's own subtree, which the core root spells as the empty
    // path. Deleted holds no live strategy, so it addresses no folder and carries no checkbox.
    // Resolved once: the row renders on every repaint, and each resolve deep-clones the path.
    let expandable = fill.has_contents();
    let folder_key = target.folder_key();
    let check_target = folder_key.clone().map(|(core, path)| (core, path, checked));
    // Every heading row carries a menu now. The core root and the Deleted heading each get their
    // own target rather than an empty folder path, so the menu can offer what only they can do:
    // paste into every visible core, and forget a whole Deleted folder.
    let menu = match &target {
        ToggleTarget::Folder(core, path) => Some((*core, MenuTarget::Folder(path.clone()))),
        ToggleTarget::Core(core) => Some((*core, MenuTarget::Core)),
        ToggleTarget::Deleted(core) => Some((*core, MenuTarget::DeletedFolder)),
    };
    // Taken before the row consumes `row_id`: the checkbox derives its own element id from this
    // node's id for the same reason the row does — see the note on `.id(row_id)` below.
    let check_row_id = row_id.clone();
    // Same rule for the counter column, which needs an id of its own to carry a tooltip. Derived
    // from the NODE id, never from the numbers it draws.
    let counts_row_id = SharedString::from(format!("cnt:{row_id}"));
    let caption_id = SharedString::from(format!("caption:{row_id}"));
    let view_click = view.clone();
    let view_menu = view.clone();
    // Resolved before the row so the caret slot and the mark after the checkbox
    // share one answer. The mark used to fill the caret slot and shove the glyph
    // into the previous indent, which stacked a folder caret on its core.
    let (folder_icon, caret) = heading_chrome(&target, fill, expanded);
    let edge = design::ui_px(app, design::DISCLOSURE_BOX + step);
    heading_row(indent, compact, step, app)
        // The node's own id, NEVER the rendered text. GPUI keeps `pending_mouse_down` in element
        // state looked up by `ElementId`, so an id derived from the caption ("core  3/10  (2)")
        // becomes a DIFFERENT element the moment a counter moves — and a repaint between press and
        // release, which a trading core produces constantly, silently discards the click. That was
        // the "clicking a folder sometimes does not expand it" defect.
        .id(row_id)
        .cursor_pointer()
        .rounded(design::ui_px(app, 3.0))
        .when(selected, |s| s.bg(moon_alpha(p.amber, 0.14)))
        .when(!selected, |s| {
            s.hover(move |s| s.bg(moon_alpha(p.panel, 0.74)))
        })
        .child(
            disclosure_slot(edge, compact, app).when_some(caret, |slot, expanded| {
                slot.child(
                    div().absolute().left_0().top_0().child(
                        MoonDisclosure::glyph(expanded)
                            .size(design::DISCLOSURE_GLYPH_MARKER + step)
                            .box_size(design::DISCLOSURE_BOX + step),
                    ),
                )
            }),
        )
        .child(match check_target.filter(|_| fill.has_contents()) {
            Some((core, path, checked)) => {
                checks::bulk_check(view, &check_row_id, core, path, checked)
            }
            // Reserved rather than omitted, so this row's caption stays on the same control column
            // as every sibling at its depth.
            None => checks::bulk_check_slot(&check_row_id),
        })
        // Status first: a core row opens with its engine word, so a column of cores reads as a
        // column of states before it reads as a column of names. Folders and Deleted carry none —
        // the engine belongs to the core, and a folder repeating it would be sixty copies of one
        // fact.
        .when(matches!(&target, ToggleTarget::Core(_)), |row| {
            row.child(engine_pill(
                EnginePill::from_engine(engine),
                columns,
                compact,
                step,
                app,
            ))
        })
        // Folder mark after the checkbox, in the same place a strategy row draws its
        // status dot. The caret slot above stays one disclosure box wide, so the
        // checkbox column does not move and strategy rows keep their indent.
        .when_some(folder_icon, |row, path| {
            row.child(
                div()
                    .flex_none()
                    .when(compact, |slot| {
                        slot.mx(design::ui_px(app, HEADING_GAP - COMPACT_HEADING_GAP))
                    })
                    .child(svg().path(path).size(edge).text_color(rgb(color))),
            )
        })
        .child({
            let caption = if matches!(target, ToggleTarget::Core(_)) {
                core_caption(color, weight, step, app).child(label.clone())
            } else {
                heading_caption(label.clone(), color, weight, step, app)
            }
            // Keep short names at their natural width. A long name must
            // leave the run control on screen even in the smallest tree.
            .when(keys.is_some(), trigger_caption)
            .id(caption_id)
            .tooltip(crate::panels::common::text_tooltip_value(label));
            match &target {
                ToggleTarget::Core(id) => covered_name(Alias::Core(*id), caption),
                ToggleTarget::Folder(..) => covered_whole(caption),
                ToggleTarget::Deleted(_) => caption.into_any_element(),
            }
        })
        .children(badge)
        // The counter tooltip keeps the default passive hitbox so clicks still reach this row.
        .child(match keys {
            // The Triggers tab: the core's key counts stand where its on/total counters do.
            Some(sum) => {
                crate::strategies::triggers::chips::core_summary(&counts_row_id, sum, step, app)
            }
            None => columns
                .render(&counts, compact, step, app)
                .id(counts_row_id)
                .tooltip(crate::panels::common::text_tooltip(tip))
                .into_any_element(),
        })
        .children({
            match &target {
                ToggleTarget::Core(core) => {
                    let backend = view.read(app).backend.clone();
                    let scope = RunScope {
                        key: RunKey::Core(*core),
                        cores: std::rc::Rc::from(vec![*core]),
                        reserve: HEADING_RUN_SLOTS,
                        offers: HEADING_RUN_SLOTS,
                    };
                    run_cell(&scope, &backend, p, app)
                }
                _ => reserved_cell(HEADING_RUN_SLOTS, app),
            }
        })
        .on_click(move |e: &ClickEvent, window, app| {
            let m = e.modifiers();
            let (shift, cmd) = (m.shift, m.secondary());
            view_click.update(app, |this, cx| {
                window.focus(&this.focus, cx);
                this.cancel_pending_reveal(cx);
                match &target {
                    ToggleTarget::Core(c) => {
                        // A MODIFIED click is selecting, not navigating: Ctrl-clicking a core to
                        // add it to the set must not also collapse the subtree the operator is
                        // building that set from.
                        if !shift && !cmd {
                            this.toggle_core_expanded(*c);
                        }
                        let root = (*c, String::new());
                        if !this.triggers_toggle_off(None, Some(&root), shift || cmd) {
                            let order = this.nav_order.clone();
                            this.apply_folder_click(root, &order, shift, cmd);
                            this.triggers_core_click(shift || cmd);
                        }
                    }
                    ToggleTarget::Folder(c, path) => {
                        // Nothing to open, so nothing is toggled: the caret is not drawn for an
                        // empty folder, and flipping hidden expansion state would still churn the
                        // hashed set the whole tree is cached on. Selecting it below is what a
                        // click on it is for.
                        if expandable && !shift && !cmd {
                            toggle(
                                &mut this.expanded_folders,
                                (*c, strategy_path::join_path(path)),
                            );
                        }
                        // Match Moonbot by selecting the clicked folder for highlighting and Ctrl+C.
                        let folder = (*c, strategy_path::join_path(path));
                        if !this.triggers_toggle_off(None, Some(&folder), shift || cmd) {
                            let order = this.nav_order.clone();
                            this.apply_folder_click(folder, &order, shift, cmd);
                        }
                    }
                    ToggleTarget::Deleted(c) => {
                        toggle(&mut this.expanded_deleted, *c);
                        this.clear_folder_selection();
                    }
                }
                this.persist_session(cx);
                cx.notify();
            });
        })
        .when_some(menu, |row, (core, target)| {
            row.on_mouse_down(
                MouseButton::Right,
                move |e: &MouseDownEvent, window, app| {
                    app.stop_propagation();
                    let pos = e.position;
                    let target = target.clone();
                    view_menu.update(app, |this, cx| {
                        // Right-clicking OUTSIDE the current set acts on the clicked node alone,
                        // the way `strategy_row` does: the menu must never act on something the
                        // operator cannot see they selected.
                        if let Some(key) = menu_folder_key(&target, core)
                            && !this.folder_sel.contains(&key)
                        {
                            let order = this.nav_order.clone();
                            this.cancel_pending_reveal(cx);
                            this.apply_folder_click(key, &order, false, false);
                            this.persist_session(cx);
                        }
                        this.open_menu(ContextMenu { core, target, pos }, window, cx);
                    });
                },
            )
        })
        .into_any_element()
}

/// Keep the checkbox aligned with rows that reserve a full disclosure run.
pub(super) fn disclosure_slot(edge: Pixels, compact: bool, app: &App) -> Div {
    div()
        .relative()
        .flex_none()
        .size(edge)
        .when(compact, |slot| {
            slot.mr(design::ui_px(app, HEADING_GAP - COMPACT_HEADING_GAP))
        })
}

/// Shared frame so each counted heading ends at the same run-slot edge.
pub(super) fn heading_row(indent: Pixels, compact: bool, step: f32, app: &App) -> Div {
    let end_inset = if compact { 2.0 } else { 6.0 };
    h_flex()
        .w_full()
        .h(row_h(app, step))
        .pl(indent)
        .pr(design::ui_px(app, end_inset))
        .items_center()
        .gap(design::ui_px(
            app,
            if compact {
                COMPACT_HEADING_GAP
            } else {
                HEADING_GAP
            },
        ))
}

/// Reserve space for the key count, letting the tooltip carry a long name.
pub(super) fn trigger_caption(caption: Div) -> Div {
    caption.flex_initial().max_w(relative(0.6))
}

/// Let GPUI shorten the direct text child against the space left by the fixed controls.
pub(super) fn core_caption(color: u32, weight: f32, step: f32, app: &App) -> Div {
    let metrics = design::text_metrics(app, step, ROW_LINE_BASE + step);
    design::core_name()
        .flex_1()
        .text_size(px(metrics.font_size))
        .line_height(px(metrics.line_height))
        .font_weight(FontWeight(weight))
        .text_color(rgb(color))
}

/// The caption is the flexible cell that can give way to fixed controls and numbers.
pub(super) fn heading_caption(label: String, color: u32, weight: f32, step: f32, app: &App) -> Div {
    div().flex_1().min_w_0().truncate().child(
        MoonText::new(label)
            .mono(true)
            .uppercase(false)
            .color(color)
            .weight(weight)
            .rendered_metrics(design::text_metrics(app, step, ROW_LINE_BASE + step))
            .render(),
    )
}
