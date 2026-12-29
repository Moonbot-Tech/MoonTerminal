//! Frame proof and erasure in the physical client bitmap.

use super::*;
use image::Rgb;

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
