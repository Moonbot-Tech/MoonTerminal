//! Frame-to-frame reuse of the left pane's whole-account derivations.
//!
//! [`super::cache`] exists because an uncached root view re-renders on every window repaint and a
//! mouse moving over the window IS a repaint. This module is the rest of that same bill. Measured
//! 2026-08-15 on 22 cores and 1727 strategies with the tree COLLAPSED — 22 visible rows — the left
//! pane still cost 868-938 us per frame while the mouse drove 34-58 frames per second. The rows
//! were never the cost: two walks over every strategy of every visible core were, plus a per-glyph
//! measurement of the footer labels, all of them redone for a hover highlight.
//!
//! What each entry is keyed on is the whole correctness argument, and each key is exactly what its
//! producer reads — no wider, because a key that folds in unrelated state does not fail safe, it
//! just moves the walk to a different trigger:
//!
//!   * the kinds list reads the store alone, so it takes the store half of the tree signature. That
//!     half also carries the open-order digest, which the kinds list does NOT read, so an order
//!     opening or closing spends one rebuild it did not need. Bounded by data events rather than by
//!     frames — the distinction this module is about — so it is left alone rather than given a
//!     fourth digest to keep in step.
//!   * the exchange list takes that same store half — which already carries `venues_digest`, so a
//!     venue appearing, vanishing or being recaptioned moves the key by construction — PLUS the
//!     active locale, which that half does not cover for a core whose venue has not arrived. It
//!     inherits the same documented overshoot as the kinds list, and is retained for a different
//!     reason: its captions are freshly allocated `String`s, not a whole-account walk.
//!   * the Start/Stop plan reads the store, staged checkboxes, workspace generation and filtered
//!     tree core scope. The view half covers filters and expansion, which determine that scope.
//!   * the footer label width reads the dictionary and the typography.
//!
//! A stale plan here is not a cosmetic defect — it is the target set the Start and Stop buttons
//! dispatch — so the completeness of that key is a test, not a comment: see
//! `the_plan_key_covers_every_field_the_plan_reads` in [`tests`]. The store half itself is covered
//! by `the_tree_cache_signature_covers_every_input_the_build_reads` in
//! `tests/theme_contract/strategies.rs`.

use moon_core::session::core_order;
use std::rc::Rc;

use super::super::actions::StartStopPlan;
use super::super::*;
use super::cache::TreeSig;

#[cfg(test)]
mod tests;

/// Numeric GPUI weight the footer labels are measured at, matching their rendered weight.
const FOOTER_LABEL_WEIGHT: f32 = 400.0;

/// Strategy kinds present across the visible cores, as `(ordinal, name)` in display order.
pub(in crate::strategies) type KindList = Rc<Vec<(u8, String)>>;

/// Exchange sections present across the visible cores, as `(section, caption)` in section order.
pub(in crate::strategies) type ExchangeList = Rc<Vec<(core_order::ExchangeSection, String)>>;

/// What the left pane needs each frame that costs a whole-account walk or a font measurement.
pub(in crate::strategies) struct LeftPaneFrame {
    /// Strategy kinds present across the visible cores, for the kind filter.
    pub(super) kinds: KindList,
    /// Exchange sections present across the visible cores, for the exchange filter.
    pub(super) exchanges: ExchangeList,
    /// Exact Start/Stop payload the footer buttons capture.
    pub(super) plan: Arc<StartStopPlan>,
    /// Measured widths of the footer's localized captions at each density.
    pub(super) footer_widths: FooterWidths,
    /// Staged checkbox count the footer both measures against and renders.
    pub(super) staged: usize,
    /// Arrow enablement and the empty-folder explanation, as `(up, down, empty_folder)`.
    pub(super) moves: (bool, bool, bool),
}

/// Everything the Start/Stop plan reads, as one comparable key.
#[derive(Clone, Copy, PartialEq, Eq)]
struct PlanKey {
    /// Cores and their strategy snapshots — the store half of the tree signature.
    store: u64,
    /// Staged checkboxes, which decide both the targets and the changes to send.
    staged: u64,
    /// Filter and expansion state deciding which core rows the tree actually exposes.
    view: u64,
    /// Auto workspace generation the plan is authorized against, or `None` in Classic.
    generation: Option<u64>,
}

/// Everything the footer label width depends on.
#[derive(Clone, PartialEq, Eq)]
struct LabelKey {
    /// Active locale: the labels come from the dictionary, and a language switch reaches windows as
    /// a bare repaint that moves nothing else here.
    locale: SharedString,
    /// Typography the widths were measured under — see [`design::text_metrics_key`].
    metrics: u64,
    /// Staged checkbox count, which the staged label spells out.
    staged: usize,
    /// Start/Stop target count, which both action labels spell out as "(N)".
    targets: usize,
    stop_cores: usize,
}

/// Retained results of the left pane's expensive derivations, each with the key it was built from.
#[derive(Default)]
pub(in crate::strategies) struct PaneCache {
    kinds: Option<(u64, KindList)>,
    exchanges: Option<(u64, SharedString, ExchangeList)>,
    plan: Option<(PlanKey, Arc<StartStopPlan>)>,
    labels: Option<(LabelKey, FooterWidths)>,
    moves: Option<(MoveKey, (bool, bool, bool))>,
}

/// Everything the move buttons' enablement reads, as one comparable key.
///
/// Both halves of the tree signature, because the answer depends on the core's strategy list AND on
/// the window: the selection, the filter that decides which rows are drawn, and any unconfirmed
/// order overlaying them. All three live in the view half already.
#[derive(Clone, Copy, PartialEq, Eq)]
struct MoveKey {
    /// Cores and their strategy snapshots.
    store: u64,
    /// Selection, filter, expansion, and the unconfirmed-order overlay.
    view: u64,
    /// The workspace scope itself, which neither half of the tree signature carries: a preset can
    /// change which cores the plan admits while naming exactly the cores already listed, moving
    /// nothing the other two hash.
    workspace: u64,
}

impl StrategiesView {
    /// Return the left pane's per-frame inputs, rebuilding only the ones whose data moved.
    ///
    /// Args:
    ///     sig: Tree signature already computed for this frame by the adapter cache.
    ///     cores: Visible cores in canonical order.
    ///     cx: Application context used to read the store, venue map, workspace generation, and typography.
    ///
    /// Returns:
    ///     Shared handles to the kind and exchange lists, Start/Stop plan, and footer label width.
    pub(in crate::strategies) fn left_pane_frame(
        &mut self,
        sig: TreeSig,
        cores: &core_order::OrderedCores,
        cx: &App,
    ) -> LeftPaneFrame {
        // Counted once and handed on: the footer measures against this number and also renders it.
        let staged = staged_count(self);
        let plan = self.pane_plan(sig, cores, cx);
        LeftPaneFrame {
            kinds: self.pane_kinds(sig.store, cores, cx),
            exchanges: self.pane_exchanges(sig.store, cores, cx),
            footer_widths: self.pane_footer_label_width(
                staged,
                plan.target_count(),
                plan.core_count(),
                cx,
            ),
            plan,
            staged,
            moves: self.pane_moves(sig, cx),
        }
    }

    /// Enablement of the two move buttons, recomputed only when its inputs moved.
    ///
    /// Retained for the same reason as everything else here: answering it walks every strategy of
    /// every core the selection touches and allocates a canonical folder path per row, and this row
    /// is rebuilt on every hover repaint. Asked once per button, per frame, it was the largest new
    /// per-frame cost in the pane.
    ///
    /// Args:
    ///     sig: Tree signature already computed for this frame.
    ///     cx: Application context used to read the store.
    ///
    /// Returns:
    ///     Arrow enablement and whether the selected folder has no position on the wire.
    fn pane_moves(&mut self, sig: TreeSig, cx: &App) -> (bool, bool, bool) {
        let key = MoveKey {
            store: sig.store,
            view: sig.view,
            workspace: workspace_digest(self.workspace_cores.as_deref()),
        };
        if let Some((cached, moves)) = &self.pane_cache.moves
            && *cached == key
        {
            return *moves;
        }
        crate::diag::bump(&crate::diag::STRAT_PANE_BUILD);
        let built = {
            let backend = self.backend.read(cx);
            let store = backend.session.store();
            let (up, down) = self.move_availability(store, backend.session.core_venues());
            let empty_folder = self.reorder_folder().is_some_and(|(core, folder)| {
                store
                    .core(core)
                    .is_some_and(|data| !super::ops::has_row_under(&data.strategies, &folder))
            });
            (up, down, empty_folder)
        };
        self.pane_cache.moves = Some((key, built));
        built
    }

    /// Strategy kinds across the visible cores, rebuilt only when the store moved.
    fn pane_kinds(
        &mut self,
        store_sig: u64,
        cores: &core_order::OrderedCores,
        cx: &App,
    ) -> KindList {
        if let Some((key, kinds)) = &self.pane_cache.kinds
            && *key == store_sig
        {
            return Rc::clone(kinds);
        }
        crate::diag::bump(&crate::diag::STRAT_PANE_BUILD);
        let built = Rc::new(kinds_present(cores, self.backend.read(cx).session.store()));
        self.pane_cache.kinds = Some((store_sig, Rc::clone(&built)));
        built
    }

    /// Exchange sections across the visible cores, rebuilt when the store or the language moved.
    ///
    /// Retained for the ALLOCATION rather than the walk: the walk is a dozen cores against a
    /// dozen sections, but every caption is a fresh `String` from `venue_section_label`, and this
    /// row is rebuilt on every hover repaint — the one path this module exists to keep empty.
    ///
    /// The locale is part of the key and cannot be dropped as redundant. `venues_digest` folds a
    /// venue's CAPTION into the store half, so an identified section does invalidate itself on a
    /// language switch — but a core whose venue has not arrived contributes a bare presence byte
    /// and no caption at all, while still producing an unidentified entry whose caption comes from
    /// the dictionary. A language switch reaches this window as a plain repaint that moves nothing
    /// else here, so without this the combo would keep the retired language while the tree heading
    /// it filters to had already switched.
    ///
    /// Args:
    ///     store_sig: Store half of the tree signature, which already carries `venues_digest`.
    ///     cores: Visible cores in canonical order.
    ///     cx: Application context used to read the session's venue map.
    ///
    /// Returns:
    ///     Shared list of `(section, caption)` in canonical section order.
    fn pane_exchanges(
        &mut self,
        store_sig: u64,
        cores: &core_order::OrderedCores,
        cx: &App,
    ) -> ExchangeList {
        let locale = rust_i18n::locale();
        let locale: &str = &locale;
        // Compared field by field like the footer widths below, and for the same reason: owning
        // the locale means allocating it, and doing that on a HIT is the per-frame allocation this
        // module exists to avoid.
        if let Some((key, cached_locale, exchanges)) = &self.pane_cache.exchanges
            && *key == store_sig
            && cached_locale.as_ref() == locale
        {
            return Rc::clone(exchanges);
        }
        crate::diag::bump(&crate::diag::STRAT_PANE_BUILD);
        let built = Rc::new(exchanges_present(
            cores,
            self.backend.read(cx).session.core_venues(),
        ));
        self.pane_cache.exchanges = Some((
            store_sig,
            SharedString::from(locale.to_string()),
            Rc::clone(&built),
        ));
        built
    }

    /// Start/Stop payload for the footer buttons, rebuilt only when its inputs moved.
    fn pane_plan(
        &mut self,
        sig: TreeSig,
        cores: &core_order::OrderedCores,
        cx: &App,
    ) -> Arc<StartStopPlan> {
        let key = PlanKey {
            store: sig.store,
            staged: sig.staged,
            view: sig.view,
            generation: self.action_workspace_generation(cx),
        };
        if let Some((cached, plan)) = &self.pane_cache.plan
            && *cached == key
        {
            return Arc::clone(plan);
        }
        crate::diag::bump(&crate::diag::STRAT_PANE_BUILD);
        let built = {
            let store = self.backend.read(cx).session.store();
            let visible = actions::start_stop_core_scope(&self.filter, &self.nav_order);
            Arc::new(self.start_stop_plan(cores, store, visible.as_ref(), cx))
        };
        self.pane_cache.plan = Some((key, Arc::clone(&built)));
        built
    }

    /// Summed width of the footer's labels, remeasured only on a language, typography or staging
    /// change.
    fn pane_footer_label_width(
        &mut self,
        staged: usize,
        targets: usize,
        stop_cores: usize,
        cx: &App,
    ) -> FooterWidths {
        let locale = rust_i18n::locale();
        let locale: &str = &locale;
        let font_size = design::CONTROL_TIER.control_metrics().font_size;
        // Fold the control tier's font and the UI-zoom size the measurement actually uses:
        // `text_metrics_key` is the font channel, so without the `ui()` bits a font or zoom
        // change would keep a stale width for every already-cached row.
        let metrics = design::text_metrics_key(cx, font_size, FOOTER_LABEL_WEIGHT, false)
            ^ u64::from(design::ui_value(cx, font_size).to_bits());
        // Compared field by field rather than against a freshly built key: owning the locale means
        // allocating it, and doing that on a HIT would put a per-frame allocation in the one path
        // this module exists to keep empty.
        if let Some((cached, width)) = &self.pane_cache.labels
            && cached.staged == staged
            && cached.targets == targets
            && cached.stop_cores == stop_cores
            && cached.metrics == metrics
            && cached.locale.as_ref() == locale
        {
            return *width;
        }
        crate::diag::bump(&crate::diag::STRAT_PANE_BUILD);
        let width = footer_label_width(cx, staged, targets, stop_cores);
        let key = LabelKey {
            locale: SharedString::from(locale.to_string()),
            metrics,
            staged,
            targets,
            stop_cores,
        };
        self.pane_cache.labels = Some((key, width));
        width
    }
}

/// Return the distinct strategy kinds present across `cores`, ordered by displayed name.
///
/// Private to this module on purpose: it walks every strategy of every visible core, so the only
/// legitimate caller is the keyed one above. Privacy says that to the compiler; a comment would
/// only say it to a reader.
///
/// Args:
///     cores: Visible cores in canonical order.
///     store: Per-core data behind the strategy rows.
///
/// Returns:
///     `(ordinal, name)` per kind, ordered case-insensitively by name.
fn kinds_present(cores: &[(CoreId, String)], store: &CoreStore) -> Vec<(u8, String)> {
    let mut map: std::collections::BTreeMap<u8, String> = std::collections::BTreeMap::new();
    for (c, _) in cores {
        if let Some(cd) = store.core(*c) {
            for r in &cd.strategies {
                if !moon_core::feed::strategy_kind_is_hidden(r.kind_ordinal) {
                    map.entry(r.kind_ordinal).or_insert_with(|| r.kind.clone());
                }
            }
        }
    }
    let mut v: Vec<(u8, String)> = map.into_iter().collect();
    v.sort_by_key(|(_, name)| name.to_lowercase());
    v
}

/// Return the exchange sections present across `cores`, in canonical section order.
///
/// Built through `core_order::exchange_sections` and `venue_section_label` — the very helper and
/// the very label function the tree's headings use — so a combo entry and the heading it filters to
/// cannot spell the same venue two ways or disagree about which cores are unidentified. The
/// unidentified entry appears only when such a core exists, because that partition drops an empty
/// leading bucket.
///
/// Args:
///     cores: Visible cores in canonical order.
///     venues: Session-owned venue identities keyed by core.
///
/// Returns:
///     `(section, caption)` per section, unidentified first and then by brand.
fn exchanges_present(
    cores: &[(CoreId, String)],
    venues: &std::collections::HashMap<CoreId, moon_core::venue::CoreVenue>,
) -> Vec<(core_order::ExchangeSection, String)> {
    core_order::exchange_sections(
        cores
            .iter()
            .enumerate()
            .map(|(index, (core, _))| (index, venues.get(core))),
    )
    .into_iter()
    .map(|(venue, _)| {
        (
            core_order::section_of(venue),
            crate::controls::venue_section_label(venue),
        )
    })
    .collect()
}

/// The Start and Stop captions for a target count: "Start (N)" when the buttons act on anything,
/// the bare verb when they act on nothing (and are disabled).
///
/// The ONE place both the footer and its width measurement get these strings, so the measured and
/// the rendered labels cannot differ.
///
/// Args:
///     targets: How many strategies the captured Start/Stop plan names.
///
/// Returns:
///     `(start, stop)` captions.
pub(in crate::strategies) fn start_stop_labels(
    targets: usize,
    stop_cores: usize,
) -> (String, String) {
    let start = if targets == 0 {
        t!("strat.start_checked")
    } else {
        t!("strat.start_checked_n", n = targets)
    };
    let stop = if stop_cores == 0 {
        t!("strat.stop_checked")
    } else {
        t!("strat.stop_checked_n", n = stop_cores)
    };
    (start.to_string(), stop.to_string())
}

/// The footer's width that never collapses: icons, padding, gaps and the divider.
///
/// Five native leading icons remain in both densities. The full state additionally reserves
/// their label gaps, six group gaps, outer padding, and the hairline divider. The two move buttons
/// never take a label: they cost their own width and one group gap each in BOTH densities, and
/// leaving them out of this sum would let the labelled state be chosen for a row that no longer
/// fits it. Labeled footer buttons set `.padding_x(7.0)`, which replaces the tier's pad_x rather
/// than adding to it — so the 7-unit inset is the pad they actually draw.
///
/// Args:
///     cx: Application context providing the UI zoom and control metrics.
///
/// Returns:
///     The width in pixels the labelled footer needs besides its measured labels.
pub(in crate::strategies) fn footer_fixed_width(cx: &App) -> f32 {
    let action_icon_width = design::action_icon_px(cx);
    let labeled_pad = design::ui_value(cx, 7.0) * 2.0 * 5.0;
    5.0 * action_icon_width
        + design::ui_value(cx, 5.0 * 6.0 + 6.0 * design::CHROME_GAP + 16.0)
        + 1.0
        + labeled_pad
        + 2.0 * design::glyph_btn_w(cx)
        + 2.0 * design::ui_value(cx, design::CHROME_GAP)
}

/// Measured widths of the footer's captions at each density that draws any.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::strategies) struct FooterWidths {
    /// Every label, the staged note included: the full density.
    pub(in crate::strategies) full: f32,
    /// "Start (N)" and "Stop (N)" alone.
    pub(in crate::strategies) verbs: f32,
    /// The bare count, twice — once per button.
    pub(in crate::strategies) counts: f32,
}

/// How much text the footer's buttons carry, widest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::strategies) enum FooterDensity {
    /// Every button labelled.
    Full,
    /// Copy/Paste/Delete as icons; Start and Stop keep "Start (N)".
    Verbs,
    /// Every button an icon; Start and Stop carry the bare N beside it.
    Counts,
    /// Every button an icon.
    Icons,
}

impl FooterDensity {
    /// Whether the selection toolbar (copy, paste, delete) is labelled.
    pub(in crate::strategies) fn toolbar_labels(self) -> bool {
        self == Self::Full
    }
}

/// Width of the footer with every button an icon: seven icon buttons, the divider, padding and
/// the half-width gaps that density draws.
///
/// Args:
///     cx: Application context providing the UI zoom and control metrics.
///
/// Returns:
///     Pixels the icon density occupies; the staged slot shrinks to nothing.
fn footer_icons_width(cx: &App) -> f32 {
    let gap = design::ui_value(cx, design::CHROME_GAP / 2.0);
    // Five toolbar buttons + Start + Stop; three row gaps, four toolbar gaps, one Start/Stop gap.
    7.0 * design::glyph_btn_w(cx) + 8.0 * gap + design::ui_value(cx, 2.0 * 4.0) + 1.0
}

/// Choose the widest footer density that fits the pane on one row.
///
/// Truncates before it wraps: each step drops text, never moves a button to a second line. The
/// two middle steps exist for the Start/Stop count — at the window's default width no locale fits
/// every label, and dropping straight to icons hid the N the buttons act on.
///
/// Args:
///     available: Rendered width of the tree pane.
///     widths: Measured caption widths for the current locale, staging and target count.
///     targets: Start/Stop target count; with nothing to act on there is no count to show.
///     cx: Application context providing the UI zoom and control metrics.
///
/// Returns:
///     The density the footer draws.
pub(in crate::strategies) fn footer_density(
    available: f32,
    widths: &FooterWidths,
    targets: usize,
    cx: &App,
) -> FooterDensity {
    if super::ui::footer_labels_fit(available, footer_fixed_width(cx), widths.full) {
        return FooterDensity::Full;
    }
    if targets == 0 {
        return FooterDensity::Icons;
    }
    // A Start/Stop button gaining text trades its square width for pad + icon + gap + text.
    let labelled = 2.0
        * (design::ui_value(cx, 7.0 * 2.0 + 6.0) + design::action_icon_px(cx)
            - design::glyph_btn_w(cx));
    let icons = footer_icons_width(cx) + labelled;
    if available >= icons + widths.verbs {
        FooterDensity::Verbs
    } else if available >= icons + widths.counts {
        FooterDensity::Counts
    } else {
        FooterDensity::Icons
    }
}

/// Measure one full set of footer labels at the size and weight they are rendered with.
///
/// Every measurement is a per-character glyph advance with no cache underneath
/// (`design::ui_text_width_zoomed`), which is why the result is retained rather than recomputed per frame.
///
/// Args:
///     cx: Application context providing the text system and font tokens.
///     staged: Staged checkbox count; zero renders no staged label and measures none.
///     targets: Start/Stop target count, spelled out in both action captions.
///
/// Returns:
///     Glyph widths of the captions at every density that draws any.
pub(in crate::strategies) fn footer_label_width(
    cx: &App,
    staged: usize,
    targets: usize,
    stop_cores: usize,
) -> FooterWidths {
    let measure = |label: &str| {
        design::ui_text_width_zoomed(
            cx,
            label,
            design::CONTROL_TIER.control_metrics().font_size,
            FOOTER_LABEL_WEIGHT,
            false,
        )
    };
    let (start, stop) = start_stop_labels(targets, stop_cores);
    let verbs = measure(&start) + measure(&stop);
    let counts = measure(&targets.to_string()) + measure(&stop_cores.to_string());
    let mut width: f32 = [
        t!("strat.action_copy").to_string(),
        t!("strat.action_paste").to_string(),
        t!("strat.action_delete").to_string(),
        start,
        stop,
    ]
    .iter()
    .map(|label| measure(label))
    .sum();
    if staged > 0 {
        // MONO, unlike the action labels summed above: `strat.staged` welds its label to a COUNT
        // in one locale string, so `staged_slot` keeps the data face while the rest of the footer
        // reads in the UI face. This term measures the family that slot actually draws.
        width += design::ui_text_width_zoomed(
            cx,
            &t!("strat.staged", n = staged),
            design::CONTROL_TIER.control_metrics().font_size,
            FOOTER_LABEL_WEIGHT,
            true,
        );
    }
    FooterWidths {
        full: width,
        verbs,
        counts,
    }
}

/// Fold the effective workspace scope into one comparable number.
///
/// Ordered, because the scope IS an ordered list of ids and two different scopes must not collide;
/// `None` — unscoped Classic — is distinct from an empty scope, which admits no core at all.
///
/// Args:
///     cores: Concrete scoped core ids, or `None` when the window is unscoped.
///
/// Returns:
///     A digest that changes whenever the scope does.
fn workspace_digest(cores: Option<&[CoreId]>) -> u64 {
    match cores {
        None => 0,
        Some(cores) => cores
            .iter()
            .fold(1u64, |acc, core| acc.wrapping_mul(31).wrapping_add(*core)),
    }
}
