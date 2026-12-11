//! Typed errors and the non-fatal diagnostics terrain operations report.

use std::error::Error;
use std::fmt;

use crate::material::Material;

/// Largest number of candidate cells a fill primitive may inspect.
pub const FILL_CELL_LIMIT: u64 = 67_108_864;

/// Largest number of cells the region read/write APIs may address.
pub const REGION_CELL_LIMIT: u64 = 4_194_304;

/// A rejected terrain operation.
///
/// Every public method validates its complete argument set before touching
/// voxel storage, so an error leaves the terrain unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerrainError {
    /// A vector, size, height, radius, resolution or transform was not finite.
    NonFinite(&'static str),
    /// A size component, height or radius was zero or negative.
    NonPositive(&'static str),
    /// A shape or region had an empty axis.
    EmptyExtents,
    /// A region corner was not an exact multiple of four studs.
    UnalignedRegion,
    /// A region API received a resolution other than four.
    ResolutionNotFour,
    /// A region API's cell count exceeded [`REGION_CELL_LIMIT`].
    RegionTooLarge {
        /// Number of cells the region covers.
        cells: u64,
        /// The applicable limit.
        limit: u64,
    },
    /// A fill primitive's candidate count exceeded [`FILL_CELL_LIMIT`].
    FillTooLarge {
        /// Number of candidate cells the shape's bounding box covers.
        cells: u64,
        /// The applicable limit.
        limit: u64,
    },
    /// A shape or region lay wholly outside the editable grid.
    OutsideMaxExtents,
    /// A material slot index was outside `0..=63`.
    InvalidSlot(u8),
    /// A channel name is not one of the four supported channels.
    InvalidChannel(&'static str),
    /// A channel write supplied no channels.
    EmptyChannelSet,
    /// A channel write supplied both `SolidMaterial` and `SolidMaterialIndex`.
    ConflictingChannels,
    /// An array's declared size did not match the target region.
    DimensionMismatch {
        /// The region size the API requires.
        expected: [usize; 3],
        /// The size the caller supplied.
        actual: [usize; 3],
    },
    /// A flat array held the wrong number of entries.
    ArrayLength {
        /// Required entry count.
        expected: usize,
        /// Supplied entry count.
        actual: usize,
    },
    /// An occupancy value was not finite.
    NonFiniteOccupancy,
    /// The terrain holds an unrecognised voxel blob and refuses edits.
    OpaqueStorage,
    /// The material has no entry in the `MaterialColors` palette.
    MaterialHasNoColor(Material),
}

impl fmt::Display for TerrainError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonFinite(field) => write!(formatter, "{field} must be finite"),
            Self::NonPositive(field) => write!(formatter, "{field} must be greater than zero"),
            Self::EmptyExtents => formatter.write_str("the operation has empty extents"),
            Self::UnalignedRegion => {
                formatter.write_str("region corners must be multiples of four studs")
            }
            Self::ResolutionNotFour => formatter.write_str("resolution must be exactly 4"),
            Self::RegionTooLarge { cells, limit } => {
                write!(formatter, "region has {cells} cells; the limit is {limit}")
            }
            Self::FillTooLarge { cells, limit } => write!(
                formatter,
                "fill candidate volume has {cells} cells; the limit is {limit}"
            ),
            Self::OutsideMaxExtents => formatter.write_str("the shape is outside MaxExtents"),
            Self::InvalidSlot(slot) => write!(formatter, "material slot {slot} is outside 0..=63"),
            Self::InvalidChannel(name) => write!(formatter, "unsupported voxel channel {name}"),
            Self::EmptyChannelSet => formatter.write_str("at least one channel is required"),
            Self::ConflictingChannels => formatter
                .write_str("SolidMaterial and SolidMaterialIndex cannot be written together"),
            Self::DimensionMismatch { expected, actual } => write!(
                formatter,
                "array size {actual:?} does not match the region size {expected:?}"
            ),
            Self::ArrayLength { expected, actual } => write!(
                formatter,
                "array has {actual} entries; the region needs {expected}"
            ),
            Self::NonFiniteOccupancy => formatter.write_str("occupancy values must be finite"),
            Self::OpaqueStorage => formatter
                .write_str("the terrain holds an unrecognised voxel blob; edits are refused"),
            Self::MaterialHasNoColor(material) => {
                write!(formatter, "{} has no MaterialColors entry", material.name())
            }
        }
    }
}

impl Error for TerrainError {}

/// A non-fatal note produced while loading or editing terrain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Diagnostic {
    /// A fill primitive addressed cells outside `MaxExtents` and was clipped.
    ClippedToMaxExtents,
    /// A `SmoothGrid` blob was not in a format this build understands.
    UnsupportedSmoothGrid,
    /// A non-empty `VoxelGridAssetContentMap` was found.
    UnsupportedExpandedTerrain,
    /// A solid occupancy channel value was discarded because the cell is air.
    DiscardedSolidOccupancy,
    /// A `MaterialColors` blob was not 69 bytes; the default palette is used.
    NonStandardMaterialColors,
    /// A voxel edit was refused because the terrain holds opaque storage.
    OpaqueStorage,
}
