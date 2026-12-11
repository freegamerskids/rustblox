//! Cell ranges and the region alignment rules shared by the APIs.

use rbx_math::{Region3, Vector3};

use crate::error::{FILL_CELL_LIMIT, REGION_CELL_LIMIT, TerrainError};
use crate::grid::{CELL_SIZE, MAX_CELL, MIN_CELL};

/// An inclusive cell range, held in `i64` so clipping cannot overflow.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CellRange {
    pub(crate) lo: [i64; 3],
    pub(crate) hi: [i64; 3],
}

impl CellRange {
    /// The candidate-cell count as an `f64`.
    pub(crate) fn count(self) -> f64 {
        (0..3)
            .map(|axis| (self.hi[axis] - self.lo[axis] + 1) as f64)
            .product()
    }

    /// Clips to `MaxExtents`, returning `None` when nothing remains.
    pub(crate) fn clip_to_extents(mut self) -> Option<(Self, bool)> {
        let mut clipped = false;
        for axis in 0..3 {
            let low = i64::from(MIN_CELL);
            let high = i64::from(MAX_CELL) - 1;
            if self.lo[axis] < low {
                self.lo[axis] = low;
                clipped = true;
            }
            if self.hi[axis] > high {
                self.hi[axis] = high;
                clipped = true;
            }
            if self.lo[axis] > self.hi[axis] {
                return None;
            }
        }
        Some((self, clipped))
    }
}

/// Converts a world-space bounding box to its inclusive candidate-cell range.
///
/// `lo = floor(min / 4)` and `hi = ceil(max / 4) - 1`, exactly as the fill
/// primitives define their candidate work set.
pub(crate) fn cell_range_from_world(min: Vector3, max: Vector3) -> Result<CellRange, TerrainError> {
    if !min.x.is_finite() || !min.y.is_finite() || !min.z.is_finite() {
        return Err(TerrainError::NonFinite("shape minimum"));
    }
    if !max.x.is_finite() || !max.y.is_finite() || !max.z.is_finite() {
        return Err(TerrainError::NonFinite("shape maximum"));
    }
    let minimum = [min.x, min.y, min.z];
    let maximum = [max.x, max.y, max.z];
    let mut lo = [0_i64; 3];
    let mut hi = [0_i64; 3];
    for axis in 0..3 {
        let low = ((minimum[axis] / CELL_SIZE) as f64).floor();
        let high = ((maximum[axis] / CELL_SIZE) as f64).ceil() - 1.0;
        if high < low {
            return Err(TerrainError::EmptyExtents);
        }
        // Clamp before the integer cast; the candidate count then rejects
        // the enormous ranges long before iteration.
        lo[axis] = low.clamp(-1.0e15, 1.0e15) as i64;
        hi[axis] = high.clamp(-1.0e15, 1.0e15) as i64;
    }
    Ok(CellRange { lo, hi })
}

/// Converts a fill shape's bounding box and enforces the fill cell limit.
pub(crate) fn fill_cell_range(min: Vector3, max: Vector3) -> Result<CellRange, TerrainError> {
    let range = cell_range_from_world(min, max)?;
    let count = range.count();
    if count > FILL_CELL_LIMIT as f64 {
        return Err(TerrainError::FillTooLarge {
            cells: count as u64,
            limit: FILL_CELL_LIMIT,
        });
    }
    Ok(range)
}

/// A validated region converted to cell coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RegionCells {
    pub(crate) lo: [i32; 3],
    pub(crate) size: [usize; 3],
}

impl RegionCells {
    pub(crate) fn volume(self) -> usize {
        self.size[0] * self.size[1] * self.size[2]
    }

    /// The cell coordinate for a flat index.
    pub(crate) fn cell(self, index: usize) -> [i32; 3] {
        let x = index / (self.size[1] * self.size[2]);
        let rest = index % (self.size[1] * self.size[2]);
        let y = rest / self.size[2];
        let z = rest % self.size[2];
        [
            self.lo[0] + x as i32,
            self.lo[1] + y as i32,
            self.lo[2] + z as i32,
        ]
    }
}

/// Validates an aligned region and converts it to cells.
///
/// Enforces the 4-stud resolution, exact corner alignment, strict ordering,
/// `MaxExtents` containment and [`REGION_CELL_LIMIT`].
pub(crate) fn region_cells(region: Region3, resolution: f32) -> Result<RegionCells, TerrainError> {
    if !resolution.is_finite() {
        return Err(TerrainError::NonFinite("resolution"));
    }
    if resolution != CELL_SIZE {
        return Err(TerrainError::ResolutionNotFour);
    }
    let minimum = [region.min.x, region.min.y, region.min.z];
    let maximum = [region.max.x, region.max.y, region.max.z];
    if minimum
        .iter()
        .chain(maximum.iter())
        .any(|value| !value.is_finite())
    {
        return Err(TerrainError::NonFinite("region"));
    }
    for value in minimum.iter().chain(maximum.iter()) {
        if (value / CELL_SIZE).fract() != 0.0 {
            return Err(TerrainError::UnalignedRegion);
        }
    }
    for axis in 0..3 {
        if minimum[axis] >= maximum[axis] {
            return Err(TerrainError::EmptyExtents);
        }
    }
    let mut lo = [0_i32; 3];
    let mut hi = [0_i32; 3];
    for axis in 0..3 {
        let low = (minimum[axis] / CELL_SIZE) as f64;
        let high = (maximum[axis] / CELL_SIZE) as f64;
        if low < f64::from(MIN_CELL)
            || high > f64::from(MAX_CELL)
            || low < f64::from(i32::MIN)
            || high > f64::from(i32::MAX)
        {
            return Err(TerrainError::OutsideMaxExtents);
        }
        lo[axis] = low as i32;
        hi[axis] = high as i32;
    }
    let mut size = [0_usize; 3];
    let mut count = 1_u64;
    for axis in 0..3 {
        let width = (hi[axis] - lo[axis]) as u64;
        size[axis] = usize::try_from(width).map_err(|_| TerrainError::RegionTooLarge {
            cells: u64::MAX,
            limit: REGION_CELL_LIMIT,
        })?;
        count = count
            .checked_mul(width)
            .ok_or(TerrainError::RegionTooLarge {
                cells: u64::MAX,
                limit: REGION_CELL_LIMIT,
            })?;
    }
    if count > REGION_CELL_LIMIT {
        return Err(TerrainError::RegionTooLarge {
            cells: count,
            limit: REGION_CELL_LIMIT,
        });
    }
    Ok(RegionCells { lo, size })
}
