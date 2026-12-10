//! Static contract for the one writer of each core's full safe-share configuration.

use super::support::*;

const SEQUENCE: &str = "moon-core-settings/src/sequence.rs";
const TRANSPORT: &str = "moon-core-settings/src/sequence/transport.rs";
const AUTOMATION: &str = "moon-core/src/feed/live/shared_config/automation.rs";

/// Read and normalize a source before scanning for call sites.
fn source(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()))
        .replace("\r\n", "\n")
}

/// Remove comments and whitespace so formatting does not hide a second call.
fn compact_code(text: &str) -> String {
    code_only(text).split_whitespace().collect()
}

/// Return one file entry per call across the workspace crates' production sources.
fn production_calls(crates: &Path, method: &str) -> Vec<String> {
    let mut files = Vec::new();
    for entry in fs::read_dir(crates).expect("read workspace crates") {
        let src = entry
            .expect("read workspace crate entry")
            .path()
            .join("src");
        if src.is_dir() {
            rust_sources(&src, &mut files);
        }
    }
    let method_call = format!(".{method}(");
    let qualified_call = format!("::{method}(");
    let mut calls = Vec::new();
    for path in files {
        let rel = path.strip_prefix(crates).expect("source under crates");
        if rel.iter().any(|part| part == "tests") || rel.ends_with("tests.rs") {
            continue;
        }
        let code = compact_code(&source(&path));
        let count = code.matches(&method_call).count() + code.matches(&qualified_call).count();
        let file = rel.to_string_lossy().replace('\\', "/");
        calls.extend(std::iter::repeat_n(file, count));
    }
    calls.sort();
    calls
}

/// The SDK write, transport call and sequencer funnel each have a fixed production owner.
#[test]
fn shared_config_has_one_live_sequence_writer() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let sequence = source(&crates.join(SEQUENCE));
    let transport = source(&crates.join(TRANSPORT));
    let automation = source(&crates.join(AUTOMATION));

    let transmit = compact_code(braced_body(&sequence, "fn transmit<"));
    assert_eq!(transmit.matches("::transmit_full(").count(), 1);
    let transmit_full = compact_code(braced_body(&sequence, "fn transmit_full<"));
    assert_eq!(transmit_full.matches(".send_full(").count(), 1);
    let moon_client = braced_body(&transport, "impl SharedConfigTransport for MoonClient");
    let send_full = compact_code(braced_body(moon_client, "fn send_full("));
    assert_eq!(send_full.matches(".send_shared_config(").count(), 1);
    let drive = compact_code(braced_body(&sequence, "fn drive<"));
    assert_eq!(drive.matches("::transmit_full(").count(), 1);
    assert_eq!(
        compact_code(&automation).matches(".seq.transmit(").count(),
        1
    );

    assert_eq!(
        production_calls(&crates, "send_shared_config"),
        [TRANSPORT],
        "only the MoonClient transport may call the SDK's full-config write"
    );
    assert_eq!(
        production_calls(&crates, "send_full"),
        [SEQUENCE],
        "only the sequencer may call the full-config transport"
    );
    let mut funnel_owners = production_calls(&crates, "transmit_full");
    funnel_owners.extend(production_calls(&crates, "transmit"));
    assert_eq!(funnel_owners.len(), 3, "the only calls are pinned above");
    funnel_owners.dedup();
    assert_eq!(
        funnel_owners,
        [SEQUENCE, AUTOMATION],
        "ordinary and automation writes must share the sequencer funnel"
    );
}
