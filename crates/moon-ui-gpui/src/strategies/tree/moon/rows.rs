//! MoonTree rows helpers.

use super::*;

/// Renders one row from `NodeData`.
pub(super) fn render_row(
    data: &HashMap<SharedString, NodeData>,
    view: &Entity<StrategiesView>,
    entry: &MoonTreeEntry,
    meta: MoonTreeRowMeta,
    app: &mut App,
) -> AnyElement {
    let _ = meta;
    crate::diag::bump(&crate::diag::STRAT_ROW_RENDER);
    let p = MoonPalette::active(app);
    // Read from the entity each render rather than a value captured into the row closure, so a
    // preference change is never served stale.
    let step = view.read(app).prefs.tree_text_step;
    let depth = entry.depth();
    let indent = design::ui_px(app, tree_row_indent(depth as f32));
    let node_id = entry.item().id().clone();
    let Some(node) = data.get(entry.item().id()) else {
        return div().into_any_element();
    };

    match node {
        NodeData::Exchange { label, logo } => {
            exchange_row(node_id, indent, label, logo.clone(), step, app)
        }
        NodeData::StoppedSection { count } => stopped_section_row(
            view,
            node_id,
            indent,
            entry.is_expanded(),
            *count,
            step,
            app,
        ),
        NodeData::Core {
            core,
            label,
            active,
            total,
            open_orders,
            selected,
            checked,
            engine,
            ram_saver,
        } => {
            let core = *core;
            // The preference is read live like `step` above; whether the core is Compact comes
            // from the cached build, which hashes it.
            let badge = (*ram_saver && view.read(app).prefs.compact_badge).then(|| {
                crate::controls::compact_badge::compact_badge(
                    SharedString::from(format!("strat-core-compact-{core}")),
                    app,
                )
            });
            core_folder_row(
                view,
                node_id,
                entry.is_expanded(),
                *selected,
                *checked,
                indent,
                label.clone(),
                RowCounts::subtree(*active, *total, Some(*open_orders), *engine),
                // A core with no strategy is dimmed: it is somewhere to create one, not a unit
                // that trades.
                match *total {
                    0 => p.text_muted,
                    _ => p.blue,
                },
                600.0,
                ToggleTarget::Core(core),
                // A core root is a heading, not a folder: it keeps its caret and its bulk box even
                // with nothing under it, because what it covers is the whole core.
                FolderFill::Populated,
                *engine,
                badge,
                step,
                app,
            )
        }
        NodeData::Folder {
            fill,
            core,
            path,
            label,
            active,
            total,
            selected,
            checked,
            engine,
        } => {
            let core = *core;
            let path = path.clone();
            core_folder_row(
                view,
                node_id,
                entry.is_expanded(),
                *selected,
                *checked,
                indent,
                label.clone(),
                // A folder carries no order count of its own; the core root above it owns that.
                // An empty one shows no numbers at all rather than `0/0`: there is nothing to
                // count, and the slot's tooltip says what the row is instead.
                match fill.has_contents() {
                    true => RowCounts::subtree(*active, *total, None, *engine),
                    false => RowCounts::empty_folder(fill.empty_tip()),
                },
                // Empty folder captions remain quieter than populated ones beside their icon.
                match fill.has_contents() {
                    true => p.text_soft,
                    false => p.text_muted,
                },
                400.0,
                ToggleTarget::Folder(core, path),
                *fill,
                None,
                None,
                step,
                app,
            )
        }
        NodeData::Strategy {
            core,
            id,
            name,
            kind,
            open_orders,
            server_checked,
            staged,
            engine,
            highlighted,
            is_short,
            cut,
            ..
        } => strategy_row(
            view,
            *core,
            *id,
            name,
            kind,
            *open_orders,
            *server_checked,
            *staged,
            *engine,
            *highlighted,
            *is_short,
            *cut,
            indent,
            step,
            app,
        ),
        NodeData::DeletedFolder { core, count } => {
            let core = *core;
            core_folder_row(
                view,
                node_id,
                entry.is_expanded(),
                false,
                // Deleted addresses no folder, so `core_folder_row` draws it no checkbox at all.
                false,
                indent,
                rust_i18n::t!("strat.deleted_folder").to_string(),
                RowCounts::deleted(*count),
                p.text_muted,
                400.0,
                ToggleTarget::Deleted(core),
                // Deleted is only ever drawn when it holds rows.
                FolderFill::Populated,
                None,
                None,
                step,
                app,
            )
        }
        NodeData::DeletedStrategy {
            core,
            id,
            name,
            kind,
            is_short,
            highlighted,
        } => deleted_strategy_row(
            view,
            *core,
            *id,
            name,
            kind,
            *is_short,
            *highlighted,
            indent,
            step,
            app,
        ),
    }
}

/// Render a passive exchange section heading above its core children.
///
/// Args:
///     row_id: Stable exchange identity used as the row element ID.
///     indent: Tree-provided indentation for the heading depth.
///     label: Localized shared venue-section caption.
///     logo: Prewarmed brand logo, absent for unidentified venues.
///     step: Local unscaled text-size step read from the tree's own preference.
///     app: Application context providing palette and scaled geometry.
///
/// Returns:
///     Non-interactive hierarchy row with no selection, hover, disclosure, drag, or drop behavior.
pub(super) fn exchange_row(
    row_id: SharedString,
    indent: Pixels,
    label: &str,
    logo: Option<Arc<RenderImage>>,
    step: f32,
    app: &App,
) -> AnyElement {
    let p = MoonPalette::active(app);
    h_flex()
        .id(row_id)
        .w_full()
        .h(row_h(app, step))
        .pl(indent)
        .pr(design::ui_px(app, 6.0))
        .items_center()
        .gap(design::ui_px(app, 6.0))
        .when_some(logo, |row, logo| {
            row.child(
                img(logo)
                    .flex_none()
                    .w(design::ui_px(app, 13.0))
                    .h(design::ui_px(app, 13.0))
                    .rounded(design::ui_px(app, 2.0)),
            )
        })
        .child(
            div().flex_1().min_w_0().truncate().child(
                MoonText::new(label.to_string())
                    .mono(true)
                    .uppercase(false)
                    .color(p.text_soft)
                    .weight(600.0)
                    .font_size(design::body_font_base(app, step))
                    .line_height(ROW_LINE_BASE + step)
                    .render(),
            ),
        )
        .into_any_element()
}

/// Render the collapsible Stopped section heading: caret, amber caption and core count.
///
/// The one heading in the tree a click folds. Exchange headings stay open by design, but this
/// section exists to be SEEN first and then put away once read — so it collapses, and the choice
/// lives in `StrategiesView::stopped_collapsed`, which the tree signature hashes.
///
/// Args:
///     view: Strategies view whose collapse flag the click flips.
///     row_id: Stable section id used as the row element id.
///     indent: Tree-provided indentation for the heading depth.
///     expanded: Whether the section's cores are drawn.
///     count: How many cores the section lists.
///     step: Local unscaled text-size step read from the tree's own preference.
///     app: Application context providing palette and scaled geometry.
///
/// Returns:
///     The interactive heading row.
pub(super) fn stopped_section_row(
    view: &Entity<StrategiesView>,
    row_id: SharedString,
    indent: Pixels,
    expanded: bool,
    count: usize,
    step: f32,
    app: &App,
) -> AnyElement {
    let p = MoonPalette::active(app);
    let view = view.clone();
    let edge = design::ui_px(app, design::DISCLOSURE_BOX + step);
    h_flex()
        .id(row_id)
        .w_full()
        .h(row_h(app, step))
        .pl(indent)
        .pr(design::ui_px(app, 6.0))
        .items_center()
        .gap(design::ui_px(app, 6.0))
        .cursor_pointer()
        .rounded(design::ui_px(app, 3.0))
        .hover(move |s| s.bg(moon_alpha(p.panel, 0.74)))
        .tooltip(crate::panels::common::text_tooltip(SharedString::from(
            rust_i18n::t!("strat.tree_section_stopped_tip").to_string(),
        )))
        .child(
            div().flex_none().size(edge).child(
                MoonDisclosure::glyph(expanded)
                    .size(design::DISCLOSURE_GLYPH_MARKER + step)
                    .box_size(design::DISCLOSURE_BOX + step),
            ),
        )
        .child(
            div().flex_none().child(
                MoonText::new(rust_i18n::t!("strat.tree_section_stopped").to_string())
                    .mono(true)
                    .uppercase(false)
                    .color(p.amber)
                    .weight(600.0)
                    .font_size(design::body_font_base(app, step))
                    .line_height(ROW_LINE_BASE + step)
                    .render(),
            ),
        )
        .child(
            div().flex_1().min_w_0().truncate().child(
                MoonText::new(count.to_string())
                    .mono(true)
                    .uppercase(false)
                    .color(p.text_muted)
                    .font_size(design::body_font_base(app, step))
                    .line_height(ROW_LINE_BASE + step)
                    .render(),
            ),
        )
        .on_click(move |_: &ClickEvent, _window, app| {
            view.update(app, |this, cx| {
                this.stopped_collapsed = !this.stopped_collapsed;
                cx.notify();
            });
        })
        .into_any_element()
}
