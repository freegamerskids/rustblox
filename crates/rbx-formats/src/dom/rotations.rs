//! The 24 axis-aligned CFrame rotations and their attribute-blob selectors.
//!
//! Attribute blobs store a CFrame as a position, an unsigned selector and,
//! only for selector zero, a row-major rotation matrix. The selectors below
//! are the same special rotations the binary property encoding uses. Each
//! matrix entry is exactly zero or a unit, so the table is kept as `i8` and
//! widened at use time; computing the matrices from Euler angles would leave
//! rounding noise in entries that must compare equal to the wire constants.

/// One special rotation: its selector byte and nine row-major matrix entries.
type Rotation = (u8, [i8; 9]);

/// The special rotations, in selector order.
///
/// The Euler angles are the YXZ triples documented for the binary format;
/// the matrices are their exact values.
pub(super) const SPECIAL_ROTATIONS: [Rotation; 24] = [
    (0x02, [1, 0, 0, 0, 1, 0, 0, 0, 1]),
    (0x03, [1, 0, 0, 0, 0, -1, 0, 1, 0]),
    (0x05, [1, 0, 0, 0, -1, 0, 0, 0, -1]),
    (0x06, [1, 0, 0, 0, 0, 1, 0, -1, 0]),
    (0x07, [0, 1, 0, 1, 0, 0, 0, 0, -1]),
    (0x09, [0, 0, 1, 1, 0, 0, 0, 1, 0]),
    (0x0A, [0, -1, 0, 1, 0, 0, 0, 0, 1]),
    (0x0C, [0, 0, -1, 1, 0, 0, 0, -1, 0]),
    (0x0D, [0, 1, 0, 0, 0, 1, 1, 0, 0]),
    (0x0E, [0, 0, -1, 0, 1, 0, 1, 0, 0]),
    (0x10, [0, -1, 0, 0, 0, -1, 1, 0, 0]),
    (0x11, [0, 0, 1, 0, -1, 0, 1, 0, 0]),
    (0x14, [-1, 0, 0, 0, 1, 0, 0, 0, -1]),
    (0x15, [-1, 0, 0, 0, 0, 1, 0, 1, 0]),
    (0x17, [-1, 0, 0, 0, -1, 0, 0, 0, 1]),
    (0x18, [-1, 0, 0, 0, 0, -1, 0, -1, 0]),
    (0x19, [0, 1, 0, -1, 0, 0, 0, 0, 1]),
    (0x1B, [0, 0, -1, -1, 0, 0, 0, 1, 0]),
    (0x1C, [0, -1, 0, -1, 0, 0, 0, 0, -1]),
    (0x1E, [0, 0, 1, -1, 0, 0, 0, -1, 0]),
    (0x1F, [0, 1, 0, 0, 0, -1, -1, 0, 0]),
    (0x20, [0, 0, 1, 0, 1, 0, -1, 0, 0]),
    (0x22, [0, -1, 0, 0, 0, 1, -1, 0, 0]),
    (0x23, [0, 0, -1, 0, -1, 0, -1, 0, 0]),
];

/// The matrix for a selector, or `None` when the selector is not special.
pub(super) fn matrix(selector: u8) -> Option<[f32; 9]> {
    SPECIAL_ROTATIONS
        .iter()
        .find(|(candidate, _)| *candidate == selector)
        .map(|(_, entries)| entries.map(f32::from))
}

/// The selector for a matrix, when the matrix is bit-exactly a special one.
///
/// `-0.0` compares equal to `0.0`, which is the documented treatment: the
/// sign of a zero rotation entry carries no information.
pub(super) fn selector(matrix: [f32; 9]) -> Option<u8> {
    SPECIAL_ROTATIONS
        .iter()
        .find(|(_, entries)| {
            entries
                .iter()
                .zip(matrix)
                .all(|(expected, actual)| f32::from(*expected) == actual)
        })
        .map(|(selector, _)| *selector)
}
