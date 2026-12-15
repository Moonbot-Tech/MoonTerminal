use std::collections::HashSet;

use super::super::conn_sig;
use super::dialed;
use crate::config::{KeyChange, Secret, ServerConfig};

/// A server whose confirmed key is `old`, under the given change.
fn server(change: Option<KeyChange>) -> ServerConfig {
    ServerConfig {
        id: 1,
        uid: 1,
        key: Secret::new("old"),
        key_change: change,
        ..toml::from_str("id = 0").unwrap()
    }
}

/// The replacement is dialed by default — a restarted terminal tries it first — and the confirmed
/// key when asked to. With no replacement stored there is only one key to dial.
#[test]
fn the_replacement_is_dialed_unless_the_confirmed_key_is_asked_for() {
    let nobody = HashSet::new();
    let core = HashSet::from([1]);
    let changing = server(Some(KeyChange::Replacement(Secret::new("new"))));
    assert_eq!(dialed(&changing, &nobody).key.expose(), "new");
    assert_eq!(dialed(&changing, &core).key.expose(), "old");
    for single in [server(None), server(Some(KeyChange::Asked))] {
        assert_eq!(dialed(&single, &nobody).key.expose(), "old");
    }
}

/// Storing the outcome must not drop the connection that proved it: the feed restarts on a moved
/// signature, and the confirmed row dials exactly what was dialed before.
#[test]
fn storing_the_outcome_keeps_the_proving_connection() {
    let nobody = HashSet::new();
    let trying = server(Some(KeyChange::Replacement(Secret::new("new"))));
    let mut confirmed = server(None);
    confirmed.key = Secret::new("new");
    assert_eq!(
        conn_sig(&dialed(&trying, &nobody)),
        conn_sig(&dialed(&confirmed, &nobody))
    );
    let kept = server(None);
    assert_eq!(
        conn_sig(&dialed(&trying, &HashSet::from([1]))),
        conn_sig(&dialed(&kept, &nobody))
    );
}
