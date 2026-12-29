//! Only named fields from the two writers may appear in the crash section.

use super::*;
use crate::problem_report::runs::CrashRecord;

/// Populate only the record and platform supplied by the isolated writer.
fn fields(crash: &CrashRecord, platform: Platform) -> Section {
    let facts = CrashFacts {
        crash: crash.clone(),
        run: None,
        platform,
        main_thread: None,
        posix_system: None,
    };
    section(&facts, &SystemFacts::default()).unwrap()
}

/// Join fixture fields to inspect the allowlist independently of redaction.
fn render(crash: &CrashRecord, platform: Platform) -> String {
    fields(crash, platform)
        .into_iter()
        .map(|line| {
            line.into_iter()
                .map(|f| match f {
                    Field::Literal(s) | Field::ForCleaner(s) | Field::Code(s) => s,
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Even an injected process suffix and module folder must disappear before cleaning.
#[test]
fn windows_fields_are_rebuilt() {
    let crash = CrashRecord {
        native: Some(Incident {
            at: 1_704_153_600_000,
            thread: Some("12".into()),
            code: Some("3221225477".into()),
            address: Some("4096".into()),
            process: Some("process: working_set=12MiB (peak 13MiB) handles=4 WM_CHAR typed".into()),
            frames: vec![r"private\folder\module.dll +0x18".into()],
            dump: Some("written".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let text = render(&crash, Platform::Windows);
    assert!(text.contains("02.01 00:00:00 UTC"));
    assert!(text.contains("code=0xC0000005 at instruction 0x0000000000001000"));
    assert!(text.contains("working_set=12MiB (peak 13MiB)"));
    assert!(text.contains("module.dll+0x18"));
    assert!(text.contains("dump: written"));
    for forbidden in ["private", "folder", "typed", "WM_CHAR"] {
        assert!(!text.contains(forbidden))
    }
}

/// Missing evidence stays unknown and no Windows counters are invented on Unix.
#[test]
fn partial_native_record() {
    let crash = CrashRecord {
        native: Some(Incident {
            at: 1000,
            code: Some("11".into()),
            process: Some("rss_mb=8 gdi_objects=55".into()),
            dump: Some("written".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let text = render(&crash, Platform::Posix);
    assert!(text.contains("SIGSEGV (11) code=неизвестно at address неизвестно"));
    assert!(text.contains("rss_mb=8"));
    for forbidden in ["dump", "modules", "gdi", "GPU", "DLL"] {
        assert!(!text.contains(forbidden))
    }
}

/// A dependency mentioning our crate must not pass the frame filter. Payloads need cleaning.
#[test]
fn panic_marks_untrusted_fields() {
    let crash = CrashRecord {
        panics: vec![Incident {
            at: 1000,
            text: Some("payload".into()),
            thread: Some("worker".into()),
            location: Some("outside/folder/source.rs:12".into()),
            frames: vec![
                "std std::panic".into(),
                "moon_core moon_core::feed::sample".into(),
                "other moon_core::wrong".into(),
            ],
            ..Default::default()
        }],
        ..Default::default()
    };
    let fields = fields(&crash, Platform::Posix);
    let external: Vec<_> = fields
        .into_iter()
        .flatten()
        .filter_map(|field| match field {
            Field::ForCleaner(s) | Field::Code(s) => Some(s),
            Field::Literal(_) => None,
        })
        .collect();
    assert_eq!(
        external,
        [
            "source.rs:12",
            "payload",
            "worker",
            "moon_core::feed::sample"
        ]
    );
}

/// Stripped stacks keep both writers' offsets, but a panic includes only our image.
#[test]
fn stripped_frames_keep_own_offsets_on_both_platforms() {
    let event = Incident {
        at: 1000,
        frames: vec![
            r"private\MoonTerminal.exe+0x1f".into(),
            "private/moonterminal +0x002A".into(),
            "HiddenModule+0x42".into(),
            "HiddenModule +0x43".into(),
            "moonterminal+0x1x".into(),
            "moonterminal+0x12345678901234567".into(),
        ],
        ..Default::default()
    };
    for platform in [Platform::Windows, Platform::Posix] {
        for panic in [false, true] {
            let crash = CrashRecord {
                native: (!panic).then(|| event.clone()),
                panics: if panic { vec![event.clone()] } else { vec![] },
                ..Default::default()
            };
            let text = render(&crash, platform);
            assert!(text.contains("0: moonterminal+0x1f\n   1: moonterminal+0x002A"));
            assert_eq!(text.contains("2: HiddenModule+0x42"), !panic);
            assert_eq!(text.contains("3: HiddenModule+0x43"), !panic);
            assert_eq!(text.contains("HiddenModule"), !panic);
            for forbidden in ["private", "0x1x", "0x12345678901234567"] {
                assert!(!text.contains(forbidden));
            }
        }
    }
}

/// A trait name can be foreign even though the receiver belongs to the terminal.
#[test]
fn qualified_receivers_keep_only_our_crates() {
    for raw in [
        "<moonterminal <moonterminal::X as gpui::Render>::render",
        "moonterminal <moonterminal::X as gpui::Render>::render",
        "&moon_core &moon_core::X::read",
        "<&mut moon_core <&mut moon_core::X as Iterator>::next",
        "moon_core <&mut moon_core::X as Iterator>::next",
        "dyn moon_app dyn moon_app::Work",
    ] {
        assert!(frame(raw, true).is_some(), "{raw}");
    }
    assert!(frame("<other <other::X as moon_core::Run>::run", true).is_none());
    assert!(frame("other <moonterminal::X as gpui::Render>::render", true).is_none());
}

/// An abort may trigger a second native record. Its address cannot replace the panic site.
#[test]
fn aborted_panic_owns_the_crash_section() {
    let crash = CrashRecord {
        panics: vec![Incident {
            at: 1000,
            aborted: true,
            location: Some("moon_core/src/feed.rs:12:8".into()),
            text: Some("cause".into()),
            ..Default::default()
        }],
        native: Some(Incident {
            at: 2000,
            ..Default::default()
        }),
        ..Default::default()
    };
    let text = render(&crash, Platform::Windows);
    assert!(text.contains("PANIC at moon_core/src/feed.rs:12:8: cause"));
    assert!(!text.contains("NATIVE CRASH"));
}

/// The name cleaner skips module paths, so prose disguised as a symbol must stop at the crate.
#[test]
fn frames_require_complete_rust_symbols() {
    for symbol in [
        "moon_core::SAMPLE RED",
        "moon_core::this is a sentence",
        "moon_core::work::call secret",
        "moon_core::work::<SAMPLE RED>::call",
        "moon_core::work::<T",
        "moon_core::work::call=secret",
    ] {
        assert_eq!(
            frame(&format!("moon_core {symbol}"), true).as_deref(),
            Some("moon_core")
        );
    }
    for (module, symbol) in [
        (
            "<impl core",
            "<impl core::fmt::Display for moon_core::X>::fmt",
        ),
        ("moon_core", "<T as Trait>::call"),
        (
            "moon_core",
            "moon_core::work::<T, Vec<U>>::call::{{closure}}::h0123456789abcdef",
        ),
        ("<&mut moon_core", "<&mut moon_core::X as Iterator>::next"),
    ] {
        assert_eq!(
            frame(&format!("{module} {symbol}"), true).as_deref(),
            Some(symbol)
        );
    }
    assert!(
        frame(
            "<impl moon_core <impl moon_core::Trait for other::X>::call",
            true
        )
        .is_none()
    );
}

/// Requiring Rust source identifiers loses MSVC method, closure and type names.
#[test]
fn windows_backtrace_symbols_keep_the_call_site() {
    for path in [
        "std::backtrace_rs::backtrace::win64::trace",
        "std::backtrace_rs::backtrace::trace_unsynchronized",
        "std::backtrace::Backtrace::create",
        "std::backtrace::Backtrace::force_capture",
        "m::impl$0::fmt<tuple$<u8,ref$<str$> > >",
        "core::fmt::impl$82::fmt<m::Panel<tuple$<u8,ref$<str$> > > >",
        "core::fmt::write",
        "core::fmt::Write::write_fmt::impl$1::spec_write_fmt",
        "core::fmt::Write::write_fmt",
        "alloc::fmt::format::format_inner",
        "alloc::fmt::format::closure$0",
        "enum2$<core::option::Option<ref$<str$> > >::map_or_else<ref$<str$>,alloc::string::String,alloc::fmt::format::closure_env$0,alloc::string::String (*)(ref$<str$>)>",
        "alloc::fmt::format",
        "m::impl$1::draw::closure$0",
        "m::impl$1::draw",
        "m::main",
        "core::ops::function::FnOnce::call_once<void (*)(),tuple$<> >",
        "std::sys::backtrace::__rust_begin_short_backtrace<void (*)(),tuple$<> >",
        "std::rt::lang_start::closure$0<tuple$<> >",
        "std::rt::lang_start_internal::closure$0",
        "std::panicking::catch_unwind::do_call",
        "std::panicking::catch_unwind",
        "std::panic::catch_unwind",
        "std::rt::lang_start_internal",
        "std::rt::lang_start<tuple$<> >",
        "main",
        "invoke_main",
        "__scrt_common_main_seh",
        "BaseThreadInitThunk",
        "RtlUserThreadStart",
        "handler<unsafe extern \"C\" fn(*const u8),dyn Iterator<Item=u8>>",
    ] {
        let symbol = format!("moon_core::{path}");
        assert_eq!(frame(&format!("moon_core {symbol}"), true), Some(symbol));
    }
}
