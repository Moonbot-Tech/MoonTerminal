//! Keep normal strategy-operation dependencies independent of the application.

use std::collections::BTreeSet;

/// Compile-time test tools may use TOML, while the shipped crate has just two normal dependencies.
#[test]
fn normal_dependencies_are_anyhow_and_moonproto() {
    let manifest: toml::Table =
        toml::from_str(include_str!("../Cargo.toml")).expect("valid crate manifest");
    let mut packages = BTreeSet::new();
    check_dependencies(&manifest, &mut packages);
    if let Some(targets) = manifest.get("target").and_then(toml::Value::as_table) {
        for target in targets.values() {
            check_dependencies(
                target.as_table().expect("target settings table"),
                &mut packages,
            );
        }
    }
    assert_eq!(packages, BTreeSet::from(["anyhow", "moonproto"]));
}

/// Read declared package names as well as aliases, including target-specific dependencies.
fn check_dependencies<'a>(table: &'a toml::Table, packages: &mut BTreeSet<&'a str>) {
    let Some(value) = table.get("dependencies") else {
        return;
    };
    for (name, spec) in value.as_table().expect("dependencies must be a table") {
        let package = spec
            .get("package")
            .and_then(toml::Value::as_str)
            .unwrap_or(name);
        assert!(
            matches!(package, "anyhow" | "moonproto"),
            "unexpected normal dependency: {name} ({package})"
        );
        assert!(
            spec.get("path").is_none(),
            "local normal dependency: {name} ({package})"
        );
        assert_ne!(
            spec.get("workspace").and_then(toml::Value::as_bool),
            Some(true),
            "inherited normal dependency: {name}"
        );
        packages.insert(package);
    }
}
