//! The session owner behind a local transport, played by a test in the host's crate: the host
//! drives its real socket, the test decides when and how each queued call is answered.

use std::future::Future;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use anyhow::Result;
use moon_core::station_api::mcp::Scope;
use serde_json::Value;

use super::{
    ActionIdentity, Call, LocalAccess, LocalClient, OwnerReply, Shared, auth, local_fixture,
};

/// Read access to the one `core`, for the user `identity` names.
pub fn read_access(core: u64, identity: ActionIdentity) -> Arc<dyn LocalAccess> {
    local_fixture::read_access(core, identity)
}

/// The receiving end of the local queue, with no sessions behind it.
pub struct HeldOwner {
    shared: Arc<Shared>,
    calls: mpsc::Receiver<Call>,
}

impl HeldOwner {
    /// A queue of its own, as a host without `[mcp]` has.
    pub fn start() -> Self {
        let (shared, calls) =
            Shared::channel(String::new(), auth::Auth::inactive(), Default::default());
        Self { shared, calls }
    }

    /// The client a host hands its local transport.
    pub fn client(&self) -> LocalClient {
        LocalClient(self.shared.clone())
    }

    /// The next queued call, or a panic once `limit` passes without one.
    pub fn next(&self, limit: Duration) -> HeldCall {
        HeldCall {
            call: self.calls.recv_timeout(limit).expect("a queued call"),
            shared: self.shared.clone(),
        }
    }

    /// Whether nothing is queued.
    pub fn is_idle(&self) -> bool {
        self.calls.try_recv().is_err()
    }
}

/// One call waiting for its answer. Each way to answer says whether the caller still listens.
pub struct HeldCall {
    call: Call,
    shared: Arc<Shared>,
}

impl HeldCall {
    /// The tool asked for.
    pub fn name(&self) -> &str {
        &self.call.name
    }

    /// Its arguments, as the dispatch admitted them.
    pub fn arguments(&self) -> &Value {
        &self.call.arguments
    }

    /// The caller's live access, asked as a tool asks it.
    pub fn check(&self, scope: Scope, cores: &[u64]) -> Result<()> {
        self.call.who.check(&self.shared, scope, cores)
    }

    /// Answer now, about `core`.
    pub fn answer(self, core: u64, value: Value) -> bool {
        self.reply(Ok(OwnerReply::for_core(core, value)))
    }

    /// Answer now with a failure.
    pub fn refuse(self, error: anyhow::Error) -> bool {
        self.reply(Err(error))
    }

    /// Hand off a read that completes on its own, about `core`.
    pub fn answer_later(
        self,
        core: u64,
        read: impl Future<Output = Result<Value>> + Send + 'static,
    ) -> bool {
        let result = self.call.runtime.spawn(read);
        self.reply(Ok(OwnerReply::ScopedRead {
            cores: vec![core],
            result,
        }))
    }

    fn reply(self, result: Result<OwnerReply>) -> bool {
        self.call.reply.send(result).is_ok()
    }
}
