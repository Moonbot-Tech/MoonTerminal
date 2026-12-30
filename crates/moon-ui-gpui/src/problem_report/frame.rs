//! A frame stamp painted in client coordinates while cover registration is armed.

use gpui::{Bounds, IntoElement, Styled as _, canvas, fill, point, px, rgb, size};
#[cfg(any(windows, target_os = "macos", test))]
use image::RgbImage;

const CELL: f32 = 4.;
const LEFT: f32 = 8.;
// Keep both the mark and its one-pixel erasure margin above the title glyphs.
const TOP: f32 = 2.;
const CELLS: usize = 42;

/// Bookend a little-endian frame number and its check byte with opposite colours.
fn encode(number: u32) -> [bool; CELLS] {
    let check = number.to_le_bytes().into_iter().fold(0xa5, |a, b| a ^ b);
    let bits = 1 | (u64::from(number) << 1) | (u64::from(check) << 33);
    std::array::from_fn(|i| bits & (1 << i) != 0)
}

/// Recover the frame number only if the contrast anchors and check byte match.
#[cfg(any(windows, target_os = "macos", test))]
fn decode(cells: [bool; CELLS]) -> Option<u32> {
    let mut number = 0;
    for (bit, set) in cells[1..33].iter().enumerate() {
        number |= u32::from(*set) << bit;
    }
    (encode(number) == cells).then_some(number)
}

/// Add as the last child of the full client root for each armed frame.
pub fn stamp(number: u32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            for (i, white) in encode(number).into_iter().enumerate() {
                let origin = bounds.origin + point(px(i as f32 * CELL), px(0.));
                window.paint_quad(fill(
                    Bounds::new(origin, size(px(CELL), px(CELL))),
                    rgb(if white { 0xffffff } else { 0 }),
                ));
            }
        },
    )
    .absolute()
    .left(px(LEFT))
    .top(px(TOP))
    .w(px(CELL * CELLS as f32))
    .h(px(CELL))
}

/// Three device pixels leave a centre sample clear of both antialiased edges.
pub(super) fn readable(scale: f32) -> bool {
    scale.is_finite() && CELL * scale >= 3.
}

/// Sample just the cell centres, including on an unconverted native surface.
#[cfg(any(windows, target_os = "macos", test))]
pub(super) fn read(scale: f32, pixel: impl Fn(u32, u32) -> Option<[u8; 3]>) -> Option<u32> {
    if !readable(scale) {
        return None;
    }
    let at = |i: f32| ((LEFT + i * CELL) * scale) as u32;
    let mut cells = [false; CELLS];
    for (i, cell) in cells.iter_mut().enumerate() {
        *cell = match pixel(at(i as f32 + 0.5), ((TOP + CELL * 0.5) * scale) as u32)? {
            [0..=32, 0..=32, 0..=32] => false,
            [223..=255, 223..=255, 223..=255] => true,
            _ => return None,
        };
    }
    decode(cells)
}

/// Read the cell centres in physical pixels, then replace the entire mark with adjacent background.
#[cfg(any(windows, target_os = "macos", test))]
pub fn read_and_erase(image: &mut RgbImage, scale: f32) -> Option<u32> {
    if !readable(scale) {
        return None;
    }
    let at = |i: f32| (LEFT + i * CELL) * scale;
    let start = at(0.).floor() as u32;
    let margin = start.checked_sub(1)?;
    let end = (at(CELLS as f32).ceil() as u32).checked_add(1)?;
    let top = ((TOP * scale).floor() as u32).checked_sub(1)?;
    let bottom = (((TOP + CELL) * scale).ceil() as u32).checked_add(1)?;
    if end > image.width() || bottom >= image.height() {
        return None;
    }
    let number = read(scale, |x, y| image.get_pixel_checked(x, y).map(|p| p.0))?;
    let background = *image.get_pixel(start, bottom);
    for y in top..bottom {
        for x in margin..end {
            image.put_pixel(x, y, background);
        }
    }
    Some(number)
}

#[cfg(test)]
mod tests;
