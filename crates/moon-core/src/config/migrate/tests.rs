//! Legacy-config constructor regressions.

use super::servers::{TotalMode, WorkspaceMembership};
use super::{FeedFlags, ServerConfig, config_from_legacy_enc, config_from_legacy_toml};

/// Regression target: removing group materialization from `config_from_legacy_enc` lets an older
/// encrypted config reach schema v17 without durable Size, TP, or SL state for its server group.
#[test]
fn encrypted_legacy_constructor_materializes_missing_server_groups() {
    let config = config_from_legacy_enc(
        br#"
            [[servers]]
            name = "alpha"
            key = "secret"
            group = "desk"
            market = "BTCUSDT"
        "#,
        None,
    )
    .expect("a valid decrypted legacy config must parse");

    assert_eq!(
        config.groups,
        vec![super::GroupConfig::new("desk")],
        "every migrated encrypted server group needs concrete local controls"
    );
}

/// Regression target: removing group materialization from `config_from_legacy_toml` persists the
/// oldest one-core migration without a `GroupConfig`, leaving its manual controls on fallbacks.
#[test]
fn plaintext_legacy_constructor_materializes_the_default_server_group() {
    let config = config_from_legacy_toml(
        r#"
            key = "secret"
            market = "ETHUSDT"
        "#,
        None,
    )
    .expect("a valid legacy plaintext config must parse");

    assert_eq!(
        config.groups,
        vec![super::GroupConfig::new(config.servers[0].group.clone())],
        "the oldest migration must own concrete controls for its server group"
    );
}

/// Assert every field of one core built by a legacy migration.
///
/// `identity` is the core's expected `(id, name, key, group, market, color)`: the parts a legacy
/// file supplies. Everything the old formats never stored is compared with a value written out
/// here. The exhaustive patterns make a new field a compile error until its migrated value is
/// decided.
fn assert_migrated_core(server: &ServerConfig, identity: (u64, &str, &str, &str, &str, [u8; 3])) {
    let ServerConfig {
        id,
        uid,
        name,
        active,
        feed,
        key,
        replacement_key,
        endpoint_override,
        endpoint_to_station,
        group,
        market,
        color,
        synthetic,
        chart_bundle,
        default_alert_strategy,
        own_trade_config,
        strat_slots,
        manual_strategy,
        trade,
        transport,
        workspace_membership,
        total_mode,
    } = server;
    assert_eq!(
        (
            *id,
            name.as_str(),
            key.expose(),
            group.as_str(),
            market.as_str(),
            *color
        ),
        identity
    );
    assert_eq!(uid, id, "a migrated core's uid starts equal to its id");
    assert!(*active, "a migrated core starts switched on");
    let FeedFlags {
        orders,
        detects,
        reports,
        balance,
        strategies,
        log,
        alerts,
        arb,
        log_delivery,
    } = feed;
    assert_eq!(
        [
            orders,
            detects,
            reports,
            balance,
            strategies,
            log,
            alerts,
            arb,
            log_delivery
        ],
        [&true; 9],
        "a migrated core subscribes to every feed"
    );
    assert!(replacement_key.is_none());
    assert_eq!(endpoint_override, "");
    assert!(!endpoint_to_station);
    assert!(!synthetic);
    assert_eq!(chart_bundle, "");
    assert_eq!(*default_alert_strategy, 0);
    assert!(!own_trade_config);
    assert!(strat_slots.is_none());
    assert!(manual_strategy.is_none());
    assert!(trade.is_none());
    assert!(transport.is_none(), "the key seeds it on the next merge");
    assert_eq!(*workspace_membership, WorkspaceMembership::Both);
    assert_eq!(*total_mode, TotalMode::Auto);
}

/// Mutation: number the cores from 0, give them all one id, or start one switched off or with a
/// transport of its own. The second core names nothing, so it also pins the format's own defaults.
#[test]
fn encrypted_legacy_cores_are_numbered_from_one_with_fresh_settings() {
    let config = config_from_legacy_enc(
        br#"
            [[servers]]
            name = "alpha"
            key = "secret"
            group = "desk"
            market = "ETHUSDT"
            color = [1, 2, 3]

            [[servers]]
        "#,
        None,
    )
    .expect("a valid decrypted legacy config must parse");

    assert_eq!(config.servers.len(), 2);
    assert_migrated_core(
        &config.servers[0],
        (1, "alpha", "secret", "desk", "ETHUSDT", [1, 2, 3]),
    );
    assert_migrated_core(
        &config.servers[1],
        (2, "", "", "default", "BTCUSDT", [0xff, 0xb3, 0x47]),
    );
}

/// Mutation: drop the fallback for an absent market, or carry the empty string into the config.
#[test]
fn plaintext_legacy_core_is_the_default_one_with_fresh_settings() {
    for (text, market) in [
        ("key = \"secret\"\nmarket = \"ETHUSDT\"", "ETHUSDT"),
        ("key = \"secret\"", "BTCUSDT"),
    ] {
        let config = config_from_legacy_toml(text, None)
            .expect("a valid legacy plaintext config must parse");
        assert_eq!(config.servers.len(), 1);
        assert_migrated_core(
            &config.servers[0],
            (
                1,
                "default",
                "secret",
                "default",
                market,
                [0xff, 0xb3, 0x47],
            ),
        );
    }
}
