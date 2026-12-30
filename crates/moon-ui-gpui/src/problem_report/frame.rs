//! A frame stamp painted in client coordinates while cover registration is armed.

use gpui::{Bounds, IntoElement, Styled as _, canvas, fill, point, px, rgb, size};
#[cfg(any(windows, target_os = "macos", test))]
use image::RgbImage;

const CELL: f32 = 4.;
const MIN_DEVICE_CELL: f32 = 3.;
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

/// At ordinary zoom retain the original mark. Below 75% on a 1x display reserve
/// three device pixels so that neither edge can contaminate the centre sample.
fn device_cell(scale: f32) -> f32 {
    (CELL * scale).max(MIN_DEVICE_CELL)
}

/// Convert back to content units only at the paint boundary. The reader and the
/// eraser operate directly on the same physical cell pitch.
pub fn stamp(number: u32, scale: f32) -> impl IntoElement {
    let cell = device_cell(scale) / scale;
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            for (i, white) in encode(number).into_iter().enumerate() {
                let origin = bounds.origin + point(px(i as f32 * cell), px(0.));
                window.paint_quad(fill(
                    Bounds::new(origin, size(px(cell), px(cell))),
                    rgb(if white { 0xffffff } else { 0 }),
                ));
            }
        },
    )
    .absolute()
    .left(px(LEFT))
    .top(px(TOP))
    .w(px(cell * CELLS as f32))
    .h(px(cell))
}

/// The top erasure margin must still have a physical pixel of its own.
pub(super) fn readable(scale: f32) -> bool {
    TOP * scale >= 1. && device_cell(scale).is_finite()
}

/// Sample just the cell centres, including on an unconverted native surface.
#[cfg(any(windows, target_os = "macos", test))]
pub(super) fn read(scale: f32, pixel: impl Fn(u32, u32) -> Option<[u8; 3]>) -> Option<u32> {
    if !readable(scale) {
        return None;
    }
    let pitch = device_cell(scale);
    let at = |i: f32| (LEFT * scale + i * pitch) as u32;
    let mut cells = [false; CELLS];
    for (i, cell) in cells.iter_mut().enumerate() {
        *cell = match pixel(at(i as f32 + 0.5), (TOP * scale + pitch * 0.5) as u32)? {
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
    let pitch = device_cell(scale);
    let at = |i: f32| LEFT * scale + i * pitch;
    let start = at(0.).floor() as u32;
    let margin = start.checked_sub(1)?;
    let end = (at(CELLS as f32).ceil() as u32).checked_add(1)?;
    let top = ((TOP * scale).floor() as u32).checked_sub(1)?;
    let bottom = ((TOP * scale + pitch).ceil() as u32).checked_add(1)?;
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
