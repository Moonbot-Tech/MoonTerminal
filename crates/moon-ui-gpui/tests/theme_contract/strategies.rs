//! Strategies-window contracts for folder paths, copy/reveal behavior, refresh routing, MoonTree
//! ownership, and per-frame tree construction.

use std::collections::BTreeSet;

use super::support::*;

/// Removing the row-filter guard hides servers with neither strategies nor folders.
#[test]
fn empty_core_roots_remain_available_without_row_filters() {
    let source = read_src("strategies/tree/moon/build.rs");
    let body = braced_body(&source, "fn build_core_root(");
    // `narrows_rows`, not `narrows`: the core-level Stopped chip must keep an empty stopped core.
    assert!(body.contains("if filter.narrows_rows() && !any_matched && empty_folders.is_empty()"));
}

/// A strategy copy goes to the core root, sits beside its source, and is revealed to the user.
///
/// Plausible edits this catches: inheriting `row.folder_path` lets the receiving core reinterpret
/// the flat path described by `moon_core::feed::strategy_path::path_segments`; dropping the
/// reveal hides the copy from an open Strategies window, while dropping the notification leaves
/// its destination unstated in this trade-derived view.
#[test]
fn analytics_copy_places_and_reveals_the_new_strategy() {
    let save = read_src("analytics/tuner/save.rs");
    // Scoped to the one function: whole-file greps would let an edit move the anchor while an
    // unrelated match elsewhere in the file kept this green.
    let body = braced_body(&save, "fn create_strategy_copy(");
    assert!(
        body.contains("insert_after: Some((core, source.row.id))"),
        "the copy must be placed after the strategy it was copied from"
    );
    assert!(
        body.contains("folder_path: String::new()") && !body.contains("folder_path: row."),
        "the copy must be sent to the core root, never inheriting its source's folder"
    );
    let confirmed = braced_body(&save, "fn drain_strategy_copies(");
    assert!(
        body.contains("submit_creations(")
            && confirmed.contains("CreatedStrategy::Confirmed(id)")
            && confirmed.contains("crate::strategies::reveal_created(")
            && confirmed.contains("\"analytics.copy_created_root\""),
        "the copy must be revealed in the Strategies window and named where it went"
    );
    // #1256: the copied fields carry the source's LastEditDate, which the core keeps.
    assert!(
        body.contains("LAST_EDIT_DATE_FIELD,")
            && body.contains("edit_date_now(")
            && body.contains("item.data.time_offset.offset_secs"),
        "the copy must be dated now on its core's clock, not with the source's last edit"
    );
}

/// A `folder_path` is split only by `moon_core::feed::strategy_path::path_segments`.
///
/// Plausible edit this catches: a second hand-written split can disagree with the owning helper
/// and address a folder the tree does not show.
///
/// The scan covers the whole crate and flags the obvious same-line `folder_path` plus `.split`
/// form. It skips test modules, where spelling a deliberately invalid split is legitimate.
#[test]
fn folder_paths_are_split_only_by_path_segments() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    rust_sources(&root, &mut sources);

    let mut violations = Vec::new();
    for path in sources {
        if path.ends_with("tests.rs") {
            continue;
        }
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
        for (line_ix, line) in text.lines().enumerate() {
            if line.contains("folder_path") && line.contains(".split") {
                violations.push(format!(
                    "{}:{}: {}",
                    path.display(),
                    line_ix + 1,
                    line.trim()
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "a folder path must be split through strategy_path::path_segments, never by hand:\n{}",
        violations.join("\n")
    );
}

/// A revealed strategy is expanded to AND scrolled to, not merely selected.
///
/// The plausible edit is dropping the `pending_scroll` hand-off as redundant "because the row
/// is already selected". Selection paints a highlight; only `scroll_to_item` brings the row on
/// screen, and on a core with a hundred strategies a selected row the user cannot see reads
/// exactly like a copy that was saved somewhere else.
#[test]
fn a_revealed_strategy_is_expanded_and_scrolled_into_view() {
    let selection = read_src("strategies/selection.rs");
    let window = read_src("strategies/mod.rs");
    let sync = braced_body(&selection, "fn sync_pending_select(");
    assert!(
        sync.contains("reveal_row(")
            && sync.contains("pending_scroll = Some(key)")
            && braced_body(&selection, "fn reveal_row(").contains("expand_path("),
        "an echoed-back strategy must have its folder chain expanded and be queued for scroll"
    );
    assert!(
        window.contains("pending_scroll.take()"),
        "render must drain the queued scroll alongside a direct goto"
    );
    // The paste-target precedence rests on a strategy selection retiring any folder selection.
    // One setter makes that structural instead of four copies a fifth site could omit.
    let focus = braced_body(&selection, "fn focus_strategy(");
    assert!(
        focus.contains("self.clear_folder_selection();"),
        "focusing a strategy must retire the folder selection"
    );
}

/// `startup.rs` must feed both report commit classes through the dedicated revision gate rather
/// than the global Backend; adding `mark_backend_dirty` repaints every shell for each report
/// burst, while bypassing the gate makes historical catch-up rescan Report and Analytics every
/// five to ten seconds.
#[test]
fn report_commits_use_a_dedicated_revision_channel() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let startup = read_startup();
    let analytics = read_src("analytics/construct.rs");
    let report = fs::read_to_string(root.join("panels").join("report").join("state.rs")).unwrap();

    assert!(
        startup.contains("coord_report_revision.update(cx, |_, cx| cx.notify());")
            && analytics.contains("cx.observe(&report_revision")
            && report.contains("cx.observe(&report_revision"),
        "report-derived consumers must observe only the dedicated revision entity"
    );
    let commit_block = startup
        .split("consume_report_commit(coord_report_immediate_dirty.as_deref()")
        .nth(1)
        .expect("startup must consume the immediate report edge");
    let commit_block = commit_block
        .split("b.maybe_diag_open_first_market")
        .next()
        .unwrap();
    assert!(
        commit_block.contains("consume_report_commit(coord_report_background_dirty.as_deref()")
            && commit_block.contains("let revision = report_revision_gate.observe("),
        "both report commit classes must enter the shared revision gate"
    );
    assert!(
        !commit_block.contains("mark_backend_dirty"),
        "report commits must not notify the global Backend entity"
    );
}

/// `analytics/observe.rs:refresh_visible_report_data` must route a stale Strategies
/// base through `strategy_base_data`; replacing it with `reload_summary` incurs
/// the full charts/rankings scan on every high-rate report refresh.
#[test]
fn strategies_refresh_uses_the_compact_base() {
    let analytics = read_unsplit("analytics/mod.rs");
    assert!(
        analytics.contains("self.reload_strategy_base(true, true, show_overlay, cx)")
            && analytics
                .contains("moon_core::db::analytics::strategy_base_data_with_replica_scope(",),
        "Strategies refresh must not pay for the full Summary surface"
    );
}

/// A closure handed to `MoonTree` must never capture a STRONG handle to the view that owns the
/// tree state.
///
/// `MoonTree` moves both the row renderer and the row decorators into the long-lived
/// `MoonTreeState` on every frame (MoonUI `tree.rs`, `impl RenderOnce for Tree`). When that state
/// is a field of the same view, a strong capture closes the cycle
/// `View -> tree_state -> closure -> View`: the view never drops, so its `on_release` never runs
/// and its subscriptions are never released.
///
/// The same ownership cycle prevents a Settings view from clearing its draft in `on_release`.
/// `strategies/tree/moon.rs` has no reopen gate, so the corresponding cycle would instead leak a
/// view and its subscriptions on every open/close cycle.
///
/// The plausible edit this catches: someone reads the `upgrade()` dance as ceremony and
/// "simplifies" it back to `cx.entity()`, which compiles and behaves correctly for one session.
#[test]
fn moon_tree_closures_hold_weak_view_handles() {
    let text = read_unsplit("strategies/tree/moon.rs");

    assert!(
        text.contains("cx.entity().downgrade()"),
        "tree_moon.rs must downgrade the view handle before handing closures to MoonTree"
    );
    assert!(
        !text.contains("let view = cx.entity();"),
        "tree_moon.rs captures a STRONG view handle: MoonTree retains its renderer and decorators \
         in MoonTreeState, which this view owns, so the view can never drop"
    );
}

/// The window pushes its forest into `MoonTreeState` only when the tree shape changes.
///
/// Each push costs two full deep clones of the item forest inside MoonUI (`set_items` and
/// `set_expanded` each rebuild the flattened entries, and `TreeItem::clone` is recursive), and
/// this window renders on every keystroke in a parameter field, every hover, and every scroll.
///
/// The plausible edit this catches: moving one of the three calls out of the guard "to be safe"
/// silently adds per-frame deep clones, with no visible symptom in a small account and severe input
/// lag in a large account.
#[test]
fn the_tree_is_pushed_into_moon_tree_state_only_when_its_shape_changed() {
    let src = read_src("strategies/mod.rs");
    let render = braced_body(&src, "fn render(&mut self, window: &mut Window");

    assert!(
        render.contains("tree::moon::shape_sig(") && render.contains("last_tree_shape = Some("),
        "the push must be gated on the tree shape signature, which is then remembered"
    );
    // Brace-balanced, not positional: "appears after the guard starts" would also hold for a call
    // moved just AFTER the block, which is exactly the regression this test exists to catch.
    let guard = braced_body(render, "if self.last_tree_shape != Some(shape)");
    for call in ["set_items(", "set_force_expanded(", "set_expanded("] {
        assert_eq!(
            render.matches(call).count(),
            1,
            "{call} must appear exactly once in the render root"
        );
        assert!(
            guard.contains(call),
            "{call} must sit INSIDE the shape guard, not beside it"
        );
    }
}

/// Navigating to a row must not depend on whether this frame pushed the forest.
///
/// A reveal expands its target's core and folder chain in the WINDOW's own expansion state before
/// render runs, so the row is always in the forest MoonTree holds — with or without a push.
///
/// The plausible edit this catches: moving `scroll_to_item` inside the shape guard makes
/// "reveal in Strategies" silently do nothing whenever the tree happens to be unchanged, which is
/// the common case for a second reveal of a row in an already-open core.
#[test]
fn navigation_is_independent_of_the_shape_guard() {
    let src = read_src("strategies/mod.rs");
    let render = braced_body(&src, "fn render(&mut self, window: &mut Window");
    assert!(
        render.contains("scroll_to_item"),
        "render must scroll to the navigation target"
    );
    let guard = braced_body(render, "if self.last_tree_shape != Some(shape)");
    assert!(
        !guard.contains("scroll_to_item"),
        "the scroll must sit OUTSIDE the shape guard, or a reveal onto an unchanged tree does \
         nothing"
    );

    // Direct, delayed and trigger navigation must use the same scoped reveal.
    let selection = read_src("strategies/selection.rs");
    let reveal = braced_body(&selection, "fn reveal_row(");
    let open = braced_body(&selection, "fn open_core(");
    assert!(reveal.contains("open_core(") && reveal.contains("expand_path("));
    assert!(reveal.contains("prepare_for_core(") && reveal.contains("cancel_pending_reveal("));
    assert!(
        open.contains("expanded_cores.insert(core)") && open.contains("stopped_collapsed = false")
    );
    assert!(
        braced_body(
            &read_src("strategies/triggers/mod.rs"),
            "fn triggers_reveal("
        )
        .contains("reveal_row(")
    );
    for producer in ["fn drain_goto(", "fn sync_pending_select("] {
        let body = braced_body(&selection, producer);
        assert!(
            body.contains("reveal_row("),
            "{producer} must expand its target's core and folder chain, or the row is not in \
             the forest when render tries to scroll to it"
        );
    }
}

/// The per-frame row pass runs on the prepared filter, never on the stored one.
///
/// `StrategyFilter::matches` prepares and lowercases the search text for a single-row query. The
/// tree instead prepares once before walking strategies so its query normalization cost is
/// independent of row count.
///
/// The plausible edit this catches: calling `view.filter.matches` inside the loop compiles and
/// behaves identically but adds one query allocation per row per frame.
#[test]
fn the_per_frame_row_pass_uses_the_prepared_filter() {
    let src = read_src("strategies/tree/moon/build.rs");
    let body = braced_body(&src, "pub(crate) fn build(");
    assert!(
        body.contains("view.filter.prepare()"),
        "build must prepare the filter once per frame"
    );
    assert!(
        !body.contains("view.filter.matches(") && !body.contains("view.filter.counts("),
        "build must not evaluate the stored filter per row"
    );
}

/// Strategies owns a persisted `active_only` filter edited from the search row, but the retired
/// toolbar/parameter symbols and active-dependent parameter skipping must stay gone. The current
/// toggle is built in `settings.rs` and writes through `write_pref`; reviving a retired symbol
/// would give one preference a second, unpersisted authority or hide dependency-inactive fields
/// again.
#[test]
fn persisted_active_filter_does_not_restore_retired_controls_or_hide_params() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("strategies");
    let mut sources = Vec::new();
    rust_sources(&root, &mut sources);

    let forbidden = [
        ["only", "active"].join("_"),
        ["only", "active", "params"].join("_"),
        ["flt", "active"].join("-"),
        ["params", "only", "active"].join("-"),
    ];
    let mut leftovers = Vec::new();
    for path in sources {
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
        for forbidden in &forbidden {
            if text.contains(forbidden) {
                leftovers.push(format!("{} contains {forbidden}", path.display()));
            }
        }
    }
    assert!(
        leftovers.is_empty(),
        "retired active-only toolbar and parameter controls must stay decommissioned:\n{}",
        leftovers.join("\n")
    );

    let tree = read_src("strategies/tree/mod.rs");
    let tree_panel = code_only(braced_body(&tree, "pub(super) fn tree_panel("));
    let toggle = code_only(braced_body(
        &read_src("strategies/settings.rs"),
        "pub(super) fn active_only_toggle(",
    ));
    assert!(
        tree_panel.contains("self.active_only_toggle("),
        "the pane must render the active-only toggle it delegates to settings.rs"
    );
    // Once, through a labelled checkbox: the caption is MoonUI's own label, so the box and the
    // caption are one hit target, and a separate caption handler would be a second writer to keep
    // in step.
    assert_eq!(
        toggle.matches("set_active_only(").count(),
        1,
        "the filter-row toggle must write through the persisted setter exactly once"
    );
    assert!(
        toggle.contains(".label(") && toggle.contains("strat.active_only"),
        "the filter-row toggle must own its localized clickable label"
    );
    assert!(
        !toggle.contains("prefs.active_only ="),
        "the toggle must never assign the resolved preference directly"
    );

    let params = read_src("strategies/params/panel.rs");
    let params_panel = code_only(braced_body(
        &params,
        "pub(in crate::strategies) fn params_panel(",
    ));
    let active_at = params_panel
        .find("let active = self.rules.field_active")
        .expect("the parameter pane must still compute dependency activity");
    let field_row_at = params_panel[active_at..]
        .find("self.field_row(")
        .map(|offset| active_at + offset)
        .expect("the dependency activity must still reach field_row");
    assert!(
        !params_panel[active_at..field_row_at].contains("continue;"),
        "dependency-inactive fields must be rendered and disabled by field_row, never skipped"
    );
}

/// MoonTree's keyboard expansion is reconciled with the window-owned expansion state.
///
/// `MoonTreeState` expands and collapses entries from keyboard input without updating
/// `expanded_cores` or `expanded_folders`, which remain authoritative. The event subscription
/// invalidates the shape cache so the next frame reasserts the window-owned state.
///
/// The plausible edit this catches: dropping the subscription as redundant leaves the tree and the
/// window disagreeing about which nodes are open, and under the collapsed-subtree pruning in
/// `tree::moon::build` a keyboard-expanded node would have no children to show at all.
#[test]
fn tree_state_events_reassert_the_windows_own_expansion() {
    let src = read_src("strategies/state.rs");
    let body = braced_body(&src, "pub(super) fn new(");
    assert!(
        body.contains("cx.subscribe(&tree_state")
            && body.contains("MoonTreeEvent")
            && body.contains("this.last_tree_shape = None;"),
        "a MoonTreeEvent subscription must drop the cached shape so the next frame re-pushes"
    );
    // Dropping the shape alone is not enough since the adapter became cacheable: a keyboard
    // expansion moves nothing `tree::cache::data_sig` hashes, so a surviving entry would let the
    // next frame skip the push entirely and leave the tree where the keyboard put it.
    assert!(
        body.contains("this.tree_cache = None;"),
        "the same event must drop the adapter cache, or the re-push it schedules never happens"
    );
    // An undetached `Subscription` is dropped where it is built, tearing the subscription down at
    // construction — every grep above still matches while the mechanism is silently dead.
    // Bounded by the next statement in `new`, not by the first `;` — the closure body has its own.
    let after = body
        .split_once("cx.subscribe(&tree_state")
        .expect("the tree-state subscription must exist")
        .1;
    let sub = after.split("cx.observe(").next().unwrap_or(after);
    assert!(
        sub.contains(".detach()"),
        "the subscription must be detached, or it is dropped before it can ever fire"
    );
}

/// A collapsed core builds no subtree — but still renders its own row, and a search still prunes
/// nothing.
///
/// Search force-expands every node, so pruning while searching would make search stop finding rows
/// inside collapsed cores. And the subtree is the ONLY thing skipped: dropping the core's own row
/// would make every collapsed core vanish from the tree.
///
/// The plausible edits this catches: dropping the `searching` disjunct from the open test, or
/// moving the core row inside the `core_open` branch.
#[test]
fn a_collapsed_core_skips_its_subtree_but_keeps_its_row() {
    let src = read_src("strategies/tree/moon/build.rs");
    let body = braced_body(&src, "fn build_core_root(");
    // Whitespace-stripped so a `core_open` binding rustfmt wraps across lines is found the same
    // way as one written inline.
    let packed: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        packed.contains(
            "searching||view.expanded_cores.contains(&core)||view.rail_expanded_core==Some(core)"
        ),
        "an open core must cover the search-forced case, hand expansion, AND the rail overlay"
    );
    let call_at = body
        .find("build_core_subtree(")
        .expect("the subtree builder must be called");
    // Brace-balanced from the guard nearest the call, so "inside the branch" and "just after it"
    // cannot be confused — the second is what would make every collapsed core disappear.
    let guard_at = body[..call_at]
        .rfind("if core_open {")
        .expect("the subtree must be built only for an open core");
    let open_only = braced_body(&body[guard_at..], "if core_open {");
    assert!(
        open_only.contains("build_core_subtree("),
        "the subtree must be built inside the open-core branch"
    );
    assert!(
        !open_only.contains("NodeData::Core") && !open_only.contains("MoonTreeItem::new(cid"),
        "the core's own row must be emitted OUTSIDE that branch, or every collapsed core vanishes"
    );
    assert!(
        body.contains("NodeData::Core") && body.contains("MoonTreeItem::new(cid"),
        "every listed core must emit its own row, pruned or not"
    );
}

/// Grouping ON must preserve canonical venue headings, while grouping OFF emits the same canonical
/// core roots directly. Reusing reported captions would split one venue, and retaining an exchange
/// wrapper in the flat branch would leave grouping visually enabled after the checkbox is cleared.
#[test]
fn strategy_tree_groups_visible_cores_by_venue_identity() {
    let window = read_src("strategies/mod.rs");
    let state = read_src("strategies/state.rs");
    let constructor = code_only(braced_body(&state, "pub(super) fn new("));
    assert!(
        constructor
            .contains("cx.background_spawn(async { crate::media::exchange_logos::prewarm() })")
            && constructor.contains("this.exchange_logos_ready = true")
            && constructor.contains("cx.notify();"),
        "strategy exchange logos must prewarm off the UI thread and publish one ready edge"
    );
    let render = code_only(braced_body(
        &window,
        "fn render(&mut self, window: &mut Window",
    ));
    assert!(render.contains("session.core_venues()"));
    assert!(
        render.contains("tree::cache::data_sig(self, store, &cores, venues, cx)")
            && render.contains("tree::moon::build(self, store, &cores, venues)"),
        "render must pass the same canonical venue map into cache invalidation and tree building"
    );

    let tree = read_unsplit("strategies/tree/moon.rs");
    let build = code_only(braced_body(&tree, "pub(crate) fn build("));
    let grouped = braced_body(&build, "if view.prefs.group_by_venue {");
    assert!(grouped.contains("moon_core::session::core_order::exchange_sections("));
    assert!(grouped.contains("crate::controls::venue_section_label("));
    assert!(grouped.contains("section_children.is_empty()"));
    assert!(
        grouped.contains(".folder(false)") && grouped.contains(".disabled(true)"),
        "exchange headings must expose children without becoming selectable/collapsible folders"
    );
    assert!(
        build.contains("} else {")
            && build.contains("for (core, core_name) in others.iter().map(|&index| &cores[index])")
            && build.contains("items.push(root)"),
        "grouping OFF must emit canonical core roots directly without an Exchange wrapper"
    );
    assert!(!grouped.contains("items.push(root)"));
    assert!(!build.contains(".reported ==") && !build.contains(".reported.cmp("));
    let id = code_only(braced_body(&tree, "fn id_exchange("));
    assert!(id.contains("venue.id.code") && id.contains("venue.id.dex"));
    assert!(id.contains("x:unknown"));
    let drop_dest = code_only(braced_body(&tree, "fn drop_dest("));
    assert!(drop_dest.contains("NodeData::Exchange") && drop_dest.contains("=> None"));
    let row = code_only(braced_body(&tree, "fn render_row("));
    assert!(row.contains("NodeData::Exchange") && row.contains("exchange_row("));
    let exchange_row = code_only(braced_body(&tree, "fn exchange_row("));
    assert!(exchange_row.contains("img(logo)"));
    assert!(!exchange_row.contains("rounded_full()") && !exchange_row.contains("p.accent"));
    assert!(
        grouped.contains("exchange_logos_ready")
            && grouped.contains("venue.brand()")
            && grouped.contains("exchange_logos::exchange_logo")
            && grouped.contains("logo,"),
        "grouped exchange nodes must carry one prewarmed heading logo"
    );

    let cache = read_src("strategies/tree/cache.rs");
    let sig = code_only(braced_body(&cache, "pub(crate) fn data_sig("));
    assert!(sig.contains("venues_digest("));
}

/// Both tree modes must prune cores excluded by the exchange filter.
///
/// Removing `tree::moon::build`'s flat `core_matches(venues.get(core))` guard would leave the
/// grouped default looking correct but make an exchange selection ineffective after users disable
/// grouping. The two branch-local source slices are independent of the predicate implementation:
/// they verify that each rendering route delegates the exclusion at the venue representation it
/// owns.
#[test]
fn strategy_tree_prunes_exchange_filter_in_grouped_and_flat_modes() {
    let tree = read_src("strategies/tree/moon/build.rs");
    let build = code_only(braced_body(&tree, "pub(crate) fn build("));
    let grouped = code_only(braced_body(&build, "if view.prefs.group_by_venue {"));
    let flat = code_only(braced_body(&build, "} else {"));

    assert!(
        grouped.contains("view.filter.core_matches(venue)"),
        "grouped mode must exclude an entire exchange section before its heading is rendered"
    );
    assert!(
        flat.contains("view.filter.core_matches(venues.get(core))"),
        "flat mode must exclude each core by its venue after grouping is disabled"
    );
}

/// Keep all three localized phrase parts in their reading order, including empty parts.
#[test]
fn strategy_counter_words_surround_on_then_total_in_every_locale() {
    let root = locales_root();
    for locale in SHIPPED {
        let source = read_locale_path(&root.join(locale).join(format!("strategies.{locale}.yml")));
        let parts: Vec<_> = source
            .lines()
            .filter_map(|line| line.strip_prefix("strat.tree_counts_"))
            .filter_map(|line| line.split_once(':').map(|(key, _)| key))
            .filter(|key| matches!(*key, "pre" | "mid" | "post"))
            .collect();
        assert_eq!(parts, ["pre", "mid", "post"], "{locale}");
    }
}

/// Dropping the filtered folder total at either adapter boundary hides its fraction.
#[test]
fn populated_folder_headings_keep_the_filtered_total() {
    let shape = code_only(&read_src("strategies/tree/moon/shape.rs"));
    let rows = code_only(&read_src("strategies/tree/moon/rows.rs"));
    let folder = braced_body(&shape, "NodeData::Folder");
    let folder_row = chain_between(
        &rows,
        "NodeData::Folder",
        "NodeData::Strategy",
        "folder row",
    );
    assert!(shape.contains("let (active, total) = counts.for_path(&path);"));
    assert!(folder.contains("total,"));
    assert!(folder_row.contains("RowCounts::subtree(*active, *total, None, *engine)"));
}

/// Raw shortcuts belong only to the focused Strategies tree, and both keyboard and footer Copy
/// must prefer the last clicked folder/core over a stale strategy selection.
#[test]
fn strategy_tree_shortcuts_require_exact_focus_and_share_copy_dispatch() {
    let window = read_src("strategies/mod.rs");
    assert_eq!(window.matches(".on_key_down(").count(), 1);

    let panel = read_src("strategies/tree/mod.rs");
    let body = code_only(braced_body(&panel, "pub(super) fn tree_panel("));
    assert!(in_order(
        &body,
        &[
            r#".id("strat-tree-scroll")"#,
            ".on_any_mouse_down(",
            "window.focus(&this.focus, cx)"
        ]
    ));
    let ui = read_src("strategies/tree/ui.rs");
    let keys = code_only(braced_body(&ui, "pub(crate) fn handle_tree_key("));
    let guard = keys
        .find("!self.focus.is_focused(window)")
        .expect("the tree shortcut handler must guard exact focus");
    let dispatch = keys
        .find("copy_tree_target(")
        .expect("Ctrl+C must use the shared folder-first dispatcher");
    assert!(guard < dispatch);
    let copy = code_only(braced_body(&ui, "fn copy_tree_target("));
    assert!(in_order(
        &copy,
        &["selected_folders(self)", "copy_selection(cx)"]
    ));
    let toolbar = code_only(braced_body(&ui, "pub(super) fn selection_toolbar("));
    assert!(toolbar.contains("copy_tree_target(") && toolbar.contains("disabled(!can_copy)"));
    assert!(toolbar.contains("paste_to_targets("));

    let tree = read_unsplit("strategies/tree/moon.rs");
    let core_folder = code_only(braced_body(&tree, "fn core_folder_row("));
    assert!(core_folder.contains("window.focus(&this.focus, cx)"));
    assert!(core_folder.contains("(*c, String::new())"));
    let strategy = code_only(braced_body(&tree, "fn strategy_row("));
    assert!(strategy.contains("window.focus(&this.focus, cx)"));
}

/// A selected folder must keep its amber surface under the pointer; restoring an unconditional
/// neutral hover makes the row appear unselected until the pointer leaves.
#[test]
fn selected_folder_hover_does_not_replace_its_surface() {
    let tree = read_src("strategies/tree/moon/headings.rs");
    let row = code_only(braced_body(&tree, "fn core_folder_row("));
    assert!(row.contains(".when(selected,"));
    assert!(
        row.contains(".when(!selected,") && row.contains("s.hover("),
        "neutral hover must be installed only for an unselected folder row"
    );
    assert!(!row.contains(".when(selected, |s| s.bg(") || !row.contains("\n.hover("));
}

/// The search row must end with the active-only toggle and the gear pinned right of a flexible
/// input, and the filter row below it must wrap fitted triggers while keeping the expand/collapse
/// caret in an atomic right-aligned cluster. Restoring fixed trigger widths, letting the cluster
/// split, or giving the search input a fixed width recreates horizontal overflow in a narrow
/// Strategies pane.
#[test]
fn strategy_filter_rows_wrap_fitted_controls_and_pin_their_right_hand_controls() {
    let tree = read_src("strategies/tree/mod.rs");
    let panel = code_only(braced_body(&tree, "pub(super) fn tree_panel("));
    assert_eq!(
        panel.matches(".flex_wrap()").count(),
        2,
        "both the search row and the filter row below it must wrap"
    );
    let input_at = panel
        .find("MoonInput::new(\"strat-search\")")
        .expect("the search row must host the search input");
    let cluster_at = panel
        .find(".ml_auto()")
        .map(|at| at + ".ml_auto()".len())
        .expect("the caret cluster must be right-aligned");
    // The input yields its width to the two controls beside it instead of pushing them out of the
    // pane, which a `w_full` input did — but keeps a floor, so the row wraps before the field is
    // squeezed to nothing.
    let slot = &panel[..input_at];
    assert!(
        slot.contains(".flex_1()") && slot.contains("min_w(design::ui_px(cx, SEARCH_MIN_W))"),
        "the search input must sit in a flexible slot with a scaled minimum width"
    );
    let toggle_at = panel
        .find("self.active_only_toggle(")
        .expect("the active-only toggle must sit in the search row");
    let gear_at = panel
        .find(".child(settings)")
        .expect("the settings popover must sit in the search row");
    assert!(
        input_at < toggle_at && toggle_at < gear_at && gear_at < cluster_at,
        "search row order must read input -> active-only -> gear, all above the filter row"
    );
    let cluster = &panel[cluster_at..];
    assert!(cluster.contains(".flex_none()"));
    assert!(
        cluster.contains("MoonButton::new(\"expand-all\")"),
        "the expand/collapse caret must be inside the atomic cluster"
    );

    let kind = braced_body(&tree, "fn combo_kind(");
    let direction = braced_body(&tree, "fn combo_dir(");
    let ui = read_src("strategies/tree/ui.rs");
    let create = braced_body(&ui, "pub(super) fn create_dropdown(");
    for (body, bounds) in [
        (kind, ".fit_trigger_width(96.0, 116.0)"),
        (direction, ".fit_trigger_width(96.0, 128.0)"),
        (create, ".fit_trigger_width(96.0, 160.0)"),
    ] {
        assert!(
            body.contains(bounds),
            "missing fitted trigger bounds {bounds}"
        );
        assert!(!body.contains(".trigger_width_scaled("));
    }
}

/// New Strategy kind/name controls must size to the padded card, never a scaled 320 trigger
/// inside an unscaled 360 dialog. Restoring `MoonInput::new("create-name")` as a direct v_flex
/// child, or `trigger_width_scaled(320.0)` next to `dialog.w(px(360.0))`, recreates the overflow.
/// Restoring `client_w - 2.0 * TREE_OP_DIALOG_PAD` inside `clamp_tree_op_dialog_width` double-
/// subtracts DialogContent pads (`MoonDialog::w` is the outer card) and reddens the clamp-body
/// check below; dropping `window_decorations` / `client_inset` from the frame helper ignores
/// MoonUI `window_paddings` left/right on decorated windows.
///
/// Scoped to `op_dialog_body` / `open_op_dialog` so the fitted toolbar dropdowns in tree/mod.rs
/// and tree/ui.rs cannot satisfy or break these checks.
#[test]
fn new_strategy_dialog_controls_stay_inside_the_scaled_card() {
    let src = read_src("strategies/tree/dialogs.rs");
    let body = code_only(braced_body(&src, "fn op_dialog_body("));
    let create = code_only(braced_body(&body, "core, target, kind, .."));
    let helper = code_only(braced_body(&src, "fn tree_op_name_input("));
    let open = code_only(braced_body(&src, "fn open_op_dialog("));
    let confirm = code_only(braced_body(&src, "fn confirm_op_dialog("));
    let footer = code_only(braced_body(&src, "fn op_dialog_footer("));

    let input_at = helper
        .find("MoonInput::new(")
        .expect("tree_op_name_input must construct MoonInput");
    let slot = &helper[..input_at];
    assert!(
        slot.contains(".w_full()") && slot.contains("min_w_0()"),
        "the name field must sit in a w_full/min_w_0 slot, not as a direct v_flex child"
    );

    assert!(
        create.contains("tree_op_name_input(") && create.contains("\"create-name\""),
        "CreateStrategy must host create-name through the shared min_w_0 slot"
    );
    assert!(
        !create.contains("MoonInput::new(\"create-name\")"),
        "CreateStrategy must not mount MoonInput as a direct v_flex child"
    );
    assert!(
        body.contains("tree_op_name_input(")
            && body.contains("\"folder-name\"")
            && body.contains("\"rename-name\""),
        "folder and rename name fields share the same contained input slot"
    );

    assert!(
        create.contains(".trigger_width(field_w)")
            && create.contains(".fit_menu_width(menu_min_w, 560.0)")
            && create.contains("field_w / design::ui_value(cx, 1.0)")
            && create.contains("tree_op_field_width("),
        "kind dropdown must retain the rendered field width as its trigger and fitted menu floor"
    );
    assert!(
        !create.contains("trigger_width_scaled(320.0)")
            && !create.contains("menu_width_scaled(320.0)")
            && !create.contains(".menu_width(field_w)"),
        "kind dropdown must not pin a scaled trigger or fixed-width menu"
    );
    assert!(
        !create.contains("overflow_hidden"),
        "the kind menu is a MoonUI Root popup and must not be clipped on the dropdown wrap"
    );

    let clamp = code_only(braced_body(&src, "fn clamp_tree_op_dialog_width("));
    let field = code_only(braced_body(&src, "fn tree_op_field_width("));
    let width = code_only(braced_body(&src, "fn tree_op_dialog_width("));
    let client = code_only(braced_body(&src, "fn tree_op_dialog_client_width("));
    let frame = code_only(braced_body(&src, "fn tree_op_window_frame_pads("));
    assert!(
        !clamp.contains("TREE_OP_DIALOG_PAD"),
        "outer-card clamp must not subtract DialogContent pads; MoonDialog::w is the outer card"
    );
    assert!(
        field.contains("TREE_OP_DIALOG_PAD") && field.contains("2.0"),
        "field width must subtract both DialogContent pads from the outer card"
    );
    assert!(
        width.contains("tree_op_window_frame_pads(")
            && width.contains("tree_op_dialog_client_width(")
            && !width.contains("TREE_OP_DIALOG_PAD"),
        "card budget must come from MoonUI window_paddings left/right, not raw viewport minus DialogContent pads"
    );
    assert!(
        client.contains("pad_left") && client.contains("pad_right"),
        "client width must subtract both window-frame insets"
    );
    assert!(
        frame.contains("window_decorations(") && frame.contains("client_inset("),
        "frame insets must follow MoonUI window_paddings: decorations plus client_inset"
    );

    let open_packed: String = open.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        open.contains("tree_op_dialog_width("),
        "open_op_dialog must size the card with tree_op_dialog_width"
    );
    assert!(
        !open_packed.contains("dialog.w(px(360.0))") && !open.contains(".w(px(360.0))"),
        "open_op_dialog must not pin the card at unscaled 360 px"
    );

    let confirm_packed: String = confirm.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        confirm_packed.contains("ifop_uses_input(&op)")
            && confirm_packed.contains("value().trim().to_owned()")
            && confirm_packed.contains("ifname.is_empty(){returnOk(false);}"),
        "empty-name Create must still reject with Ok(false) and keep the dialog open"
    );
    assert!(
        footer.contains("this.confirm_op_dialog_and_report(")
            && braced_body(&src, "fn confirm_op_dialog_and_report(")
                .contains("MoonNotification::warning(t!(\"dialogs.name_required\")"),
        "the footer must still warn with dialogs.name_required when validation rejects"
    );
}

/// Strategies settings must own the two boolean and one numeric optional layout preferences, each
/// with one writer; bypassing their persisted setters would make popup edits or explicit reveals
/// diverge across restart.
#[test]
fn strategies_settings_own_restore_persistence_and_reveal_visibility() {
    let settings = read_src("strategies/settings.rs");
    let state = read_src("strategies/state.rs");
    let layout = read_unsplit("../../moon-core/src/config/layout.rs");
    let selection = read_src("strategies/selection.rs");
    let dialogs = read_src("strategies/tree/dialogs.rs");
    let dnd = read_src("strategies/tree/dnd.rs");
    for id in ["group-by-venue", "active-only", "compact-badge"] {
        assert!(
            settings.contains(&format!("id: \"{id}\"")),
            "missing row id {id}"
        );
    }
    for key in [
        "strat.settings.title",
        "strat.settings.display",
        "strat.settings.group_by_venue",
        // Still consumed after active-only left the popup: it is the toggle's tooltip, the only
        // place the preference still spells itself out in full.
        "strat.settings.active_only",
        "strat.active_only",
        "strat.settings.text_step",
        "strat.settings.compact_badge",
    ] {
        assert!(settings.contains(key), "settings UI does not consume {key}");
        assert_locale_key_in_every_language("strategies", key);
    }
    let src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut production_sources = Vec::new();
    rust_sources(&src_root, &mut production_sources);
    for (field, declaration, decoder, store) in [
        (
            "strategies_group_by_venue",
            "pub strategies_group_by_venue: Option<bool>",
            "de_lenient",
            "layout.strategies_group_by_venue = Some(value)",
        ),
        (
            "strategies_active_only",
            "pub strategies_active_only: Option<bool>",
            "de_lenient",
            "layout.strategies_active_only = Some(value)",
        ),
        (
            "strategies_compact_badge",
            "pub strategies_compact_badge: Option<bool>",
            "de_lenient",
            "layout.strategies_compact_badge = Some(value)",
        ),
        (
            "strategies_tree_text_step",
            "pub strategies_tree_text_step: Option<f32>",
            "de_strategies_tree_text_step",
            "backend.layout.strategies_tree_text_step = Some(value)",
        ),
    ] {
        assert!(
            layout.contains(declaration),
            "{field} must remain an optional layout preference"
        );
        let at = layout
            .find(declaration)
            .unwrap_or_else(|| panic!("missing {field} declaration"));
        let attrs = &layout[at.saturating_sub(120)..at];
        assert!(
            attrs.contains(&format!("deserialize_with = \"{decoder}\"")),
            "{field} must use its optional lenient decoder"
        );
        assert_eq!(
            settings.matches(store).count(),
            1,
            "{field} must have one Strategies-owned store closure"
        );
        let assignments = production_sources
            .iter()
            .map(|path| {
                fs::read_to_string(path)
                    .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()))
                    .matches(&format!(".{field} = Some("))
                    .count()
            })
            .sum::<usize>();
        assert_eq!(
            assignments, 1,
            "{field} must have exactly one production writer"
        );
    }
    assert!(!settings.contains("de_lenient_bool"));

    let write = code_only(braced_body(&settings, "fn write_pref("));
    assert!(write.contains("if (row.read)(&self.prefs) == value"));
    assert!(write.contains("store(&mut backend.layout, value)"));
    assert!(write.contains("backend.layout_dirty = true"));
    assert!(write.contains("self.filter.active_only = self.prefs.active_only"));
    let set_tree_text_step = code_only(braced_body(&settings, "fn set_tree_text_step("));
    assert!(set_tree_text_step.contains("clamp_strategies_tree_text_step(value)"));
    assert!(set_tree_text_step.contains("backend.layout_dirty = true"));
    assert!(!settings.contains("strategies_open"));

    let restore = code_only(braced_body(&state, "pub(super) fn new("));
    assert!(restore.contains("StrategiesPrefs::restore(&backend.read(cx).layout)"));
    assert!(restore.contains("active_only: prefs.active_only"));
    assert!(restore.contains("settings_open: false"));

    let disable = code_only(braced_body(
        &settings,
        "pub(super) fn disable_active_only_for_reveal(",
    ));
    assert!(disable.contains("self.set_active_only(false, cx)"));
    let set_active = code_only(braced_body(&settings, "fn set_active_only("));
    assert!(
        set_active.contains("self.write_pref(&ACTIVE_ONLY, value, cx)"),
        "the reveal path and the filter-row toggle must share one persisted writer"
    );
    assert!(
        braced_body(&selection, "fn clear_filters_for_reveal(")
            .contains("disable_active_only_for_reveal(cx)")
    );
    assert!(braced_body(&selection, "fn reveal_row(").contains("clear_filters_for_reveal("));
    assert!(dialogs.contains("submit_creations("));
    assert!(dnd.contains("sync_pending_select("));

    let panel = code_only(braced_body(
        &read_src("strategies/tree/mod.rs"),
        "pub(super) fn tree_panel(",
    ));
    assert!(panel.contains("settings_popover(") && panel.contains("settings_trigger("));
    assert!(!panel.contains("MoonCheckbox::new"));
    // Scoped to the popup's own group builder: asserting it against the whole file would now be
    // satisfied by the search-row toggle, and the popup could quietly lose every checkbox.
    assert!(code_only(braced_body(&settings, "fn pref_group(")).contains("MoonCheckbox::new"));
    assert!(settings.contains(".close_on_content_click(false)"));
    assert!(settings.contains("fn settings_content_width("));
    assert!(settings.contains(".content_width(settings_content_width(cx))"));
    let measured_width = code_only(braced_body(&settings, "fn settings_content_width("));
    let popup_measurement = code_only(braced_body(&settings, "fn popup_text_width("));
    assert!(popup_measurement.contains("design::ui_text_width("));
    assert!(measured_width.contains("CHECKBOX_METRICS.mark"));
    assert!(measured_width.contains("CHECKBOX_METRICS.gap"));
    assert!(measured_width.contains("strat.settings.text_step"));
    assert!(measured_width.contains("design::CONTROL_TIER.control_metrics().height"));
    // The reserve is the control tier's two square buttons plus the ratio-derived value cell plus
    // the checkbox gap, all under one `tokens.ui(..)`; pinned piecewise so rustfmt's line
    // breaking cannot red this contract.
    assert!(measured_width.contains(".ui(height * 2.0"));
    assert!(measured_width.contains("+ (height * ratio).round()"));
    assert!(measured_width.contains("+ crate::panels::common::CHECKBOX_METRICS.gap)"));
    assert!(measured_width.contains("popup_group_inset_px(cx)"));
    assert!(!settings.contains("const CONTENT_WIDTH"));
    for tuner_symbol in [
        "strat_active_only",
        "an-strat-active",
        "analytics.strat.active_only",
    ] {
        assert!(
            !settings.contains(tuner_symbol),
            "Strategies settings must not reuse Analytics Tuner symbol {tuner_symbol}"
        );
    }
}

/// The footer must be one Action-size row whose five labels collapse together after measuring the
/// current locale and staged text; restoring either old v-flex stack recreates the cramped layout.
#[test]
fn strategy_footer_is_one_atomic_action_row() {
    let tree = read_src("strategies/tree/mod.rs");
    let action = code_only(braced_body(&tree, "fn action_bar("));
    assert!(
        !action.contains("v_flex()")
            && !action.contains(".flex_wrap()")
            && !action.contains("MoonButtonSize::Micro")
    );
    assert!(
        action.contains("let show_labels") && action.contains("pane_cache::footer_density("),
        "action_bar must compute one shared footer-density decision"
    );
    assert!(action.contains("self.panels.tree_w") && action.contains("pane.footer_widths"));
    // The density ladder still opens with the full-label boundary test.
    let ladder = read_src("strategies/tree/pane_cache.rs");
    assert!(
        code_only(braced_body(&ladder, "fn footer_density(")).contains("ui::footer_labels_fit(")
    );
    // The measurement moved behind the pane cache — a hover repaint rebuilds this row 34-58 times a
    // second and one full label set is ~40 uncached glyph advances — but the density decision must
    // still come from measuring the CURRENT locale and staged text, never from a stored constant.
    let pane_cache = read_src("strategies/tree/pane_cache.rs");
    let measured = code_only(braced_body(&pane_cache, "fn footer_label_width("));
    assert!(measured.contains("design::ui_text_width_zoomed("));
    assert!(
        measured.contains("t!(\"strat.staged\""),
        "the staged label is part of the width the footer collapses against"
    );
    assert!(action.contains("staged_label") && action.contains("design::chrome_divider("));
    // Substrings rather than the whole call: rustfmt decides where this one breaks, and a contract
    // that pins the line layout fails on formatting instead of on behaviour.
    assert!(action.contains("selection_toolbar(") && action.contains("!cores.is_empty()"));
    for icon in ["icons/play.svg", "icons/pause.svg"] {
        assert!(action.contains(icon), "missing {icon}");
    }
    assert!(action.matches(".tooltip(").count() >= 2);
    assert!(in_order(&action, &["start-checked", "stop-checked"]));

    let ui = read_src("strategies/tree/ui.rs");
    let selection = code_only(braced_body(&ui, "pub(super) fn selection_toolbar("));
    assert!(!selection.contains("v_flex()") && !selection.contains(".flex_wrap()"));
    assert!(!selection.contains("176.0") && !selection.contains("MoonButtonSize::Micro"));
    assert!(
        !selection.contains(".size("),
        "the selection toolbar's buttons must inherit the control tier, never pin one \
         back explicitly"
    );
    assert!(
        selection.matches("MoonButton::new(\"sel-").count() >= 3,
        "the footer's selection toolbar must still build at least three same-family controls"
    );
    for icon in ["icons/copy.svg", "icons/inbox.svg", "icons/delete.svg"] {
        assert!(selection.contains(icon), "missing {icon}");
    }
    assert!(selection.matches(".tooltip(").count() >= 3);
    assert!(in_order(
        &selection,
        &["sel-copy", "sel-paste", "sel-delete"]
    ));
    assert!(
        action.contains(".padding_x(7.0)") && selection.contains(".padding_x(7.0)"),
        "labeled Action footer buttons must keep text off the border"
    );
}

/// Every window field the tree build reads is an input to the cache signature.
///
/// The adapter is now rebuilt only when `tree::cache::data_sig` moves, because a hover repaint was
/// paying 1.0-1.3 ms to rebuild an identical tree ~85 times a second. That trade is only safe while
/// the signature sees everything the build does: a field read by `build` and missed by the
/// signature renders a tree frozen at whatever it looked like when the last hashed input changed —
/// a checkbox that stays where the user left it after the core disagreed, a folder count stuck
/// mid-session. Both look like data bugs, not like a cache.
///
/// So this walks the build's own source for `view.<field>` reads and requires each one to appear in
/// the signature. The plausible edit it catches: adding a filter, an expansion set or a highlight
/// to the tree and not to `data_sig` — which compiles, renders correctly on the frame it is
/// introduced, and goes stale on the next hover.
#[test]
fn the_tree_cache_signature_covers_every_input_the_build_reads() {
    let src = read_unsplit("strategies/tree/moon.rs");
    let cache = read_src("strategies/tree/cache.rs");

    // Whitespace-stripped so a field reached across a line break (`view\n    .deleted`) is found
    // the same way as one written inline — the formatter decides which of the two it is.
    let scanned: String = [
        "pub(crate) fn build(",
        "fn build_core_root(",
        "fn build_core_subtree(",
        "fn convert_node(",
    ]
    .iter()
    .map(|f| braced_body(&src, f))
    .collect::<Vec<_>>()
    .join("\n");
    let packed: String = scanned.chars().filter(|c| !c.is_whitespace()).collect();

    // Accessors read state indirectly, so they stand in for the field behind them.
    fn behind(field: &str) -> &str {
        match field {
            "drag_ids_for_core" => "sel",
            "ui_folder_paths" => "ui_folders",
            // Loaded in the background; the map itself is too big to hash, so an explicit counter
            // represents it. `deleted_gen` deliberately does NOT: it moves when a load STARTS.
            "deleted" => "deleted_rev",
            other => other,
        }
    }

    let mut missing = Vec::new();
    let mut checked = 0;
    for chunk in packed.split("view.").skip(1) {
        let field: String = chunk
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if field.is_empty() {
            continue;
        }
        checked += 1;
        let expected = behind(&field);
        if !cache.contains(&format!("view.{expected}")) {
            missing.push(format!("{field} (expected view.{expected} in data_sig)"));
        }
    }
    assert!(
        checked >= 8,
        "the scan found only {checked} field reads — the build was renamed or split and this test \
         is now checking nothing"
    );
    missing.sort();
    missing.dedup();
    assert!(
        missing.is_empty(),
        "these inputs are read by the tree build but absent from the cache signature, so the tree \
         would render stale after they change:\n{}",
        missing.join("\n")
    );

    // The store side has no `view.` form to scan for, and the captions carry both numbers. Matched
    // as CODE, not as any occurrence: the prose here names the counters it rejects, so a substring
    // search over the whole file would go green on a comment.
    let sig_body = code_only(braced_body(&cache, "pub(crate) fn data_sig("));
    for read in [
        "view.prefs.group_by_venue",
        "view.filter.exchange",
        "view.filter.active_only",
        "view.prefs.tree_text_step",
        "venues_digest(",
    ] {
        assert!(
            sig_body.contains(read),
            "the tree cache must retain preference/venue input {read}"
        );
    }
    for read in ["cd.strategies_rev", "open_orders_digest(cd)"] {
        assert!(
            sig_body.contains(read),
            "the signature must read {read}, or the tree freezes while the core keeps talking"
        );
    }
    // `orders_table_rev` advances for every order batch, including a price moving on an untouched
    // order — keying on it made a busy account miss on roughly half its frames.
    assert!(
        !sig_body.contains("orders_table_rev"),
        "the open-order digest, not the batch revision: the tree renders counts, not batches"
    );
    // The Deleted folder's caption comes from the dictionary and a language switch is only a
    // repaint, which moves nothing else the signature reads.
    assert!(
        cache.contains("rust_i18n::locale()"),
        "the active locale must be an input, or a language switch leaves the Deleted row translated"
    );

    // A counter nothing increments is worse than no counter: it reads as covered.
    let versions = read_src("strategies/versions.rs");
    let ensure = braced_body(&versions, "pub(super) fn ensure_deleted(");
    assert!(
        ensure.contains("deleted_rev = this.deleted_rev.wrapping_add(1)"),
        "deleted_rev must advance where `deleted` is actually replaced"
    );

    // And the render path has to consult the cache at all.
    let window = read_src("strategies/mod.rs");
    let render = braced_body(&window, "fn render(&mut self, window: &mut Window");
    assert!(
        render.contains("tree::cache::data_sig(") && render.contains("TreeCache::store("),
        "render must key the build on the signature and retain the result"
    );
}

/// A core/folder row's `ElementId` is the node's own tree id, never its rendered caption.
///
/// GPUI keeps `pending_mouse_down` in element state addressed by `ElementId` (fork
/// `elements/div.rs`), and a click is only delivered when press and release find the SAME state. A
/// caption-derived id ("core  3/10  (2)") changes identity the moment a counter moves, so any
/// repaint between press and release — which a trading core produces continuously — discards the
/// click and the folder silently fails to expand.
///
/// The plausible edit this catches: rebuilding the id from the row text "so it reads nicely in the
/// inspector", which compiles, looks correct, and only misbehaves on a live account.
#[test]
fn a_core_folder_rows_element_id_is_its_node_id() {
    let src = read_unsplit("strategies/tree/moon.rs");
    let row = code_only(braced_body(&src, "fn core_folder_row("));
    assert!(
        row.contains(".id(row_id)"),
        "the core/folder row must take its ElementId from the node id passed in"
    );
    assert!(
        !row.contains("format!(\"strat-tree-cf-"),
        "a caption-derived ElementId changes whenever a count moves and drops the click"
    );
    // The id has to be the node's, not another per-frame string: `render_row` reads it from the
    // MoonTree entry, which is exactly the `c:`/`f:`/`d:` identity `build` assigned.
    let render = code_only(braced_body(&src, "fn render_row("));
    assert!(
        render.contains("let node_id = entry.item().id().clone();"),
        "render_row must source the row id from the tree entry's node id"
    );
}

/// `core_folder_row`'s expand/collapse marker must stay a passive `MoonDisclosure::glyph`.
///
/// Plausible edit: swap `MoonDisclosure::glyph(expanded)` for `MoonDisclosure::button(id, ..)` so
/// the marker "looks" clickable on its own. In this fork `should_insert_hitbox` inserts a hitbox
/// for a cursor, a hover style OR a listener — `button` installs all three — so the marker would
/// then take a hitbox of its own and swallow the click meant for the whole core/folder row, which
/// is what actually expands/selects on click. Clicking anywhere else on the row still works, so
/// this is invisible without clicking the marker itself.
#[test]
fn a_core_folder_row_marker_stays_passive() {
    let src = read_src("strategies/tree/moon/headings.rs");
    let body = code_only(braced_body(&src, "fn core_folder_row("));
    assert!(
        body.contains("MoonDisclosure::glyph(expanded)"),
        "the core/folder row marker must stay a passive MoonDisclosure::glyph, not ::button"
    );
    assert!(
        !body.contains("MoonDisclosure::button("),
        "an interactive MoonDisclosure::button here would take a hitbox and swallow the row's click"
    );
}

/// `strategies/tree/moon/headings.rs::core_folder_row` keeps its counter cluster passive.
///
/// Mutation: add `.cursor_pointer()` to the `counts_row_id` cluster. That installs an
/// interactive hitbox over the counters, so a click on the rightmost numbers no longer reaches
/// the row handler that expands or collapses the core; clicking elsewhere on the same row still
/// works and makes the regression look flaky.
#[test]
fn a_core_folder_row_counter_cluster_stays_passive() {
    let src = read_src("strategies/tree/moon/headings.rs");
    let row = code_only(braced_body(&src, "fn core_folder_row("));
    let columns = read_src("strategies/tree/moon/counts.rs");
    let cluster = code_only(braced_body(&columns, "pub(super) fn render("));
    let tooltip = chain_between(
        &row,
        ".render(&counts, compact, step, app)",
        ".tooltip(crate::panels::common::text_tooltip(tip))",
        "core/folder counter cluster",
    );

    assert!(
        cluster.contains(".flex_none()")
            && cluster.contains("primary.number(")
            && cluster.contains("orders.number("),
        "the identified counter cluster must retain its shared counter columns"
    );
    assert!(
        [cluster.as_str(), tooltip].into_iter().all(|body| {
            !body.contains(".cursor_pointer()")
                && !body.contains(".hover(")
                && !body.contains(".on_click(")
        }),
        "the counter cluster must remain passive so clicks on its numbers reach the row handler"
    );
}

/// `strategies/state.rs::StrategiesView::new` restores the persisted set UNCHANGED and seeds the
/// Auto rail's selection into a separate overlay field, never into `expanded_cores` itself.
///
/// Mutation: replace the two-field initialisation with an insert of the seed into the restored
/// set (the pre-`48bd2266` shape: `expanded_cores.extend(rail_seed)` /
/// `expanded_cores.insert(core)`). Every rail-visited core would then stay unfolded in Auto
/// Overview for the whole process lifetime — the reported bug, in full.
#[test]
fn strategies_window_seeds_expansion_from_the_auto_workspace() {
    let ctor = code_only(braced_body(
        &read_src("strategies/state.rs"),
        "pub(super) fn new(",
    ));
    assert!(
        ctor.contains("Some(s) => s.expanded_cores.clone()")
            && ctor.contains("None => HashSet::new()")
            && ctor.contains("rail_seed_core(")
            && ctor.contains("rail_expanded_core"),
        "construction must restore the persisted set as-is and seed the rail overlay separately"
    );
    assert!(
        !ctor.contains("expanded_cores: HashSet::new()"),
        "construction must not assign an empty expansion field, bypassing restore"
    );
    assert!(
        !ctor.contains("&mut expanded_cores")
            && !ctor.contains("expanded_cores.insert(")
            && !ctor.contains("expanded_cores.extend("),
        "the rail seed must never be written into the persisted expansion set"
    );
}

/// Protects the process boundary of Strategies browsing memory.
///
/// The plausible edit is rebuilding `StrategiesView` from hard-coded defaults or moving its
/// snapshot into `WindowLayout`. Closing the tool window would then forget expansion, selection,
/// and filters, or a full application restart would incorrectly retain them.
///
/// Construction restores the persisted set as-is and seeds the Auto rail's selection into the
/// separate `rail_expanded_core` overlay, never into `expanded_cores` itself; the live workspace
/// observer moves only that overlay too. `capture` must mirror the same split: it snapshots
/// `expanded_cores` alone, so a "fix" that captured the union of both fields would let a rail
/// seed outlive the window that received it and reappear as if the user had expanded it by
/// hand, in another scope or window — and no runtime test in the tree would notice.
#[test]
fn strategies_reopen_state_is_process_lifetime_only() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let main = fs::read_to_string(root.join("main.rs")).unwrap();
    let startup = read_startup();
    let state = read_src("strategies/state.rs");
    let session = read_src("strategies/session.rs");
    let selection = read_src("strategies/selection.rs");
    let tree_mod = read_src("strategies/tree/mod.rs");
    let moon = read_unsplit("strategies/tree/moon.rs");
    let actions = read_src("strategies/actions.rs");
    let ui_session = fs::read_to_string(root.join("ui_session.rs")).unwrap();
    let layout = read_module_tree("../../moon-core/src/config/layout.rs");

    assert!(
        main.contains("ui_session: UiSessionState,")
            && startup.contains("ui_session: UiSessionState::default(),"),
        "Backend must create one process-lifetime UiSessionState at application startup"
    );
    assert!(
        ui_session.contains("pub(crate) strategies: Option<StrategiesSessionState>"),
        "Strategies session must be Option so None means never snapshotted this process"
    );
    assert!(
        state.contains("let session = backend.read(cx).ui_session.strategies.clone();")
            && state.contains("Some(s) => s.expanded_cores.clone()")
            && state.contains("None => HashSet::new()")
            && state.contains("rail_seed_core(")
            && state.contains("input.default_value(s.search.clone())")
            && state.contains("b.ui_session.strategies = Some(snapshot)")
            && state.contains("this.reconcile_ui_folders(this.backend.read(cx).session.store())")
            && state.contains("this.clamp_selected_section(cx)"),
        "Strategies construction and persist helper must share the Backend UI-session snapshot"
    );
    assert!(
        selection.contains("self.persist_session(cx)")
            && selection.contains("before_folder != (self.folder_sel.len()")
            && tree_mod.contains("this.persist_session(cx)")
            && tree_mod.contains("this.on_filter_changed(c)")
            && moon.contains("this.persist_session(cx)")
            && actions.contains("self.on_filter_changed(cx)")
            && read_src("strategies/versions.rs").contains("self.persist_session(cx)"),
        "Strategies mutation writers must share persist_session"
    );
    let observer = code_only(braced_body(&state, "cx.observe(&workspace_revision,"));
    assert!(
        observer.contains("this.rail_seen_core = rail")
            && !observer.contains("this.expanded_cores"),
        "the live window's workspace observer must move only the rail overlay, never the persisted set"
    );
    let capture = code_only(braced_body(&session, "pub(super) fn capture("));
    assert!(
        capture.contains("expanded_cores: view.expanded_cores.clone()")
            && !capture.contains("rail"),
        "capture must snapshot the persisted set alone, never the rail overlay"
    );
    let session_struct = code_only(braced_body(
        &session,
        "pub(crate) struct StrategiesSessionState",
    ));
    assert!(
        !session_struct.contains("rail"),
        "StrategiesSessionState must never carry a rail overlay field"
    );
    assert!(
        !ui_session.contains("Serialize")
            && !layout.contains("UiSessionState")
            && !layout.contains("StrategiesSessionState")
            && !session.contains("Serialize"),
        "process-lifetime UI state must not enter the serialized WindowLayout"
    );
}

/// `strategies/window.rs::open` live-handle branch must expand the Auto-selected core.
///
/// Mutation: revert the existing-window branch to activate-only (drop downcast +
/// `ensure_auto_selected_core_expanded`). Clicking Strategies while the window already exists
/// then leaves the Auto-selected core collapsed, so the user extra-clicks the core row.
///
/// The live-handle half is everything before `tool_window_options`, which starts new-window
/// construction. A call only on the create path would not catch this breakage.
#[test]
fn strategies_open_re_seeds_the_auto_core_on_an_existing_handle() {
    let open = code_only(braced_body(
        &read_src("strategies/window.rs"),
        "pub fn open(",
    ));
    let live = open
        .split("tool_window_options")
        .next()
        .expect("open must create a new window after the live-handle branch");
    assert!(
        live.contains("ensure_auto_selected_core_expanded"),
        "the existing-handle branch of open must expand the Auto-selected core before returning"
    );
    assert!(
        live.contains("activate_window") && live.contains("downcast::<StrategiesView>"),
        "the existing-handle branch must activate the live Strategies view, not only a window"
    );
}

/// `versions.rs::stage_version_into_current` must only stage restored fields, never dispatch them.
///
/// Plausible edit: call `apply_field_edits` or `strategy_edit` directly from the restore path.
/// That would make Restore write a live strategy immediately, skipping the visible Apply step and
/// its core-confirmed pending window.
#[test]
fn version_restore_stays_a_two_step_stage_then_apply_flow() {
    let versions = read_src("strategies/versions.rs");
    let restore = code_only(braced_body(
        &versions,
        "pub(super) fn stage_version_into_current(",
    ));

    assert!(
        restore.contains("this.field_edits.insert("),
        "Restore must stage changed fields in field_edits for the separate Apply action"
    );
    assert!(
        restore.contains("this.select_version(None"),
        "Restore must return to live edit mode after staging the snapshot"
    );
    assert!(
        !restore.contains("apply_field_edits"),
        "Restore must not dispatch Apply itself, or one click writes the live strategy"
    );
    assert!(
        !restore.contains("strategy_edit"),
        "Restore must not bypass Apply by sending strategy_edit directly"
    );
}

/// `versions.rs::stage_version_into_current` must clear stale drafts only for the restored key.
///
/// Plausible edit: weaken `*c == core && *i == id` to the core check alone. Restoring strategy A
/// would then silently discard unsaved parameter edits on strategy B in that same core.
#[test]
fn version_restore_clears_stale_drafts_only_for_its_own_strategy() {
    let versions = read_src("strategies/versions.rs");
    let restore = code_only(braced_body(
        &versions,
        "pub(super) fn stage_version_into_current(",
    ));

    assert!(
        restore.contains("this.field_edits.retain("),
        "Restore must remove stale field drafts before staging the selected snapshot"
    );
    assert!(
        restore.contains("*c == core && *i == id"),
        "Restore must match both core and strategy id so other strategies retain their drafts"
    );
}

/// `params.rs::field_keys` and each `locales/<lang>/strategies.<lang>.yml`: dropping a lookup arm
/// or one locale value would either fall back to a raw identifier or show a `strat.label.*` key
/// to traders instead of a human label.
#[test]
fn strategy_field_label_lookup_and_dictionary_remain_bijective() {
    let params = read_src("strategies/params/labels.rs");
    let lookup = braced_body(&params, "fn field_keys(");
    let returned: BTreeSet<String> = lookup
        .match_indices("\"strat.label.")
        .filter_map(|(at, _)| {
            lookup[at + 1..]
                .split_once('"')
                .map(|(key, _)| key.to_string())
        })
        .collect();
    assert_eq!(
        returned.len(),
        415,
        "the contract labels exactly 415 schema fields; an absent arm silently falls back to raw text"
    );

    for lang in SHIPPED {
        let text = fs::read_to_string(locale_path("strategies", lang))
            .unwrap_or_else(|err| panic!("read Strategies locales ({lang}): {err}"))
            .replace("\r\n", "\n");
        let mut keys = BTreeSet::new();
        for line in text.lines() {
            let Some(rest) = line.strip_prefix("strat.label.") else {
                continue;
            };
            let Some((name, _)) = rest.split_once(':') else {
                continue;
            };
            if name.contains(' ') {
                continue;
            }
            keys.insert(format!("strat.label.{name}"));
        }
        assert_eq!(
            returned, keys,
            "{lang} strategies labels must match field_keys so rust-i18n cannot render a raw key"
        );
    }
}

/// `params.rs::StrategiesView::field_row`: returning the label line to a width-less flex makes
/// every translated field name truncate to an ellipsis, removing the new feature from the editor.
#[test]
fn strategy_field_label_cell_keeps_a_definite_width_through_each_truncating_line() {
    let params = read_src("strategies/params/editors.rs");
    let field_row = code_only(braced_body(
        &params,
        "pub(in crate::strategies) fn field_row(",
    ));
    let label_id = field_row
        .find("field-label-{row_id}")
        .expect("field_row must retain the label cell id");
    let label_start = field_row[..label_id]
        .rfind("v_flex()")
        .expect("the label cell id must remain on its vertical width-owning flex");
    let label_cell = &field_row[label_start..];
    assert!(
        label_cell.contains("v_flex()")
            && label_cell.contains(".w(design::font_w_px(cx, 180.0))")
            && label_cell.contains(".flex_none()")
            && label_cell.contains(".min_w_0()"),
        "the label cell must own the fixed scaled width before either text line can truncate"
    );

    let before_first_truncate = label_cell
        .split_once(".truncate()")
        .expect("the label cell must keep a truncating label line")
        .0;
    assert!(
        before_first_truncate.contains("h_flex()") && before_first_truncate.contains(".w_full()"),
        "the first label line must be a full-width flex below the fixed-width label cell"
    );
    let subtitle_leaf = chain_between(
        label_cell,
        ".when_some(subtitle, |cell, raw| {",
        "\n                    }),",
        "the subtitle label leaf",
    );
    let width = subtitle_leaf
        .find(".w_full()")
        .expect("the subtitle leaf must retain a definite width");
    let min_width = subtitle_leaf
        .find(".min_w_0()")
        .expect("the subtitle leaf must be shrinkable before it truncates");
    let truncate = subtitle_leaf
        .find(".truncate()")
        .expect("the subtitle leaf must truncate its raw identifier");
    assert!(
        width < min_width && min_width < truncate,
        "the subtitle leaf must own a definite width and shrinkability before truncation"
    );
}
