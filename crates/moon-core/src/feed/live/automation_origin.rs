//! When the station automation's connection proof is minted, kept and withdrawn.
//!
//! Station automation binds a preview to the exact connection, process and market it ran on
//! (`crate::automation::ConnectionOrigin`), and vouches for a strategy's "active" / "stopped" only
//! with a runtime packet seen on that same connection. This module decides when the feed holds
//! such a proof. It runs on a station only: the terminal never previews automation actions, so its
//! feed mints nothing and its command paths never consult a proof.
//!
//! The lifecycle follows the feed's own restart model (`publish_gate::RestartIdentity`): the
//! client is kept across a restart on the same market, so the proof cannot be pinned once per
//! run. It is withdrawn on every boundary (link loss or resume, server restart, market switch, a
//! status that is not Ready) and on every `Event::IdentityUpdated`, then minted afresh from the
//! current snapshot at the first point after a lifecycle drain where the core is Ready, its
//! identity is confirmed and no restart is withheld. Minting after the lifecycle drain, never in
//! the domain drain that saw the confirmation, matters: MoonProto can publish a restarted
//! process's identity just before the feed drains that `ServerRestart`, and a proof minted in
//! between would vouch for the departed process's retained orders.
//!
//! Generic over the proof type so the decisions are testable without a live client.

/// Which proofs changed, for the caller to publish: the connection proof to the client slot
/// (`SharedMoonClient::set_automation_origin`), the runtime proof as
/// `FeedMsg::StrategyRuntimeObserved`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Changed {
    /// The connection proof was minted or withdrawn.
    pub(super) origin: bool,
    /// The runtime proof was set or withdrawn.
    pub(super) runtime: bool,
}

/// The feed's station-automation proofs for one client run.
#[derive(Debug)]
pub(super) struct ProofLifecycle<O> {
    /// The connection proof minted from the current, confirmed identity.
    origin: Option<O>,
    /// The connection proof under which a native strategy runtime packet was accepted.
    runtime: Option<O>,
    /// A runtime packet arrived after the last boundary while no connection proof was held (before
    /// the first Ready, or while a refreshed identity waited for its mint); the next mint vouches
    /// for it.
    runtime_unbound: bool,
    /// The runtime proof was withdrawn only because the identity refreshed, not by a boundary:
    /// the process that sent the packet is still the one answering, so the next mint restores it.
    runtime_carry: bool,
    /// The MoonBot process now answering has sent a runtime packet on this client. Cleared only
    /// when another process answers (`server_restarted`, `retire`), not by a link blip, so a
    /// resume on the same process can vouch for what it already reported. Kept here rather than
    /// read from the feed's `RunStateSeen`, which a light station never sets (its event filter
    /// drops strategy events before that point).
    reported_by_process: bool,
    /// The core switched market. Nothing is minted again on this client; the respawn the switch
    /// requests replaces the whole run.
    retired: bool,
}

impl<O> Default for ProofLifecycle<O> {
    fn default() -> Self {
        Self {
            origin: None,
            runtime: None,
            runtime_unbound: false,
            runtime_carry: false,
            reported_by_process: false,
            retired: false,
        }
    }
}

impl<O: Clone> ProofLifecycle<O> {
    /// The connection proof currently held.
    pub(super) fn origin(&self) -> Option<&O> {
        self.origin.as_ref()
    }

    /// The runtime proof currently held.
    pub(super) fn runtime(&self) -> Option<&O> {
        self.runtime.as_ref()
    }

    /// A lifecycle boundary: the link dropped or resumed, a different process answers, or the
    /// market changed. Both proofs go, and no earlier runtime packet may vouch for the next one.
    pub(super) fn boundary(&mut self) -> Changed {
        self.runtime_unbound = false;
        self.runtime_carry = false;
        self.withdraw()
    }

    /// The link resumed on the same process (`Connected { fresh: false }` once init is done),
    /// after its boundary was drained.
    ///
    /// A resume repeats neither init nor the run-state resync, and the protocol has no request for
    /// run state, so the core may never send another runtime packet; the feed republishes the
    /// retained one instead. The same evidence vouches for the next mint here, under the same
    /// guard: only a runtime state THIS process already reported, never one a restarted core's
    /// predecessor left in the retained snapshot.
    ///
    /// Args:
    ///     retained: The retained snapshot still holds a runtime state.
    pub(super) fn resumed(&mut self, retained: bool) {
        self.runtime_unbound |= retained && self.reported_by_process && !self.retired;
    }

    /// The core switched market: a boundary after which this run never mints again.
    pub(super) fn retire(&mut self) -> Changed {
        self.retired = true;
        self.server_restarted()
    }

    /// A different MoonBot process answers (`LifecycleEvent::ServerRestart`): a boundary after
    /// which nothing the predecessor reported, retained by the library, may vouch again.
    pub(super) fn server_restarted(&mut self) -> Changed {
        self.reported_by_process = false;
        self.boundary()
    }

    /// The status left Ready. Both proofs go; a runtime packet already seen during init is kept
    /// for the first mint, since init steps are not Ready and are not boundaries either.
    pub(super) fn not_ready(&mut self) -> Changed {
        self.runtime_carry = false;
        self.withdraw()
    }

    /// `Event::IdentityUpdated` was drained, confirming or invalidating the identity. The proof
    /// no longer matches a refreshed identity, so it goes; a runtime proof is carried to the next
    /// mint unless a boundary intervenes.
    pub(super) fn identity_updated(&mut self) -> Changed {
        self.runtime_carry |= self.runtime.is_some();
        self.withdraw()
    }

    /// The post-lifecycle check of one feed pass: drop a proof that stopped matching, or mint
    /// one when none is held.
    ///
    /// A dropped proof is not re-minted in the same call, so a change the feed has not drained
    /// yet (a restart's lifecycle event) gets one more pass to arrive first.
    ///
    /// Args:
    ///     eligible: The core is Ready and no restart's identity is withheld.
    ///     stale: Whether a held proof no longer matches the live client.
    ///     capture: Mint a proof from the current snapshot; `None` when the core has no exchange
    ///         code or no confirmed identity.
    pub(super) fn refresh(
        &mut self,
        eligible: bool,
        stale: impl FnOnce(&O) -> bool,
        capture: impl FnOnce() -> Option<O>,
    ) -> Changed {
        if let Some(origin) = &self.origin {
            if stale(origin) {
                return self.identity_updated();
            }
            return Changed::default();
        }
        if self.retired || !eligible {
            return Changed::default();
        }
        let Some(origin) = capture() else {
            return Changed::default();
        };
        let runtime =
            std::mem::take(&mut self.runtime_unbound) | std::mem::take(&mut self.runtime_carry);
        if runtime {
            self.runtime = Some(origin.clone());
        }
        self.origin = Some(origin);
        Changed {
            origin: true,
            runtime,
        }
    }

    /// A native strategy runtime packet was drained.
    ///
    /// Args:
    ///     boundary_pass: This feed pass also drained a lifecycle boundary. Lifecycle and domain
    ///         events travel on separate queues, so a packet drained in such a pass may predate
    ///         the boundary and is not evidence about the connection after it.
    ///     current: Whether the held proof still matches the live client.
    pub(super) fn runtime_packet(
        &mut self,
        boundary_pass: bool,
        current: impl FnOnce(&O) -> bool,
    ) -> Changed {
        if boundary_pass || self.retired {
            return Changed::default();
        }
        self.reported_by_process = true;
        match &self.origin {
            Some(origin) if current(origin) => {
                self.runtime = Some(origin.clone());
                Changed {
                    origin: false,
                    runtime: true,
                }
            }
            Some(_) => Changed::default(),
            None => {
                self.runtime_unbound = true;
                Changed::default()
            }
        }
    }

    /// Withdraw both proofs and report which of them were held.
    fn withdraw(&mut self) -> Changed {
        Changed {
            origin: self.origin.take().is_some(),
            runtime: self.runtime.take().is_some(),
        }
    }
}

#[cfg(test)]
mod tests;
