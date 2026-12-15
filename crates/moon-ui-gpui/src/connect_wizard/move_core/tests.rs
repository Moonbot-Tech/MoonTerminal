use super::{default_dir, stale_stream_text};
use crate::backend::core_move::StaleStream;

/// The folder goes into a shell command on the server: a core name with spaces, punctuation or
/// non-Latin letters must still give a plain word.
#[test]
fn the_offered_folder_is_a_plain_word() {
    assert_eq!(default_dir("HL Spot (Ядро) #2"), "mbhlspot2");
}

/// Breakage: a warning with nothing to warn about, or one that gives the other cores the port of
/// MoonProto along with the address, which the stream server field refuses.
#[test]
fn the_stream_note_names_each_address_and_stays_out_without_one() {
    let _locale = crate::test_locale::force("en");
    let new = "203.0.113.5:3302";
    assert_eq!(stale_stream_text(&StaleStream::default(), new), None);

    let text = stale_stream_text(
        &StaleStream {
            own: Some("198.51.100.7".parse().unwrap()),
            others: vec!["CORE_A".into(), "CORE_B".into()],
        },
        new,
    )
    .unwrap();
    assert!(text.contains("198.51.100.7"), "{text}");
    assert!(text.contains("CORE_A, CORE_B"), "{text}");
    assert!(text.contains("203.0.113.5"), "{text}");
    assert!(!text.contains("3302"), "{text}");
}
