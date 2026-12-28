//! Address and local directory redaction for everything that reaches a log.
//!
//! Cores are identified by NAME in the log; their address is not. Our own log calls simply do not
//! format one, but two sources we do not own still carry addresses into the same output: moonproto
//! (`server address resolve failed for <host>:<port>`, NTP and socket lines) and the MoonBot core's
//! own `ServerLog` text. [`super`] describes which sink calls this and why.
//!
//! Only configured DNS names are private. Masking every dotted word would swallow exchange
//! endpoints, file names and symbols.
//!
//! The scan is hand-rolled rather than a regex — `regex` is already in the tree, so this is not
//! about dependencies: the accept rules need lookbehind (an address may not start mid-token) and
//! rejections a pattern cannot express (a version, a clock, a Rust path). It runs on every log line,
//! including the high-volume core stream, so a line without an address is returned borrowed and
//! allocates nothing.

use std::borrow::Cow;
use std::path::Path;
use std::sync::RwLock;

/// Keep old hosts masked while a replaced connection can still emit diagnostics.
static KNOWN: RwLock<Known> = RwLock::new(Known {
    roots: Vec::new(),
    hosts: Vec::new(),
});

/// Roots precede hosts so a dotted component cannot split a private directory.
#[derive(Default)]
struct Known {
    roots: Vec<(String, &'static str)>,
    hosts: Vec<String>,
}

/// Resolve aliases before taking the logger lock, since a root may be on a network drive.
pub(super) fn init_paths() {
    let mut paths = Known::default();
    paths.add_paths(&std::env::temp_dir(), "<temp>");
    paths.add_paths(&crate::config::paths::data_dir_raw(), "<data>");
    if let Some(home) = dirs::home_dir() {
        paths.add_paths(&home, "<home>");
    }
    KNOWN
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .roots = paths.roots;
}

/// Remember configured DNS endpoints only. Literal addresses already have their own scanner.
pub fn remember_endpoints<'a>(endpoints: impl IntoIterator<Item = &'a str>) {
    use crate::config::{CoreHost, parse_endpoint_override};

    let names = endpoints.into_iter().filter_map(|text| {
        let CoreHost::Name(host) = parse_endpoint_override(text).ok()??.host? else {
            return None;
        };
        Some(host)
    });
    for host in names {
        let mut known = KNOWN
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !known.hosts.contains(&host) {
            known.hosts.push(host);
        }
    }
}

impl Known {
    /// Keep the launch spelling even when the directory does not exist yet.
    fn add_paths(&mut self, path: &Path, mask: &'static str) {
        self.add_root(path, mask);
        if let Ok(resolved) = path.canonicalize() {
            self.add_root(&resolved, mask);
        }
    }

    /// A drive or filesystem root alone would match unrelated paths.
    fn add_root(&mut self, path: &Path, mask: &'static str) {
        if !path.is_absolute() {
            return;
        }
        let text = path.to_string_lossy();
        // A share itself can be the resolved target of a mapped drive.
        if path.parent().is_none() && !(cfg!(windows) && windows_path(&text).0) {
            return;
        }
        let root = text.trim_end_matches(std::path::is_separator);
        if !root.is_empty() && !self.roots.iter().any(|(known, _)| known == root) {
            self.roots.push((root.to_owned(), mask));
            if cfg!(target_os = "macos") && mask == "<home>" {
                self.roots.push((mac_home_alias(root), mask));
            }
            // A verbatim prefix on a shorter home must not give it priority over nested data.
            self.roots.sort_by_key(|(root, _)| {
                let path = if cfg!(windows) {
                    windows_path(root).1
                } else {
                    root
                };
                std::cmp::Reverse(path.len())
            });
        }
    }

    /// Only match complete host names and complete path components at a token boundary.
    fn at(&self, msg: &str, i: usize) -> Option<(usize, &'static str)> {
        let bytes = msg.as_bytes();
        if !self.roots.is_empty()
            && (bytes[i] == b'/'
                || bytes[i] == b'\\'
                || cfg!(windows) && bytes.get(i + 1) == Some(&b':'))
        {
            let tail = msg.get(i..)?;
            for (root, mask) in &self.roots {
                if let Some(len) = root_len(tail, root, cfg!(windows)) {
                    return Some((i + len, mask));
                }
            }
        }
        if !self.hosts.is_empty()
            && bytes[i].is_ascii_alphanumeric()
            && !msg
                .get(..i)?
                .ends_with(|c: char| c == '-' || c.is_alphanumeric())
        {
            for host in &self.hosts {
                let end = i + host.len();
                if bytes
                    .get(i..end)
                    .is_some_and(|s| s.eq_ignore_ascii_case(host.as_bytes()))
                {
                    let rest = msg.get(end..)?;
                    if !rest
                        .strip_prefix('.')
                        .unwrap_or(rest)
                        .starts_with(|c: char| c.is_alphanumeric() || matches!(c, '-' | '_'))
                    {
                        let after_port = port_suffix(bytes, end);
                        if host.contains('.') || after_port > end {
                            return Some((after_port, MASK));
                        }
                    }
                }
            }
        }
        None
    }
}

/// A home on the writable volume can also appear under the unified macOS filesystem.
fn mac_home_alias(home: &str) -> String {
    const DATA: &str = "/System/Volumes/Data";
    match home.strip_prefix(DATA).filter(|path| path.starts_with('/')) {
        Some(path) => path.to_owned(),
        None => format!("{DATA}{home}"),
    }
}

/// Separate the UNC marker from the path so two leading slashes cannot become one Debug escape.
/// Canonicalization may add a verbatim prefix to either a drive or a share.
fn windows_path(text: &str) -> (bool, &str) {
    let Some(rest) = text
        .strip_prefix(r"\\\\")
        .or_else(|| text.strip_prefix(r"\\"))
        .or_else(|| text.strip_prefix("//"))
    else {
        return (false, text);
    };
    let Some(path) = rest.strip_prefix('?').and_then(strip_separator) else {
        return (true, rest);
    };
    if let Some(share) = path
        .get(..3)
        .filter(|s| s.eq_ignore_ascii_case("UNC"))
        .and_then(|_| path.get(3..))
        .and_then(strip_separator)
    {
        return (true, share);
    }
    (false, path)
}

/// Debug output doubles a backslash but leaves a forward slash alone.
fn strip_separator(text: &str) -> Option<&str> {
    text.strip_prefix(r"\\")
        .or_else(|| text.strip_prefix(['/', '\\']))
}

/// Windows path comparisons ignore separator direction and case, including non-ASCII home names.
fn root_len(text: &str, root: &str, windows: bool) -> Option<usize> {
    let rest = if windows {
        let (unc, path) = windows_path(text);
        let (root_unc, root) = windows_path(root);
        if unc != root_unc {
            return None;
        }
        let mut chars = path.chars();
        for expected in root.chars() {
            if matches!(expected, '/' | '\\') {
                chars = strip_separator(chars.as_str())?.chars();
                continue;
            }
            let actual = chars.next()?;
            if !actual.eq_ignore_ascii_case(&expected)
                && !actual.to_lowercase().eq(expected.to_lowercase())
            {
                return None;
            }
        }
        chars.as_str()
    } else {
        text.strip_prefix(root)?
    };
    (rest.is_empty()
        || rest.starts_with(|c: char| {
            c.is_whitespace() || "/\"':,;)]}>".contains(c) || windows && c == '\\'
        }))
    .then_some(text.len() - rest.len())
}

/// Placeholder written in place of an address (and its port, when one follows).
const MASK: &str = "<addr>";

/// Longest colon run worth scanning as an IPv6 literal; the longest legal form is 45 characters,
/// and the extra room lets a trailing `:port` or a malformed tail be seen and rejected as a whole.
const MAX_IPV6: usize = 64;

/// A file dialog or writer can embed a private path even in the innermost error.
/// Keep the OS cause when available and use the caller's fixed category otherwise.
pub fn file_failure(error: &anyhow::Error, category: &'static str) -> String {
    let Some(io) = error.downcast_ref::<std::io::Error>() else {
        return category.to_owned();
    };
    match io.raw_os_error() {
        Some(code) => format!("{category}: {:?} (os error {code})", io.kind()),
        None => format!("{category}: {:?}", io.kind()),
    }
}

/// Remove addresses and the current connection's configured key before text is bounded.
pub(crate) fn core_diagnostic(text: &str, key: &str) -> String {
    if key.len() >= 8 && text.contains(key) {
        literal_addresses(&text.replace(key, "[core key]")).into_owned()
    } else {
        literal_addresses(text).into_owned()
    }
}

/// Station messages preserve configured names and folders while masking literal addresses.
pub fn literal_addresses(msg: &str) -> Cow<'_, str> {
    mask_line(msg, &Known::default())
}

/// A fault may interrupt the thread updating the redaction registry.
pub(super) fn crash_text(msg: &str) -> Cow<'_, str> {
    match KNOWN.try_read() {
        Ok(known) => mask_line(msg, &known),
        Err(_) => Cow::Owned("[redaction unavailable]".into()),
    }
}

/// Mask configured roots and DNS names alongside literal addresses and their ports.
///
/// A colon run counts as IPv6 only in the shapes [`is_ipv6_text`] admits, so clocks, durations and
/// colon-separated ids survive. A dotted quad counts as IPv4 on a token boundary with every octet
/// in `0..=255`: `v8.1.2.3` and a five-component version keep their text, but a BARE four-component
/// version (`8.5.1.212`) is indistinguishable from an address and is masked — deliberately, since
/// hiding the address is what this exists for.
///
/// Args:
///     msg: One log line, in any language and encoding valid UTF-8 allows.
///
/// Returns:
///     The input borrowed unchanged when it holds no address, or an owned redacted copy.
pub fn addresses(msg: &str) -> Cow<'_, str> {
    if std::thread::panicking() {
        return crash_text(msg);
    }
    let known = KNOWN
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    mask_line(msg, &known)
}

/// Scan once and allocate only after the first match.
fn mask_line<'a>(msg: &'a str, known: &Known) -> Cow<'a, str> {
    let bytes = msg.as_bytes();
    let mut out: Option<String> = None;
    // Start of the tail not yet copied into `out`; everything before it is already emitted.
    let mut copied = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if !is_boundary(bytes, i) {
            i += 1;
            continue;
        }
        let Some((end, mask)) = known
            .at(msg, i)
            .or_else(|| match_address(bytes, i).map(|end| (port_suffix(bytes, end), MASK)))
        else {
            i += 1;
            continue;
        };
        let buf = out.get_or_insert_with(|| String::with_capacity(msg.len()));
        buf.push_str(&msg[copied..i]);
        buf.push_str(mask);
        copied = end;
        i = end;
    }
    match out {
        Some(mut buf) => {
            buf.push_str(&msg[copied..]);
            Cow::Owned(buf)
        }
        None => Cow::Borrowed(msg),
    }
}

/// Whether an address may start at `i`: the previous byte must not continue a token, so the tail of
/// a version (`v8.1.2.3`), an identifier or a longer number is never taken for an address.
///
/// A colon or hyphen does NOT continue a token here, because the core writes `host:10.0.0.7` and
/// `10.0.0.1-10.0.0.9` without spaces. IPv6 needs the stricter rule; see [`match_address`].
fn is_boundary(bytes: &[u8], i: usize) -> bool {
    let Some(prev) = i.checked_sub(1).map(|p| bytes[p]) else {
        return true;
    };
    !(prev.is_ascii_alphanumeric() || matches!(prev, b'.' | b'_'))
}

/// End index of the address starting at `i`, in either family, brackets and zone id included.
///
/// The caller has already established [`is_boundary`]; IPv6 additionally refuses to start after a
/// colon, or the scan would begin mid-path in `moon_core::feed::live`, whose segments are hex.
fn match_address(bytes: &[u8], i: usize) -> Option<usize> {
    if bytes[i] == b'[' {
        // `[::]:port` is the unspecified bind address; its empty literal fails the ordinary rules.
        let inner = if bytes[i + 1..].starts_with(b"::]") {
            i + 3
        } else {
            // Both families appear in brackets: `[::1]:3000` from a dual-stack bind, `[10.0.0.1]:80`
            // from a URL.
            match ipv6(bytes, i + 1) {
                Some(end) => zone_suffix(bytes, end),
                None => ipv4(bytes, i + 1)?,
            }
        };
        return (bytes.get(inner) == Some(&b']')).then_some(inner + 1);
    }
    if let Some(end) = ipv4(bytes, i) {
        return Some(end);
    }
    if i.checked_sub(1).is_some_and(|p| bytes[p] == b':') {
        return None;
    }
    Some(zone_suffix(bytes, ipv6(bytes, i)?))
}

/// End index past a `%zone` interface suffix at `end`, or `end` itself when none follows. A zone id
/// names the local interface, which is machine identity of the same kind as the address.
fn zone_suffix(bytes: &[u8], end: usize) -> usize {
    if bytes.get(end) != Some(&b'%') {
        return end;
    }
    let mut pos = end + 1;
    while pos < bytes.len() && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'.') {
        pos += 1;
    }
    if pos == end + 1 { end } else { pos }
}

/// End index of a dotted-quad IPv4 literal starting at `i`.
fn ipv4(bytes: &[u8], i: usize) -> Option<usize> {
    let mut pos = i;
    for octet in 0..4 {
        if octet > 0 {
            if bytes.get(pos) != Some(&b'.') {
                return None;
            }
            pos += 1;
        }
        let start = pos;
        let mut value = 0u16;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() && pos - start < 3 {
            value = value * 10 + u16::from(bytes[pos] - b'0');
            pos += 1;
        }
        if pos == start || value > 255 {
            return None;
        }
    }
    ends_token(bytes, pos)
}

/// `pos` when the token ends there, or `None` when the following byte continues it.
///
/// A fifth dotted component means a version string, not an address; a sentence-ending dot does not,
/// so a dot only continues the token when a digit follows it.
fn ends_token(bytes: &[u8], pos: usize) -> Option<usize> {
    match bytes.get(pos) {
        Some(b'.') => bytes
            .get(pos + 1)
            .is_none_or(|b| !b.is_ascii_digit())
            .then_some(pos),
        Some(b) if b.is_ascii_alphanumeric() || *b == b'_' => None,
        _ => Some(pos),
    }
}

/// End index of an IPv6 literal starting at `i`, including the `::ffff:1.2.3.4` mapped form.
///
/// Also matches colon-separated hex runs of the same shape, such as a MAC address, which is the
/// intent: those identify a machine too.
fn ipv6(bytes: &[u8], i: usize) -> Option<usize> {
    let limit = (i + MAX_IPV6).min(bytes.len());
    let mut end = i;
    let mut colons = 0usize;
    while end < limit && (bytes[end].is_ascii_hexdigit() || bytes[end] == b':') {
        colons += usize::from(bytes[end] == b':');
        end += 1;
    }
    // A trailing colon is a separator unless it closes a `::`.
    while end > i && bytes[end - 1] == b':' && !(end - i >= 2 && bytes[end - 2] == b':') {
        end -= 1;
        colons -= 1;
    }
    // Cheap gates before validating the text: every accepted shape needs at least two colons, and a
    // run that continues into a word was never an address. Ordinary words start with hex letters
    // often enough that skipping this costs an allocation per word.
    if end <= i || colons < 2 {
        return None;
    }
    let mapped = bytes.get(end) == Some(&b'.');
    if !mapped
        && bytes
            .get(end)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
    {
        return None;
    }
    let text = std::str::from_utf8(&bytes[i..end]).ok()?;
    if !is_ipv6_text(text) {
        return None;
    }
    if mapped {
        // `::ffff:1.2.3.4`: the run stopped at the dot, so continue through the mapped IPv4 tail,
        // whose first octet is the last group scanned above. A dot that does NOT open a mapped tail
        // is just a sentence ending — the literal before it still has to be masked.
        let quad = text.rfind(':').map(|colon| i + colon + 1);
        return Some(quad.and_then(|start| ipv4(bytes, start)).unwrap_or(end));
    }
    Some(end)
}

/// Whether `text` is an address literal, judged by `std`'s own IPv6 parser plus two deliberate
/// deviations.
///
/// `std` settles the hard part — group widths, the single `::`, the `::ffff:1.2.3.4` tail — and it
/// already rejects the colon-separated counters foreign logs are full of (`1:02:03:04` uptime,
/// `0:00:01:23` elapsed, `abc:def:012:345` ids). The deviations: a MAC is accepted, because it
/// identifies a machine just as an address does; and a digit-free COMPRESSED literal is rejected,
/// because `feed::live` and `dead::beef` parse as valid IPv6 while being a Rust path and a word.
/// The uncompressed form needs no such guard — nothing writes seven colons by accident — so an
/// all-letter address such as `cafe:babe:dead:beef:cafe:babe:dead:beef` is still masked.
fn is_ipv6_text(text: &str) -> bool {
    if is_mac(text) {
        return true;
    }
    text.parse::<std::net::Ipv6Addr>().is_ok()
        && (!text.contains("::") || text.bytes().any(|b| b.is_ascii_digit()))
}

/// Whether `text` is a six-group MAC address (`aa:bb:cc:dd:ee:ff`).
fn is_mac(text: &str) -> bool {
    let mut groups = 0usize;
    for group in text.split(':') {
        if group.len() != 2 || !group.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
        groups += 1;
    }
    groups == 6
}

/// End index past a `:port` suffix at `end`, or `end` itself when no port follows the address.
///
/// `addr:port: message` is the shape moonproto errors take, so a following colon still ends the
/// port — [`ends_token`] treats it as a terminator.
fn port_suffix(bytes: &[u8], end: usize) -> usize {
    if bytes.get(end) != Some(&b':') {
        return end;
    }
    let start = end + 1;
    let mut pos = start;
    while pos < bytes.len() && bytes[pos].is_ascii_digit() && pos - start < 5 {
        pos += 1;
    }
    if pos == start {
        return end;
    }
    ends_token(bytes, pos).unwrap_or(end)
}

#[cfg(test)]
mod tests;
