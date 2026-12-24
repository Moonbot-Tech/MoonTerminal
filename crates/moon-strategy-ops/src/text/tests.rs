use super::*;

/// The library and MoonBot read the block line by line: the header first and once, a value never
/// spilling onto a line of its own.
#[test]
fn a_block_keeps_its_header_and_one_line_a_field() {
    let mut text = String::new();
    let fields = [("active", "0"), ("FVersion", "3"), ("Comment", "a\r\nb\nc")];
    push_strategy(&mut text, true, fields);
    assert_eq!(
        text,
        "##Begin_Strategy\r\n   Active=-1\r\n   FVersion=12\r\n  Comment=a b c\r\n##End_Strategy\r\n"
    );
}
