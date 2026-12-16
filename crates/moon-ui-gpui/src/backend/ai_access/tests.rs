//! What an AI client may do here, and where it finds the terminal.

use moon_ai::mcp::{Denied, LocalAccess};
use moon_core::config::{AppConfig, ServerConfig};
use moon_core::station_api::mcp::Scope;

use super::{Grant, Peer, endpoint};

/// A configuration of these cores, AI access switched on.
fn config(cores: &[u64]) -> AppConfig {
    let server = |&uid: &u64| ServerConfig {
        id: uid,
        uid,
        name: format!("core {uid}"),
        ..serde_json::from_str(r#"{"id":0}"#).expect("ServerConfig must deserialize from defaults")
    };
    let mut config = AppConfig::headless(cores.iter().map(server).collect());
    config.ai_access.enabled = true;
    config
}

fn readable(grant: &Grant) -> Vec<u64> {
    let access = grant.access(Scope::Read, &[]).unwrap_or_default();
    assert!(access.iter().all(|entry| entry.scopes == [Scope::Read]));
    access.iter().map(|entry| entry.core).collect()
}

/// Regression target: a write permission left in the settings file reaching a tool in a release
/// that has no way to grant one, or an excluded core being read.
#[test]
fn only_reading_is_granted_whatever_the_settings_say() {
    let mut config = config(&[1, 2, 3]);
    let every = vec![
        Scope::Read,
        Scope::Strategies,
        Scope::Trading,
        Scope::Settings,
    ];
    config.ai_access.set_scopes(1, every.clone());
    config.ai_access.set_scopes(2, Vec::new());
    let grant = Grant::new(&Peer::Unix(7), &config);
    assert_eq!(readable(&grant), [1, 3]);
    for scope in every {
        let allowed = scope == Scope::Read;
        assert_eq!(grant.access(scope, &[]).is_ok(), allowed, "{scope:?}");
        assert_eq!(grant.access(scope, &[1]).is_ok(), allowed, "{scope:?}");
    }
    let refusal = grant.access(Scope::Read, &[1, 2]).unwrap_err();
    assert!(refusal.is::<Denied>());
}

/// Regression target: rights that outlive a core, its exclusion or the switch, or that wait for a
/// restart.
#[test]
fn the_grant_follows_the_configured_cores_and_ends_with_the_switch() {
    let mut config = config(&[1, 2]);
    let grant = Grant::new(&Peer::Unix(7), &config);
    config.servers.remove(0);
    grant.follow(&config);
    assert_eq!(readable(&grant), [2]);
    assert!(grant.access(Scope::Read, &[1]).is_err());
    config.ai_access.set_scopes(2, Vec::new());
    grant.follow(&config);
    let refused = grant.access(Scope::Read, &[]).unwrap_err().to_string();
    assert!(
        refused.contains("no core of this MoonTerminal"),
        "{refused}"
    );
    config.ai_access.set_scopes(2, vec![Scope::Read]);
    grant.follow(&config);
    assert_eq!(readable(&grant), [2]);
    grant.close();
    assert!(grant.access(Scope::Read, &[2]).is_err());
}

/// Regression target: one fixed name, on which two users' terminals, or two copies, would meet.
#[cfg(windows)]
#[test]
fn the_channel_belongs_to_one_user_and_one_folder() {
    let name = |sid: &str| endpoint(&Peer::Windows(sid.into())).display().to_string();
    let folder = moon_core::config::paths::instance_identity_token(
        std::env::current_exe().unwrap().parent().unwrap(),
    );
    let mine = name("S-1-5-21-1");
    assert!(mine.starts_with(r"\\.\pipe\MoonTerminal-ai-") && mine.contains(&folder));
    assert_ne!(mine, name("S-1-5-21-2"));
}
