use super::{Changed, ProofLifecycle};

/// Mint proof `id` through `refresh` on an eligible core with no stale proof held.
fn mint(proofs: &mut ProofLifecycle<u32>, id: u32) -> Changed {
    proofs.refresh(true, |_| false, || Some(id))
}

/// A same-market restart keeps the client: the proof must be minted again from the confirmed
/// identity, not pinned to the first one of the run.
#[test]
fn a_confirmed_restart_mints_a_new_proof_on_the_kept_client() {
    let mut proofs = ProofLifecycle::default();
    assert!(mint(&mut proofs, 1).origin);
    assert_eq!(proofs.origin(), Some(&1));
    // ServerRestart, then the confirmation in a later domain drain.
    assert!(proofs.boundary().origin);
    assert_eq!(proofs.identity_updated(), Changed::default());
    assert!(mint(&mut proofs, 2).origin);
    assert_eq!(proofs.origin(), Some(&2));
}

/// The restart's identity refresh can be drained before its `ServerRestart`: the proof minted in
/// the pass after the refresh is withdrawn by the boundary that follows, and the runtime packet
/// of the departed process is never carried across it.
#[test]
fn a_boundary_after_the_refresh_drops_the_carried_runtime() {
    let mut proofs = ProofLifecycle::default();
    mint(&mut proofs, 1);
    assert!(proofs.runtime_packet(false, |_| true).runtime);
    proofs.identity_updated();
    proofs.boundary();
    let minted = mint(&mut proofs, 2);
    assert!(minted.origin);
    assert!(!minted.runtime);
    assert_eq!(proofs.runtime(), None);
}

/// An identity refresh on the same process keeps the runtime evidence for the next proof.
#[test]
fn an_identity_refresh_without_a_boundary_carries_the_runtime_proof() {
    let mut proofs = ProofLifecycle::default();
    mint(&mut proofs, 1);
    proofs.runtime_packet(false, |_| true);
    let withdrawn = proofs.identity_updated();
    assert_eq!(
        withdrawn,
        Changed {
            origin: true,
            runtime: true
        }
    );
    assert!(mint(&mut proofs, 2).runtime);
    assert_eq!(proofs.runtime(), Some(&2));
}

/// A runtime packet seen during init, before the first Ready, vouches for the first proof; one
/// drained in the same pass as a boundary does not.
#[test]
fn runtime_packets_count_only_outside_boundary_passes() {
    let mut proofs = ProofLifecycle::default();
    proofs.runtime_packet(false, |_| true);
    proofs.not_ready();
    assert!(mint(&mut proofs, 1).runtime);

    let mut proofs = ProofLifecycle::default();
    proofs.boundary();
    proofs.runtime_packet(true, |_| true);
    assert!(!mint(&mut proofs, 1).runtime);
    assert!(!proofs.runtime_packet(true, |_| true).runtime);
    assert!(proofs.runtime_packet(false, |_| true).runtime);
    assert!(!proofs.runtime_packet(false, |_| false).runtime);
}

/// Nothing is minted while the core is not eligible, after a market switch, or for a core whose
/// identity yields no proof (no exchange code).
#[test]
fn no_proof_without_eligibility_market_or_identity() {
    let mut proofs = ProofLifecycle::<u32>::default();
    assert!(!proofs.refresh(false, |_| false, || Some(1)).origin);
    assert!(!proofs.refresh(true, |_| false, || None).origin);
    mint(&mut proofs, 1);
    assert!(proofs.retire().origin);
    assert!(!mint(&mut proofs, 2).origin);
    assert_eq!(proofs.origin(), None);
}

/// A proof that stops matching is dropped and only re-minted on the next pass.
#[test]
fn a_stale_proof_is_dropped_before_a_new_one_is_minted() {
    let mut proofs = ProofLifecycle::default();
    mint(&mut proofs, 1);
    let dropped = proofs.refresh(true, |_| true, || Some(2));
    assert!(dropped.origin);
    assert_eq!(proofs.origin(), None);
    assert!(mint(&mut proofs, 2).origin);
    assert_eq!(proofs.origin(), Some(&2));
}

/// A link resume on the same process repeats no runtime packet: the runtime it already reported
/// vouches for the next proof, as the feed's retained run-state republish does.
#[test]
fn a_resume_on_the_same_process_re_mints_the_runtime_proof_without_a_packet() {
    let mut proofs = ProofLifecycle::default();
    mint(&mut proofs, 1);
    proofs.runtime_packet(false, |_| true);
    proofs.boundary();
    proofs.resumed(true);
    let minted = mint(&mut proofs, 2);
    assert!(minted.runtime);
    assert_eq!(proofs.runtime(), Some(&2));
    // Nothing retained, nothing to vouch for.
    proofs.boundary();
    proofs.resumed(false);
    assert!(!mint(&mut proofs, 3).runtime);
}

/// After a server restart the retained runtime belongs to the departed process, so a resume
/// cannot vouch for it even though the library still holds it; only a packet from the new process
/// can, and then a later resume vouches for that one.
#[test]
fn a_resume_after_a_restart_keeps_the_predecessors_runtime_out() {
    let mut proofs = ProofLifecycle::default();
    mint(&mut proofs, 1);
    proofs.runtime_packet(false, |_| true);
    proofs.server_restarted();
    proofs.boundary();
    proofs.resumed(true);
    assert!(!mint(&mut proofs, 2).runtime);
    assert_eq!(proofs.runtime(), None);
    assert!(proofs.runtime_packet(false, |_| true).runtime);
    proofs.boundary();
    proofs.resumed(true);
    assert!(mint(&mut proofs, 3).runtime);
}

/// A packet drained in a boundary pass may predate the restart, so it does not count as the new
/// process having reported.
#[test]
fn a_packet_in_the_restart_pass_does_not_count_as_reported() {
    let mut proofs = ProofLifecycle::<u32>::default();
    proofs.server_restarted();
    proofs.runtime_packet(true, |_| true);
    proofs.resumed(true);
    assert!(!mint(&mut proofs, 1).runtime);
}
