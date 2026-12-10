//! Keep core settings usable without the terminal, the application layer, or the window stack.

use std::fs;
use std::path::Path;

/// Whether a Cargo dependency names the terminal, application layer, or window stack.
fn is_forbidden_crate(name: &str) -> bool {
    let name = name.replace('_', "-");
    matches!(name.as_str(), "moon-core" | "moon-app" | "gpui")
        || name.starts_with("gpui-")
        || name.starts_with("moon-gpui")
        || name.starts_with("moon-ui")
}

/// Reject forbidden dependencies in every manifest section, including renamed packages.
#[test]
fn manifest_names_no_app_or_window_crate() {
    let manifest: toml::Table =
        toml::from_str(include_str!("../Cargo.toml")).expect("valid manifest");
    let targets = manifest
        .get("target")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flat_map(|targets| targets.values().filter_map(toml::Value::as_table));
    for section in std::iter::once(&manifest).chain(targets) {
        for kind in ["dependencies", "dev-dependencies", "build-dependencies"] {
            let Some(dependencies) = section.get(kind).and_then(toml::Value::as_table) else {
                continue;
            };
            for (name, spec) in dependencies {
                let package = spec.get("package").and_then(toml::Value::as_str);
                for dependency in std::iter::once(name.as_str()).chain(package) {
                    assert!(
                        !is_forbidden_crate(dependency),
                        "{kind} names forbidden crate {dependency}"
                    );
                }
            }
        }
    }
}

/// Check every Rust file in this directory and its descendants for a moon-core reference.
fn check_sources(dir: &Path) {
    for entry in fs::read_dir(dir).expect("source directory is readable") {
        let path = entry.expect("source directory entry is readable").path();
        if path.is_dir() {
            check_sources(&path);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let source = fs::read_to_string(&path).expect("Rust source is readable");
            // The extracted writer keeps the original module's log target for existing filters.
            let source = source.replace("\"moon_core::feed::live::shared_config\"", "");
            let names_core = source
                .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
                .any(|token| token == "moon_core");
            assert!(!names_core, "{} names moon_core", path.display());
        }
    }
}

/// Reject stale moon-core paths while preserving the original diagnostic target.
#[test]
fn sources_name_no_moon_core_path() {
    check_sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
}
