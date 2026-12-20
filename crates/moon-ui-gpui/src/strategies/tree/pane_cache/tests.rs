//! Unit tests for the left-pane cache: what its keys must cover, and that the walks it removed
//! stayed removed.
//!
//! Explicit imports, never `use super::*`: the parent re-exports `gpui::*`, whose own `test`
//! shadows the built-in attribute and makes `#[test]` expand recursively.

// The key-equality tests a reader expects here are absent on purpose: `PlanKey` and `LabelKey`
// derive `PartialEq`, so "a different field compares unequal" is a property of the derive and
// cannot fail. What CAN fail is a producer growing an input nobody added to the key, which is what
// the scans below are for.

/// Reads `start_stop_plan`'s direct window-state accesses and maps them to `PlanKey` components.
/// A new direct read must name its cache authority rather than relying on an unrelated hash.
///
/// Store data and filtered core visibility arrive as arguments. The tree's own contract test
/// covers the store half; `the_plan_cache_tracks_filtered_tree_core_visibility` guards the
/// navigation-derived scope and its filter/expansion signature separately.
#[test]
fn the_plan_key_covers_every_field_the_plan_reads() {
    let actions = include_str!("../../actions.rs");
    let body = actions
        .split("pub(super) fn start_stop_plan(")
        .nth(1)
        .and_then(|tail| tail.split("\n    }").next())
        .expect("the plan builder must exist");
    // Whitespace-stripped so a field reached across a line break is found like an inline one.
    let packed: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    let packed_cache: String = include_str!("../pane_cache.rs")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();

    /// Which component of `PlanKey` carries this read, if any.
    fn key_component(field: &str) -> Option<&'static str> {
        match field {
            // The staged digest `data_sig` computes and `TreeSig` carries.
            "staged" => Some("staged:sig.staged"),
            // The accessor IS the component.
            "action_workspace_generation" => Some("generation:self.action_workspace_generation("),
            _ => None,
        }
    }

    let mut missing = Vec::new();
    let mut checked = 0;
    for chunk in packed.split("self.").skip(1) {
        let field: String = chunk
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if field.is_empty() {
            continue;
        }
        checked += 1;
        // The map is only worth anything while the key still builds that component, so both halves
        // are checked: the field is claimed, and the claim is present in the key.
        match key_component(&field) {
            Some(component) if packed_cache.contains(component) => {}
            _ => missing.push(field),
        }
    }

    assert!(
        checked >= 2,
        "the scan found only {checked} state reads — the plan builder was renamed or split and \
         this test now checks nothing"
    );
    missing.sort();
    missing.dedup();
    assert!(
        missing.is_empty(),
        "the Start/Stop plan reads these but the cache key does not, so a cached plan can dispatch \
         a stale target set:\n{}",
        missing.join("\n")
    );
}

/// The footer's density decision is made from a measured width, so the key that retains it has to
/// carry everything a measurement depends on. Scoped to the construction site: a presence check
/// over the whole file would pass on the struct definition or a doc comment alone.
#[test]
fn the_label_key_is_built_from_locale_typography_and_staging() {
    let built = include_str!("../pane_cache.rs")
        .split("let key = LabelKey {")
        .nth(1)
        .and_then(|tail| tail.split("};").next())
        .expect("the label key must be built somewhere");

    for component in ["locale", "metrics", "staged"] {
        assert!(
            built.contains(component),
            "a measured width that outlives a change in {component} is a stale footer"
        );
    }
}

/// The plan is the one producer that cannot simply be made private — `apply_start_stop` needs it
/// too — so a scan stands in for privacy. The kinds walk needed no such guard: it moved INTO the
/// cache module as a private fn, where the compiler enforces what this would only assert.
#[test]
fn the_footer_never_rebuilds_the_plan_per_frame() {
    for (name, source) in [
        ("tree/mod.rs", include_str!("../mod.rs")),
        ("tree/ui.rs", include_str!("../ui.rs")),
        ("strategies/mod.rs", include_str!("../../mod.rs")),
    ] {
        assert!(
            !source.contains("start_stop_plan("),
            "{name} must capture the cached plan, not rebuild it per frame"
        );
    }
    assert!(include_str!("../pane_cache.rs").contains("self.start_stop_plan("));
}

/// Dropping the view signature would reuse the pre-filter engine scope after a chip, search,
/// dropdown or stopped-section expansion changes which core rows the user sees.
#[test]
fn the_plan_cache_tracks_filtered_tree_core_visibility() {
    let source = include_str!("../pane_cache.rs");
    let plan = source.split_once("fn pane_plan(").unwrap().1;
    let key = plan
        .split_once("let key = PlanKey {")
        .unwrap()
        .1
        .split_once("};")
        .unwrap()
        .0;
    assert!(key.contains("view: sig.view"));
    assert!(plan.contains("start_stop_core_scope(&self.filter, &self.nav_order)"));
}

/// `can_paste` used to re-derive the visible core list on every frame to answer a question its
/// caller already held. Scoped to that one statement on purpose: the paste ACTION next to it must
/// keep resolving its own target at click time, when the workspace may have moved since the frame.
#[test]
fn the_selection_toolbar_takes_core_visibility_from_its_caller() {
    let can_paste = include_str!("../ui.rs")
        .split("let can_paste =")
        .nth(1)
        .and_then(|tail| tail.split(';').next())
        .expect("the paste enablement statement must exist");

    assert!(
        !can_paste.contains("visible_strategy_cores("),
        "enablement must use the caller's canonical core list"
    );
    assert!(can_paste.contains("has_visible_cores"));
}

/// The same demand as the plan key, for the move buttons' enablement: every piece of WINDOW state
/// the planner touches must be covered by a named component of `MoveKey`.
///
/// Two functions are scanned, not one. `movable_selection` reads most of it, but it reaches the
/// unconfirmed-order overlay through `displayed_rows`; whitelisting that name as if it were a field
/// would put everything behind it — today `pending_order`, tomorrow whatever is added — outside the
/// scan this test is named for.
///
/// And covering the view HALF is only half an argument, since that half is built elsewhere. So the
/// second block below checks the other end: that `data_sig` still folds each of these fields into
/// it. Without that pair, `MoveKey` could name a component that no longer carries what it claims.
///
/// One input the scan cannot see either way: `workspace_cores`, which the planner reads through
/// `selected_keys` and which NEITHER half of the tree signature hashes — a preset naming exactly
/// the connected cores moves no signature at all. It gets its own component, asserted at the end.
#[test]
fn the_move_key_covers_every_field_the_enablement_reads() {
    /// Window state the planner reads directly, all of it inside the signature's view half.
    const VIEW_FIELDS: [&str; 4] = [
        "filter",
        "expanded_cores",
        "rail_expanded_core",
        // Read by `displayed_rows`, which is scanned alongside the planner for exactly this reason.
        "pending_order",
    ];

    let reorder = include_str!("../reorder.rs");
    let body = |marker: &str| {
        reorder
            .split(marker)
            .nth(1)
            .and_then(|tail| tail.split("\n    }").next())
            .expect("the scanned function must exist")
            .to_string()
    };
    let scanned = format!(
        "{}{}",
        body("fn movable_selection<"),
        body("fn displayed_rows<")
    );
    let packed: String = scanned.chars().filter(|c| !c.is_whitespace()).collect();
    let cache: String = include_str!("../pane_cache.rs")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let signature = include_str!("../cache.rs");

    let mut missing = Vec::new();
    let mut checked = 0;
    for chunk in packed.split("self.").skip(1) {
        let field: String = chunk
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        // `displayed_rows` is the scanned callee itself, not an input of its own.
        if field.is_empty() || field == "displayed_rows" {
            continue;
        }
        checked += 1;
        if !VIEW_FIELDS.contains(&field.as_str()) {
            missing.push(field);
        }
    }
    assert!(
        checked >= 5,
        "the scan found only {checked} field reads — a read moved into a helper and left this \
         test guarding less than it claims"
    );
    missing.sort();
    missing.dedup();
    assert!(
        missing.is_empty(),
        "these inputs decide the move buttons but are absent from MoveKey, so their enablement \
         would go stale:\n{}",
        missing.join("\n")
    );

    // The key names the view half...
    assert!(
        cache.contains("view:sig.view"),
        "the view half must be a component of MoveKey, since every field above lives in it"
    );
    // ... and the view half still carries each of those fields.
    for field in VIEW_FIELDS {
        assert!(
            signature.contains(&format!("view.{field}")),
            "data_sig no longer folds `{field}` into the view half, so MoveKey's claim to cover it \
             through `sig.view` is empty"
        );
    }

    // The one input neither scan nor signature can account for.
    assert!(
        packed.contains("selected_keys(self)"),
        "the selection must come from the canonical resolver, which is what applies the workspace \
         scope the component below stands for"
    );
    assert!(
        cache.contains("workspace:workspace_digest(self.workspace_cores"),
        "the workspace scope is hashed by neither half of the tree signature, so MoveKey must \
         carry it directly"
    );
}

/// The enablement walks every strategy of every selected core and allocates a canonical folder path
/// per row. It belongs behind the pane cache, and every render path must take the answer from its
/// caller — the same rule `the_plan_key_covers_every_field_the_plan_reads` enforces for the
/// Start/Stop plan.
///
/// The context menu is exempt and named here so the exemption is deliberate: it is built on a
/// right-click, not on a frame.
#[test]
fn the_move_buttons_take_their_enablement_from_the_pane_cache() {
    for (name, source) in [
        ("tree/ui.rs", include_str!("../ui.rs")),
        ("tree/mod.rs", include_str!("../mod.rs")),
        (
            "tree/moon.rs",
            concat!(
                include_str!("../moon.rs"),
                include_str!("../moon/geometry.rs"),
                include_str!("../moon/node.rs"),
                include_str!("../moon/build.rs"),
                include_str!("../moon/shape.rs"),
                include_str!("../moon/callbacks.rs"),
                include_str!("../moon/rows.rs"),
                include_str!("../moon/counts.rs"),
                include_str!("../moon/headings.rs"),
                include_str!("../moon/strategy_row.rs"),
            ),
        ),
        ("tree/cache.rs", include_str!("../cache.rs")),
        ("strategies/mod.rs", include_str!("../../mod.rs")),
    ] {
        assert!(
            !source.contains("move_availability("),
            "{name} must render the cached answer, not re-derive it per frame"
        );
    }
    assert!(include_str!("../pane_cache.rs").contains("self.move_availability("));
}

/// Removing the hidden-kind predicate from `kinds_present` exposes the internal ChartWall type in
/// the tree's type filter even though saved rows of that kind must continue to load.
#[test]
fn the_kind_filter_omits_hidden_chart_wall_rows() {
    use moon_core::feed::StrategyRow;
    use moon_core::session::CoreStore;

    let row = |id, kind_ordinal, kind: &str| StrategyRow {
        id,
        name: format!("UNIT_{id}"),
        kind: kind.to_string(),
        kind_ordinal,
        folder_path: String::new(),
        last_edit_ms: 0,
        active: Some(false),
        checked: false,
        is_short: false,
        fields: Vec::new(),
    };
    let mut store = CoreStore::default();
    store.ensure(7);
    store.core_mut(7).unwrap().strategies = vec![row(1, 19, "Unknown"), row(2, 2, "Drops")];
    let cores = vec![(7, "CORE_A".to_string())];

    assert_eq!(
        super::kinds_present(&cores, &store),
        vec![(2, "Drops".to_string())]
    );
}

/// The buttons name N once there is something to act on and fall back to the plain verb at zero,
/// where they are disabled anyway.
#[test]
fn start_stop_labels_carry_the_count_only_when_there_is_one() {
    let _locale = crate::test_locale::force("en");
    let (start, stop) = super::start_stop_labels(0, 0);
    assert!(
        !start.contains('0') && !stop.contains('0'),
        "{start} / {stop}"
    );
    let (start, stop) = super::start_stop_labels(12, 12);
    assert!(
        start.contains("(12)") && stop.contains("(12)"),
        "{start} / {stop}"
    );
}

/// The footer is one row at every width: the narrowest density fits the narrowest tree the split
/// allows, and at the window's default tree width every locale still shows the Start/Stop count
/// instead of dropping straight to bare icons. Narrowing never adds text.
#[gpui::test]
fn the_footer_keeps_one_row_and_its_count_in_every_locale(cx: &mut gpui::TestAppContext) {
    use super::{FooterDensity, footer_density, footer_icons_width, footer_label_width};
    use moon_core::config::{Language, UiThemeMode};
    /// `PanelsLayout::default().tree_w` in moon-core.
    const DEFAULT_TREE_W: f32 = 418.0;
    /// The lower clamp in `split.rs`.
    const MIN_TREE_W: f32 = 240.0;
    cx.update(|cx| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0),
            cx,
        );
    });
    let rank = |d: FooterDensity| match d {
        FooterDensity::Full => 3,
        FooterDensity::Verbs => 2,
        FooterDensity::Counts => 1,
        FooterDensity::Icons => 0,
    };
    for language in Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        cx.update(|cx| {
            let code = language.code();
            assert!(
                footer_icons_width(cx) <= MIN_TREE_W,
                "{code}: icon footer {:.1}px wider than the {MIN_TREE_W}px minimum",
                footer_icons_width(cx)
            );
            let widths = footer_label_width(cx, 12, 999, 999);
            let at_default = footer_density(DEFAULT_TREE_W, &widths, 999, cx);
            assert_ne!(at_default, FooterDensity::Icons, "{code}: count hidden");
            let mut last = rank(footer_density(2000.0, &widths, 999, cx));
            for width in (240..2000).rev().step_by(7) {
                let now = rank(footer_density(width as f32, &widths, 999, cx));
                assert!(now <= last, "{code}: {width}px gained text while narrowing");
                last = now;
            }
            // With nothing to act on the footer has two states and never a count: every label
            // where the pane holds them all (a compact script does at the default width), bare
            // icons otherwise.
            let idle = footer_density(DEFAULT_TREE_W, &footer_label_width(cx, 0, 0, 0), 0, cx);
            assert!(
                matches!(idle, FooterDensity::Full | FooterDensity::Icons),
                "{code}: nothing to act on has no count to show, got {idle:?}"
            );
        });
    }
}

/// Measure native button geometry without any account or action callbacks.
struct FooterProbe;

impl gpui::Render for FooterProbe {
    /// Keep the same eight spaces between the two move buttons, five actions,
    /// divider and empty staged slot that the tree actually renders.
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use crate::design;
        use gpui::{InteractiveElement, ParentElement, Styled, div, px};
        use moon_ui::{MoonButton, MoonButtonIconSlot, h_flex};

        let (start, stop) = super::start_stop_labels(1234, 56);
        let mut row = h_flex()
            .debug_selector(|| "strategy-footer-measured".into())
            .flex_none()
            .border_r_1()
            .font_family(design::ui_font())
            .px(design::ui_px(cx, 8.0))
            .gap(design::ui_px(cx, design::CHROME_GAP));
        for id in ["probe-up", "probe-down"] {
            row = row.child(MoonButton::new(id).width(design::glyph_btn_w(cx)).render());
        }
        for (id, icon, label) in [
            (
                "probe-copy",
                "icons/copy.svg",
                rust_i18n::t!("strat.action_copy").to_string(),
            ),
            (
                "probe-paste",
                "icons/inbox.svg",
                rust_i18n::t!("strat.action_paste").to_string(),
            ),
            (
                "probe-delete",
                "icons/delete.svg",
                rust_i18n::t!("strat.action_delete").to_string(),
            ),
            ("probe-start", "icons/play.svg", start),
            ("probe-stop", "icons/pause.svg", stop),
        ] {
            row = row.child(
                MoonButton::new(id)
                    .leading_icon(MoonButtonIconSlot::new(icon))
                    .padding_x(7.0)
                    .label(label)
                    .render(),
            );
        }
        h_flex()
            .size_full()
            .child(row.child(div().w(px(1.0))).child(div().w(px(0.0))))
    }
}

/// A full row chosen a pixel before the native controls fit clips the Stop button.
#[gpui::test]
fn footer_folds_before_stop_is_clipped(cx: &mut gpui::TestAppContext) {
    use super::{FooterDensity, footer_density, footer_label_width};
    use gpui::{VisualTestContext, px, size};
    use moon_core::config::{Language, UiThemeMode};
    cx.update(moon_ui::init);
    cx.update(|app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0),
            app,
        )
    });
    for language in Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        let window = cx.open_window(size(px(1600.0), px(60.0)), |_, _| FooterProbe);
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.update(|window, app| {
            let _ = window.draw(app);
        });
        let width = f32::from(
            visual
                .debug_bounds("strategy-footer-measured")
                .expect("footer")
                .size
                .width,
        );
        cx.update(|app| {
            let widths = footer_label_width(app, 0, 1234, 56);
            let budget = super::footer_fixed_width(app) + widths.full;
            assert_ne!(
                footer_density(width - 1.0, &widths, 1234, app),
                FooterDensity::Full,
                "{}: full buttons need {width} px but were enabled at {budget}",
                language.code()
            );
        });
        visual.update(|window, _| window.remove_window());
    }
}
