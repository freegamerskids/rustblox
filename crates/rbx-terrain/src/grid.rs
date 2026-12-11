//! Sparse chunked voxel storage and the cell/world coordinate conversions.

use std::collections::BTreeMap;

use rbx_math::{Region3int16, Vector3, Vector3int16};

use crate::voxel::Voxel;

/// The length in studs of one voxel cell's edge.
pub const CELL_SIZE: f32 = 4.0;

/// Lowest stored cell coordinate on every axis, inclusive.
pub const MIN_CELL: i32 = -32_000;

/// Highest stored cell coordinate on every axis, exclusive.
pub const MAX_CELL: i32 = 32_000;

/// Number of cells along one edge of a storage chunk.
pub const CHUNK_SIZE: i32 = 32;

/// The editable grid bounds in cell coordinates.
pub const MAX_EXTENTS: Region3int16 = Region3int16::new(
    Vector3int16::new(MIN_CELL as i16, MIN_CELL as i16, MIN_CELL as i16),
    Vector3int16::new(MAX_CELL as i16, MAX_CELL as i16, MAX_CELL as i16),
);

/// Returns [`MAX_EXTENTS`].
pub const fn max_extents() -> Region3int16 {
    MAX_EXTENTS
}

/// The lower-left-forward corner of `cell` in world space, `4 * cell`.
pub fn cell_corner_to_world(cell: Vector3int16) -> Vector3 {
    Vector3::new(
        (cell.x as f32) * CELL_SIZE,
        (cell.y as f32) * CELL_SIZE,
        (cell.z as f32) * CELL_SIZE,
    )
}

/// The centre of `cell` in world space, `4 * cell + 2`.
pub fn cell_center_to_world(cell: Vector3int16) -> Vector3 {
    Vector3::new(
        (cell.x as f32) * CELL_SIZE + 2.0,
        (cell.y as f32) * CELL_SIZE + 2.0,
        (cell.z as f32) * CELL_SIZE + 2.0,
    )
}

/// The cell containing `position`, using floor division on every axis.
///
/// Non-finite components are mapped by Rust's saturating float-to-integer
/// cast; the script boundary rejects them before they reach this function.
pub fn world_to_cell(position: Vector3) -> Vector3int16 {
    Vector3int16::new(
        floor_to_cell(position.x),
        floor_to_cell(position.y),
        floor_to_cell(position.z),
    )
}

/// Floors `component / 4` and saturates it to the `i16` cell range.
fn floor_to_cell(component: f32) -> i16 {
    let cell = (component / CELL_SIZE).floor();
    if cell.is_nan() {
        0
    } else {
        cell.clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
    }
}

/// The cell containing `position` as a `Vector3` with integral-valued
/// components, matching the engine method's return type.
///
/// Non-finite components are mapped by Rust's float floor; the script
/// boundary rejects them before they reach this function.
pub fn world_to_cell_vector(position: Vector3) -> Vector3 {
    Vector3::new(
        (position.x / CELL_SIZE).floor(),
        (position.y / CELL_SIZE).floor(),
        (position.z / CELL_SIZE).floor(),
    )
}

/// Whether a world point lies inside the world box of [`MAX_EXTENTS`].
pub(crate) fn world_in_extents(point: Vector3) -> bool {
    let low = MIN_CELL as f32 * CELL_SIZE;
    let high = MAX_CELL as f32 * CELL_SIZE;
    point.x >= low
        && point.x < high
        && point.y >= low
        && point.y < high
        && point.z >= low
        && point.z < high
}

/// A storage chunk coordinate: the cell coordinate divided by 32.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct ChunkKey {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) z: i32,
}

impl ChunkKey {
    pub(crate) fn of(cell: [i32; 3]) -> Self {
        Self {
            x: cell[0].div_euclid(CHUNK_SIZE),
            y: cell[1].div_euclid(CHUNK_SIZE),
            z: cell[2].div_euclid(CHUNK_SIZE),
        }
    }

    pub(crate) fn base_cell(self) -> [i32; 3] {
        [
            self.x * CHUNK_SIZE,
            self.y * CHUNK_SIZE,
            self.z * CHUNK_SIZE,
        ]
    }
}

/// One 32³ chunk in X-fastest, then Z, then Y order.
#[derive(Debug, Clone)]
pub(crate) struct Chunk {
    cells: Box<[Voxel]>,
    non_empty: u32,
}

impl Chunk {
    fn new() -> Self {
        Self {
            cells: vec![Voxel::EMPTY; 32 * 32 * 32].into_boxed_slice(),
            non_empty: 0,
        }
    }

    pub(crate) fn cells(&self) -> &[Voxel] {
        &self.cells
    }

    pub(crate) fn non_empty(&self) -> u32 {
        self.non_empty
    }

    pub(crate) fn set(&mut self, cell: [i32; 3], value: Voxel) {
        let index = Self::index(cell);
        let previous = self.cells[index];
        if previous.is_empty() == value.is_empty() {
            self.cells[index] = value;
            return;
        }
        if value.is_empty() {
            self.non_empty -= 1;
        } else {
            self.non_empty += 1;
        }
        self.cells[index] = value;
    }

    fn index(cell: [i32; 3]) -> usize {
        let x = cell[0].rem_euclid(CHUNK_SIZE) as usize;
        let y = cell[1].rem_euclid(CHUNK_SIZE) as usize;
        let z = cell[2].rem_euclid(CHUNK_SIZE) as usize;
        x + 32 * (z + 32 * y)
    }
}

/// The sparse voxel grid: a hash map from chunk coordinate to 32³ chunk.
///
/// Only non-empty cells are stored. Absent cells read as [`Voxel::EMPTY`];
/// writes are bounded by [`MAX_EXTENTS`] at the API layer.
#[derive(Debug, Clone, Default)]
pub(crate) struct SparseGrid {
    chunks: BTreeMap<ChunkKey, Chunk>,
}

impl SparseGrid {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Reads a cell; a cell in an absent chunk is empty.
    pub(crate) fn get(&self, cell: [i32; 3]) -> Voxel {
        self.chunks
            .get(&ChunkKey::of(cell))
            .map_or(Voxel::EMPTY, |chunk| chunk.cells[Chunk::index(cell)])
    }

    /// Writes a cell, creating or dropping a chunk as needed.
    pub(crate) fn set(&mut self, cell: [i32; 3], value: Voxel) {
        let key = ChunkKey::of(cell);
        if value.is_empty() {
            if let Some(chunk) = self.chunks.get_mut(&key) {
                chunk.set(cell, value);
                if chunk.non_empty == 0 {
                    self.chunks.remove(&key);
                }
            }
            return;
        }
        self.chunks
            .entry(key)
            .or_insert_with(Chunk::new)
            .set(cell, value);
    }

    pub(crate) fn clear(&mut self) {
        self.chunks.clear();
    }

    /// Number of non-empty cells.
    pub(crate) fn len(&self) -> u64 {
        self.chunks
            .values()
            .map(|chunk| u64::from(chunk.non_empty()))
            .sum()
    }

    /// The inclusive cell bounds of every cell with liquid occupancy.
    pub(crate) fn liquid_bounds(&self) -> Option<([i32; 3], [i32; 3])> {
        self.bounds_where(|voxel| voxel.liquid_occupancy() > 0.0)
    }

    fn bounds_where(&self, predicate: impl Fn(Voxel) -> bool) -> Option<([i32; 3], [i32; 3])> {
        let mut minimum = [i32::MAX; 3];
        let mut maximum = [i32::MIN; 3];
        let mut found = false;
        self.for_each_cell(|cell, voxel| {
            if !predicate(voxel) {
                return;
            }
            found = true;
            for axis in 0..3 {
                minimum[axis] = minimum[axis].min(cell[axis]);
                maximum[axis] = maximum[axis].max(cell[axis]);
            }
        });
        found.then_some((minimum, maximum))
    }

    /// Iterates every stored cell without allocating a filtered iterator.
    pub(crate) fn for_each_cell(&self, mut function: impl FnMut([i32; 3], Voxel)) {
        for (key, chunk) in &self.chunks {
            let base = key.base_cell();
            for (index, voxel) in chunk.cells.iter().enumerate() {
                if voxel.is_empty() {
                    continue;
                }
                let x = (index % 32) as i32;
                let z = ((index / 32) % 32) as i32;
                let y = (index / 1024) as i32;
                function([base[0] + x, base[1] + y, base[2] + z], *voxel);
            }
        }
    }

    /// Chunk keys in ascending `(x, y, z)` order.
    pub(crate) fn sorted_chunk_keys(&self) -> Vec<ChunkKey> {
        let mut keys: Vec<_> = self.chunks.keys().copied().collect();
        keys.sort_unstable();
        keys
    }

    pub(crate) fn chunk(&self, key: ChunkKey) -> &Chunk {
        &self.chunks[&key]
    }
}
