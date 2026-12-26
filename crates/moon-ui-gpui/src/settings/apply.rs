//! Saving a Settings draft and applying presentation, logging, market, session, and window
//! changes at their appropriate boundaries.

use std::collections::{HashMap, HashSet};

use gpui::*;
use moon_ui::Root;

use super::SettingsView;
use moon_core::config::{AppConfig, ServerConfig, WorkspaceMembership};

/// One core, projected to exactly what the window decision reads.
///
/// The three questions this file used to answer with three separate `Vec<(u64, String)>` walks —
/// who moved group, whose bundle changed, who is gone — are one comparison over one projection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CoreEntry {
    /// Stable core UID. Equal to `ServerConfig::id` since schema v11, so it is also the `CoreId`
    /// that chart buckets and sessions key on.
    pub uid: u64,
    pub group: String,
    pub bundle: String,
}

/// What one save changed about the set of cores.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct CoreDelta {
    /// Cores that changed group, each with the group it LEFT.
    pub moved: Vec<(u64, String)>,
    /// Cores present before the save and absent after it.
    pub removed: Vec<u64>,
    /// Cores present in both whose `chart_bundle` changed.
    pub rebundled: Vec<u64>,
    /// Cores that appeared in this save.
    pub added: Vec<u64>,
}

/// Compare two core projections.
///
/// Additions and removals are judged separately from value changes, because they pull in opposite
/// directions: an addition must NOT force a window rebuild, a removal must. See
/// [`CoreDelta::needs_window_rebuild`].
pub(super) fn core_delta(before: &[CoreEntry], after: &[CoreEntry]) -> CoreDelta {
    let after_by_uid: HashMap<u64, &CoreEntry> = after.iter().map(|c| (c.uid, c)).collect();
    let before_uids: HashSet<u64> = before.iter().map(|c| c.uid).collect();
    let mut delta = CoreDelta::default();
    for old in before {
        match after_by_uid.get(&old.uid) {
            None => delta.removed.push(old.uid),
            Some(new) => {
                if new.group != old.group {
                    delta.moved.push((old.uid, old.group.clone()));
                }
                if new.bundle != old.bundle {
                    delta.rebundled.push(old.uid);
                }
            }
        }
    }
    delta.added = after
        .iter()
        .filter(|c| !before_uids.contains(&c.uid))
        .map(|c| c.uid)
        .collect();
    delta
}

impl CoreDelta {
    /// Whether this save must close and recreate the group windows.
    ///
    /// A rebuild is destructive in a way the user sees: every group window is recreated, so every
    /// chart tab in it disappears (only Main's settings and detached tabs are restored from
    /// `charts.json` — ordinary stacks are rebuilt from live detects). It is therefore taken only
    /// when nothing else can repair the topology:
    ///
    /// * a core MOVED between groups — its tabs and its old group's persistence must be swept;
    /// * a core was REMOVED — `ChartTabs::ingest` only ever appends stacks for live sessions and
    ///   never retires one, so a dead `CoreId` would otherwise keep its tab;
    /// * a core was REBUNDLED — bucket keys change, and `chart_tabs_sig` does not hash the bundle;
    /// * split-by-core was toggled — every bucket key changes at once.
    ///
    /// An ADDITION is deliberately absent: `chart_tabs_sig` hashes the group's core ids, so the
    /// live window composes the new core's tabs on its own. Adding a server used to land here only
    /// because the old bundle signature compared whole vectors and a longer vector differs.
    pub(super) fn needs_window_rebuild(&self, split_changed: bool) -> bool {
        split_changed
            || !self.moved.is_empty()
            || !self.removed.is_empty()
            || !self.rebundled.is_empty()
    }
}

/// Drop chart persistence that a topology change orphaned, returning whether anything changed.
///
/// Two kinds of orphan, both invisible to the user until they resurface as a tab bound to the wrong
/// settings or to a core that no longer exists:
///
/// * a core that LEFT this group — its dedicated tab, its coins inside a custom multi-market tab,
///   and a compare anchor pointing at it all still name this group's spec while the core now reads
///   another group's settings;
/// * a core that was REMOVED entirely — same, for every group.
///
/// A custom tab emptied of coins is dropped; a compare anchor is cleared without dropping the tab,
/// because the tab still has its own markets.
fn prune_orphaned_chart_specs(
    specs: &mut Vec<crate::persistence::chart_persist::ChartTabSpec>,
    moved: &[(u64, String)],
    removed: &[u64],
) -> bool {
    let orphaned = |core: u64, group: &str| {
        removed.contains(&core)
            || moved
                .iter()
                .any(|(moved_core, old_group)| *moved_core == core && old_group == group)
    };
    let mut changed = false;
    specs.retain_mut(|spec| {
        let group = spec.group.clone();
        if let moon_core::config::ChartBucket::Core(core) = spec.bucket()
            && orphaned(core, &group)
        {
            changed = true;
            return false;
        }
        if let Some(coins) = spec.custom_coins.as_mut() {
            let before_len = coins.len();
            coins.retain(|(core, _)| !orphaned(*core, &group));
            changed |= coins.len() != before_len;
            if coins.is_empty() {
                changed = true;
                return false;
            }
        }
        if spec
            .compare_anchor
            .as_ref()
            .is_some_and(|(core, _)| orphaned(*core, &group))
        {
            // Comparison mode is meaningless without its anchor, so it goes with it.
            spec.compare_anchor = None;
            spec.compare_orderbook_only = false;
            changed = true;
        }
        true
    });
    changed
}

/// Whether any core's workspace-preset membership changed between two saves.
///
/// Compared per stable `uid`, never positionally: the servers vector is reorderable, so an
/// index-wise comparison would report a change whenever two rows merely swapped. A core absent
/// from `before` (freshly added, and therefore already `struct_changed`) is not compared -- it
/// has no prior value to differ from, and the caller only acts on this when `struct_changed` is
/// false.
fn membership_changed(before: &[ServerConfig], after: &[ServerConfig]) -> bool {
    let before_by_uid: HashMap<u64, WorkspaceMembership> = before
        .iter()
        .map(|s| (s.uid, s.workspace_membership))
        .collect();
    after.iter().any(|s| {
        before_by_uid
            .get(&s.uid)
            .is_some_and(|prior| *prior != s.workspace_membership)
    })
}

/// Project a saved config down to the cores the window decision compares.
fn cores_of(config: &AppConfig) -> Vec<CoreEntry> {
    config
        .servers
        .iter()
        .map(|server| CoreEntry {
            uid: server.uid,
            group: server.group.clone(),
            bundle: server.chart_bundle.clone(),
        })
        .collect()
}

/// What one Save achieved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SaveOutcome {
    /// The config is on disk and any password change was accepted.
    Saved,
    /// The config may be on disk, but a password change was refused; the reason is localized.
    Rejected(String),
    /// A write failed or was skipped. The message identifies any partial save.
    WriteFailed(String),
}

/// Combine the password step and the config write into one outcome.
///
/// A partial write keeps the window open even when the password reached disk.
///
/// Args:
///     security: What the password step did.
///     write: The config write's result, its error already rendered.
///
/// Returns:
///     The outcome `save` reports.
pub(super) fn save_outcome(
    security: &super::security::SecurityApply,
    write: Result<(), String>,
) -> SaveOutcome {
    match (write, security) {
        (Err(error), _) => SaveOutcome::WriteFailed(error),
        (Ok(()), super::security::SecurityApply::Rejected(key)) => {
            SaveOutcome::Rejected(rust_i18n::t!(*key).to_string())
        }
        (Ok(()), _) => SaveOutcome::Saved,
    }
}

/// The draft a Settings window holds right after it opens on `config`, or after a revert.
///
/// The group list is synchronized from the servers exactly as on open, so a revert lands on the
/// same draft a fresh window would and reads clean.
///
/// Args:
///     config: The saved config.
///
/// Returns:
///     A fresh draft equal, for every saved field, to `config`.
pub(super) fn reverted(config: &AppConfig) -> AppConfig {
    let mut draft = config.clone();
    super::connections::sync_groups_from_servers(&draft.servers, &mut draft.groups);
    draft
}

impl SettingsView {
    /// Drop every unsaved edit: the draft goes back to the saved config, the saved theme is
    /// reinstalled, typed passwords are cleared, and the editors that snapshot the draft when
    /// built are built again. Nothing is written to disk.
    ///
    /// Args:
    ///     window: Settings window the editors are rebuilt in.
    ///     cx: Settings context.
    pub(super) fn revert_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.backend.update(cx, |b, bcx| {
            b.preview = Some(reverted(&b.config));
            crate::install_moon_theme_for_config(&b.config, bcx);
            bcx.notify();
        });
        self.security.clear_fields(window, cx);
        self.discard_security_slots();
        self.security.revert_toggles();
        // Row keys are reissued by the rebuild, so anything naming a row goes first.
        self.picking = None;
        let selected = self.conn_selected_index();
        self.rebuild_conn(selected, None, window, cx);
        self.iface = super::interface::build(&self.backend, window, cx);
        self.lines = super::lines::build(&self.backend, window, cx);
        self.badges = super::badges::build(&self.backend, window, cx);
        self.ui_zoom = super::general::build_zoom(&self.backend, cx);
        // Selectors keep their own selection and do not re-read the draft on render.
        let saved = self.backend.read(cx).config.clone();
        self.theme_mode
            .update(cx, |s, _| s.set_selected_value(&saved.ui_theme_mode));
        self.valuation.update(cx, |s, _| {
            s.set_selected_value(&saved.report_valuation_mode)
        });
        self.live_scope
            .update(cx, |s, _| s.set_selected_value(&saved.live_scope));
        self.notation
            .update(cx, |s, _| s.set_selected_value(&saved.number_notation));
        self.mode
            .update(cx, |s, _| s.set_selected_value(&saved.market_mode));
        self.core_sort
            .update(cx, |s, _| s.set_selected_value(&saved.core_sort));
        let token = saved.telegram.token.expose().to_string();
        self.telegram.reseed(token, window, cx);
        self.status = None;
        cx.notify();
    }

    /// Validate and save the draft, then apply it without closing the Settings window.
    ///
    /// A failed save changes neither the active config nor the draft.
    ///
    /// Returns:
    ///     [`SaveOutcome::Saved`] only when the config reached disk and any password change was
    ///     accepted; the window must stay open on anything else.
    pub(super) fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) -> SaveOutcome {
        let _stall =
            crate::diag::stall::span(crate::diag::stall::StallKind::Input, "settings:save")
                .with_window(|| window.window_handle().window_id().as_u64());
        self.backend
            .update(cx, |backend, _| backend.finish_pending_persistence());
        // Passwords FIRST. Applying them only changes key material in memory; the config write
        // below is what puts the resulting key slots on disk. Running it afterwards would leave
        // the passwords for a write that already happened, and quitting there would lose them with
        // no error anywhere. Whether they actually reached disk is reported after that write.
        let security = self.apply_security(cx);
        // Compare the saved candidate with this snapshot to select live updates and required
        // rebuilds.
        let before = self.backend.read(cx).config.clone();
        use moon_core::config::PartialSave;
        let (res, partial) = self.backend.update(cx, |b, _| {
            // Commit the candidate only after validation and I/O succeed. Otherwise the config
            // would change without corresponding session and window reconciliation.
            let mut candidate = b.preview.as_ref().unwrap_or(&b.config).clone();
            crate::backend::key_change::keep_open_changes(
                &mut candidate.servers,
                &b.config.servers,
            );
            let res = candidate.save();
            let partial = res
                .as_ref()
                .err()
                .and_then(|e| e.downcast_ref::<PartialSave>())
                .copied();
            if res.is_ok() || partial == Some(PartialSave::MarkerPending) {
                // Propagate uid normalization from the save back into the draft so the next save
                // cannot roll back `next_uid` and reuse an id from reports.sqlite history.
                if let Some(p) = b.preview.as_mut() {
                    *p = candidate.clone();
                }
                b.config = candidate;
            }
            (res, partial)
        });
        let access_saved = res.is_ok() || partial.is_some();
        let mut write = res.as_ref().map(|_| ()).map_err(|e| match partial {
            Some(PartialSave::ServersOnly) => rust_i18n::t!("settings.servers_only").to_string(),
            Some(PartialSave::MarkerPending) => {
                rust_i18n::t!("settings.marker_pending").to_string()
            }
            None => e.to_string(),
        });
        if res.is_ok() || partial == Some(PartialSave::MarkerPending) {
            let after = self.backend.read(cx).config.clone();
            // Draft keystrokes and a pasted Orders set stay in the preview until this
            // write succeeds. Applying the keep here, not in the draft callback, is what
            // lets Cancel leave retained history alone.
            moon_core::session::order_lines::apply_orders_config(&after.orders);
            moon_core::backups::update_daily_sources(&after);
            use moon_core::config::{is_sealed, paths};
            let skipped = [
                paths::theme_path(),
                paths::orders_path(),
                paths::hotkeys_path(),
                paths::badges_path(),
            ]
            .into_iter()
            .filter(|path| is_sealed(path))
            .filter_map(|path| path.file_name()?.to_str().map(str::to_owned))
            .collect::<Vec<_>>();
            if skipped.is_empty() {
                self.status = Some((super::StatusMsg::Key("settings.saved"), false));
            } else {
                let message =
                    rust_i18n::t!("settings.skipped", files = skipped.join(", ")).to_string();
                match &mut write {
                    Ok(()) => write = Err(message),
                    Err(previous) => previous.push_str(&format!(" {message}")),
                }
            }
            self.apply_settings(&before, cx);
        }
        if let Err(error) = &write {
            self.status = Some((super::StatusMsg::Text(error.clone()), true));
        }
        // The key slots ride along in `servers.enc`, so they reached disk exactly when this write
        // did — and a password that did not is worth saying out loud.
        self.report_security_saved(access_saved, window, cx);
        cx.notify();
        save_outcome(&security, write)
    }

    /// Caption the localized dropdowns again when the interface language moved since last time.
    ///
    /// Asked on every render because the language has more than one way to move, and a saved
    /// choice here is only one of them. A string compare, and the settings window draws rarely.
    pub(super) fn captions_sync(&mut self, cx: &mut Context<Self>) {
        let locale = rust_i18n::locale();
        if *locale == *self.captions_locale {
            return;
        }
        self.captions_locale = locale.to_string();
        self.relabel_selects(cx);
    }

    /// Build the localized dropdowns' captions in the current language.
    ///
    /// Their captions are copied into each select's state when the window opens, while the row
    /// labels beside them go through `t!` on every render, so without this the window shows a
    /// translated label over a value still in the old language until it is reopened. `set_items`
    /// keeps the selected value and emits nothing, so the draft is not touched.
    fn relabel_selects(&mut self, cx: &mut Context<Self>) {
        use super::{
            CORE_SORT_LABELS, LIVE_SCOPE_LABELS, MODE_LABELS, THEME_MODE_LABELS, VALUATION_LABELS,
            localized_items,
        };
        self.theme_mode.update(cx, |state, cx| {
            state.set_items(localized_items(&THEME_MODE_LABELS), cx)
        });
        self.valuation.update(cx, |state, cx| {
            state.set_items(localized_items(&VALUATION_LABELS), cx)
        });
        self.live_scope.update(cx, |state, cx| {
            state.set_items(localized_items(&LIVE_SCOPE_LABELS), cx)
        });
        self.notation
            .update(cx, |state, cx| state.set_items(super::notation_items(), cx));
        self.mode.update(cx, |state, cx| {
            state.set_items(localized_items(&MODE_LABELS), cx)
        });
        self.core_sort.update(cx, |state, cx| {
            state.set_items(localized_items(&CORE_SORT_LABELS), cx)
        });
    }

    /// Apply saved settings at the narrowest required boundary.
    ///
    /// Presentation, logging, and market-mode changes apply live. Structural server or group
    /// changes reconcile sessions, while chart-topology changes rebuild group windows.
    fn apply_settings(&mut self, before: &AppConfig, cx: &mut Context<Self>) {
        let after = self.backend.read(cx).config.clone();
        // Presentation settings are read during rendering, so update locale/order and redraw
        // without recreating windows or sessions.
        let lang_changed = before.language != after.language;
        let sort_changed = before.core_sort != after.core_sort;
        // Every shortened figure in every window respells at once, the way a language change
        // retranslates every caption: the same one-off redraw, and the caches that hold formatted
        // text fold `fmt::notation()` into their keys the way they fold the locale.
        let notation_changed = before.number_notation != after.number_notation;
        if lang_changed {
            rust_i18n::set_locale(after.language.code());
            crate::window::titles::rewrite(cx);
        }
        if notation_changed {
            moon_core::util::fmt::set_notation(after.number_notation);
        }
        self.backend.update(cx, |b, bcx| {
            b.core_cmds_reconcile(before);
            b.reconcile_telegram(&before.telegram);
            bcx.notify();
        });
        if lang_changed || sort_changed || notation_changed {
            // Notify Backend before redrawing so signature-gated panels recompute their order.
            self.backend.update(cx, |b, bcx| {
                // An order change can replace the canonical first core while the cached core is
                // still live, so bypass the usual liveness early return.
                if sort_changed {
                    b.refresh_header_ticker_default(true);
                }
                bcx.notify();
            });
            cx.refresh_windows();
        }

        // The saved conversion is already in `config`, but two things do not follow from the write:
        // the valuation worker only fetches current rates while they are demanded, and every open
        // Report host and the Analytics window learn about the change through the report revision
        // rather than by polling the config.
        if before.report_valuation_mode != after.report_valuation_mode {
            self.backend
                .update(cx, |b, bcx| b.apply_valuation_mode(bcx));
        }

        // Apply file logging live; purge immediately after toggling it or changing retention.
        if before.log_to_file != after.log_to_file
            || before.log_retention_days != after.log_retention_days
        {
            moon_core::applog::set_file_logging(after.log_to_file, after.log_retention_days);
            moon_core::applog::purge_old();
        }

        let struct_changed = before.structural_sig() != after.structural_sig();
        let mode_changed = before.market_mode != after.market_mode;
        let split_changed = before.charts_split_by_core != after.charts_split_by_core;
        let delta = core_delta(&cores_of(before), &cores_of(&after));
        // `structural_sig` is deliberately blind to `workspace_membership` (a cosmetic display
        // toggle must not reconnect the fleet), so a membership-only save leaves `struct_changed`
        // false and would otherwise change nothing on screen until a restart: every surface that
        // filters by membership rebuilds from an observation of the workspace revision, which
        // only the branches below publish. Checked independently of `struct_changed` so a save
        // that changes ONLY membership still invalidates; gated on `!struct_changed` here only to
        // avoid a second publish when the struct branch below already published one for the same
        // save (a membership edit bundled with a structural one).
        let membership_changed = membership_changed(&before.servers, &after.servers);
        let ui_theme_changed =
            before.ui_theme_mode != after.ui_theme_mode || before.ui_scale != after.ui_scale;

        if ui_theme_changed {
            crate::install_moon_theme_for_config(&after, cx);
        }

        if struct_changed {
            // Reconcile sessions incrementally: stop removed or disabled cores and cores in disabled
            // groups, add newly active cores, restart only connections whose `conn_sig` changed,
            // and update other metadata in place. Reconciliation preserves epoch and the existing
            // market mode; the following setter is a no-op unless the saved mode changed, in which
            // case it applies the new mode. Keep `chart_market_refs`: surviving windows retain their
            // subscriptions, closed panels release theirs, and new panels register when opened.
            self.backend.update(cx, |b, bcx| {
                b.sessions_reconcile(&before.servers, bcx);
                // A saved row is a core the user asked for: a group it made two asks about AUTO.
                b.offer_auto_for_second_core(&before.servers, bcx);
                b.session.set_market_mode(b.config.market_mode);
                b.market_catalog_revision.update(bcx, |_, cx| cx.notify());
                if b.reconcile_open_main_request_group() {
                    bcx.notify();
                }
            });
            // A rebuild closes every group window, and with it every chart tab those windows
            // hold: only Main's settings and detached tabs come back from `charts.json`, ordinary
            // stacks are recomposed from live detects. So it is taken only when the topology cannot
            // be repaired in place — never for a plain server addition.
            let rebuild = delta.needs_window_rebuild(split_changed);
            log::info!(
                "apply settings: struct change → windows {} (added={} removed={} moved={} rebundled={} split={split_changed})",
                if rebuild { "rebuilt" } else { "reconciled" },
                delta.added.len(),
                delta.removed.len(),
                delta.moved.len(),
                delta.rebundled.len(),
            );
            if rebuild {
                // Bucket keys change only when the split mode or a bundle assignment changes; a
                // move or a removal leaves the surviving keys addressable.
                let bucket_keys_changed = split_changed || !delta.rebundled.is_empty();
                self.rebuild_group_windows(&delta, bucket_keys_changed, cx);
            } else {
                self.reconcile_group_windows(cx);
            }
        } else if mode_changed {
            // Apply market mode live. Cores stay connected and the coordinator reselects providers
            // on its next tick.
            self.backend.update(cx, |b, bcx| {
                b.session.set_market_mode(b.config.market_mode);
                b.market_catalog_revision.update(bcx, |_, cx| cx.notify());
            });
        }

        // A bundle or split edit alone does not reach `structural_sig` (both are presentation), so
        // it lands here: the tabs must be recomposed against the new bucket keys, and in GPUI tabs
        // belong to their window, so the window is recreated. Nothing moved or vanished, so the
        // delta carries no pruning work.
        if !struct_changed && delta.needs_window_rebuild(split_changed) {
            log::info!(
                "apply settings: presentation change → windows rebuilt (rebundled={} split={split_changed})",
                delta.rebundled.len(),
            );
            // Both triggers of this branch rekey the buckets by definition.
            self.rebuild_group_windows(&delta, true, cx);
        }

        // A membership-only save reaches neither branch above (both require `struct_changed` or
        // a bundle/split edit), so nothing else in this function would tell the membership-filtered
        // surfaces to rebuild. Publish through the SAME publisher those branches already use —
        // `struct_changed || delta.needs_window_rebuild(split_changed)` guards against a second
        // publish when this save also triggered one of them.
        if membership_changed && !struct_changed && !delta.needs_window_rebuild(split_changed) {
            self.backend.update(cx, |b, bcx| {
                b.publish_workspace_window_change(&[], bcx);
            });
        }
    }

    /// Close every group window and reopen it from the current config, porting egui's
    /// `needs_rebuild` path. Saved layout restores window geometry.
    ///
    /// Also close every detached chart-tab window, because a window outliving its group window
    /// would hold a stale handle. Whether those tabs come back detached depends on
    /// `bucket_keys_changed`: their windows are addressed by bucket, so a split or bundle edit must
    /// return them to the strip, while a move or a removal leaves the surviving buckets valid and
    /// `ChartTabs::new` reopens them from their own specs. The specs carry the geometry in the same
    /// `Option`, so clearing the marker when it is not required would cost the user their saved
    /// window positions for nothing.
    ///
    /// Detached PANEL windows are different: a panel belongs to a group, never to a chart bucket,
    /// so a topology change gives no reason to undo the user's detachment. They are OS-owned by
    /// their group window and die with it regardless, so they are taken off
    /// `detached_panel_windows` first — silencing their repin, which would otherwise return each
    /// panel to the dock and erase its `DetachedSpec` from `detached.json` — and reopened against
    /// the new group windows below.
    ///
    /// Every intended group is pre-registered as Opening. Individual opens suppress workspace
    /// publication, and one final revision is published after the complete registry is restored.
    fn rebuild_group_windows(
        &mut self,
        delta: &CoreDelta,
        bucket_keys_changed: bool,
        cx: &mut Context<Self>,
    ) {
        let (close, cfg, epoch, layout, groups, gone_groups) = self.backend.update(cx, |b, _| {
            let groups = crate::window::group_window::groups(&b.config);
            let intended: HashSet<&str> = groups.iter().map(String::as_str).collect();
            let mut gone_groups: Vec<String> = b
                .group_windows
                .keys()
                .filter(|group| !intended.contains(group.as_str()))
                .cloned()
                .collect();
            gone_groups.sort();
            let mut close: Vec<WindowHandle<Root>> = b.group_windows.values().copied().collect();
            b.group_windows.clear();
            // Pre-register the complete intended registry before the first Shell is built.
            // Singleton resolution therefore keeps an owner reopened later in this batch.
            b.opening_group_windows = groups.iter().cloned().collect();
            // Draining the registry silences the hosts about to be destroyed: nobody asked for
            // their tabs back, and a repin would clear the very `detached` markers this rebuild
            // preserves and resurrect the specs it prunes.
            close.extend(b.detached_chart_windows.drain(..).map(|(_, h)| h));
            close.extend(crate::window::detached::take_windows(b, |_| true));
            // A rebuild can retire a group outright (a rename moves every core out of the old
            // name). Requests still addressed to it would otherwise wait for a future window of
            // that same name and be replayed against it.
            crate::window::detached::prune_requests(b, |group| !intended.contains(group));
            let mut changed = false;
            // Only a change that rekeys the buckets forces detached chart tabs back into the strip:
            // their windows are keyed by bucket, so a stale one would duplicate or point nowhere.
            // A removal or a move leaves the surviving buckets addressable, and `detached` holds the
            // geometry as well as the marker — clearing it there would cost every detached chart its
            // saved position for nothing, and `ChartTabs::new` reopens them from these very specs.
            if bucket_keys_changed {
                for s in b.chart_specs.iter_mut() {
                    changed |= s.detached.take().is_some();
                }
            }
            changed |= prune_orphaned_chart_specs(&mut b.chart_specs, &delta.moved, &delta.removed);
            b.chart_specs_dirty |= changed;
            (
                close,
                b.config.clone(),
                b.epoch,
                b.layout.clone(),
                groups,
                gone_groups,
            )
        });
        crate::window::windowing::close_all(close, cx);
        // Requests already queued before this save belong to windows the user closed, whose tabs
        // this rebuild is about to recompose anyway. The hosts dying right now add nothing to the
        // queue: draining the registry above took them off it, and that is what their release
        // checks before queueing anything.
        self.backend
            .update(cx, |b, _| b.chart_repin_request.clear());
        for (i, g) in groups.into_iter().enumerate() {
            crate::window::group_window::spawn_group_window_deferred(
                cx,
                &self.backend,
                &cfg,
                g,
                epoch,
                &layout,
                i as f32 * 40.0,
            );
        }
        self.backend.update(cx, |b, bcx| {
            b.publish_workspace_window_change(&gone_groups, bcx)
        });
    }

    /// Reconcile group windows incrementally instead of calling [`Self::rebuild_group_windows`].
    ///
    /// Close removed groups and their detached hosts, and open new groups.
    ///
    /// Retained group windows stay intact. Their `ChartTabs` signatures pick up added or removed
    /// cores, preserving open tabs and layout across server membership changes. Config invalidation,
    /// removals, and new windows are coalesced into one publication after the final registry state.
    fn reconcile_group_windows(&mut self, cx: &mut Context<Self>) {
        let (close, spawn_groups, gone_groups, cfg, epoch, layout) =
            self.backend.update(cx, |b, _| {
                let want = crate::window::group_window::groups(&b.config);
                let want_set: HashSet<&str> = want.iter().map(String::as_str).collect();
                // Collect windows belonging to groups that no longer exist.
                let mut close: Vec<WindowHandle<Root>> = b
                    .group_windows
                    .iter()
                    .filter(|(g, _)| !want_set.contains(g.as_str()))
                    .map(|(_, h)| *h)
                    .collect();
                let gone: HashSet<String> = b
                    .group_windows
                    .keys()
                    .filter(|g| !want_set.contains(g.as_str()))
                    .cloned()
                    .collect();
                b.group_windows.retain(|g, _| want_set.contains(g.as_str()));
                b.opening_group_windows
                    .retain(|group| want_set.contains(group.as_str()));
                // A detached host keeps its group for life, so removed groups close their hosts.
                close.extend(
                    b.detached_chart_windows
                        .iter()
                        .filter(|(g, _)| gone.contains(g))
                        .map(|(_, h)| *h),
                );
                b.detached_chart_windows.retain(|(g, _)| !gone.contains(g));
                // Detached panel windows of a removed group have no dock left to return to, and
                // `take_windows` unregisters them before they close so their release stays silent.
                // Their SPECS stay: the group can come back (a deactivated server, a rename undone) and
                // the panel is absent from `dock_states`, so forgetting the spec would leave it nowhere.
                close.extend(crate::window::detached::take_windows(b, |g| {
                    gone.contains(g)
                }));
                crate::window::detached::prune_requests(b, |g| gone.contains(g));
                // Same reasoning for the chart tabs of those windows: no `ChartTabs` exists for a
                // departed group, so the request would wait for a future window of that name.
                b.chart_repin_request.retain(|(g, _, _)| !gone.contains(g));
                // Spawn groups requested by the config that do not already have a window.
                let spawn_groups: Vec<String> = want
                    .iter()
                    .filter(|g| !b.group_windows.contains_key(g.as_str()))
                    .cloned()
                    .collect();
                b.opening_group_windows.extend(spawn_groups.iter().cloned());
                let mut gone_groups: Vec<String> = gone.iter().cloned().collect();
                gone_groups.sort();
                (
                    close,
                    spawn_groups,
                    gone_groups,
                    b.config.clone(),
                    b.epoch,
                    b.layout.clone(),
                )
            });
        crate::window::windowing::close_all(close, cx);
        for (i, g) in spawn_groups.into_iter().enumerate() {
            crate::window::group_window::spawn_group_window_deferred(
                cx,
                &self.backend,
                &cfg,
                g,
                epoch,
                &layout,
                i as f32 * 40.0,
            );
        }
        self.backend.update(cx, |b, bcx| {
            b.publish_workspace_window_change(&gone_groups, bcx)
        });
    }
}

#[cfg(test)]
mod tests;

/// What a close request does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CloseDecision {
    /// Close at once.
    Allow,
    /// Keep the window and ask what to do with the unsaved work.
    Ask,
}

/// Decide a close request.
///
/// Args:
///     dirty: Something a Save would still write exists.
///     confirmed: The user already chose to close without saving.
///
/// Returns:
///     [`CloseDecision::Ask`] only for unsaved work the user has not chosen to drop.
pub(super) fn close_decision(dirty: bool, confirmed: bool) -> CloseDecision {
    if dirty && !confirmed {
        CloseDecision::Ask
    } else {
        CloseDecision::Allow
    }
}

/// What "Save and close" does once the config Save has run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SaveClose {
    /// Everything is stored: close now.
    Close,
    /// The station draft was sent: close when the station answers.
    WaitStation,
    /// Something did not go through: keep the window and its error in view.
    Stay,
    /// The config is saved but the station draft could not be sent (no station known, or a job
    /// already running): stay and say so.
    StationNotStarted,
}

/// Decide "Save and close" after the config Save.
///
/// Args:
///     saved: The config Save came out [`SaveOutcome::Saved`].
///     station_pending: The station draft still waits to be applied.
///     station_started: The station apply job was started for it.
///
/// Returns:
///     What the window does next.
pub(super) fn save_close(saved: bool, station_pending: bool, station_started: bool) -> SaveClose {
    match (saved, station_pending, station_started) {
        (false, _, _) => SaveClose::Stay,
        (true, false, _) => SaveClose::Close,
        (true, true, true) => SaveClose::WaitStation,
        (true, true, false) => SaveClose::StationNotStarted,
    }
}

/// Where a window waiting to close on the station's answer stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum StationClose {
    /// The station is still applying.
    Wait,
    /// The station applied the draft: close.
    Close,
    /// The station refused, or nothing is running: stay, with the reason when there is one.
    Stay(Option<String>),
}

/// Map the station's apply state to the waiting window's next step.
///
/// Args:
///     applying: The station's apply job is running.
///     applied: How the last apply came out.
///
/// Returns:
///     The step.
pub(super) fn station_close(
    applying: bool,
    applied: Option<&Result<String, String>>,
) -> StationClose {
    match (applying, applied) {
        (true, _) => StationClose::Wait,
        (false, Some(Ok(_))) => StationClose::Close,
        (false, Some(Err(reason))) => StationClose::Stay(Some(reason.clone())),
        (false, None) => StationClose::Stay(None),
    }
}

/// The close dialog's body.
///
/// Args:
///     pages: Pages with unsaved edits, in navigation order.
///     station_pending: The station draft waits to be applied.
///
/// Returns:
///     The localized text: the pages when there are any, otherwise the generic line when other
///     work is unsaved, and the station line when the station draft is pending.
pub(super) fn close_body(pages: &[super::Tab], other: bool, station_pending: bool) -> String {
    let mut lines = Vec::new();
    if !pages.is_empty() {
        let names = pages
            .iter()
            .map(|t| t.title())
            .collect::<Vec<_>>()
            .join(", ");
        let n = pages.len();
        let key = super::telegram::plural_key("settings.close.body", n as u64);
        lines.push(rust_i18n::t!(&key, n = n, pages = names).to_string());
    } else if other {
        lines.push(rust_i18n::t!("settings.close.body_other").to_string());
    }
    if station_pending {
        lines.push(rust_i18n::t!("settings.close.station_pending").to_string());
    }
    lines.join("\n")
}

impl SettingsView {
    /// Answer the window's close request: close a clean window, otherwise ask first.
    ///
    /// Args:
    ///     window: The Settings window.
    ///     cx: Settings context.
    ///
    /// Returns:
    ///     Whether the window may close now.
    pub(super) fn should_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        finish: super::common::Action,
    ) -> bool {
        self.close_after_station = None;
        self.draft_dirty = super::backend_dirty(self.backend.read(cx));
        match close_decision(self.has_unsaved(cx), self.close_confirmed) {
            CloseDecision::Allow => true,
            CloseDecision::Ask => {
                let pages = self.dirty_page_set(cx).iter().collect::<Vec<_>>();
                let body = close_body(&pages, self.draft_dirty, self.station_draft_pending());
                window.activate_window();
                self.ask_close(body, window, cx, finish);
                false
            }
        }
    }

    /// Close the window once the station has applied the draft "Save and close" sent; stay with
    /// the station's reason when it refused. Run on every frame while that wait is on.
    pub(super) fn close_after_station_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(finish) = self.close_after_station.take() else {
            return;
        };
        let station = &self.backend.read(cx).station;
        match station_close(station.applying, station.applied.as_ref()) {
            StationClose::Wait => self.close_after_station = Some(finish),
            StationClose::Close => {
                self.close_confirmed = true;
                cx.defer_in(window, move |_, window, cx| finish(window, cx));
            }
            StationClose::Stay(reason) => {
                let reason = reason.unwrap_or_else(|| {
                    rust_i18n::t!("settings.close.station_no_answer").to_string()
                });
                self.close_error(reason, window, cx);
            }
        }
    }

    /// Remote pages have their own footer. Show a failed close on any
    /// page, after the render that may have received the station response.
    fn close_error(&mut self, reason: String, window: &mut Window, cx: &mut Context<Self>) {
        self.status = None;
        cx.defer_in(window, move |_, window, cx| {
            use moon_ui::{MoonNotification, MoonWindowExt as _};
            window.push_notification(MoonNotification::error(reason), cx);
        });
    }

    /// Ask what to do with unsaved work: stay, close without saving, or save and close. The window
    /// closes after a save only when everything reached disk.
    fn ask_close(
        &mut self,
        body: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        finish: super::common::Action,
    ) {
        use super::common::{Confirm, ConfirmBtn, ConfirmKind, confirm};
        let discard = cx.entity().downgrade();
        let after_discard = finish.clone();
        let save = cx.entity().downgrade();
        confirm(
            window,
            cx,
            Confirm {
                title: rust_i18n::t!("settings.close.title").to_string(),
                body,
                buttons: vec![
                    ConfirmBtn {
                        label: rust_i18n::t!("settings.close.stay").to_string(),
                        kind: ConfirmKind::Cancel,
                        on: std::rc::Rc::new(|_, _| {}),
                    },
                    ConfirmBtn {
                        label: rust_i18n::t!("settings.close.discard").to_string(),
                        kind: ConfirmKind::Danger,
                        on: std::rc::Rc::new(move |window, app| {
                            let _ = discard.update(app, |this, _| {
                                this.close_confirmed = true;
                                // Key material must not keep a password nobody saved.
                                this.discard_security_slots();
                            });
                            after_discard(window, app);
                        }),
                    },
                    ConfirmBtn {
                        label: rust_i18n::t!("settings.close.save_close").to_string(),
                        kind: ConfirmKind::Primary,
                        on: std::rc::Rc::new(move |window, app| {
                            let step = save.update(app, |this, cx| {
                                let outcome = this.save(window, cx);
                                let saved = outcome == SaveOutcome::Saved;
                                let pending = this.station_draft_pending();
                                let started = saved && pending && this.apply_station_access(cx);
                                let step = save_close(saved, pending, started);
                                this.close_confirmed |= step == SaveClose::Close;
                                this.close_after_station =
                                    (step == SaveClose::WaitStation).then(|| finish.clone());
                                match outcome {
                                    SaveOutcome::WriteFailed(reason)
                                    | SaveOutcome::Rejected(reason) => {
                                        this.close_error(reason, window, cx);
                                    }
                                    SaveOutcome::Saved if step == SaveClose::StationNotStarted => {
                                        this.close_error(
                                            rust_i18n::t!("settings.close.station_busy")
                                                .to_string(),
                                            window,
                                            cx,
                                        );
                                    }
                                    SaveOutcome::Saved => {}
                                }
                                step
                            });
                            // Anything short of everything stored keeps the window and its error
                            // in view; a sent station draft closes it from its answer.
                            if matches!(step, Ok(SaveClose::Close)) {
                                finish(window, app);
                            }
                        }),
                    },
                ],
            },
        );
    }
}
