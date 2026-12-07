//! Keep the model's normal dependencies independent of the application and its storage.

/// Reject application, database, credential-store, and local path dependencies.
#[test]
fn independence() {
    let manifest: toml::Table =
        toml::from_str(include_str!("../Cargo.toml")).expect("valid crate manifest");
    let Some(dependencies) = manifest.get("dependencies") else {
        return;
    };
    let dependencies = dependencies
        .as_table()
        .expect("dependencies must be a table");
    for (name, spec) in dependencies {
        let options = spec.as_table();
        let package = options
            .and_then(|table| table.get("package"))
            .and_then(toml::Value::as_str)
            .unwrap_or(name);
        let forbidden = |name| matches!(name, "moon-core" | "rusqlite" | "keyring");
        assert!(
            !forbidden(name.as_str()) && !forbidden(package),
            "forbidden model dependency: {name}"
        );
        assert!(
            !options.is_some_and(|table| table.contains_key("path")),
            "local model dependency: {name}"
        );
    }
}
