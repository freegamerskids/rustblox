//! The opaque `SmoothGrid` blob codec and the serialisation container.
//!
//! The public byte layout of `SmoothGrid` is not specified. This crate reads
//! and writes its own framing, marked with a magic string and version 1.
//! Every other blob, including foreign or corrupt data, is preserved
//! byte-for-byte and makes the terrain opaque to editing.

use crate::colors::DEFAULT_MATERIAL_COLORS;
use crate::error::TerrainError;
use crate::grid::{CHUNK_SIZE, ChunkKey, MAX_CELL, MIN_CELL, SparseGrid};
use crate::material::Material;
use crate::terrain::Terrain;
use crate::voxel::Voxel;

/// Magic prefix of this crate's `SmoothGrid` framing.
const SMOOTH_MAGIC: [u8; 4] = *b"RBTG";

/// Version of this crate's `SmoothGrid` framing.
const SMOOTH_VERSION: u8 = 1;

const FLAG_OCCUPANCY: u8 = 1 << 0;
const FLAG_RUN_LENGTH: u8 = 1 << 1;
const FLAG_LIQUID: u8 = 1 << 2;
const FLAG_SLOT: u8 = 1 << 3;
const FLAG_RESERVED: u8 = 0xF0;

/// The opaque property blobs that make up a serialised terrain.
///
/// `smooth_grid` and `physics_grid` are the `Terrain.SmoothGrid` and
/// `Terrain.PhysicsGrid` `BinaryString` values; `material_colors` is
/// `Terrain.MaterialColors`; `voxel_grid_asset_content_map` carries an
/// Expanded-Terrain map opaquely.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerrainSerialized {
    /// The authoritative voxel blob. Empty means an empty terrain.
    pub smooth_grid: Vec<u8>,
    /// Derived collision data. This crate writes it empty and never trusts
    /// it.
    pub physics_grid: Vec<u8>,
    /// The `MaterialColors` blob; empty means the default palette.
    pub material_colors: Vec<u8>,
    /// An opaque Expanded-Terrain `VoxelGridAssetContentMap`; empty means
    /// absent.
    pub voxel_grid_asset_content_map: Vec<u8>,
}

impl Default for TerrainSerialized {
    fn default() -> Self {
        Self {
            smooth_grid: Vec::new(),
            physics_grid: Vec::new(),
            material_colors: DEFAULT_MATERIAL_COLORS.to_vec(),
            voxel_grid_asset_content_map: Vec::new(),
        }
    }
}

impl Terrain {
    /// Loads a terrain from its property blobs.
    ///
    /// A zero-length `SmoothGrid` is an empty terrain. A recognised blob is
    /// decoded; any other non-empty blob, and any non-empty Expanded-Terrain
    /// map, is kept opaque: the runtime exposes an empty terrain, preserves
    /// the bytes on save and refuses edits.
    pub fn from_serialized(serialized: &TerrainSerialized) -> Self {
        Self::from_blobs(
            serialized.smooth_grid.clone(),
            serialized.physics_grid.clone(),
            serialized.material_colors.clone(),
            serialized.voxel_grid_asset_content_map.clone(),
        )
    }

    /// Serialises the terrain into property blobs.
    ///
    /// An opaque terrain returns every loaded blob unchanged. An editable
    /// terrain emits a version-1 `SmoothGrid` (header-only when empty), an
    /// empty `PhysicsGrid` and its current `MaterialColors` blob.
    pub fn to_serialized(&self) -> TerrainSerialized {
        let (smooth_grid, physics_grid, material_colors, voxel_map) = self.blobs();
        TerrainSerialized {
            smooth_grid,
            physics_grid,
            material_colors,
            voxel_grid_asset_content_map: voxel_map,
        }
    }

    /// Refuses an edit on opaque storage.
    pub fn ensure_editable(&self) -> Result<(), TerrainError> {
        if self.is_editable() {
            Ok(())
        } else {
            Err(TerrainError::OpaqueStorage)
        }
    }
}

/// Encodes a sparse grid into this crate's version-1 `SmoothGrid` framing.
///
/// Chunks are sorted by `(x, y, z)` and their coordinates are stored as
/// interleaved big-endian `i32` deltas from the previous chunk. Within a
/// chunk, cells are linearised X-fastest, then Z, then Y and grouped into
/// runs of up to 256 equal cells. Each run starts with the six-bit material
/// index and a flag byte; optional occupancy, liquid, slot and run-length
/// bytes follow in that order.
pub(crate) fn encode_smooth_grid(grid: &SparseGrid) -> Vec<u8> {
    let keys = grid.sorted_chunk_keys();
    let mut output = Vec::new();
    output.extend_from_slice(&SMOOTH_MAGIC);
    output.push(SMOOTH_VERSION);
    output.extend_from_slice(&(keys.len() as u32).to_be_bytes());
    let mut previous = [0_i32; 3];
    for key in keys {
        let current = [key.x, key.y, key.z];
        let delta = [
            current[0] - previous[0],
            current[1] - previous[1],
            current[2] - previous[2],
        ];
        for byte in 0..4 {
            let shift = 24 - byte * 8;
            output.push((delta[0] >> shift) as u8);
            output.push((delta[1] >> shift) as u8);
            output.push((delta[2] >> shift) as u8);
        }
        previous = current;
        let chunk = grid.chunk(key);
        let cells = chunk.cells();
        let mut records = Vec::new();
        let mut record_count = 0_u32;
        let mut index = 0;
        while index < cells.len() {
            let value = cells[index];
            let mut length = 1;
            while length < 256 && index + length < cells.len() && cells[index + length] == value {
                length += 1;
            }
            encode_record(&mut records, value, length);
            record_count += 1;
            index += length;
        }
        output.extend_from_slice(&record_count.to_be_bytes());
        output.extend_from_slice(&records);
    }
    output
}

fn encode_record(output: &mut Vec<u8>, value: Voxel, length: usize) {
    let material = value.solid_material();
    let mut flags = 0_u8;
    if material != Material::Air {
        flags |= FLAG_OCCUPANCY;
    }
    if length > 1 {
        flags |= FLAG_RUN_LENGTH;
    }
    if value.liquid_byte().is_some() {
        flags |= FLAG_LIQUID;
    }
    if value.slot().is_some() {
        flags |= FLAG_SLOT;
    }
    output.push(material.blob_index());
    output.push(flags);
    if flags & FLAG_OCCUPANCY != 0 {
        output.push(value.solid_byte());
    }
    if flags & FLAG_LIQUID != 0 {
        output.push(value.liquid_byte().unwrap_or(0));
    }
    if flags & FLAG_SLOT != 0 {
        output.push(value.slot().unwrap_or(0));
    }
    if flags & FLAG_RUN_LENGTH != 0 {
        output.push((length - 1) as u8);
    }
}

/// Decodes this crate's `SmoothGrid` framing; `None` for any other blob.
pub(crate) fn decode_smooth_grid(bytes: &[u8]) -> Option<SparseGrid> {
    if bytes.len() < SMOOTH_MAGIC.len() + 1 + 4 {
        return None;
    }
    if bytes[..SMOOTH_MAGIC.len()] != SMOOTH_MAGIC {
        return None;
    }
    if bytes[SMOOTH_MAGIC.len()] != SMOOTH_VERSION {
        return None;
    }
    let chunk_volume = (CHUNK_SIZE * CHUNK_SIZE * CHUNK_SIZE) as usize;
    let mut cursor = SMOOTH_MAGIC.len() + 1;
    let chunk_count = u32::from_be_bytes(bytes.get(cursor..cursor + 4)?.try_into().ok()?) as usize;
    cursor += 4;
    let mut grid = SparseGrid::new();
    let mut previous = [0_i32; 3];
    let mut previous_key: Option<[i32; 3]> = None;
    for _ in 0..chunk_count {
        let mut delta = [0_i32; 3];
        for byte in 0..4 {
            let shift = 24 - byte * 8;
            for value in &mut delta {
                let source = *bytes.get(cursor)?;
                cursor += 1;
                *value |= i32::from(source) << shift;
            }
        }
        let current = [
            previous[0].checked_add(delta[0])?,
            previous[1].checked_add(delta[1])?,
            previous[2].checked_add(delta[2])?,
        ];
        if previous_key.is_some_and(|key| current <= key) {
            return None;
        }
        let minimum_chunk = MIN_CELL.div_euclid(CHUNK_SIZE);
        let maximum_chunk = (MAX_CELL - 1).div_euclid(CHUNK_SIZE);
        if current
            .iter()
            .any(|coordinate| *coordinate < minimum_chunk || *coordinate > maximum_chunk)
        {
            return None;
        }
        previous = current;
        previous_key = Some(current);
        let record_count =
            u32::from_be_bytes(bytes.get(cursor..cursor + 4)?.try_into().ok()?) as usize;
        cursor += 4;
        let key = ChunkKey {
            x: current[0],
            y: current[1],
            z: current[2],
        };
        let base = key.base_cell();
        let mut linear = 0_usize;
        for _ in 0..record_count {
            let material_index = *bytes.get(cursor)?;
            cursor += 1;
            let flags = *bytes.get(cursor)?;
            cursor += 1;
            if flags & FLAG_RESERVED != 0 {
                return None;
            }
            let material = Material::from_blob_index(material_index)?;
            let solid_q = if flags & FLAG_OCCUPANCY != 0 {
                let value = *bytes.get(cursor)?;
                cursor += 1;
                value
            } else {
                0
            };
            let liquid_q = if flags & FLAG_LIQUID != 0 {
                let value = *bytes.get(cursor)?;
                cursor += 1;
                Some(value)
            } else {
                None
            };
            let slot = if flags & FLAG_SLOT != 0 {
                let value = *bytes.get(cursor)?;
                cursor += 1;
                Some(value)
            } else {
                None
            };
            let run = if flags & FLAG_RUN_LENGTH != 0 {
                let value = *bytes.get(cursor)?;
                cursor += 1;
                usize::from(value) + 1
            } else {
                1
            };
            if linear + run > chunk_volume {
                return None;
            }
            let voxel = Voxel::from_stored(material, solid_q, liquid_q, slot)?;
            for offset in 0..run {
                let index = linear + offset;
                let x = (index % 32) as i32;
                let z = ((index / 32) % 32) as i32;
                let y = (index / (32 * 32)) as i32;
                grid.set([base[0] + x, base[1] + y, base[2] + z], voxel);
            }
            linear += run;
        }
        if linear != chunk_volume {
            return None;
        }
    }
    (cursor == bytes.len()).then_some(grid)
}

#[cfg(test)]
mod tests {
    use super::{decode_smooth_grid, encode_smooth_grid};
    use crate::grid::SparseGrid;
    use crate::material::Material;
    use crate::voxel::Voxel;

    #[test]
    fn own_framing_round_trips_cells() {
        let mut grid = SparseGrid::new();
        grid.set([0, 0, 0], Voxel::full_solid(Material::Grass));
        grid.set([1, 0, 0], Voxel::from_legacy(Material::Sand, 0.5));
        grid.set([-33, 2, 5], Voxel::from_legacy(Material::Water, 0.25));
        let bytes = encode_smooth_grid(&grid);
        let decoded = decode_smooth_grid(&bytes).expect("our framing decodes");
        assert_eq!(decoded.get([0, 0, 0]), Voxel::full_solid(Material::Grass));
        assert_eq!(
            decoded.get([1, 0, 0]),
            Voxel::from_legacy(Material::Sand, 0.5)
        );
        assert_eq!(
            decoded.get([-33, 2, 5]),
            Voxel::from_legacy(Material::Water, 0.25)
        );
        assert_eq!(decoded.len(), 3);
    }

    #[test]
    fn absurd_chunk_coordinates_are_rejected_without_panicking() {
        let mut bytes = encode_smooth_grid(&SparseGrid::new());
        bytes[4] = 1;
        bytes[5..9].copy_from_slice(&1_u32.to_be_bytes());
        // One interleaved delta of 0x7fffffff on every axis, then no records.
        bytes.extend_from_slice(&[
            0x7f, 0x7f, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        ]);
        bytes.extend_from_slice(&0_u32.to_be_bytes());
        assert!(decode_smooth_grid(&bytes).is_none());
    }
}
