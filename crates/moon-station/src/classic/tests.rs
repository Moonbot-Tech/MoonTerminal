use super::*;

/// The host must reject an invalid launch before touching the user profile or starting any feed.
#[test]
fn reject_invalid_bootstrap_before_station_start() {
    let mut launch = Launch {
        key: "invalid".into(),
        scopes: vec![Scope::Trading],
        account: "a".repeat(64),
        app: String::new(),
    };
    assert!(
        settings(&mut launch)
            .err()
            .unwrap()
            .to_string()
            .contains("read access")
    );
    launch.scopes.push(Scope::Read);
    launch.account = "../outside".into();
    assert!(
        settings(&mut launch)
            .err()
            .unwrap()
            .to_string()
            .contains("partition")
    );
    launch.account = "1".repeat(64);
    assert!(
        settings(&mut launch)
            .err()
            .unwrap()
            .to_string()
            .contains("key")
    );
}

/// The Classic channel must never alias the terminal for the same user.
#[test]
fn endpoints_are_private_to_classic_and_the_user() {
    let alice = program(&Peer::Windows("alice".into())).unwrap().endpoint;
    assert_ne!(alice, paths::local_ai_endpoint("alice"));
    assert_ne!(
        alice,
        program(&Peer::Windows("bob".into())).unwrap().endpoint
    );
    assert!(program(&Peer::Unix(1)).is_err());
}
