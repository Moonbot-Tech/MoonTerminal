//! The local caller's journal of created orders: what a restarted host takes up again, and what a
//! read-only binding leaves alone.

use moon_core::station_api::mcp::{EntryFill, OrderEnd, OrderEndKind};

use super::*;

/// The binding of `peer` with `scopes` on core 1, over the journal at `path`, as a host opens it.
fn open(path: &std::path::Path, peer: &str, scopes: &[Scope]) -> Binding {
    let config = Config {
        peer: Peer::Windows(peer.into()),
        access: vec![CoreGrant {
            core: 1,
            scopes: scopes.to_vec(),
        }],
    };
    let journal = Journal::open(path.to_owned(), config.can_act()).unwrap();
    Binding {
        config,
        active: AtomicBool::new(true),
        audit: journal.map(Mutex::new),
    }
}

fn placement(operation: &str) -> AuditEntry {
    AuditEntry {
        at_ms: 1,
        grant_id: String::new(),
        action: "order_place".into(),
        cores: vec![1],
        outcome: "submitted".into(),
        operation: operation.into(),
        client_name: String::new(),
        subject: None,
        changes: Vec::new(),
        changes_omitted: 0,
        strategies: 0,
        order: None,
    }
}

fn resting() -> TracedOrder {
    TracedOrder {
        market: "0GUSDT".into(),
        short: false,
        uid: 442_416_365_379_930_293,
        entry_created_ms: Some(1_000),
        core_offset_secs: None,
        entry: None,
        end: None,
    }
}

fn cancelled() -> TracedOrder {
    TracedOrder {
        entry: Some(EntryFill {
            ordered_quantity: Some(129.0),
            bought_quantity: 0.0,
            seen_ms: 5,
        }),
        end: Some(OrderEnd {
            how: OrderEndKind::Cancelled,
            fill_resolved: true,
            seen_ms: 5,
        }),
        ..resting()
    }
}

/// Classic ends its host with every restart and every change of AI access. The next host takes up
/// the resting order, records its end, and any later host reads it, also with read access only.
#[test]
fn a_later_host_takes_up_a_resting_order_and_keeps_its_end() {
    let dir = std::env::temp_dir().join(format!("moon-local-journal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("audit.json");
    let act = [Scope::Read, Scope::Trading];

    #[cfg(target_os = "linux")]
    let _ = std::fs::DirBuilder::new().mode(0o700).create(&dir);
    let first = open(&path, "alice", &act);
    first.audit(placement("op")).unwrap();
    first.audit(placement("unmatched")).unwrap();
    assert_eq!(first.audit_order("op", &resting()).unwrap(), Kept::Saved);
    assert_eq!(first.audit_order("gone", &resting()).unwrap(), Kept::Gone);
    drop(first);

    // A reader takes the order up as well, but its end stays in the host's memory.
    let written = std::fs::read(&path).unwrap();
    let reader = open(&path, "alice", &[Scope::Read]);
    let open_ids = |binding: &Binding| -> Vec<String> {
        binding
            .open_orders()
            .into_iter()
            .map(|entry| entry.operation)
            .collect()
    };
    assert_eq!(open_ids(&reader), ["op"]);
    assert_eq!(
        reader.audit_order("op", &cancelled()).unwrap(),
        Kept::ReadOnly
    );
    assert_eq!(std::fs::read(&path).unwrap(), written);
    // Another user of the computer, or a revoked binding, takes up nothing.
    assert!(open_ids(&open(&path, "bob", &act)).is_empty());
    reader.active.store(false, Ordering::Release);
    assert!(open_ids(&reader).is_empty());

    let second = open(&path, "alice", &act);
    assert_eq!(open_ids(&second), ["op"]);
    assert_eq!(second.audit_order("op", &cancelled()).unwrap(), Kept::Saved);
    assert!(open_ids(&second).is_empty());
    drop(second);

    let third = open(&path, "alice", &[Scope::Read]);
    let receipt = third.operation_receipt("op").unwrap().unwrap();
    assert_eq!(receipt.order, Some(cancelled()));
    std::fs::remove_dir_all(dir).unwrap();
}
