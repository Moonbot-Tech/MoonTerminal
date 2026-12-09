use std::path::PathBuf;
use std::process::Command;

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn workspace_dir() -> PathBuf {
    manifest_dir()
        .parent()
        .and_then(|p| p.parent())
        .expect("moon-core must live under workspace/crates")
        .to_path_buf()
}

/// Both writer crates must use the same MoonProto source without requesting diagnostics.
#[test]
fn moonproto_dependency_does_not_request_diagnostics() {
    let root = workspace_dir().join("crates");
    let dependency = |krate| {
        let manifest = root.join(krate).join("Cargo.toml");
        let text = std::fs::read_to_string(&manifest).expect("read writer crate Cargo.toml");
        let parsed: toml::Table = toml::from_str(&text).expect("parse writer crate Cargo.toml");
        let moonproto = parsed["dependencies"]["moonproto"]
            .as_table()
            .expect("explicit MoonProto git dependency");
        if let Some(features) = moonproto.get("features") {
            let features = features.as_array().expect("MoonProto feature list");
            for name in ["diagnostics", "diagnostic-trace"] {
                assert!(
                    !features
                        .iter()
                        .any(|feature| feature.as_str() == Some(name)),
                    "{krate} must only enable MoonProto {name} through an opt-in feature"
                );
            }
        }
        ["git", "branch", "rev", "tag"].map(|key| moonproto.get(key).cloned())
    };
    assert_eq!(dependency("moon-core"), dependency("moon-core-settings"));
}

/// Two resolved MoonProto packages would make their SharedConfig types incompatible.
#[test]
fn cargo_lock_has_one_moonproto_package() {
    let lock =
        std::fs::read_to_string(workspace_dir().join("Cargo.lock")).expect("read Cargo.lock");
    let lock: toml::Table = toml::from_str(&lock).expect("parse Cargo.lock");
    let packages = lock["package"].as_array().expect("lockfile packages");
    let moonproto: Vec<_> = packages
        .iter()
        .filter(|package| package["name"].as_str() == Some("moonproto"))
        .collect();
    assert_eq!(
        moonproto.len(),
        1,
        "expected one MoonProto package: {moonproto:?}"
    );
}

#[test]
fn resolved_default_moonproto_features_do_not_include_diagnostics() {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let output = Command::new(cargo)
        .current_dir(workspace_dir())
        .args([
            "tree",
            "-p",
            "moon-core",
            "-e",
            "features",
            "--prefix",
            "none",
        ])
        .output()
        .expect("run cargo tree feature guard");

    assert!(
        output.status.success(),
        "cargo tree feature guard failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let forbidden = [
        "moonproto feature \"diagnostics\"",
        "moonproto feature \"diagnostic-trace\"",
    ];

    for feature in forbidden {
        assert!(
            !stdout.lines().any(|line| line.trim() == feature),
            "terminal default dependency graph must not enable {feature}\n{stdout}"
        );
    }
}

#[test]
fn moonproto_diagnostics_requires_explicit_feature() {
    let manifest = manifest_dir().join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).expect("read moon-core Cargo.toml");
    let expected = r#"moonproto-diagnostics = ["moonproto/diagnostics"]"#;
    assert!(
        text.lines().any(|line| line.trim() == expected),
        "debug fill exception must stay explicit and reviewable: expected `{expected}`"
    );
}
