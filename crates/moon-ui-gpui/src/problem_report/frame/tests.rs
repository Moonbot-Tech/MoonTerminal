//! Frame proof and erasure in the physical client bitmap.

use super::*;
use image::Rgb;

/// Simulate the client bitmap independently of the stamp reader. Even at 50% on a
/// one-to-one display the cell has an interior pixel and a complete erasure margin.
#[test]
fn all_workspace_zooms_certify_only_their_own_device_pixels() {
    let background = Rgb([33, 45, 80]);
    for dpi in [1.0_f32, 1.25, 1.5, 2.] {
        for percent in (50..=200).step_by(5) {
            let scale = percent as f32 * dpi / 100.;
            let cell = (4. * scale).max(3.);
            let left = 8. * scale;
            let top = 2. * scale;
            let mut bitmap = RgbImage::from_pixel(800, 50, background);
            for i in 0..42 {
                let bit = if matches!(i, 0 | 1 | 35 | 38 | 40) {
                    255
                } else {
                    0
                };
                let begin = (left + i as f32 * cell).round() as u32;
                let end = (left + (i + 1) as f32 * cell).round() as u32;
                for x in begin..end {
                    for y in top.round() as u32..(top + cell).round() as u32 {
                        bitmap.put_pixel(x, y, Rgb([bit; 3]));
                    }
                }
            }
            let mut damaged = bitmap.clone();
            damaged.put_pixel(
                (left + 0.5 * cell) as u32,
                (top + 0.5 * cell) as u32,
                Rgb([110; 3]),
            );
            let original = damaged.clone();
            assert_eq!(read_and_erase(&mut damaged, scale), None);
            assert_eq!(damaged, original);
            assert_eq!(
                read_and_erase(&mut bitmap, scale),
                Some(1),
                "{percent}% at {dpi}"
            );
            assert!(bitmap.pixels().all(|p| *p == background));
        }
    }
}

/// Reject every single-cell error, including the anchors and check digit.
#[test]
fn no_single_damaged_cell_proves_a_different_frame() {
    for number in [0, 1, 0x1234_5678, u32::MAX] {
        let cells = encode(number);
        assert_eq!(decode(cells), Some(number));
        for index in 0..cells.len() {
            let mut damaged = cells;
            damaged[index] = !damaged[index];
            assert_eq!(decode(damaged), None);
        }
    }
}

/// Fractional DPI must not leave the marker in the report or misread a neighbouring cell.
#[test]
fn physical_centres_and_erase_match_scaled_client_pixels() {
    for width in 2_u32..=8 {
        let background = Rgb([33, 45, 80]);
        let mut bitmap = RgbImage::from_pixel(370, 30, background);
        // Frame 1 has check byte A4, with both bytes starting after the leading white cell.
        for cell in 0..42 {
            let shade = if matches!(cell, 0 | 1 | 35 | 38 | 40) {
                255
            } else {
                0
            };
            for x in (cell + 2) * width..(cell + 3) * width {
                for y in width / 2..(3 * width).div_ceil(2) {
                    bitmap.put_pixel(x, y, Rgb([shade; 3]));
                }
            }
        }
        // The title starts below the strip. Its ink must survive erasure at every DPI.
        let mut expected = RgbImage::from_pixel(370, 30, background);
        for x in 12 * width..24 * width {
            expected.put_pixel(x, 2 * width + 1, Rgb([174, 202, 238]));
            bitmap.put_pixel(x, 2 * width + 1, Rgb([174, 202, 238]));
        }
        if width == 2 {
            let original = bitmap.clone();
            assert_eq!(read_and_erase(&mut bitmap, 0.5), None);
            assert_eq!(bitmap, original);
            continue;
        }
        assert_eq!(read_and_erase(&mut bitmap, width as f32 / 4.), Some(1));
        assert_eq!(bitmap, expected);
    }
}
