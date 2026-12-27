use std::path::PathBuf;

use super::{other_name, with_ending};

/// The system's dialog gives back the name as it was typed: the ending is the file's all the same,
/// and one that is there is not doubled.
///
/// Mutation: put the ending on every name, and a kept one becomes `shots.zip.zip`.
#[test]
fn a_typed_name_gets_its_ending() {
    let of = |typed: &str| with_ending(PathBuf::from(typed), "Shots.zip", |_| false);
    assert_eq!(of("D:/out/mine"), PathBuf::from("D:/out/mine.zip"));
    for ext in ["csv", "xlsx", "json"] {
        let typed = PathBuf::from("october");
        let named = with_ending(typed, &format!("out.{ext}"), |_| false);
        assert_eq!(named, PathBuf::from(format!("october.{ext}")));
    }
    assert_eq!(of("D:/out/mine.ZIP"), PathBuf::from("D:/out/mine.ZIP"));
    // A dot of a date is no ending.
    assert_eq!(of("D:/out/24.12"), PathBuf::from("D:/out/24.12.zip"));
}

/// The system asked about the name as it was typed. The file the ending makes of it is another one,
/// and is not written over.
///
/// Mutation: only add the ending, and "mine" typed over a "mine.zip" destroys it unasked.
#[test]
fn a_file_nobody_was_asked_about_is_not_written_over() {
    let taken = |path: &std::path::Path| path == std::path::Path::new("D:/out/mine.zip");
    let of = |typed: &str| with_ending(PathBuf::from(typed), "Shots.zip", taken);
    assert_eq!(of("D:/out/mine"), PathBuf::from("D:/out/mine (2).zip"));
    assert_eq!(
        of("D:/out/mine.zip"),
        PathBuf::from("D:/out/mine.zip"),
        "asked about"
    );
}

/// A collection made because the asked one could not be written is told from it by its name.
///
/// Mutation: keep the name, and two sets of one name stand in the list.
#[test]
fn a_second_collection_has_a_name_of_its_own() {
    let taken = |name: &str| ["Shots", "Shots (2)"].contains(&name);
    assert_eq!(other_name("Shots", taken), "Shots (3)");
    assert_eq!(other_name("Shots", |_| false), "Shots (2)");
}
