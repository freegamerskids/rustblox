//! The 24 special `CFrame` rotation selectors.
//!
//! A `CFrame` record on the wire either carries a full raw rotation matrix or
//! one selector byte naming one of the proper rotations whose entries are all
//! `0`, `+1` or `-1`. The selectors below are the table in the binary format
//! specification; the full matrix is always accepted and is what this writer
//! emits, so the table is only needed when reading.

/// Returns the row-major rotation matrix named by `selector`, if any.
///
/// The rows are `R00 R01 R02`, `R10 R11 R12`, `R20 R21 R22`.
pub(crate) fn special_rotation(selector: u8) -> Option<[f32; 9]> {
    let rows: [[i8; 3]; 3] = match selector {
        0x02 => [[1, 0, 0], [0, 1, 0], [0, 0, 1]],
        0x03 => [[1, 0, 0], [0, 0, -1], [0, 1, 0]],
        0x05 => [[1, 0, 0], [0, -1, 0], [0, 0, -1]],
        0x06 => [[1, 0, 0], [0, 0, 1], [0, -1, 0]],
        0x07 => [[0, 1, 0], [1, 0, 0], [0, 0, -1]],
        0x09 => [[0, 0, 1], [1, 0, 0], [0, 1, 0]],
        0x0A => [[0, -1, 0], [1, 0, 0], [0, 0, 1]],
        0x0C => [[0, 0, -1], [1, 0, 0], [0, -1, 0]],
        0x0D => [[0, 1, 0], [0, 0, 1], [1, 0, 0]],
        0x0E => [[0, 0, -1], [0, 1, 0], [1, 0, 0]],
        0x10 => [[0, -1, 0], [0, 0, -1], [1, 0, 0]],
        0x11 => [[0, 0, 1], [0, -1, 0], [1, 0, 0]],
        0x14 => [[-1, 0, 0], [0, 1, 0], [0, 0, -1]],
        0x15 => [[-1, 0, 0], [0, 0, 1], [0, 1, 0]],
        0x17 => [[-1, 0, 0], [0, -1, 0], [0, 0, 1]],
        0x18 => [[-1, 0, 0], [0, 0, -1], [0, -1, 0]],
        0x19 => [[0, 1, 0], [-1, 0, 0], [0, 0, 1]],
        0x1B => [[0, 0, -1], [-1, 0, 0], [0, 1, 0]],
        0x1C => [[0, -1, 0], [-1, 0, 0], [0, 0, -1]],
        0x1E => [[0, 0, 1], [-1, 0, 0], [0, -1, 0]],
        0x1F => [[0, 1, 0], [0, 0, -1], [-1, 0, 0]],
        0x20 => [[0, 0, 1], [0, 1, 0], [-1, 0, 0]],
        0x22 => [[0, -1, 0], [0, 0, 1], [-1, 0, 0]],
        0x23 => [[0, 0, -1], [0, -1, 0], [-1, 0, 0]],
        _ => return None,
    };
    let mut matrix = [0.0f32; 9];
    for row in 0..3 {
        for column in 0..3 {
            matrix[row * 3 + column] = f32::from(rows[row][column]);
        }
    }
    Some(matrix)
}

#[cfg(test)]
mod tests {
    use super::special_rotation;

    /// The selector values listed by the specification.
    const SELECTORS: [u8; 24] = [
        0x02, 0x03, 0x05, 0x06, 0x07, 0x09, 0x0A, 0x0C, 0x0D, 0x0E, 0x10, 0x11, 0x14, 0x15, 0x17,
        0x18, 0x19, 0x1B, 0x1C, 0x1E, 0x1F, 0x20, 0x22, 0x23,
    ];

    fn determinant(matrix: &[f32; 9]) -> f32 {
        let m = matrix;
        m[0] * (m[4] * m[8] - m[5] * m[7]) - m[1] * (m[3] * m[8] - m[5] * m[6])
            + m[2] * (m[3] * m[7] - m[4] * m[6])
    }

    #[test]
    fn every_selector_is_a_proper_signed_rotation() {
        assert_eq!(SELECTORS.len(), 24);
        for selector in SELECTORS {
            let matrix = special_rotation(selector).expect("listed selector");
            for entry in matrix {
                assert!(entry == 0.0 || entry == 1.0 || entry == -1.0);
            }
            assert!((determinant(&matrix) - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn unlisted_selectors_are_rejected() {
        for selector in 0..=u8::MAX {
            if !SELECTORS.contains(&selector) {
                assert!(special_rotation(selector).is_none());
            }
        }
        assert!(special_rotation(0).is_none());
    }

    #[test]
    fn specification_vector_rotations() {
        assert_eq!(
            special_rotation(0x02).expect("identity"),
            [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]
        );
        assert_eq!(
            special_rotation(0x20).expect("quarter turn"),
            [0.0, 0.0, 1.0, 0.0, 1.0, 0.0, -1.0, 0.0, 0.0]
        );
    }
}
