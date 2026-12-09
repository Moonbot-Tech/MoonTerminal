//! LEB128 varints and zigzag, shared by the market plane's byte layouts.
//!
//! The price recorder's segment blobs and the trade cache's packed prints both write integers
//! this way; one copy keeps the two layouts from drifting apart on how a varint is read.

/// Zigzag, so a small negative value stays short as a varint.
#[doc(hidden)]
pub fn zigzag(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

/// The inverse of [`zigzag`].
#[doc(hidden)]
pub fn unzigzag(z: u64) -> i64 {
    ((z >> 1) as i64) ^ -((z & 1) as i64)
}

/// Append `v` as a LEB128 varint: seven bits a byte, low first, the high bit set on every byte
/// but the last.
#[doc(hidden)]
pub fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// A LEB128 varint at the head of `bytes`: its value and the bytes it took, or `None` for one
/// that runs past the end or past 64 bits.
#[doc(hidden)]
pub fn get_varint(bytes: &[u8]) -> Option<(u64, usize)> {
    let mut v = 0u64;
    for (i, &b) in bytes.iter().enumerate().take(10) {
        v |= u64::from(b & 0x7f) << (7 * i);
        if b & 0x80 == 0 {
            return Some((v, i + 1));
        }
    }
    None
}

#[cfg(test)]
mod tests;
