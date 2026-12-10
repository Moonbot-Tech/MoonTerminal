//! Guard the trade-report model's independence from application and I/O dependencies.

/// Allow only approved runtime and build dependencies and reject app dependencies in any section.
#[test]
fn no_app_deps() {
    const PERMITTED_DEPENDENCIES: &[&str] =
        &["chrono-tz", "moon-tape-model", "serde", "unicode-casefold"];
    let manifest: toml::Table =
        toml::from_str(include_str!("../Cargo.toml")).expect("valid crate manifest");
    let targets = manifest
        .get("target")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flat_map(|targets| targets.values().filter_map(toml::Value::as_table));
    for scope in std::iter::once(&manifest).chain(targets) {
        for kind in ["dependencies", "dev-dependencies", "build-dependencies"] {
            let Some(dependencies) = scope.get(kind).and_then(toml::Value::as_table) else {
                continue;
            };
            for (name, spec) in dependencies {
                let package = spec
                    .get("package")
                    .and_then(toml::Value::as_str)
                    .unwrap_or(name);
                let forbidden =
                    |name| matches!(name, "rusqlite" | "ureq" | "keyring" | "moon-core");
                // The deny-list covers all sections. The allow-list covers runtime and build dependencies.
                assert!(
                    !forbidden(name.as_str()) && !forbidden(package),
                    "forbidden report model dependency: {name} ({package})"
                );
                if matches!(kind, "dependencies" | "build-dependencies") {
                    assert!(
                        PERMITTED_DEPENDENCIES.contains(&name.as_str())
                            && PERMITTED_DEPENDENCIES.contains(&package),
                        "unlisted report model dependency: {name} ({package})"
                    );
                }
            }
        }
    }
}
