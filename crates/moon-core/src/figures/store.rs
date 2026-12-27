//! The figure store and its `figures.json` persistence.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};

use serde::{Deserialize, Serialize};

use crate::config::{paths, write_file_atomic};
use crate::feed::ChartAlertUpdate;
use crate::session::CoreId;

use super::{AlertState, DEFAULT_FILL_ALPHA, Figure};

/// Separate independent terminals even if both draw their fifth line at the same instant.
pub(super) fn new_alert_uid() -> u64 {
    RandomState::new().hash_one(()).max(1)
}

/// Figure-set key identifying the chart for a specific core and market. A figure always belongs
/// to the core it was drawn on; [`Figure::shared`] only widens who SEES it.
pub type FigureKey = (CoreId, String);

/// Store for all chart figures and their persistence. It lives in the UI backend; interactive
/// edits go through store methods that increment `rev` to gate redraws and set `dirty` for a
/// debounced save by the coordination tick, like config and dock state.
#[derive(Debug, Default)]
pub struct FigureStore {
    /// All chart figures: persisted local figures (`from_server=false`) and server-managed
    /// Moonbot alerts (`from_server=true`). Both are selected, moved, and deleted identically.
    by_key: HashMap<FigureKey, Vec<Figure>>,
    /// Figures this build could not parse, kept VERBATIM and written back unchanged.
    ///
    /// A file written by a newer build can hold a tool this one has no arm for. Skipping such a
    /// figure on load is only half the promise: the next debounced save would rewrite the file
    /// without it and destroy the drawing for the build that CAN draw it. Keeping the raw JSON
    /// here is what makes "an unknown figure costs only itself" true across a save, not merely
    /// across a load.
    unknown: HashMap<FigureKey, Vec<serde_json::Value>>,
    next_id: u64,
    /// Incremented on every change so the chart data state knows to reload the set.
    rev: u64,
    /// Whether edits are awaiting a debounced save.
    pub dirty: bool,
}

/// Owned local drawings captured without serializing or touching the filesystem on the UI thread.
#[derive(Clone)]
pub struct FigureSnapshot {
    by_key: HashMap<FigureKey, Vec<Figure>>,
    unknown: HashMap<FigureKey, Vec<serde_json::Value>>,
}

impl FigureStore {
    pub fn rev(&self) -> u64 {
        self.rev
    }

    /// Figures OWNED by this chart: drawn on this core, plus this core's server alerts.
    pub fn figures(&self, core: CoreId, market: &str) -> &[Figure] {
        self.by_key
            .get(&(core, market.to_string()))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Figures VISIBLE on this chart: the ones it owns, plus figures shared by other cores on the
    /// same market.
    ///
    /// The shared half scans the key set instead of keeping an index: the store holds tens of
    /// entries, and an index would have to be rebuilt on every drag frame — `edit` hands out a
    /// `&mut Figure` and cannot know whether the closure touched `shared`.
    pub fn visible<'a>(
        &'a self,
        core: CoreId,
        market: &'a str,
    ) -> impl Iterator<Item = &'a Figure> + 'a {
        let shared = self
            .by_key
            .iter()
            .filter(move |((c, m), _)| *c != core && m == market)
            .flat_map(|(_, v)| v.iter())
            .filter(|f| f.shared);
        self.figures(core, market).iter().chain(shared)
    }

    /// Whether any figure is visible on this chart, without building the iterator's tail.
    pub fn has_visible(&self, core: CoreId, market: &str) -> bool {
        self.visible(core, market).next().is_some()
    }

    /// Whether this chart OWNS the figure, as opposed to merely seeing it because another core
    /// shares it onto this market. Callers say so before a destructive action: deleting a figure
    /// one only sees destroys another core's original.
    pub fn owns(&self, core: CoreId, market: &str, id: u64) -> bool {
        self.figures(core, market).iter().any(|f| f.id == id)
    }

    /// Whether this chart DREW the figure: in its own list AND not a server object.
    ///
    /// The delete-side question, which [`Self::owns`] alone does not answer: a `from_server` figure
    /// sits in the owning chart's list too, but it is Moonbot's own chart object — removing it
    /// fires `chart_alert_delete` at the core and destroys it for everyone, which is why
    /// [`Self::last_local`] filters the same flag before undo touches anything.
    pub fn is_local(&self, core: CoreId, market: &str, id: u64) -> bool {
        self.figures(core, market)
            .iter()
            .any(|f| f.id == id && !f.from_server)
    }

    /// The figure `id` as seen from this chart: the chart's own set first, then a figure another
    /// core shares onto the same market.
    ///
    /// Editing a shared figure edits the ORIGINAL, which is what makes an edit on one core's chart
    /// show up on every other core's. Resolving straight to the figure — rather than to a key the
    /// caller then looks up again — keeps a drag frame at one hash lookup.
    fn find_mut(&mut self, core: CoreId, market: &str, id: u64) -> Option<&mut Figure> {
        let own = (core, market.to_string());
        // Two passes over disjoint halves, because a borrow taken in the first would outlive it.
        if self
            .by_key
            .get(&own)
            .is_some_and(|v| v.iter().any(|f| f.id == id))
        {
            return self.by_key.get_mut(&own)?.iter_mut().find(|f| f.id == id);
        }
        self.by_key
            .iter_mut()
            .filter(|((c, m), _)| *c != core && m == market)
            .find_map(|(_, v)| v.iter_mut().find(|f| f.id == id && f.shared))
    }

    /// The protocol has no snapshot terminator. Only an explicit removal can
    /// disarm a local alert. Never infer absence from an unrelated upsert.
    pub fn apply_alert(&mut self, core: CoreId, update: ChartAlertUpdate) {
        match update {
            ChartAlertUpdate::Reset => {
                self.by_key.retain(|(owner, _), list| {
                    if *owner == core {
                        list.retain(|f| !f.from_server);
                        for f in list.iter_mut() {
                            f.alert_state = AlertState::Unconfirmed;
                        }
                    }
                    !list.is_empty()
                });
            }
            ChartAlertUpdate::Deleted { market, obj_uid } => {
                let key = (core, market);
                let Some(list) = self.by_key.get_mut(&key) else {
                    return;
                };
                let Some(index) = list.iter().position(|f| f.obj_uid() == obj_uid) else {
                    return;
                };
                if list[index].from_server {
                    list.remove(index);
                    if list.is_empty() {
                        self.by_key.remove(&key);
                    }
                } else {
                    let f = &mut list[index];
                    self.dirty |= f.alert;
                    f.alert = false;
                    f.alert_state = AlertState::Unconfirmed;
                }
            }
            ChartAlertUpdate::Upserted(row) => {
                let Some(alert) = crate::alert_blob::decode(&row.blob) else {
                    return;
                };
                let list = self.by_key.entry((core, row.market)).or_default();
                let mut remote = Figure {
                    id: 0,
                    alert_uid: Some(row.obj_uid),
                    alert_state: AlertState::Confirmed,
                    fill: if alert.kind.tool().def().fills {
                        [
                            alert.color[0],
                            alert.color[1],
                            alert.color[2],
                            DEFAULT_FILL_ALPHA,
                        ]
                    } else {
                        [0; 4]
                    },
                    kind: alert.kind,
                    color: alert.color,
                    thickness: alert.thickness,
                    line_kind: alert.line_kind,
                    created_ms: alert.created_ms,
                    alert: true,
                    strategy_id: alert.strategy_id,
                    shared: false,
                    from_server: true,
                };
                if let Some(i) = list.iter().position(|f| f.obj_uid() == row.obj_uid) {
                    let f = &mut list[i];
                    if !f.shared
                        && f.tool() == remote.tool()
                        && (f.created_ms - remote.created_ms).abs() < 1.0
                    {
                        // A previous assignment can echo after a new one was sent,
                        // including an explicit switch to no strategy.
                        if f.alert_state == AlertState::Sent && f.strategy_id != remote.strategy_id
                        {
                            return;
                        }
                        if f.from_server {
                            remote.id = f.id;
                            *f = remote;
                        } else {
                            // An unchecked, unconfirmed drawing can have lost its tick
                            // in a partial snapshot saved by an earlier terminal.
                            let armed = f.alert || f.alert_state == AlertState::Unconfirmed;
                            self.dirty |= f.alert != armed || f.strategy_id != remote.strategy_id;
                            f.alert = armed;
                            f.strategy_id = remote.strategy_id;
                            f.alert_state = if f.same_geometry(&remote) {
                                AlertState::Confirmed
                            } else {
                                AlertState::DifferentGeometry
                            };
                        }
                        self.rev = self.rev.wrapping_add(1);
                        return;
                    }
                    // A legacy serial number belongs to a different object on the core.
                    // Keep the local handle so an open menu cannot target the stranger.
                    if f.from_server {
                        list.remove(i);
                    } else {
                        f.alert_uid = Some(new_alert_uid());
                        f.alert = false;
                        f.alert_state = AlertState::Unconfirmed;
                        self.dirty = true;
                    }
                }
                self.next_id += 1;
                remote.id = self.next_id;
                list.push(remote);
            }
        }
        self.rev = self.rev.wrapping_add(1);
    }

    /// Every READABLE figure in the store, as `(core, market, &Figure)` tuples.
    ///
    /// Readable excludes the [`Self::unknown`] set — figures written by a newer build that this one
    /// cannot parse. They are kept and written back verbatim, but there is no `Figure` to yield and
    /// nothing a list could usefully do with one.
    ///
    /// The Alerts panel lists the whole drawing layer — local figures and the core's own alerts
    /// side by side — and decides for itself which of them to show. It is deliberately not an
    /// "alerts only" iterator: a figure's `alert` flag is one of the columns the panel offers to
    /// filter and sort by, and the flag is what its checkbox WRITES, so a figure has to be listed
    /// before it can be armed.
    ///
    /// Each figure is yielded once, under the core that OWNS it — a figure shared onto other cores'
    /// charts is not repeated per viewer.
    pub fn all(&self) -> impl Iterator<Item = (CoreId, &str, &Figure)> + '_ {
        self.by_key
            .iter()
            .flat_map(|((c, m), v)| v.iter().map(move |f| (*c, m.as_str(), f)))
    }

    /// The figure as seen from this chart: its own set first, then a figure another core shares
    /// onto the same market. Spelled out rather than `visible(..).find(..)` because that iterator
    /// ties the market string's lifetime to the store's.
    pub fn get(&self, core: CoreId, market: &str, id: u64) -> Option<&Figure> {
        self.figures(core, market)
            .iter()
            .find(|f| f.id == id)
            .or_else(|| {
                self.by_key
                    .iter()
                    .filter(|((c, m), _)| *c != core && m == market)
                    .find_map(|(_, v)| v.iter().find(|f| f.id == id && f.shared))
            })
    }

    /// The newest figure this chart DREW, or `None` when it drew none.
    ///
    /// Local handles are allocated in drawing order, independently of the alert UID.
    /// Server-owned figures are excluded outright — an alert drawn in Moonbot is not something
    /// this terminal drew — and a figure another core merely SHARES onto this market is excluded
    /// by construction, because this reads the chart's own set and not [`Self::visible`].
    pub fn last_local(&self, core: CoreId, market: &str) -> Option<u64> {
        self.figures(core, market)
            .iter()
            .filter(|f| !f.from_server)
            .map(|f| f.id)
            .max()
    }

    /// Adds a LOCAL figure and returns its ID.
    pub fn add(&mut self, core: CoreId, market: &str, mut fig: Figure) -> u64 {
        self.next_id += 1;
        fig.id = self.next_id;
        fig.alert_uid = fig.tool().def().alertable.then(new_alert_uid);
        fig.from_server = false;
        let id = fig.id;
        self.by_key
            .entry((core, market.to_string()))
            .or_default()
            .push(fig);
        self.bump();
        id
    }

    /// Edits a figure in place while dragging a node or body. `edit` returns true if it changed
    /// anything. A figure shared by another core is found and edited in its owner's set.
    pub fn edit(
        &mut self,
        core: CoreId,
        market: &str,
        id: u64,
        edit: impl FnOnce(&mut Figure) -> bool,
    ) -> bool {
        let Some(fig) = self.find_mut(core, market, id) else {
            return false;
        };
        if edit(fig) {
            self.bump();
            true
        } else {
            false
        }
    }

    /// Shares a figure across every core on its market, or takes the sharing back.
    ///
    /// Refused for a figure that cannot be shared — an armed alert belongs to one core, and a
    /// server-owned figure is not ours to widen. Returns whether anything changed.
    pub fn set_shared(&mut self, core: CoreId, market: &str, id: u64, shared: bool) -> bool {
        self.edit(core, market, id, |f| {
            if f.shared == shared || (shared && !f.can_share()) {
                return false;
            }
            f.shared = shared;
            true
        })
    }

    pub fn remove(&mut self, core: CoreId, market: &str, id: u64) -> Option<Figure> {
        // The owning key, resolved the same way `find_mut` resolves the figure itself.
        let own = (core, market.to_string());
        let key = if self
            .by_key
            .get(&own)
            .is_some_and(|v| v.iter().any(|f| f.id == id))
        {
            own
        } else {
            self.by_key
                .iter()
                .find(|((c, m), v)| {
                    *c != core && m == market && v.iter().any(|f| f.id == id && f.shared)
                })
                .map(|(k, _)| k.clone())?
        };
        let list = self.by_key.get_mut(&key)?;
        let idx = list.iter().position(|f| f.id == id)?;
        let fig = list.remove(idx);
        if list.is_empty() {
            self.by_key.remove(&key);
        }
        self.bump();
        Some(fig)
    }

    fn bump(&mut self) {
        self.rev = self.rev.wrapping_add(1);
        self.dirty = true;
    }

    // Persistence

    /// Highest core uid this store still holds figures for.
    ///
    /// Feeds the durable uid high-water mark: figures are keyed by `(CoreId, market)`, so a
    /// reissued uid would surface a deleted core's figures on the new core — and any edit or
    /// alert toggle made there would then target the new core.
    pub fn max_core_uid(&self) -> Option<u64> {
        // Retained-but-unreadable figures pin the floor as much as readable ones: their core still
        // owns a drawing, and its uid must not be handed to a new core.
        self.by_key
            .keys()
            .chain(self.unknown.keys())
            .map(|(core, _)| *core)
            .max()
    }

    /// Load figures while protecting an unread original from later edits to the fallback store.
    pub fn load() -> Self {
        let path = paths::figures_path();
        match crate::config::read_config_text(&path, "figures.json") {
            Ok(Some(text)) => Self::parse_json(&text).unwrap_or_else(|error| {
                crate::config::preserve_unreadable_config(&path);
                log::warn!(
                    "figures.json parse failed ({error}); preserving the original until restart"
                );
                Self::default()
            }),
            Ok(None) | Err(_) => Self::default(),
        }
    }

    /// Parse standalone figure text without assigning it to any persistent file.
    pub fn from_json(text: &str) -> Self {
        Self::parse_json(text).unwrap_or_else(|error| {
            log::warn!("figures.json parse failed ({error}); using an empty in-memory store");
            Self::default()
        })
    }

    /// Parse store contents figure by figure, returning document errors to the persistence owner.
    ///
    /// The flat array format and unknown per-figure values remain compatible with older builds.
    fn parse_json(text: &str) -> Result<Self, serde_json::Error> {
        let mut store = Self::default();
        if text.trim().is_empty() {
            return Ok(store);
        }
        let entries: Vec<PersistEntry> = serde_json::from_str(text)?;
        for e in entries {
            let key = (e.core, e.market);
            let mut figures = Vec::with_capacity(e.figures.len());
            let mut unknown = Vec::new();
            for raw in e.figures {
                match serde_json::from_value::<Figure>(raw.clone()) {
                    Ok(mut f) => {
                        // An armed figure belongs to ONE core, so it cannot also be shared with
                        // all of them. The runtime guards cannot produce that pair; a hand-edited
                        // or foreign file can, and the alert is the half with a core to act on.
                        if f.alert && f.shared {
                            f.shared = false;
                        }
                        figures.push(f);
                    }
                    Err(err) => {
                        log::warn!(
                            "figures.json: фигуру ядра {} на {} читает только более новый билд ({err}) — сохраняю как есть",
                            key.0,
                            key.1
                        );
                        unknown.push(raw);
                    }
                }
            }
            if figures.is_empty() && unknown.is_empty() {
                continue;
            }
            // Ids of RETAINED figures count too: handing a new figure the id of one this build
            // cannot read would put two figures with one id in the file, and the build that reads
            // both could not tell them apart.
            let max_id = figures
                .iter()
                .map(|f| f.id)
                .chain(unknown.iter().filter_map(|v| v.get("id")?.as_u64()))
                .max()
                .unwrap_or(0);
            store.next_id = store.next_id.max(max_id);
            if !unknown.is_empty() {
                store.unknown.insert(key.clone(), unknown);
            }
            store.by_key.insert(key, figures);
        }
        Ok(store)
    }

    /// Save local figures, clearing dirty only after a successful write so transient failures retry.
    /// Server alerts remain core-managed and are not persisted.
    pub fn save(&mut self) {
        if self.snapshot().save() {
            self.dirty = false;
        }
    }

    /// Copy only persisted drawings; server alerts stay with the live core-owned collection.
    pub fn snapshot(&self) -> FigureSnapshot {
        FigureSnapshot {
            by_key: self
                .by_key
                .iter()
                .filter_map(|(key, figures)| {
                    let local: Vec<_> = figures
                        .iter()
                        .filter(|figure| !figure.from_server)
                        .cloned()
                        .collect();
                    (!local.is_empty()).then(|| (key.clone(), local))
                })
                .collect(),
            unknown: self.unknown.clone(),
        }
    }
}

impl FigureSnapshot {
    /// Serialize and atomically replace the captured drawings on the persistence worker.
    pub fn save(&self) -> bool {
        let result = serde_json::to_string_pretty(&self.to_persist())
            .map_err(anyhow::Error::from)
            .and_then(|text| {
                write_file_atomic(&paths::figures_path(), text.as_bytes(), "figures.json")
            });
        if let Err(error) = result {
            log::warn!("figures.json save failed: {error}");
            false
        } else {
            true
        }
    }

    /// Builds the persisted form: local figures only, one entry per chart, plus every figure this
    /// build could not read, written back exactly as it arrived.
    ///
    /// Keys are sorted so the file does not churn with the hash order on every save.
    fn to_persist(&self) -> Vec<PersistEntry> {
        let mut keys: Vec<&FigureKey> = self.by_key.keys().chain(self.unknown.keys()).collect();
        keys.sort_unstable();
        keys.dedup();
        keys.into_iter()
            .filter_map(|key| {
                let mut figures: Vec<serde_json::Value> = Vec::new();
                for f in self.by_key.get(key).into_iter().flatten() {
                    match serde_json::to_value(f) {
                        Ok(v) => figures.push(v),
                        Err(e) => log::warn!("figures.json: фигура {} не сериализуется: {e}", f.id),
                    }
                }
                figures.extend(self.unknown.get(key).into_iter().flatten().cloned());
                (!figures.is_empty()).then(|| PersistEntry {
                    core: key.0,
                    market: key.1.clone(),
                    figures,
                })
            })
            .collect()
    }
}

/// Flat serialization entry used because JSON cannot represent a `HashMap` with tuple keys.
///
/// Figures stay as raw values until they are parsed one by one, so an unknown figure type is
/// kept instead of failing the entry.
#[derive(Serialize, Deserialize)]
struct PersistEntry {
    core: CoreId,
    market: String,
    figures: Vec<serde_json::Value>,
}

#[cfg(test)]
mod tests;
