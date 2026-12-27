//! Local strategy-edit origin tracking.

/// A recent submission on this ID suggests local authorship when its version arrives.
pub(in crate::feed::live) struct LocalStratEdits {
    ids: std::collections::HashMap<u64, std::time::Instant>,
}

const LOCAL_EDIT_TTL: std::time::Duration = std::time::Duration::from_secs(30);

impl LocalStratEdits {
    pub(in crate::feed::live) fn new() -> Self {
        Self {
            ids: std::collections::HashMap::new(),
        }
    }

    pub(super) fn mark(&mut self, id: u64) {
        self.ids.insert(id, std::time::Instant::now());
    }

    pub(in crate::feed::live) fn is_local(&self, id: u64) -> bool {
        self.ids
            .get(&id)
            .is_some_and(|t| t.elapsed() < LOCAL_EDIT_TTL)
    }

    pub(in crate::feed::live) fn prune(&mut self) {
        self.ids.retain(|_, t| t.elapsed() < LOCAL_EDIT_TTL);
    }
}
