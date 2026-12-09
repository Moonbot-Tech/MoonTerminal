use super::{get_varint, put_varint, unzigzag, zigzag};

/// Pin the stored bytes for a two-byte positive value and a small negative delta.
#[test]
fn stored_varints_keep_their_wire_bytes() {
    let mut bytes = Vec::new();
    put_varint(&mut bytes, 300);
    put_varint(&mut bytes, zigzag(-2));
    assert_eq!(bytes, [0xac, 0x02, 0x03]);
    assert_eq!(get_varint(&bytes), Some((300, 2)));
    assert_eq!(
        get_varint(&bytes[2..]).map(|(value, _)| unzigzag(value)),
        Some(-2)
    );
    assert_eq!(get_varint(&[0xac]), None);
}
