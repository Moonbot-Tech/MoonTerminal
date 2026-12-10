//! `moon-app` must never link the window stack — GPUI or MoonUI, under any spelling.
//!
//! That absence is the crate's whole reason to exist: the station is a headless Linux server that
//! calls these rules, through `moon-tg`'s Mini App routes, and it cannot carry a window toolkit. A
//! single convenient `use` of a GPUI type here would compile fine for the terminal and break only
//! the station's static musl build, which a Windows run never compiles. So the boundary is checked
//! on every test run, by reading the crate's own manifest as TOML and its sources as text.

use std::fs;
use std::path::{Path, PathBuf};

/// Whether a crate name, in its dash or underscore spelling, belongs to the window stack.
///
/// Covers `gpui` and its `gpui_*` platform crates, every `moon-gpui*` crate of the MoonUI fork,
/// `moon-ui` and every `moon-ui-*` crate (components, their assets, and the terminal binary).
fn is_window_crate(name: &str) -> bool {
    let name = name.replace('_', "-");
    name == "gpui"
        || name.starts_with("gpui-")
        || name.starts_with("moon-gpui")
        || name == "moon-ui"
        || name.starts_with("moon-ui-")
}

/// The three dependency kinds a manifest can declare, at the top level and under `[target.*]`.
const DEPENDENCY_KINDS: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];

/// Every window-stack crate a manifest names as a dependency of any kind.
///
/// Parsed as TOML, the way `moon-tape-model/tests/independence.rs` reads its manifest, so every
/// spelling of a dependency (inline, dotted key, `[dependencies.<name>]` table) arrives as one
/// table entry. A `package = "..."` rename is followed, since it hides the real crate behind any
/// key.
fn window_dependencies(manifest: &str) -> Vec<String> {
    let manifest: toml::Table = toml::from_str(manifest).expect("valid crate manifest");
    let targets = manifest
        .get("target")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flat_map(|targets| targets.values().filter_map(toml::Value::as_table));
    let mut found = Vec::new();
    for section in std::iter::once(&manifest).chain(targets) {
        for kind in DEPENDENCY_KINDS {
            let Some(dependencies) = section.get(kind).and_then(toml::Value::as_table) else {
                continue;
            };
            for (name, spec) in dependencies {
                let package = spec
                    .get("package")
                    .and_then(toml::Value::as_str)
                    .unwrap_or(name);
                if let Some(hit) = [name.as_str(), package]
                    .into_iter()
                    .find(|crate_name| is_window_crate(crate_name))
                {
                    found.push(hit.to_string());
                }
            }
        }
    }
    found
}

/// Every identifier in one source text that names a window-stack crate, comment lines aside.
///
/// Matches whole identifiers only, so `moon_core` passes while `gpui`, `moon_gpui` or
/// `moon_ui_components` in a `use`, a path or an `extern crate` do not.
fn window_paths(source: &str) -> Vec<String> {
    source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(|line| line.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_')))
        .filter(|ident| !ident.is_empty() && is_window_crate(ident))
        .map(str::to_string)
        .collect()
}

/// Collect every `.rs` file under `dir`, recursively.
fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries =
        fs::read_dir(dir).unwrap_or_else(|err| panic!("failed to read {}: {err}", dir.display()));
    for entry in entries {
        let path = entry
            .unwrap_or_else(|err| panic!("failed to read a dir entry: {err}"))
            .path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

/// The crate's manifest and every source file stay clear of the window stack.
///
/// Mutation: add `moon-ui = { git = ... }` to `Cargo.toml`, or `use gpui::App;` to any file under
/// `src/` — this test fails and names the offender.
#[test]
fn the_crate_links_nothing_that_opens_a_window() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = fs::read_to_string(root.join("Cargo.toml")).expect("Cargo.toml is readable");
    let deps = window_dependencies(&manifest);
    assert!(
        deps.is_empty(),
        "moon-app/Cargo.toml must not depend on the window stack, found: {deps:?}"
    );

    let mut files = Vec::new();
    rust_sources(&root.join("src"), &mut files);
    // `lib.rs` plus at least one logic module: an empty walk would pass vacuously.
    assert!(files.len() >= 2, "src/ was not walked: {files:?}");
    for file in files {
        let text = fs::read_to_string(&file).expect("a source file is readable");
        let paths = window_paths(&text);
        assert!(
            paths.is_empty(),
            "{} must not name the window stack, found: {paths:?}",
            file.display()
        );
    }
}

/// The two scanners recognize every spelling a real violation would take, and nothing else.
///
/// Without this the test above could pass by scanning nothing: a scanner that never matches
/// reports a clean crate forever. Mutation: drop the `package` rename, the `target` walk, one of
/// the dependency kinds, or the underscore spelling from the scanners — a planted case below is no
/// longer found.
#[test]
fn the_guard_recognizes_every_spelling_of_the_window_stack() {
    let planted = [
        ("[dependencies]\ngpui = \"0.1\"\n", "gpui"),
        (
            "[target.'cfg(windows)'.dependencies]\nmoon_ui = { git = \"x\" }\n",
            "moon_ui",
        ),
        (
            "[dev-dependencies]\nui = { package = \"moon-ui-components\" }\n",
            "moon-ui-components",
        ),
        ("[dependencies.moon-gpui]\ngit = \"x\"\n", "moon-gpui"),
        (
            "[build-dependencies]\ngpui_platform = \"1\"\n",
            "gpui_platform",
        ),
        ("[dependencies]\nmoon-ui.git = \"x\"\n", "moon-ui"),
    ];
    for (manifest, name) in planted {
        assert_eq!(window_dependencies(manifest), vec![name], "{manifest}");
    }
    let clean = "[package]\nname = \"moon-app\"\ndescription = \"no gpui here\"\n\
                 [dependencies]\nmoon-core = { path = \"../moon-core\" } # not moon-ui\n";
    assert!(window_dependencies(clean).is_empty());

    assert_eq!(window_paths("use gpui::App;"), vec!["gpui"]);
    assert_eq!(
        window_paths("let row = moon_ui::h_flex();"),
        vec!["moon_ui"]
    );
    assert_eq!(
        window_paths("extern crate moon_gpui_platform;"),
        vec!["moon_gpui_platform"]
    );
    assert!(window_paths("use moon_core::feed::DetectRow;").is_empty());
    assert!(window_paths("    // gpui is named in a comment only").is_empty());
}
