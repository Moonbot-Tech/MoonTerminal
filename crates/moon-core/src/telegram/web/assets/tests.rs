//! Contracts of the Mini App's page files, like `theme_contract` for the terminal.
//!
//! The oracles are the files on disk and the page's own import statements and links: a module the
//! host does not serve, a served file nothing loads, an import that climbs a layer or closes a
//! cycle, a stylesheet linked out of its cascade order, a colour or a size written outside
//! `css/tokens.css` — each fails here instead of in a Telegram WebView.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::{ASSETS, CSS, JS};

/// The page's directory on disk.
fn web_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/telegram/web")
}

/// Every file under `dir`, as a `/`-separated path relative to the page's directory.
fn files_under(dir: &Path, out: &mut BTreeSet<String>) {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|err| panic!("{}: {err}", dir.display()));
    for entry in entries {
        let path = entry.expect("a readable directory entry").path();
        if path.is_dir() {
            files_under(&path, out);
        } else if path
            .extension()
            .is_some_and(|ext| ext == "js" || ext == "css")
        {
            let rel = path
                .strip_prefix(web_dir())
                .expect("under the page's directory")
                .to_string_lossy()
                .replace('\\', "/");
            out.insert(format!("/{rel}"));
        }
    }
}

/// The served JavaScript modules by path.
fn modules() -> BTreeMap<&'static str, &'static str> {
    ASSETS
        .iter()
        .filter(|asset| asset.content_type == JS)
        .map(|asset| (asset.path, asset.body))
        .collect()
}

/// The specifiers of a module's static `import ... from "<spec>";` lines.
fn imports(body: &str) -> Vec<&str> {
    body.lines()
        .map(str::trim_start)
        .filter(|line| line.starts_with("import "))
        .map(|line| {
            let from = line
                .rfind(" from \"")
                .unwrap_or_else(|| panic!("an import line names its module: {line}"));
            let rest = &line[from + " from \"".len()..];
            &rest[..rest.find('"').expect("the specifier is quoted")]
        })
        .collect()
}

/// `spec` resolved against the module at `from` (`/js/tabs/shell.js`, `../core/api.js`).
fn resolve(from: &str, spec: &str) -> String {
    assert!(
        spec.starts_with("./") || spec.starts_with("../"),
        "{from} imports `{spec}`: only relative module paths are served"
    );
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for part in spec.split('/') {
        match part {
            "." => {}
            ".." => {
                parts.pop();
            }
            name => parts.push(name),
        }
    }
    parts.join("/")
}

/// The layer of a module: core < ui < chart < trade < tabs < the entry.
fn layer(path: &str) -> usize {
    const LAYERS: [&str; 5] = [
        "/js/core/",
        "/js/ui/",
        "/js/chart/",
        "/js/trade/",
        "/js/tabs/",
    ];
    LAYERS
        .iter()
        .position(|prefix| path.starts_with(prefix))
        .unwrap_or(LAYERS.len())
}

/// Every `.js` and `.css` file of the page is served, and every served file exists.
///
/// Mutation: add a module or a stylesheet under `web/` without listing it in `ASSETS`. The page
/// would then fail to load in the WebView (a 404 on an import) while a browser opened on the
/// files directly would not notice. (A listed file that was deleted fails the build first.)
#[test]
fn every_page_file_is_served_and_nothing_served_is_missing() {
    let mut on_disk = BTreeSet::new();
    files_under(&web_dir().join("js"), &mut on_disk);
    files_under(&web_dir().join("css"), &mut on_disk);
    let served: BTreeSet<String> = ASSETS.iter().map(|asset| asset.path.to_string()).collect();
    assert_eq!(
        ASSETS.len(),
        served.len(),
        "a path is listed twice in ASSETS"
    );
    let unserved: Vec<_> = on_disk.difference(&served).collect();
    let missing: Vec<_> = served.difference(&on_disk).collect();
    assert!(
        unserved.is_empty(),
        "files the host never serves: {unserved:?}"
    );
    assert!(
        missing.is_empty(),
        "served files that are not on disk: {missing:?}"
    );
    for asset in ASSETS {
        let expect = if asset.path.ends_with(".js") { JS } else { CSS };
        assert_eq!(
            asset.content_type, expect,
            "{} has the wrong type",
            asset.path
        );
    }
}

/// Every import names a served module, every served module is imported (or is the entry), the
/// graph has no cycle, and no module imports from a layer above its own.
///
/// Mutation: import `tabs/shell.js` from `trade/order.js`, add a cycle between two tabs, or
/// leave a module nothing imports. The layering is what lets a tab change without touching the
/// chart engine; a cycle makes the evaluation order depend on who imports first.
#[test]
fn the_module_graph_is_served_acyclic_and_layered() {
    let modules = modules();
    let mut graph: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut imported: BTreeSet<String> = BTreeSet::new();
    for (path, body) in &modules {
        assert!(
            !body.contains("import(") && !body.contains("require("),
            "{path}: only static imports are served and checked"
        );
        let mut deps = Vec::new();
        for spec in imports(body) {
            let target = resolve(path, spec);
            assert!(
                modules.contains_key(target.as_str()),
                "{path} imports {spec}, which the host does not serve"
            );
            assert!(
                layer(&target) <= layer(path),
                "{path} imports {target} from a layer above its own (core < ui < chart < trade < tabs)"
            );
            imported.insert(target.clone());
            deps.push(target);
        }
        graph.insert(path, deps);
    }
    for path in modules.keys() {
        assert!(
            *path == "/js/app.js" || imported.contains(*path),
            "{path} is served but nothing imports it"
        );
    }
    // Depth-first search; a module met again while still on the stack closes a cycle.
    fn visit<'a>(
        node: &'a str,
        graph: &'a BTreeMap<&str, Vec<String>>,
        state: &mut BTreeMap<&'a str, u8>,
        stack: &mut Vec<&'a str>,
    ) {
        match state.get(node) {
            Some(2) => return,
            Some(1) => panic!("import cycle: {} -> {node}", stack.join(" -> ")),
            _ => {}
        }
        state.insert(node, 1);
        stack.push(node);
        for dep in &graph[node] {
            visit(dep, graph, state, stack);
        }
        stack.pop();
        state.insert(node, 2);
    }
    let mut state = BTreeMap::new();
    for path in graph.keys() {
        visit(path, &graph, &mut state, &mut Vec::new());
    }
}

/// `index.html` links the generated theme first, then exactly the served stylesheets in the
/// order `ASSETS` lists them (the cascade order), loads `/js/app.js` as its one module — every
/// one under the versioned prefix the host fills in — and keeps the placeholders the host fills.
///
/// Mutation: link a stylesheet twice, drop one, or swap two. A swap changes which of two equal
/// rules wins; a drop leaves a whole screen unstyled.
#[test]
fn index_links_the_stylesheets_in_cascade_order_and_one_module() {
    let html = include_str!("../index.html");
    let linked: Vec<&str> = html
        .match_indices("<link rel=\"stylesheet\" href=\"")
        .map(|(at, needle)| {
            let rest = &html[at + needle.len()..];
            &rest[..rest.find('"').expect("the href is quoted")]
        })
        .collect();
    let mut expected = vec!["__ASSET_BASE__/theme.css".to_string()];
    expected.extend(
        ASSETS
            .iter()
            .filter(|a| a.content_type == CSS)
            .map(|a| format!("__ASSET_BASE__{}", a.path)),
    );
    assert_eq!(linked, expected);
    assert_eq!(html.matches("<script type=\"module\"").count(), 1);
    assert!(html.contains("<script type=\"module\" src=\"__ASSET_BASE__/js/app.js\"></script>"));
    assert!(html.contains("__MODULE_PRELOADS__") && html.contains("__TELEGRAM_LABELS__"));
}

/// The versioned prefix is `/v/` and 16 hex digits, and a request maps back to its page path
/// only under exactly that prefix: not without it, not under another hash, not glued to it.
///
/// Mutation: let [`super::under_base`] accept any `/v/<x>` prefix, or a path without the slash.
/// A page left open from an older build would then mix that build's modules with this one's, or
/// the host would answer a path the page never names.
#[test]
fn page_paths_resolve_only_under_the_current_prefix() {
    let base = super::base();
    let hash = base
        .strip_prefix("/v/")
        .expect("the prefix starts with /v/");
    assert_eq!(hash.len(), 16);
    assert!(
        hash.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    assert_eq!(
        super::under_base(&format!("{base}/js/app.js")),
        Some("/js/app.js")
    );
    assert_eq!(super::under_base("/js/app.js"), None);
    let other = format!(
        "/v/{}{}",
        if hash.starts_with('0') { '1' } else { '0' },
        &hash[1..]
    );
    assert_eq!(super::under_base(&format!("{other}/js/app.js")), None);
    assert_eq!(super::under_base(&format!("{base}js/app.js")), None);
    assert_eq!(super::under_base(base), None);
}

/// Declarations of a stylesheet, comments dropped: the text between `{`/`;` and `;`/`}` that is
/// not a selector.
fn declarations(css: &str) -> Vec<String> {
    let mut text = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = rest.find("/*") {
        text.push_str(&rest[..at]);
        let end = rest[at..].find("*/").expect("a closed comment");
        rest = &rest[at + end + 2..];
    }
    text.push_str(rest);
    let mut out = Vec::new();
    let mut piece = String::new();
    for ch in text.chars() {
        match ch {
            '{' => piece.clear(),
            ';' | '}' => {
                let decl = piece.trim();
                if decl.contains(':') {
                    out.push(decl.to_string());
                }
                piece.clear();
            }
            _ => piece.push(ch),
        }
    }
    out
}

/// True when `value` carries a colour literal: a hex colour or an rgb()/hsl() function.
fn has_colour_literal(value: &str) -> bool {
    if value.contains("rgb(")
        || value.contains("rgba(")
        || value.contains("hsl(")
        || value.contains("hsla(")
    {
        return true;
    }
    value.match_indices('#').any(|(at, _)| {
        let digits = value[at + 1..]
            .chars()
            .take_while(char::is_ascii_hexdigit)
            .count();
        matches!(digits, 3 | 4 | 6 | 8)
    })
}

/// True when `value` holds a number in px (`12px`, `0.5px`), not only inside a `var()` name.
fn has_px(value: &str) -> bool {
    let bytes = value.as_bytes();
    value
        .match_indices("px")
        .any(|(at, _)| at > 0 && bytes[at - 1].is_ascii_digit())
}

/// Properties whose px are a stroke or a shadow, not a size of the UI: they stay hairlines at
/// every scale (Settings → Scale moves sizes, not line weights).
fn is_stroke(property: &str) -> bool {
    (property.starts_with("border") && !property.contains("radius"))
        || property.starts_with("outline")
        || property.ends_with("shadow")
}

/// The px numbers in `value` that size the UI, as written (`58px`). Left out: a `var()` with its
/// fallback (the stand-in for a JS-measured variable such as `--header-h`), a 1px hairline, the
/// 999px pill radius and 0.
fn scaled_px(value: &str) -> Vec<String> {
    let mut text = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find("var(") {
        text.push_str(&rest[..at]);
        let mut depth = 0;
        let mut end = rest.len();
        for (i, ch) in rest[at..].char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = at + i + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        text.push(' ');
        rest = &rest[end..];
    }
    text.push_str(rest);
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    for (at, _) in text.match_indices("px") {
        let mut start = at;
        while start > 0 && (bytes[start - 1].is_ascii_digit() || bytes[start - 1] == b'.') {
            start -= 1;
        }
        let number = &text[start..at];
        if number.is_empty() || matches!(number, "0" | "1" | "999") {
            continue;
        }
        out.push(format!("{number}px"));
    }
    out
}

#[test]
fn scaled_px_skips_fallbacks_hairlines_and_pills() {
    assert_eq!(
        scaled_px("calc(var(--plot-right, 58px) + var(--sp-1))"),
        Vec::<String>::new()
    );
    assert_eq!(scaled_px("-1px 0 -1px -1px"), Vec::<String>::new());
    assert_eq!(scaled_px("999px"), Vec::<String>::new());
    assert_eq!(scaled_px("calc(100% - 52px)"), vec!["52px".to_string()]);
    assert_eq!(scaled_px("0 8px"), vec!["8px".to_string()]);
}

/// Colours and every size of the UI live in `css/tokens.css` (and the generated `/theme.css`):
/// every other stylesheet and every module reads them as variables, so Settings → Scale moves
/// them all.
///
/// Mutation: write `color: #ff0000;`, `font-size: 13px;`, `padding: 8px;` or `min-height: 48px;`
/// in a component stylesheet, or `g.font = "600 10px " + mono` and `"#ff0000"` in a module. That
/// value then stops following the theme or the scale every other screen uses.
#[test]
fn colours_and_sizes_come_only_from_the_tokens() {
    let mut checked = 0;
    for asset in ASSETS
        .iter()
        .filter(|a| a.content_type == CSS && a.path != "/css/tokens.css")
    {
        for decl in declarations(asset.body) {
            let (property, value) = decl.split_once(':').expect("a declaration");
            let property = property.trim();
            assert!(
                !has_colour_literal(value),
                "{}: `{decl}` writes a colour; name it in css/tokens.css",
                asset.path
            );
            if !is_stroke(property) {
                let raw = scaled_px(value);
                assert!(
                    raw.is_empty(),
                    "{}: `{decl}` writes a raw size {raw:?}; use a token from css/tokens.css \
                     (or calc(N * var(--px))) so Settings → Scale moves it",
                    asset.path
                );
            }
            checked += 1;
        }
    }
    assert!(
        checked > 1000,
        "the declaration scanner found too few declarations: {checked}"
    );
    for (path, body) in modules() {
        let bytes = body.as_bytes();
        for (at, _) in body.match_indices('#') {
            let quoted = at > 0 && matches!(bytes[at - 1], b'"' | b'\'');
            let digits = body[at + 1..]
                .chars()
                .take_while(char::is_ascii_hexdigit)
                .count();
            assert!(
                !(quoted && matches!(digits, 3 | 6 | 8)),
                "{path} carries a colour literal at byte {at}"
            );
        }
        assert!(
            !body.contains("rgb(") && !body.contains("rgba("),
            "{path} carries an rgb() colour"
        );
        for (at, _) in body.match_indices(".font = \"") {
            let literal = &body[at + ".font = \"".len()..];
            let literal = &literal[..literal.find('"').expect("a closed string")];
            assert!(
                !has_px(literal),
                "{path} sets a canvas font size in px: `{literal}`; read it from a --chart-fs-* token"
            );
        }
    }
}

/// CSS scales UI sizes except the canvas font bases, the horizontal metrics that must fit six
/// navigation cells on a phone (Auto fits those separately on wide screens) and `--tap-min`, the
/// pointer's own smallest target, which `--tap` scales.
///
/// Mutation: add `--row-h: 40px;` to the tokens, or drop `* var(--ui-scale)` from `--sp-2`. That
/// size then stays put while every other one follows the scale.
#[test]
fn every_size_token_follows_the_scale() {
    let tokens = ASSETS
        .iter()
        .find(|a| a.path == "/css/tokens.css")
        .expect("the tokens sheet is served");
    let fixed = [
        "--chart-fs-tiny",
        "--chart-fs-micro",
        "--chart-fs-mini",
        "--fs-nav",
        "--fs-nav-compact",
        "--nav-tracking",
        "--nav-pad-x",
        "--nav-pill-width",
        "--tap-min",
    ];
    let mut scaled = 0;
    for decl in declarations(tokens.body) {
        let (name, value) = decl.split_once(':').expect("a declaration");
        let name = name.trim();
        if !name.starts_with("--") || fixed.contains(&name) || scaled_px(value).is_empty() {
            continue;
        }
        assert!(
            value.contains("var(--ui-scale)"),
            "css/tokens.css: `{decl}` is a size that ignores the page's scale; write it as \
             calc(Npx * var(--ui-scale))"
        );
        scaled += 1;
    }
    assert!(scaled > 30, "too few scaled size tokens found: {scaled}");
}

/// Custom property names in `text` that follow `prefix` (`var(` for a read, `"` for a JS literal,
/// `setProperty("` for one the page sets at run time), whole names only.
fn property_names<'a>(text: &'a str, prefix: &str) -> Vec<&'a str> {
    text.match_indices(prefix)
        .filter_map(|(at, _)| {
            let rest = &text[at + prefix.len()..];
            let len = rest
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
                .count();
            let name = &rest[..len];
            (name.starts_with("--") && name.len() > 2 && !name.ends_with('-')).then_some(name)
        })
        .collect()
}

/// Every CSS variable the stylesheets or the modules read is declared: in a stylesheet, in the
/// generated `/theme.css`, set by a module at run time, or one of Telegram's `--tg-*`.
///
/// Mutation: rename a token in `css/tokens.css`, or read `var(--coin-list-indent)` without
/// declaring it. An undeclared variable makes the whole declaration invalid at computed time, so
/// the padding or colour silently falls back to its initial value — no error anywhere.
#[test]
fn every_css_variable_read_is_declared() {
    let theme = super::super::theme::theme_css();
    let mut declared: BTreeSet<String> = BTreeSet::new();
    for asset in ASSETS {
        if asset.content_type == CSS {
            for decl in declarations(asset.body) {
                if let Some((name, _)) = decl.split_once(':') {
                    if name.trim().starts_with("--") {
                        declared.insert(name.trim().to_string());
                    }
                }
            }
        } else {
            declared.extend(
                property_names(asset.body, "setProperty(\"")
                    .into_iter()
                    .map(String::from),
            );
        }
    }
    for decl in declarations(theme) {
        if let Some((name, _)) = decl.split_once(':') {
            declared.insert(name.trim().to_string());
        }
    }
    let mut reads = 0;
    for asset in ASSETS {
        let names = if asset.content_type == CSS {
            property_names(asset.body, "var(")
        } else {
            property_names(asset.body, "\"")
        };
        for name in names {
            reads += 1;
            assert!(
                name.starts_with("--tg-") || declared.contains(name),
                "{} reads `{name}`, which nothing declares",
                asset.path
            );
        }
    }
    assert!(
        reads > 300,
        "the variable scanner found too few reads: {reads}"
    );
}

/// The prefix moves when any served byte or path does: one changed body or one renamed file
/// gives another hash, the same files give the same one.
///
/// Mutation: hash only the paths, only the bodies, or a fixed string. A changed module would then
/// keep its old URL, and a WebView would run its year-old cached copy beside the new modules.
#[test]
fn the_prefix_moves_with_any_served_byte_or_path() {
    let files = [
        ("/js/a.js", "export const a = 1;"),
        ("/theme.css", ":root{}"),
    ];
    let same = super::base_of(files.into_iter());
    assert_eq!(super::base_of(files.into_iter()), same);
    let body = [
        ("/js/a.js", "export const a = 2;"),
        ("/theme.css", ":root{}"),
    ];
    assert_ne!(super::base_of(body.into_iter()), same);
    let path = [
        ("/js/b.js", "export const a = 1;"),
        ("/theme.css", ":root{}"),
    ];
    assert_ne!(super::base_of(path.into_iter()), same);
    let theme = [
        ("/js/a.js", "export const a = 1;"),
        ("/theme.css", ":root{--x:1}"),
    ];
    assert_ne!(super::base_of(theme.into_iter()), same);
}
