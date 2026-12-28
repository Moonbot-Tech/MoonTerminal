//! Keep private names removable as a unit, including names formatted into errors before logging.

use std::fs;
use std::path::{Path, PathBuf};

/// A library-supplied path must disappear from the actual ring without losing the failure.
#[test]
fn log_labels_cover_sqlite_and_configured_hosts() {
    use moon_core::applog;
    let dir = tempfile::tempdir().expect("private data directory");
    assert!(moon_core::config::paths::set_data_dir_override(
        dir.path().to_owned()
    ));
    applog::set_file_logging(false, 0);
    applog::install("log_labels=info").expect("test logger");
    applog::redact::remember_endpoints(["node.example:3000", "local", "service.example"]);
    let path = dir.path().join("missing").join("store.sqlite");
    let error = rusqlite::Connection::open(path).expect_err("missing parent");
    log::error!("node.example:3000 service.example local: {error}");
    let line = &applog::snapshot(1)[0].msg;
    assert!(line.starts_with("<addr> <addr> local:"), "{line}");
    assert!(
        line.contains("unable to open database file") && line.contains("<data>"),
        "{line}"
    );
    assert!(!line.contains(&*dir.path().to_string_lossy()), "{line}");

    assert!(matches!(
        applog::redact::addresses("market TICK price=1.2345 size=0.01"),
        std::borrow::Cow::Borrowed(_)
    ));
}

/// Walk each crate's production sources. An unreadable source must fail the scan.
fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("source directory") {
        let path = entry.expect("directory entry").path();
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .expect("UTF-8 path");
        if matches!(name, "tests" | "test_support") || name.ends_with("_tests") {
            continue;
        }
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// Keep format strings intact so comment markers and delimiters inside them are inert.
fn tokens(source: &str) -> Vec<&str> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let rest = &bytes[i..];
        if rest.starts_with(b"//") {
            i += rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
            continue;
        }
        if rest.starts_with(b"/*") {
            i += 2;
            let mut depth = 1;
            while i < bytes.len() && depth > 0 {
                if bytes[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else if bytes[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        let ch = bytes[i];
        i += 1;
        if ch.is_ascii_whitespace() || !ch.is_ascii() {
            continue;
        }
        if ch == b'r' && matches!(bytes.get(i), Some(b'#' | b'"')) {
            let hashes = bytes[i..].iter().take_while(|&&b| b == b'#').count();
            if bytes.get(i + hashes) == Some(&b'"') {
                i += hashes + 1;
                let end = format!("\"{}", "#".repeat(hashes));
                i += source[i..].find(&end).expect("closed raw string") + end.len();
                out.push(&source[start..i]);
                continue;
            }
        }
        if ch == b'"'
            || (ch == b'\'' && (bytes.get(i) == Some(&b'\\') || bytes.get(i + 1) == Some(&b'\'')))
        {
            while i < bytes.len() {
                let b = bytes[i];
                i += 1;
                if b == ch {
                    break;
                }
                if b == b'\\' {
                    i += 1;
                }
            }
        } else if ch.is_ascii_alphanumeric() || ch == b'_' {
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
        }
        out.push(&source[start..i]);
    }
    out
}

/// Return the position of the closing delimiter of a call or block starting at token zero.
fn close(ts: &[&str]) -> usize {
    let mut depth = 0;
    for (i, token) in ts.iter().enumerate() {
        match *token {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => {
                depth -= 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
    }
    panic!("unclosed group near {:?}", &ts[..ts.len().min(8)])
}

/// A comma in a nested label belongs to that label, not to the outer format call.
fn arguments<'a>(mut ts: &'a [&'a str]) -> Vec<&'a [&'a str]> {
    let mut args = Vec::new();
    let mut i = 0;
    while i < ts.len() {
        match ts[i] {
            "(" | "[" | "{" => i += close(&ts[i..]),
            "," => {
                args.push(&ts[..i]);
                ts = &ts[i + 1..];
                i = 0;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    if !ts.is_empty() {
        args.push(ts);
    }
    args
}

/// Identify the log constructors even when qualified with a module path.
fn label(name: &str) -> bool {
    matches!(
        name,
        "core_label" | "core_snapshot_label" | "strat_label" | "group_label" | "preset_label"
    )
}

/// Names read directly from a configuration, a session or a row require a label.
fn private(name: &str) -> bool {
    matches!(
        name,
        "core_name"
            | "strat_name"
            | "server_name"
            | "group"
            | "group_name"
            | "folder"
            | "folder_path"
            | "preset_name"
            | "login"
            | "deployer"
    )
}

/// These locals can hold private text even when the owner is no longer visible.
fn indirect(name: &str) -> bool {
    matches!(
        name,
        "name" | "subject" | "title" | "label" | "dir" | "dirs" | "path"
    )
}

/// The nearest declaration wins, including a non-label that shadows a label.
fn bound(bindings: &[(&str, bool)], key: &str) -> bool {
    bindings
        .iter()
        .rev()
        .find(|(name, _)| *name == key)
        .is_some_and(|(_, labelled)| *labelled)
}

/// Inspect raw values even under a borrow or conversion, skipping only protected arguments.
fn raw_name(arg: &[&str], bindings: &[(&str, bool)], logged: bool) -> bool {
    let mut i = 0;
    while i < arg.len() {
        if (label(arg[i]) || (arg[i] == "!" && writer(&arg[..=i]))) && arg.get(i + 1) == Some(&"(")
        {
            // Nested formatters are checked at their own call site.
            i += 1 + close(&arg[i + 1..]);
            if logged && arg[i + 1..].starts_with(&[".", "identity", "("]) {
                return true;
            }
        } else if private(arg[i])
            && !matches!(arg.get(i + 1), Some(&":"))
            && (arg[..i].ends_with(&["."]) || !bound(bindings, arg[i]))
            || logged
                && indirect(arg[i])
                && !bound(bindings, arg[i])
                && !arg[..i].ends_with(&["."])
                && !matches!(arg.get(i + 1), Some(&":" | &"("))
            || logged
                && arg[..i].ends_with(&["."])
                && matches!(arg[i], "name" | "dir" | "dirs" | "path")
            || logged
                && bound(bindings, arg[i])
                && arg[i + 1..].starts_with(&[".", "identity", "("])
        {
            return true;
        }
        i += 1;
    }
    false
}

/// A named argument can have a private-looking key and still supply a protected value.
fn value<'a>(arg: &'a [&'a str]) -> &'a [&'a str] {
    match arg {
        [_, "=", rest @ ..] => rest,
        _ => arg,
    }
}

/// Check identifier components even through conversions such as wallet.total_usd.abs().
fn money_word(token: &str) -> bool {
    if !token.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        return false;
    }
    let mut lower = false;
    let mut name = String::new();
    for c in token.chars() {
        if lower && c.is_ascii_uppercase() {
            name.push('_');
        }
        name.push(c.to_ascii_lowercase());
        lower = c.is_ascii_lowercase();
    }
    name.split('_').any(|word| {
        matches!(
            word,
            "value"
                | "total"
                | "balance"
                | "amount"
                | "qty"
                | "pnl"
                | "profit"
                | "equity"
                | "margin"
                | "notional"
                | "usd"
                | "usdt"
                | "size"
        )
    })
}

/// Follow local projections of monetary fields, including closures passed to Option::map.
fn money_expression(mut expression: &[&str], projections: &[(&str, bool)]) -> bool {
    while let Some((token, tail)) = expression.split_first() {
        if matches!(*token, "format" | "format_args") && tail.starts_with(&["!", "("]) {
            expression = &tail[2 + close(&tail[1..])..];
        } else if money_word(token) || bound(projections, token) {
            return true;
        } else {
            expression = tail;
        }
    }
    false
}

/// Probe the public cleaner so field names cannot drift from the private classifier.
fn unprotected_money(
    prefix: &str,
    expression: &[&str],
    key: &str,
    projections: &[(&str, bool)],
) -> bool {
    use moon_core::problem_report::clean::{Cleaner, KnownValues, Source};
    if !money_word(key) && !money_expression(expression, projections) {
        return false;
    }
    let Some(left) = prefix.trim_end().strip_suffix('=') else {
        return true;
    };
    let name = left
        .trim_end()
        .rsplit(|c: char| !c.is_alphanumeric() && !"_.-".contains(c))
        .next()
        .unwrap_or_default();
    if name.is_empty() {
        return true;
    }
    let mut cleaner = Cleaner::new(KnownValues::default()).expect("empty vocabulary");
    cleaner
        .log(&format!("{name}=XALPHA\n"), Source::Own)
        .text
        .contains("XALPHA")
}

/// Match a positional, numbered or named argument to its placeholder before checking the prefix.
fn invalid(
    ts: &[&str],
    bindings: &[(&str, bool)],
    projections: &[(&str, bool)],
    logged: bool,
) -> bool {
    let args = arguments(ts);
    let Some(index) = args
        .iter()
        .position(|arg| matches!(arg, [s] if s.contains('"')))
    else {
        return raw_name(ts, bindings, logged);
    };
    let template = args[index][0];
    let values = &args[index + 1..];
    if template.contains("«{")
        || values
            .iter()
            .any(|arg| raw_name(value(arg), bindings, logged))
    {
        return true;
    }
    let mut rest = template;
    let mut position = 0;
    while let Some((prefix, tail)) = rest.split_once('{') {
        if let Some(after) = tail.strip_prefix('{') {
            rest = after;
            continue;
        }
        let Some((field, after)) = tail.split_once('}') else {
            break;
        };
        rest = after;
        let key = field.split(':').next().expect("placeholder");
        let arg = if key.is_empty() {
            position += 1;
            values.get(position - 1)
        } else if let Ok(n) = key.parse::<usize>() {
            values.get(n)
        } else {
            values.iter().find(|arg| arg.starts_with(&[key, "="]))
        };
        if arg.is_none() && (private(key) || logged && indirect(key)) && !bound(bindings, key) {
            return true;
        }
        let captured = [key];
        let expr = arg.map_or(&captured[..], |arg| value(arg));
        if logged && unprotected_money(prefix, expr, key, projections) {
            return true;
        }
        if ["core ", "core=", "strat ", "group ", "preset "]
            .iter()
            .any(|word| prefix.ends_with(word))
            && arg.map_or_else(
                || bound(bindings, key),
                |arg| {
                    let expr = value(arg);
                    expr.windows(2).any(|p| label(p[0]) && p[1] == "(")
                        || expr.iter().any(|token| bound(bindings, token))
                },
            )
        {
            return true;
        }
    }
    false
}

/// Recognize log writers and errors whose text may later appear in an interpolated error chain.
fn writer(before: &[&str]) -> bool {
    matches!(
        before,
        [.., "log", ":", ":", _, "!"]
            | [
                ..,
                "log" | "format" | "format_args" | "anyhow" | "bail" | "ensure",
                "!"
            ]
            | [.., "Err" | "market_diag"]
            | [
                ..,
                ".",
                "context" | "with_context" | "map_err" | "ok_or" | "ok_or_else"
            ]
            | [.., "detect_diag" | "order_diag", ":", ":", "line"]
            | [.., "stall", ":", ":", _]
            | [.., "order_diag", "!"]
    )
}

/// A conditional field ends at its comma or the owner's brace, even when it has no body.
fn after_test_item(ts: &[&str]) -> usize {
    let mut i = 0;
    let mut angles = 0usize;
    while i < ts.len() {
        match ts[i] {
            "{" => return i + close(&ts[i..]) + 1,
            "(" | "[" => i += close(&ts[i..]),
            "<" => angles += 1,
            ">" => angles = angles.saturating_sub(1),
            "," if angles == 0 => return i + 1,
            ";" => return i + 1,
            "}" | ")" => return i,
            _ => {}
        }
        i += 1;
    }
    i
}

/// A helper's path argument has no visible origin. Restrict this check to picker and drop sources,
/// where even an executable or a list of files can name an arbitrary private folder.
fn dialog_path(call: &[&str], installer: bool) -> bool {
    let private = |name: &str| {
        matches!(
            name,
            "path" | "paths" | "dir" | "dirs" | "chosen" | "exe" | "destination" | "key_path"
        ) || installer
            && matches!(name, "e" | "error")
            && !call.contains(&"file_failure")
            && !call.contains(&"install_failure")
    };
    call.iter().any(|token| {
        private(token)
            || matches!(*token, "display" | "to_string_lossy")
            || token
                .split('{')
                .skip(1)
                .any(|field| field.split([':', '}']).next().is_some_and(private))
    })
}

/// Check each call separately. Nested formatters inherit the outer writer's end position.
fn offenders(source: &str, stall: bool) -> Vec<String> {
    let ts = tokens(source);
    let picks_files = ts.iter().any(|token| {
        matches!(
            *token,
            "prompt_for_paths" | "prompt_for_new_path" | "ExternalPaths"
        )
    });
    let mut bad = Vec::new();
    let mut bindings = Vec::new();
    let mut projections = Vec::new();
    let mut scopes = Vec::new();
    let mut writer_end = 0;
    let mut i = 0;
    while i < ts.len() {
        let tail = &ts[i..];
        if tail.starts_with(&["#", "[", "cfg", "(", "test", ")", "]"]) {
            i += 7;
            i += after_test_item(&ts[i..]);
            continue;
        } else if tail[0] == "{" {
            scopes.push((bindings.len(), projections.len()));
        } else if tail[0] == "}" {
            let (names, money) = scopes.pop().unwrap_or_default();
            bindings.truncate(names);
            projections.truncate(money);
        } else if tail[0] == "let" {
            let declaration = tail[1..].strip_prefix(&["mut"]).unwrap_or(&tail[1..]);
            let Some((name, rest)) = declaration.split_first() else {
                break;
            };
            let labelled = rest.strip_prefix(&["="]).is_some_and(|rhs| {
                rhs.windows(2)
                    .take_while(|p| !matches!(p[0], "(" | ";" | "{"))
                    .any(|p| label(p[0]) && p[1] == "(")
            });
            if labelled || bound(&bindings, name) {
                bindings.push((*name, labelled));
            }
            let money = rest.strip_prefix(&["="]).is_some_and(|rhs| {
                let rhs = rhs.strip_prefix(&["move"]).unwrap_or(rhs);
                if !rhs.starts_with(&["|"]) {
                    return false;
                }
                let Some(args_end) = rhs[1..].iter().position(|t| *t == "|") else {
                    return false;
                };
                let body = &rhs[args_end + 2..];
                let mut end = 0;
                while end < body.len() && !matches!(body[end], ";" | "}") {
                    if matches!(body[end], "(" | "[" | "{") {
                        end += close(&body[end..]);
                    }
                    end += 1;
                }
                money_expression(&body[..end], &projections)
            });
            if money || bound(&projections, name) {
                projections.push((*name, money));
            }
        } else if tail[0] == "fn" {
            // Forwarded Display arguments in the sequence, archive and streamer log helpers.
            bindings.clear();
            projections.clear();
            for (start, pair) in tail
                .windows(2)
                .take_while(|p| !matches!(p[0], "{" | ";"))
                .enumerate()
            {
                if matches!(pair, ["label" | "core_label" | "core", ":"])
                    && tail[start..]
                        .iter()
                        .take_while(|&&t| !matches!(t, "," | ")"))
                        .any(|&t| t == "Display")
                {
                    bindings.push((pair[0], true));
                }
            }
        } else if tail[0] == "("
            && (writer(&ts[..i]) || stall && ts[..i].ends_with(&["write", "!"]))
        {
            let end = close(tail);
            // Err in a match arm binds a value and constructs no message.
            if ts[..i].ends_with(&["Err"]) && tail[end + 1..].starts_with(&["=", ">"]) {
                i += end + 1;
                continue;
            }
            let call = &tail[1..end];
            if !matches!(&ts[..i], [.., "format" | "format_args", "!"]) {
                writer_end = writer_end.max(i + end);
            }
            let log = matches!(&ts[..i], [.., "log", ":", ":", _, "!"] | [.., "log", "!"]);
            if invalid(call, &bindings, &projections, i < writer_end)
                || picks_files && log && dialog_path(call, ts.contains(&"download_moonbot"))
            {
                bad.push(call.concat().replace(['\n', '\r'], ""));
            }
        }
        i += 1;
    }
    bad
}

/// A dead scanner must fail on real leaks, and must still admit ids and properly quoted names.
#[test]
fn log_labels_recognize_private_arguments_and_prefixes() {
    for bad in [
        r#"log::info!("files: {dirs:#?}, {dir}, {}", path.display());"#,
        r#"bail!("read {dir}");"#,
        r#"log::warn!("{}", core_label(id).identity());"#,
        r#"log::warn!("{}", row.path.display());"#,
        r#"let core = core_label(id); log::warn!("{}", core.identity());"#,
        r#"log::info!("core {}", crate::feed::core_label(id));"#,
        r#"let label = core_label(id); log::warn!("core={label}");"#,
        r#"log!(level, "{}", &server.name);"#,
        r#"detect_diag::line(&format!("strat={strat_name:?}"));"#,
        r#"anyhow!("bad {}", cfg.folder_path);"#,
        r#"bail!("«{name}»");"#,
        r#"result.with_context(|| format!("login: {login}"));"#,
        r#"result.context(session.name);"#,
        r#"order_diag::line(group_name);"#,
        r#"stall::line("{}", preset_name);"#,
        r#"log::warn!("{}: {name:?}", label);"#,
        r#"log::info!("{}", value().name);"#,
        r#"let name = core_label(id); let name = secret(); log::info!("{name}");"#,
        r#"struct A { #[cfg(test)] f: u8, } fn run() { log::info!("{title}"); }"#,
        r#"struct A { #[cfg(test)] f: u8 } fn run() { log::info!("{title}"); }"#,
        r#"anyhow::ensure!(ok, "bad {name}");"#,
        r#"log::warn!("limit {usd:.2}");"#,
        r#"log::info!("train {:+.2}", res.train.profit);"#,
        r#"let brief = |t: &Tally| { (t.n, t.profit) }; log::info!("base {:?}", brief(t));"#,
        r#"let brief = |t| t.profit; log::info!("answer {:?}", tally.map(brief));"#,
        r#"log::info!("held {holdout_profit}");"#,
        r#"log::info!("fitted {}", format!("vs {:?}", v.map(|b| b.profit)));"#,
        r#"log::info!("{}", if run { format!("profit={}", a.profit) } else { b.profit });"#,
        r#"log::warn!("unsafe={:.2}", row.wallet_balance.abs());"#,
        r#"log::warn!("unsafe={v}", v = get(&row.pnl_usdt));"#,
        r#"log::warn!("unsafe={total_profit}");"#,
        r#"market_diag(format!("left={}", row.remainingSize));"#,
        r#"log::warn!("unsafe={1:?}", 0, order.notional);"#,
        r#"Err(format!("bad {subject}"));"#,
        r#"value.map_err(|_| format!("bad {title}"));"#,
        r#"value.ok_or(format!("bad {label}"));"#,
        r#"format!("bad {login}");"#,
        r#"format!("«{x}»");"#,
        r#"log::info!("{price}/{size}");"#,
        r#"log::info!("transfer {}", qty);"#,
        r#"log::info!("order {size}", size = order.amount);"#,
        r#"log::info!("{}", format_args!("{title}"));"#,
        r#"log::warn!("«{ticker}»");"#,
        r#"fn send(core: &dyn Display) { log::info!("core {core}"); }"#,
        r#"result.with_context(|| format!("invalid {subject}"));"#,
        r#"format!("{} strat {1}", id, strat_label(sid, name));"#,
    ] {
        assert!(!offenders(bad, false).is_empty(), "missed {bad}");
    }
    for good in [
        r#"log::info!("core {core}");"#,
        r#"format!("{}", core_label(id).identity());"#,
        r#"format!("{name} {title} {subject} {label} {usd} {size} {qty} {}", row.name);"#,
        r#"log::info!("usd={usd:.2}");"#,
        r#"let brief = |t| t.profit; log::info!("answer_profit={:?}", tally.map(brief));"#,
        r#"let brief = |t: &serde_json::Value| t.get("error"); log::info!("error {:?}", brief(t));"#,
        r#"log::info!("train_profit={:+.2} vs base_profit={:?}", train.profit, base.map(|b| b.profit));"#,
        r#"log::info!("fitted {}", format!("holdout_profit={}", h.profit));"#,
        r#"log::info!("qty_full={} tp_b={}", wallet.amount, balance);"#,
        r#"log::info!("price={}", "size");"#,
        r#"match result { Err(name) => show(name), _ => {} }"#,
        r#"let name = core_label(id); { let name = title; } log::info!("{name}");"#,
        r#"log::info!("{}", group_label(&anything.name));"#,
        r#"let name = group_label(&s.group); log::info!("{name}");"#,
        r#"let label = core_label(id); log::info!("{label} size={size:.8} qty={qty}");"#,
        r#"log::info!("{} {}", core_label(id), group_label(&s.group));"#,
        r#"format!("core {} {}", id, strat_label(sid, &strategy.name));"#,
        r#"/* log!("«{x}»"); */ log::debug!("https://example.org"); // bail!("{login}")"#,
        r#"fn a() { let x = core_label(id); } fn b() { log!("core {x}"); }"#,
    ] {
        assert!(offenders(good, false).is_empty(), "false alarm {good}");
    }
}

/// A user-selected path must stay out of both success and failure records, even through Debug.
#[test]
fn log_labels_cover_file_pickers_and_drops() {
    for bad in [
        r#"cx.prompt_for_paths(opts); log::warn!("read {}", path.display());"#,
        r#"cx.prompt_for_new_path(home, None); log::info!("wrote {dir:?}");"#,
        r#"fn drop(p: ExternalPaths) { log::info!("files: {dirs:#?}"); }"#,
        r#"cx.prompt_for_paths(opts); log::info!("started from {}", exe.display());"#,
        r#"fn download_moonbot() { cx.prompt_for_paths(opts); log::warn!("failed: {e:#}"); }"#,
        r#"cx.prompt_for_paths(opts); log::error!("{}", format!("{path:?}"));"#,
    ] {
        assert!(!offenders(bad, false).is_empty(), "missed {bad}");
    }
    let window = r#"cx.prompt_for_paths(opts); show(format!("{}", path.display()));"#;
    assert!(offenders(window, false).is_empty());
}

/// Exceptions must still describe an actual violation, so obsolete exemptions cannot accumulate.
#[test]
fn log_labels_cover_production_sources() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates");
    let mut files = Vec::new();
    for entry in fs::read_dir(root).expect("workspace crates") {
        let src = entry.expect("crate entry").path().join("src");
        if src.is_dir() {
            rust_sources(&src, &mut files);
        }
    }
    assert!(files.len() > 100, "empty or incomplete source walk");
    let allowed = fs::read_to_string(root.join("moon-core/tests/log_labels/exceptions.txt"))
        .expect("documented exceptions");
    let mut exceptions: Vec<_> = allowed
        .lines()
        .filter(|s| !s.trim().is_empty())
        .map(|line| {
            let mut pieces = line.split(" | ");
            let file = pieces.next().expect("file");
            let fragment = pieces.next().expect("fragment");
            let reason = pieces.next().expect("reason");
            assert!(!fragment.is_empty() && !reason.is_empty() && pieces.next().is_none());
            (file, fragment, false)
        })
        .collect();
    let mut failures = Vec::new();
    for path in files {
        let file = path
            .strip_prefix(root)
            .expect("crate source")
            .to_string_lossy()
            .replace('\\', "/");
        let source = fs::read_to_string(&path).expect("read Rust source");
        for call in offenders(&source, file.ends_with("/stall.rs")) {
            if let Some((_, _, used)) = exceptions
                .iter_mut()
                .find(|(f, part, _)| *f == file && call.contains(part))
            {
                *used = true;
            } else {
                failures.push(format!("{file} | {call}"));
            }
        }
    }
    for (file, fragment, used) in exceptions {
        if !used {
            failures.push(format!("stale: {file} | {fragment}"));
        }
    }
    failures.sort();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
