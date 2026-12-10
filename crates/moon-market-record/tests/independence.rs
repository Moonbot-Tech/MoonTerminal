//! Keep the market recording crate independent of its application hosts.

/// Check normal, dev and target-specific dependency declarations, including renamed packages.
#[test]
fn independence() {
    let manifest: toml::Table =
        toml::from_str(include_str!("../Cargo.toml")).expect("valid crate manifest");
    check_dependencies(&manifest);
    if let Some(targets) = manifest.get("target").and_then(toml::Value::as_table) {
        for target in targets.values() {
            check_dependencies(target.as_table().expect("target dependency table"));
        }
    }
}

/// Allow the pure model as the only local dependency and reject host packages by either name.
fn check_dependencies(manifest: &toml::Table) {
    for kind in ["dependencies", "dev-dependencies", "build-dependencies"] {
        let Some(dependencies) = manifest.get(kind).and_then(toml::Value::as_table) else {
            continue;
        };
        for (name, spec) in dependencies {
            let options = spec.as_table();
            let package = options
                .and_then(|table| table.get("package"))
                .and_then(toml::Value::as_str)
                .unwrap_or(name);
            let forbidden = |name| {
                matches!(
                    name,
                    "moon-core" | "moon-ui-gpui" | "moonproto" | "keyring" | "gpui" | "moon-gpui"
                )
            };
            assert!(
                !forbidden(name) && !forbidden(package),
                "forbidden market dependency: {name}"
            );
            assert!(
                package == "moon-tape-model"
                    || !options.is_some_and(|table| table.contains_key("path")),
                "local market dependency: {name}"
            );
        }
    }
}
