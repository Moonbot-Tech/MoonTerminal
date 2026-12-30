//! A complete install survives a crash. A partial one restores the user's unfinished edit.

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use moon_core::config::{
    WindowLayout, is_sealed, paths,
    presets::{
        Preset, PresetId, PresetMode, PresetState, Sections,
        drafts::definition_hash,
        library::Library,
        parse_local_preset,
        sections::{columns::ColumnsSection, lite::LiteSectionPayload, look::LookSection},
        to_json, user,
    },
    write_file_atomic,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod desktop;
use super::chart_persist::{self, ChartTabSpec};
use super::dock_persist::DockMap;
use crate::shell::presets::{
    fingerprint,
    sections::{columns, lite},
};
pub(crate) use desktop::Desktop;
pub(super) use desktop::save_desktop;

/// A table drag or a header toggle can update only the layout. Neither a dock fingerprint
/// nor the preset journal alone distinguishes those edits from a quiet manual peer.
#[derive(Clone)]
pub(crate) struct ManualPeer {
    follows: bool,
    dock: Option<u64>,
    columns: ColumnsSection,
    lite: LiteSectionPayload,
}

impl ManualPeer {
    /// Keep a non-following window on its previous default across a definition rewrite.
    /// An existing local override already masks the new default, even when it is empty.
    pub(crate) fn retain_looks(
        base: &PresetState,
        state: &mut PresetState,
        owner: &str,
        replacement: Option<&Preset>,
    ) {
        let mode = PresetMode::Manual;
        let Some(next) = replacement.filter(|p| p.mode == mode) else {
            return;
        };
        let Some(old) = base.users.iter().find(|p| p.id == next.id) else {
            return;
        };
        let look = LookSection::from_sections(mode, &old.sections);
        if look == LookSection::from_sections(mode, &next.sections) {
            return;
        }
        for (group, peer) in &mut state.groups {
            if group != owner
                && peer.active_manual == next.id
                && !peer.pending_manual_apply
                && !state.pending_first_apply.contains(group)
                && base
                    .groups
                    .get(group)
                    .is_some_and(|g| g.active_manual == next.id)
            {
                peer.memory
                    .entry(next.id.clone())
                    .or_default()
                    .entry(LookSection::key(mode).into())
                    .or_insert_with(|| serde_json::json!(look));
            }
        }
    }

    /// Keep a compact comparison at submission for both clean and already-edited windows.
    pub(crate) fn capture(b: &crate::Backend, group: &str, follows: bool) -> Self {
        let dock = b.dock_states.get(group);
        Self {
            follows,
            dock: dock.map(|stored| fingerprint(&stored.dock)),
            // Compare only layout values here and at acknowledgement. Orders can have
            // another fallback in the dock, which is already covered by its fingerprint.
            columns: columns::saved(&b.layout, group, None),
            lite: lite::saved(&b.layout, group),
        }
    }

    /// Compare only fields backed by layout. Never replace a live Orders order with a stale dump.
    fn late_controls(&self, layout: &WindowLayout, group: &str, staged: &PresetState) -> Sections {
        let mut changes = Sections::new();
        let latest = lite::saved(layout, group);
        if self.lite != latest {
            changes.insert("lite".into(), serde_json::json!(latest));
        }
        let latest = columns::saved(layout, group, None);
        if self.columns == latest {
            return changes;
        }
        // A group's own memory contains only the order. Rejoin it with the profile
        // before remembering it, or a late drag can clear both shared visibility lists.
        let id = staged.active(group, PresetMode::Manual);
        let mut merged = staged
            .resolved(group, &id, |_| Sections::new())
            .get("columns")
            .and_then(|v| serde_json::from_value::<ColumnsSection>(v.clone()).ok())
            .unwrap_or_else(|| self.columns.clone());
        for (old, new, to) in [
            (
                &self.columns.report.order,
                latest.report.order,
                &mut merged.report.order,
            ),
            (
                &self.columns.orders.visible,
                latest.orders.visible,
                &mut merged.orders.visible,
            ),
            (
                &self.columns.report.visible,
                latest.report.visible,
                &mut merged.report.visible,
            ),
        ] {
            // Rewriting the definition can clear profile memory just before this
            // merge. A bare local order still needs the layout's visible columns.
            if old != &new || to.is_empty() {
                *to = new;
            }
        }
        changes.insert("columns".into(), serde_json::json!(merged));
        changes
    }
}

/// A private snapshot. The serial worker reads the predecessor only after older writes have drained.
#[derive(Clone)]
pub(crate) struct Commit {
    /// Compare only at publication. The writer never serializes a second live profile.
    pub base: std::sync::Arc<PresetState>,
    pub group: String,
    pub mode: PresetMode,
    /// A stored movement can precede the peer's next journal capture.
    pub manual_peers: BTreeMap<String, ManualPeer>,
    pub journal: PresetState,
    pub definition: Option<Preset>,
    /// None means create-only. A changed file cannot be silently replaced by the editor.
    pub expected: Option<String>,
    /// Only edits that copied a comparison set have chart files to install.
    pub charts: Option<Vec<ChartTabSpec>>,
    /// The complete native image that the pending journal installation replays from.
    pub desktop: Option<Desktop>,
    /// Only this suffix is new. Charts opened after submission must survive publication and quit.
    pub first_copy: usize,
    /// Only this editor closes. A second window can keep changing its draft during the write.
    pub completed: Option<PresetId>,
}

/// Exact byte images keep recovery independent of JSON number and map round trips.
/// A missing predecessor must be restored by deleting only our own newly installed file.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Image {
    original: Option<String>,
    before: Option<String>,
    body: String,
    after: String,
}

impl Image {
    /// Capture the predecessor once, after older jobs on the serial writer have drained.
    fn capture(path: &Path, body: String) -> Result<Self> {
        let original = bytes(path)?.map(String::from_utf8).transpose()?;
        Ok(Self {
            before: original.as_deref().map(|text| hash(text.as_bytes())),
            after: hash(body.as_bytes()),
            original,
            body,
        })
    }

    /// Reject a damaged marker before reading or writing any of its destinations.
    fn validate(&self) -> Result<()> {
        ensure!(
            self.before == self.original.as_deref().map(|text| hash(text.as_bytes()))
                && self.after == hash(self.body.as_bytes()),
            "damaged preset transaction"
        );
        Ok(())
    }
}

/// A marker represents one complete choice. Every canonical path is derived locally.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stage {
    journal: Image,
    definition: Option<Image>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    library: Option<Image>,
    charts: Option<Image>,
    hosts: Option<Image>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    docks: Option<Image>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detached: Option<Image>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    auto: Option<Image>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    layout: Option<Image>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detects: Option<Image>,
}

/// A third state belongs to another writer and is never replaced during recovery.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    Before,
    Installed,
    Foreign,
}

/// A validated destination resolved without trusting a path from disk.
struct Target<'a> {
    step: Step,
    path: PathBuf,
    image: &'a Image,
}

impl Target<'_> {
    /// Classify exact content rather than timestamp or size.
    fn position(&self) -> Result<Position> {
        let current = bytes(&self.path)?.as_deref().map(hash);
        Ok(if current.as_ref() == Some(&self.image.after) {
            Position::Installed
        } else if current == self.image.before {
            Position::Before
        } else {
            Position::Foreign
        })
    }

    /// Restore only the file this save installed. Leave a newer external decision alone.
    fn restore(&self, before: &mut impl FnMut(Step) -> Result<()>) -> Result<()> {
        if self.position()? != Position::Installed
            || self.image.before.as_ref() == Some(&self.image.after)
        {
            return Ok(());
        }
        before(self.step)?;
        match &self.image.original {
            Some(data) => write_file_atomic(&self.path, data.as_bytes(), "preset rollback"),
            None => remove(&self.path),
        }
    }
}

/// Every durable boundary can be interrupted independently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Stage,
    Definition,
    Library,
    Journal,
    Charts,
    Hosts,
    Docks,
    Detached,
    Auto,
    Layout,
    Detects,
    Remove,
}

/// Do not treat unreadable or linked files as an absent predecessor.
fn bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    ensure!(!is_sealed(path), "protected preset destination");
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(meta.is_file(), "not a regular preset file");
            Ok(Some(fs::read(path)?))
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Compare the exact predecessor including its whitespace, never the length or modification date.
fn hash(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

/// A retry after successful cleanup has no marker to remove.
fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// When the last file is installed but the marker is held, retire all rollback authority.
const DONE: &[u8] = br#"{"done":true}"#;

/// Try the small replacement once. A failed replacement leaves every predecessor available
/// and ordinary writes must continue to wait for the worker to settle the full marker.
fn mark_done(error: anyhow::Error) -> Result<()> {
    log::warn!("completed preset marker could not be removed: {error:#}");
    write_file_atomic(
        &paths::preset_commit_path(),
        DONE,
        "completed preset commit",
    )
}

/// Merge changed sections independently so a mode flip cannot erase a later departure,
/// even if both writes affected different sections of the same preset.
fn merge_memory(
    base: &HashMap<PresetId, Sections>,
    planned: &HashMap<PresetId, Sections>,
    live: &mut HashMap<PresetId, Sections>,
) {
    for (id, old) in base {
        let saved = planned.get(id);
        if saved == Some(old) {
            continue;
        }
        if let Some(now) = live.get_mut(id) {
            now.retain(|key, value| {
                saved.is_some_and(|s| s.contains_key(key)) || old.get(key) != Some(value)
            });
            if saved.is_none() && now.is_empty() {
                live.remove(id);
            }
        }
    }
    for (id, saved) in planned {
        let old = base.get(id);
        if old == Some(saved) || (old.is_some() && !live.contains_key(id)) {
            continue;
        }
        let now = live.entry(id.clone()).or_default();
        for (key, value) in saved {
            let previous = old.and_then(|s| s.get(key));
            if previous != Some(value) && now.get(key) == previous {
                now.insert(key.clone(), value.clone());
            }
        }
    }
}

impl Commit {
    /// Apply only this transaction's changes to the latest journal. A later manual movement
    /// cancels a follower's pending install on both the live and quit paths.
    pub(crate) fn reconcile(
        &self,
        current: &PresetState,
        docks: Option<&DockMap>,
        layout: Option<&WindowLayout>,
    ) -> (PresetState, Vec<String>) {
        let mut state = current.clone();
        let mut independent = Vec::new();
        let mut late_controls = Vec::new();
        if let Some(source) = &self.completed {
            state.drafts.take_in(source, self.mode, &self.group);
            state.drafts.open.remove(&self.group);
        }
        if let Some(definition) = &self.definition
            && let Some(saved) = self.journal.users.iter().find(|p| p.id == definition.id)
        {
            if let Some(existing) = state.users.iter_mut().find(|p| p.id == saved.id) {
                existing.clone_from(saved);
            } else {
                state.users.push(saved.clone());
            }
            state.user_formats.remove(&saved.id.0);
            if self.journal.imported.contains(&saved.id) {
                state.imported.insert(saved.id.clone());
            }
        }
        let base = &self.base;
        let done = &self.journal;
        if done.library != base.library {
            state.library.clone_from(&done.library);
            if done.pending_auto_apply
                && !base.pending_auto_apply
                && state.active_auto == base.active_auto
            {
                state.pending_auto_apply = true;
            }
        }
        if state.undo == base.undo && done.undo != base.undo {
            state.undo.clone_from(&done.undo);
        }
        merge_memory(
            &base.profile_memory,
            &done.profile_memory,
            &mut state.profile_memory,
        );
        if self.mode == PresetMode::Auto {
            if done.active_auto != base.active_auto {
                state.active_auto.clone_from(&done.active_auto);
            }
            if done.pending_auto_apply != base.pending_auto_apply {
                state.pending_auto_apply = done.pending_auto_apply;
            }
            merge_memory(&base.auto_memory, &done.auto_memory, &mut state.auto_memory);
        }
        for (group, planned) in &done.groups {
            let Some(original) = base.groups.get(group) else {
                continue;
            };
            let Some(now) = state.groups.get_mut(group) else {
                if self
                    .manual_peers
                    .get(group)
                    .is_some_and(|peer| peer.follows)
                {
                    independent.push(group.clone());
                }
                continue;
            };
            if self.mode == PresetMode::Manual && group != &self.group {
                let peer = self.manual_peers.get(group);
                let follows = peer.is_some_and(|p| p.follows);
                let moved = peer.zip(docks).is_some_and(|(p, map)| {
                    p.dock != map.get(group).map(|stored| fingerprint(&stored.dock))
                });
                if now != original
                    || moved
                    || current.pending_first_apply.contains(group)
                    || (peer.is_none() && current.drafts.open.contains_key(group))
                {
                    // A catalogue Undo restores links in the peer's current preset.
                    // A late local edit vetoes a rewrite of that preset, not this restore.
                    if self.completed.is_none()
                        && self.definition.is_none()
                        && done.library != base.library
                        && planned.pending_manual_apply
                        && !original.pending_manual_apply
                        && now.active_manual == original.active_manual
                    {
                        now.pending_manual_apply = true;
                    }
                    if follows {
                        independent.push(group.clone());
                    }
                    continue;
                }
                if let Some((peer, layout)) = peer.zip(layout) {
                    let id = &original.active_manual;
                    let mut changes =
                        peer.late_controls(layout, group, if follows { base } else { done });
                    if !changes.is_empty() {
                        if follows {
                            // A clean follower had no override. Once it becomes independent,
                            // its dock and blocks must still refer to the old definition.
                            let mut original = base.resolved(group, id, |_| Sections::new());
                            for key in ["manual_dock", "blocks"] {
                                if let Some(value) = original.remove(key) {
                                    changes.insert(key.into(), value);
                                }
                            }
                        }
                        late_controls.push((group, id, changes));
                        if follows {
                            independent.push(group.clone());
                            continue;
                        }
                    }
                }
            }
            if original == planned && self.mode != PresetMode::Auto {
                continue;
            }
            if planned.active_manual != original.active_manual {
                now.active_manual.clone_from(&planned.active_manual);
            }
            if planned.pending_manual_apply != original.pending_manual_apply {
                now.pending_manual_apply = planned.pending_manual_apply;
            }
            if planned.deleted_manual != original.deleted_manual {
                now.deleted_manual.clone_from(&planned.deleted_manual);
            }
            merge_memory(&original.memory, &planned.memory, &mut now.memory);
            for (base, staged, live) in [
                (
                    &original.live_manual.window_session,
                    &planned.live_manual.window_session,
                    &mut now.live_manual.window_session,
                ),
                (
                    &original.live_auto.window_session,
                    &planned.live_auto.window_session,
                    &mut now.live_auto.window_session,
                ),
            ] {
                if base != staged && live == base {
                    live.clone_from(staged);
                }
            }
            // Only AUTO entries explicitly cleared by this edit are removed. A new local
            // choice made while the worker was writing wins over its old counterpart.
            if self.mode == PresetMode::Auto {
                let old = &original.live_auto.blocks;
                let saved = &planned.live_auto.blocks;
                let live = &mut now.live_auto.blocks;
                let late = group != &self.group && live != old;
                // Save As leaves the old preset's overrides intact, including
                // changes the peer made after the write was submitted.
                if late
                    && done.active_auto != base.active_auto
                    && let Some(local) = now.memory.get_mut(&base.active_auto)
                {
                    local.insert("blocks".into(), serde_json::json!(live));
                }
                live.entries.retain(|name, row| {
                    old.entries.get(name) != Some(row) || saved.entries.contains_key(name)
                });
                live.shown
                    .retain(|name| !old.shown.contains(name) || saved.shown.contains(name));
                // The dock adapters resolve from memory, not from the live layer.
                // Carry late choices into this preset or its new copy, never into
                // an unrelated existing preset selected by a resumed edit.
                if late
                    && (done.active_auto == base.active_auto
                        || self.definition.is_some() && self.expected.is_none())
                    && let Some(local) = now.memory.get_mut(&done.active_auto)
                    && let Some(blocks) = local.get_mut("blocks")
                {
                    *blocks = serde_json::json!(live);
                }
            }
        }
        for (group, id, changes) in late_controls {
            state.remember(group, id, changes);
        }
        // A late movement can turn a planned follower into an independent window.
        ManualPeer::retain_looks(base, &mut state, &self.group, self.definition.as_ref());
        state.refresh_removed_blocks();
        state.invalidate_rows();
        (state, independent)
    }

    /// New copies have reserved addresses. Never reinstall the old chart snapshot around them.
    pub(crate) fn append_copies(&self, current: &mut Vec<ChartTabSpec>) -> bool {
        let initial = current.len();
        if let Some(list) = &self.charts {
            for copy in list.iter().skip(self.first_copy) {
                if !current
                    .iter()
                    .any(|s| s.group == copy.group && s.num == copy.num)
                {
                    current.push(copy.clone());
                }
            }
        }
        initial != current.len()
    }

    /// Validate identities and capture every predecessor before creating a recovery obligation.
    fn prepare(&self) -> Result<Stage> {
        if self.desktop.is_some() {
            super::window_state_persist::finish_previous()?;
        }
        let mut journal = Image::capture(
            &paths::presets_state_path(),
            String::from_utf8(self.journal.journal_bytes()?)?,
        )?;
        // A final gesture and the Done click can share one UI turn. Persist that exact
        // draft before staging, even if its ordinary deferred flush has not run yet.
        if let Some(source) = &self.completed
            && self
                .base
                .drafts
                .get_in(source, self.mode, &self.group)
                .is_some()
        {
            if let Some(text) = &journal.original {
                PresetState::parse_journal(text)?;
            }
            let original = self.base.journal_bytes()?;
            if let Some(desktop) = &self.desktop {
                let before = self
                    .charts
                    .as_deref()
                    .and_then(|list| list.get(..self.first_copy))
                    .context("missing predecessor chart specs")?;
                save_desktop(&self.base, desktop, before)?;
            } else {
                write_file_atomic(&paths::presets_state_path(), &original, "unfinished preset")?;
            }
            journal.before = Some(hash(&original));
            journal.original = Some(String::from_utf8(original)?);
        }
        let definition = if let Some(preset) = &self.definition {
            let path = user::file(&paths::user_presets_dir(), &preset.id)?;
            let image = Image::capture(&path, to_json(preset))?;
            let previous = image
                .original
                .as_deref()
                .map(parse_local_preset)
                .transpose()?
                .as_ref()
                .map(definition_hash);
            ensure!(previous == self.expected, "preset definition changed");
            Some(image)
        } else {
            None
        };
        let library = if self.base.library != self.journal.library {
            let image = Image::capture(&paths::blocks_path(), self.journal.library.to_json()?)?;
            let previous = image
                .original
                .as_deref()
                .map(Library::parse)
                .transpose()?
                .map(|decoded| decoded.library)
                .unwrap_or_default();
            ensure!(
                &previous == self.base.library.as_ref(),
                "block library changed"
            );
            Some(image)
        } else {
            None
        };
        Stage::capture(
            journal,
            definition,
            library,
            self.charts.as_deref(),
            self.desktop.as_ref(),
        )
    }

    /// Resolve an earlier interrupted attempt before accepting a new preset choice.
    pub(super) fn write(&self) -> Result<()> {
        recover()?;
        self.prepare()?.attempt(|_| Ok(()), |_| Ok(()))
    }
}

impl Stage {
    /// Resolve only application-owned paths. A definition cannot change its ID during rollback.
    fn files(&self) -> Result<Vec<Target<'_>>> {
        let mut files = Vec::new();
        if let Some(image) = &self.definition {
            let preset = moon_core::config::presets::parse_preset(&image.body)?;
            if let Some(original) = &image.original {
                ensure!(
                    parse_local_preset(original)?.id == preset.id,
                    "mismatched preset predecessor"
                );
            }
            files.push(Target {
                step: Step::Definition,
                path: user::file(&paths::user_presets_dir(), &preset.id)?,
                image,
            });
        }
        if let Some(image) = &self.library {
            Library::parse(&image.body)?;
            if let Some(text) = &image.original {
                Library::parse(text)?;
            }
            files.push(Target {
                step: Step::Library,
                path: paths::blocks_path(),
                image,
            });
        }
        let state = serde_json::from_str::<PresetState>(&self.journal.body)?;
        ensure!(state.supported(), "unsupported staged journal");
        if let Some(text) = &self.journal.original {
            PresetState::parse_journal(text)?;
        }
        files.push(Target {
            step: Step::Journal,
            path: paths::presets_state_path(),
            image: &self.journal,
        });
        for (image, step, path) in [
            (&self.charts, Step::Charts, paths::charts_path()),
            (&self.hosts, Step::Hosts, paths::chart_hosts_path()),
        ] {
            if let Some(image) = image {
                ensure!(
                    chart_persist::valid_commit_file(&image.body, step == Step::Hosts),
                    "invalid staged chart file"
                );
                files.push(Target { step, path, image });
            }
        }
        self.add_desktop_files(&mut files)?;
        for file in &files {
            file.image.validate()?;
        }
        Ok(files)
    }

    /// A rename can fail after reaching disk. Only the complete set earns a success,
    /// even if the acknowledgement or marker removal is lost.
    fn attempt(
        &self,
        mut before: impl FnMut(Step) -> Result<()>,
        undo: impl FnMut(Step) -> Result<()>,
    ) -> Result<()> {
        let files = self.files()?;
        let mut staged = false;
        let mut installed = false;
        let result = self.install(&files, |op| {
            staged |= op != Step::Stage;
            installed = op == Step::Remove;
            before(op)
        });
        if let Err(error) = result {
            if installed {
                if let Err(error) = mark_done(error) {
                    log::warn!("completed preset marker still present: {error:#}");
                }
                return Ok(());
            }
            if staged {
                if Self::complete(&files).unwrap_or(false) {
                    if let Err(error) = remove(&paths::preset_commit_path()).or_else(mark_done) {
                        log::warn!("completed preset marker still present: {error:#}");
                    }
                    return Ok(());
                }
                Self::rollback(&files, undo)
                    .with_context(|| format!("preset save failed: {error:#}"))?;
            }
            return Err(error);
        }
        Ok(())
    }

    /// The rollback marker is durable before the first replacement. No second decision
    /// write is required if the volume fills up or stops accepting writes entirely.
    fn install(
        &self,
        files: &[Target<'_>],
        mut before: impl FnMut(Step) -> Result<()>,
    ) -> Result<()> {
        before(Step::Stage)?;
        write_file_atomic(
            &paths::preset_commit_path(),
            &serde_json::to_vec(self)?,
            "preset commit",
        )?;
        for target in files {
            before(target.step)?;
            match target.position()? {
                Position::Installed => continue,
                Position::Foreign => {
                    anyhow::bail!("preset destination changed during installation")
                }
                Position::Before => {
                    write_file_atomic(&target.path, target.image.body.as_bytes(), "preset commit")?
                }
            }
        }
        before(Step::Remove)?;
        remove(&paths::preset_commit_path())
    }

    /// A single known predecessor or foreign edit rules out a complete install, even if a
    /// different destination is unreadable. Otherwise an unknown outcome must stay protected.
    fn complete(files: &[Target<'_>]) -> Result<bool> {
        let mut error = None;
        for target in files {
            match target.position() {
                Ok(Position::Installed) => {}
                Ok(_) => return Ok(false),
                Err(e) => error = Some(e),
            }
        }
        error.map_or(Ok(true), Err)
    }

    /// Try every predecessor. Leave the marker until even the last repair succeeds.
    fn rollback(files: &[Target<'_>], mut before: impl FnMut(Step) -> Result<()>) -> Result<()> {
        let mut errors = Vec::new();
        for file in files.iter().rev() {
            if let Err(error) = file.restore(&mut before) {
                errors.push(format!("{:?}: {error:#}", file.step));
            }
        }
        ensure!(
            errors.is_empty(),
            "preset rollback pending: {}",
            errors.join(", ")
        );
        before(Step::Remove)?;
        remove(&paths::preset_commit_path())
    }

    /// All images installed means committed. Any interrupted set must return to the
    /// predecessor profile, except for individual files changed by another writer.
    fn settle(&self, undo: impl FnMut(Step) -> Result<()>) -> Result<()> {
        let files = self.files()?;
        if Self::complete(&files)? {
            return remove(&paths::preset_commit_path()).or_else(mark_done);
        }
        Self::rollback(&files, undo)
    }
}

/// All serial writes share this one durable rollback obligation.
fn pending() -> Result<Option<Stage>> {
    let path = paths::preset_commit_path();
    let Some(data) = bytes(&path)? else {
        return Ok(None);
    };
    if data == DONE {
        if let Err(error) = remove(&path) {
            log::debug!("completed preset marker still held: {error:#}");
        }
        return Ok(None);
    }
    serde_json::from_slice(&data)
        .map(Some)
        .context("invalid preset transaction")
}

/// Resolve the existing marker before accepting a new transaction or a plain snapshot.
pub(crate) fn recover() -> Result<()> {
    if let Some(stage) = pending()? {
        ensure!(
            !is_sealed(&paths::presets_state_path()),
            "read-only preset recovery"
        );
        stage.settle(|_| Ok(()))?;
    }
    Ok(())
}

/// A retired marker has no targets. Avoid reading large transactions on the UI thread.
pub(crate) fn unresolved() -> bool {
    let path = paths::preset_commit_path();
    match fs::symlink_metadata(&path) {
        Err(error) => error.kind() != ErrorKind::NotFound,
        Ok(meta) => {
            !meta.is_file()
                || meta.len() != DONE.len() as u64
                || !fs::read(path).is_ok_and(|data| data == DONE)
        }
    }
}

/// Hold back normal writes when rollback still needs one of their predecessor files.
pub(super) fn ready_for_write() -> bool {
    if let Err(error) = recover() {
        log::warn!("preset recovery still pending: {error:#}");
        return false;
    }
    true
}

/// A read-only start keeps orders reachable even if the storage device still rejects rollback.
pub(crate) struct ReadOnlyProfile {
    pub presets: Box<PresetState>,
    pub charts: Vec<ChartTabSpec>,
    pub desktop: Option<Desktop>,
}

/// Predecessors replace only the definition and stores covered by the transaction.
/// Other user definitions are read normally without reconciling against a partial installation.
fn read_only(stage: Option<&Stage>) -> ReadOnlyProfile {
    use moon_core::config::preserve_unreadable_config;
    let mut presets: Box<PresetState> = match stage {
        Some(s) => s
            .journal
            .original
            .as_deref()
            .and_then(|text| PresetState::parse_journal(text).ok())
            .map(Box::new)
            .unwrap_or_default(),
        // A broken marker cannot supply trustworthy images. Keep a readable public
        // journal available to the trader, and leave the profile untouched.
        None => match PresetState::load() {
            moon_core::config::presets::LoadResult::Loaded(state) => state,
            _ => Box::default(),
        },
    };
    presets.library = match stage.and_then(|s| s.library.as_ref()) {
        Some(image) => image
            .original
            .as_deref()
            .and_then(|text| Library::parse(text).ok())
            .map(|decoded| decoded.library)
            .unwrap_or_default(),
        None => Library::load(&paths::blocks_path()),
    }
    .into();
    for path in [
        paths::presets_state_path(),
        paths::blocks_path(),
        paths::charts_path(),
        paths::chart_hosts_path(),
    ] {
        preserve_unreadable_config(&path);
    }
    let mut catalogue = PresetState::default();
    catalogue.load_users(&paths::user_presets_dir());
    if let Some(definition) = stage.and_then(|s| s.definition.as_ref())
        && let Ok(next) = parse_local_preset(&definition.body)
        && let Ok(path) = user::file(&paths::user_presets_dir(), &next.id)
    {
        preserve_unreadable_config(&path);
        catalogue.users.retain(|p| p.id != next.id);
        catalogue.user_formats.remove(&next.id.0);
        if let Some(text) = &definition.original
            && let Ok(previous) = parse_local_preset(text)
            && previous.id == next.id
        {
            catalogue.users.push(previous);
            catalogue.users.sort_by(|a, b| a.id.0.cmp(&b.id.0));
        }
    }
    presets.users = catalogue.users;
    presets.user_formats = catalogue.user_formats;
    let charts = chart_persist::load_with_predecessors(
        stage
            .and_then(|s| s.charts.as_ref())
            .map(|i| i.original.as_deref().unwrap_or_default()),
        stage
            .and_then(|s| s.hosts.as_ref())
            .map(|i| i.original.as_deref().unwrap_or_default()),
    );
    let desktop = stage.and_then(Stage::predecessor);
    ReadOnlyProfile {
        presets,
        charts,
        desktop,
    }
}

/// Resolve the marker before the first profile read. A failed cleanup alone cannot turn
/// an already installed save into a rollback or conceal it from the owner.
fn startup_with(undo: impl FnMut(Step) -> Result<()>) -> Option<ReadOnlyProfile> {
    let stage = match pending() {
        Ok(Some(stage)) => stage,
        Ok(None) => return None,
        Err(error) => {
            log::warn!("unreadable preset transaction: {error:#}");
            return Some(read_only(None));
        }
    };
    if let Err(error) = stage.settle(undo) {
        log::warn!("preset recovery pending: {error:#}");
        let Ok(files) = stage.files() else {
            return Some(read_only(None));
        };
        if Stage::complete(&files).is_ok_and(|done| done) {
            return None;
        }
        return Some(read_only(Some(&stage)));
    }
    None
}

/// An unresolved rollback is retried at the next start, before any file in the set is sealed.
pub(crate) fn startup() -> Option<ReadOnlyProfile> {
    startup_with(|_| Ok(()))
}

#[cfg(test)]
mod tests;
