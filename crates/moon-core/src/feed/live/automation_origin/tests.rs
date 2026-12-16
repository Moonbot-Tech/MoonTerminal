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

/// Same-process resumes and new MoonBot processes both need fresh native evidence.
#[test]
fn resume_and_restart_requalify_only_from_the_new_clients_packets() {
    for boundary in [ProofLifecycle::boundary, ProofLifecycle::server_restarted] {
        let mut old = ProofLifecycle::default();
        mint(&mut old, 1);
        old.runtime_packet(false, |_| true);
        old.full_saved_snapshot(false, |_| true);
        old.schema_packet(true, false, |_| true);
        boundary(&mut old);
        // The two SDK queues do not order these packets against the boundary.
        assert_eq!(old.runtime_packet(true, |_| true), Changed::default());
        assert!(!old.full_saved_snapshot(true, |_| true));
        assert!(!old.schema_packet(true, true, |_| true));
        assert_eq!(
            (old.runtime(), old.saved(), old.schema()),
            (None, None, None)
        );

        let mut fresh = ProofLifecycle::default();
        assert!(!mint(&mut fresh, 2).runtime);
        assert_eq!(
            (fresh.runtime(), fresh.saved(), fresh.schema()),
            (None, None, None)
        );
        assert!(fresh.full_saved_snapshot(false, |origin| *origin == 2));
        assert!(fresh.schema_packet(true, false, |origin| *origin == 2));
        assert_eq!((fresh.saved(), fresh.schema()), (Some(&2), Some(&2)));
        assert_eq!(fresh.runtime(), None);
    }
}

/// Ready, runtime evidence and retained SDK rows cannot prove a new saved snapshot.
#[test]
fn full_saved_snapshot_proof_does_not_cross_restart_or_link_boundary() {
    let mut proofs = ProofLifecycle::default();
    assert!(!proofs.full_saved_snapshot(false, |_| unreachable!()));
    assert!(mint(&mut proofs, 1).origin);
    assert_eq!(proofs.saved(), Some(&1));
    proofs.server_restarted();
    assert!(!proofs.full_saved_snapshot(true, |_| unreachable!()));
    assert!(mint(&mut proofs, 2).origin);
    assert!(proofs.runtime_packet(false, |_| true).runtime);
    assert_eq!(proofs.saved(), None);
    assert!(!proofs.full_saved_snapshot(false, |_| false));
    assert!(proofs.full_saved_snapshot(false, |_| true));
    assert_eq!(proofs.saved(), Some(&2));
    proofs.boundary();
    assert!(!mint(&mut proofs, 3).runtime);
    assert_eq!(proofs.saved(), None);
}

#[test]
fn a_retained_schema_cannot_qualify_offers_after_restart_or_parse_failure() {
    let mut lifecycle = ProofLifecycle::<u8>::default();
    assert!(!lifecycle.schema_packet(true, false, |_| true));
    lifecycle.refresh(true, |_| false, || Some(1));
    assert_eq!(lifecycle.schema(), Some(&1));
    lifecycle.server_restarted();
    assert!(!lifecycle.schema_packet(true, true, |_| true));
    lifecycle.refresh(true, |_| false, || Some(2));
    assert_eq!(lifecycle.schema(), None);
    assert!(lifecycle.schema_packet(true, false, |origin| *origin == 2));
    assert_eq!(lifecycle.schema(), Some(&2));
    assert!(lifecycle.schema_packet(false, false, |_| true));
    assert_eq!(lifecycle.schema(), None);
}

#[test]
fn explicit_saved_snapshot_request_requires_a_compatible_build() {
    let supports = super::supports_saved_snapshot_request;
    assert!(supports(772, Some("L7")));
    assert!(supports(772, Some("L10")));
    assert!(supports(774, None));
    for (version, suffix) in [
        (771, Some("L10")),
        (772, Some("L6")),
        (772, None),
        (772, Some("L?")),
    ] {
        assert!(!supports(version, suffix));
    }
}

#[test]
fn a_full_push_while_a_saved_pull_is_pending_cannot_admit_an_edit() {
    let mut pull = super::SavedSnapshotPull::Idle;
    pull.attempted(Some(11));
    let mut proofs = ProofLifecycle::default();
    mint(&mut proofs, 2);
    for (full, reply) in [(true, None), (false, Some(99)), (false, Some(11))] {
        if pull.full_observed(full, |ticket| reply == Some(*ticket)) {
            assert!(proofs.full_saved_snapshot(false, |origin| *origin == 2));
        }
        assert_eq!(proofs.saved().is_some(), reply == Some(11));
    }
    let mut no_full = super::SavedSnapshotPull::Idle;
    no_full.attempted(Some(13));
    assert!(!no_full.full_observed(false, |ticket| *ticket == 13));
    assert!(no_full.full_observed(true, |_| unreachable!()));
}

/// A kept client with AI access off, after its core initialized and reported everything.
fn connected_with_access_off() -> ProofLifecycle<u32> {
    let mut proofs = ProofLifecycle::for_kept_client();
    for changed in [
        proofs.runtime_packet(false, |_| unreachable!()),
        proofs.not_ready(),
    ] {
        assert_eq!(changed, Changed::default());
    }
    assert!(!proofs.full_saved_snapshot(false, |_| unreachable!()));
    assert!(!proofs.schema_packet(true, false, |_| unreachable!()));
    proofs
}

/// With AI access off no pass reads the client, mints or publishes anything, whatever the core
/// sends or the link does. Every `Changed` that is not the default becomes a feed message.
#[test]
fn access_off_does_no_work_and_publishes_nothing() {
    let mut proofs = connected_with_access_off();
    let reads = std::cell::Cell::new(0);
    for step in 0..1_000 {
        let changed = proofs.pass(
            false,
            true,
            |_| {
                reads.set(reads.get() + 1);
                false
            },
            || {
                reads.set(reads.get() + 1);
                Some(1)
            },
        );
        assert_eq!(changed, Changed::default());
        let changed = match step % 4 {
            0 => proofs.runtime_packet(false, |_| unreachable!()),
            1 => proofs.boundary(),
            2 => proofs.server_restarted(),
            _ => proofs.not_ready(),
        };
        assert_eq!(changed, Changed::default());
        assert!(!proofs.full_saved_snapshot(false, |_| unreachable!()));
        assert!(!proofs.schema_packet(step % 2 == 0, false, |_| unreachable!()));
    }
    assert_eq!(reads.get(), 0);
}

/// Switching access on qualifies what the live connection already brought, with no reconnect;
/// switching it off withdraws every proof once, and on again brings them back.
#[test]
fn the_access_switch_moves_the_proofs_of_a_connected_core() {
    let mut proofs = connected_with_access_off();
    let both = Changed {
        origin: true,
        runtime: true,
    };
    for id in [1, 2] {
        assert_eq!(proofs.pass(true, true, |_| false, || Some(id)), both);
        assert_eq!(
            (proofs.runtime(), proofs.saved(), proofs.schema()),
            (Some(&id), Some(&id), Some(&id))
        );
        assert_eq!(proofs.pass(false, true, |_| false, || None), both);
        assert_eq!(
            (proofs.origin(), proofs.runtime(), proofs.saved()),
            (None, None, None)
        );
        assert_eq!(
            proofs.pass(false, true, |_| false, || None),
            Changed::default()
        );
    }
    // A link lost while the switch was off takes the remembered packets with it.
    proofs.boundary();
    let minted = proofs.pass(true, true, |_| false, || Some(3));
    assert!(minted.origin && !minted.runtime);
    assert_eq!((proofs.runtime(), proofs.saved()), (None, None));
}

/// The terminal keeps its client, and the SDK does not ask for the schema on a resume: a link
/// blip on the same process must not cost the schema for the rest of the session. Another process
/// has to send its own, and one drained with the restart may still be the departed one's.
#[test]
fn a_kept_client_keeps_the_schema_of_the_process_that_sent_it() {
    let mut proofs = connected_with_access_off();
    mint(&mut proofs, 1);
    proofs.boundary();
    assert_eq!(proofs.schema(), None);
    assert!(!mint(&mut proofs, 2).runtime);
    assert_eq!((proofs.schema(), proofs.saved()), (Some(&2), None));
    assert!(proofs.runtime_packet(false, |_| true).runtime);
    assert!(proofs.full_saved_snapshot(false, |_| true));

    proofs.server_restarted();
    mint(&mut proofs, 3);
    assert_eq!(proofs.schema(), None);
    assert!(!proofs.schema_packet(true, true, |_| true));
    assert_eq!(proofs.schema(), None);
    assert!(proofs.schema_packet(true, false, |_| true));
    assert_eq!(proofs.schema(), Some(&3));
}

/// Packets the SDK buffered across an interrupted initialization may be drained a pass before the
/// Ready that releases them. They prove no run state or saved list, and no schema either once the
/// interruption was a restart.
#[test]
fn an_interrupted_initialization_qualifies_only_the_same_process_schema() {
    for restarted in [false, true] {
        let mut proofs = ProofLifecycle::<u32>::for_kept_client();
        if restarted {
            proofs.server_restarted();
        } else {
            proofs.boundary();
        }
        proofs.runtime_packet(false, |_| unreachable!());
        proofs.full_saved_snapshot(false, |_| unreachable!());
        proofs.schema_packet(true, false, |_| unreachable!());
        proofs.interrupted_init();
        assert!(!mint(&mut proofs, 1).runtime);
        assert_eq!(proofs.saved(), None);
        assert_eq!(proofs.schema().is_some(), !restarted);
    }
}
