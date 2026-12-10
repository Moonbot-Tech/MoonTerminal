//! Local strategy-edit origin tracking.

/// Tracks local strategy-command timestamps in a `HashMap` plus a wildcard so strat_db can
/// heuristically mark snapshot versions `origin=local`. The wildcard covers commands without a
/// known id (creation assigns the id inside `rebuild_sync`). The 30-second TTL can misclassify a
/// recent remote change as local or a delayed local echo as remote.
pub(in crate::feed::live) struct LocalStratEdits {
    ids: std::collections::HashMap<u64, std::time::Instant>,
    wildcard: Option<std::time::Instant>,
}

const LOCAL_EDIT_TTL: std::time::Duration = std::time::Duration::from_secs(30);

impl LocalStratEdits {
    pub(in crate::feed::live) fn new() -> Self {
        Self {
            ids: std::collections::HashMap::new(),
            wildcard: None,
        }
    }

    pub(super) fn mark(&mut self, id: u64) {
        self.ids.insert(id, std::time::Instant::now());
    }

    pub(super) fn mark_all(&mut self) {
        self.wildcard = Some(std::time::Instant::now());
    }

    /// Returns the 30-second local-origin heuristic for this id or the wildcard.
    pub(in crate::feed::live) fn is_local(&self, id: u64) -> bool {
        let fresh = |t: &std::time::Instant| t.elapsed() < LOCAL_EDIT_TTL;
        self.ids.get(&id).map(fresh).unwrap_or(false)
            || self.wildcard.as_ref().map(fresh).unwrap_or(false)
    }

    pub(in crate::feed::live) fn prune(&mut self) {
        self.ids.retain(|_, t| t.elapsed() < LOCAL_EDIT_TTL);
        if self
            .wildcard
            .map(|t| t.elapsed() >= LOCAL_EDIT_TTL)
            .unwrap_or(false)
        {
            self.wildcard = None;
        }
    }
}
