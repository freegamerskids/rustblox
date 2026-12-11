//! Region reads and writes, channel arrays, material replacement, and the
//! sparse `TerrainRegion` snapshot used by copy and paste.

use std::collections::BTreeMap;

use rbx_math::{Region3, Region3int16, Vector3, Vector3int16};

use crate::error::{Diagnostic, TerrainError};
use crate::grid::{MAX_CELL, MIN_CELL};
use crate::material::Material;
use crate::range::region_cells;
use crate::terrain::Terrain;
use crate::voxel::{Voxel, decode_occupancy, encode_occupancy};

/// The two parallel 3-D arrays of `ReadVoxels` and `WriteVoxels`.
///
/// The flat layout is x-major, then y, then z:
/// `index = (x * size.Y + y) * size.Z + z`.
#[derive(Debug, Clone, PartialEq)]
pub struct VoxelData {
    size: [usize; 3],
    materials: Vec<Material>,
    occupancies: Vec<f32>,
}

impl VoxelData {
    /// Builds the pair of arrays, validating their dimensions and values.
    pub fn new(
        size: [usize; 3],
        materials: Vec<Material>,
        occupancies: Vec<f32>,
    ) -> Result<Self, TerrainError> {
        let expected = size[0]
            .checked_mul(size[1])
            .and_then(|value| value.checked_mul(size[2]))
            .ok_or(TerrainError::ArrayLength {
                expected: usize::MAX,
                actual: materials.len().max(occupancies.len()),
            })?;
        if materials.len() != expected {
            return Err(TerrainError::ArrayLength {
                expected,
                actual: materials.len(),
            });
        }
        if occupancies.len() != expected {
            return Err(TerrainError::ArrayLength {
                expected,
                actual: occupancies.len(),
            });
        }
        if occupancies.iter().any(|value| !value.is_finite()) {
            return Err(TerrainError::NonFiniteOccupancy);
        }
        Ok(Self {
            size,
            materials,
            occupancies,
        })
    }

    /// The array dimensions.
    pub const fn size(&self) -> [usize; 3] {
        self.size
    }

    /// The material entries in x-major, then y, then z order.
    pub fn materials(&self) -> &[Material] {
        &self.materials
    }

    /// The occupancy entries in x-major, then y, then z order.
    pub fn occupancies(&self) -> &[f32] {
        &self.occupancies
    }

    /// The material at a 0-based `(x, y, z)` index, or `None` out of bounds.
    pub fn material(&self, x: usize, y: usize, z: usize) -> Option<Material> {
        self.index(x, y, z).map(|index| self.materials[index])
    }

    /// The occupancy at a 0-based `(x, y, z)` index, or `None` out of bounds.
    pub fn occupancy(&self, x: usize, y: usize, z: usize) -> Option<f32> {
        self.index(x, y, z).map(|index| self.occupancies[index])
    }

    fn index(&self, x: usize, y: usize, z: usize) -> Option<usize> {
        if x >= self.size[0] || y >= self.size[1] || z >= self.size[2] {
            return None;
        }
        Some((x * self.size[1] + y) * self.size[2] + z)
    }
}

/// One of the four voxel channels understood by the channel API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VoxelChannel {
    /// The base solid material, `Air` for empty and water-only cells.
    SolidMaterial,
    /// The material-slot index, `0` when no slot is referenced.
    SolidMaterialIndex,
    /// The solid occupancy exactly as stored.
    SolidOccupancy,
    /// The liquid occupancy exactly as stored.
    LiquidOccupancy,
}

impl VoxelChannel {
    /// Every supported channel.
    pub const ALL: [Self; 4] = [
        Self::SolidMaterial,
        Self::SolidMaterialIndex,
        Self::SolidOccupancy,
        Self::LiquidOccupancy,
    ];

    /// The script-visible channel name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::SolidMaterial => "SolidMaterial",
            Self::SolidMaterialIndex => "SolidMaterialIndex",
            Self::SolidOccupancy => "SolidOccupancy",
            Self::LiquidOccupancy => "LiquidOccupancy",
        }
    }

    /// Resolves a script-visible channel name.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|channel| channel.name() == name)
    }
}

/// The value array of one requested channel.
#[derive(Debug, Clone, PartialEq)]
pub enum ChannelData {
    /// A `SolidMaterial` array.
    Materials(Vec<Material>),
    /// A `SolidMaterialIndex` array.
    Indices(Vec<u8>),
    /// A `SolidOccupancy` or `LiquidOccupancy` array.
    Occupancies(Vec<f32>),
}

impl ChannelData {
    /// Number of entries.
    pub fn len(&self) -> usize {
        match self {
            Self::Materials(values) => values.len(),
            Self::Indices(values) => values.len(),
            Self::Occupancies(values) => values.len(),
        }
    }

    /// Whether the array is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The result of [`Terrain::read_voxel_channels`].
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelRead {
    size: [usize; 3],
    values: BTreeMap<VoxelChannel, ChannelData>,
}

impl ChannelRead {
    /// The region dimensions shared by every returned array.
    pub const fn size(&self) -> [usize; 3] {
        self.size
    }

    /// The array for one requested channel.
    pub fn get(&self, channel: VoxelChannel) -> Option<&ChannelData> {
        self.values.get(&channel)
    }

    /// The channels present, in channel-name order.
    pub fn channels(&self) -> impl Iterator<Item = (VoxelChannel, &ChannelData)> {
        self.values.iter().map(|(channel, data)| (*channel, data))
    }
}

/// The channels supplied to [`Terrain::write_voxel_channels`].
///
/// Omitted channels are left untouched. `solid_material` and
/// `solid_material_index` are mutually exclusive.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChannelWrite {
    /// Replacement base solid materials.
    pub solid_material: Option<Vec<Material>>,
    /// Replacement material-slot indices in `0..=63`.
    pub solid_material_index: Option<Vec<u8>>,
    /// Replacement solid occupancies.
    pub solid_occupancy: Option<Vec<f32>>,
    /// Replacement liquid occupancies.
    pub liquid_occupancy: Option<Vec<f32>>,
}

impl Terrain {
    /// Reads the legacy `(materials, occupancies)` view of an aligned region.
    ///
    /// The arrays are in x-major, then y, then z order; `(0, 0, 0)` is the
    /// cell at the region's minimum corner.
    pub fn read_voxels(&self, region: Region3, resolution: f32) -> Result<VoxelData, TerrainError> {
        let cells = region_cells(region, resolution)?;
        let volume = cells.volume();
        let mut materials = Vec::with_capacity(volume);
        let mut occupancies = Vec::with_capacity(volume);
        for index in 0..volume {
            let voxel = self.grid.get(cells.cell(index));
            if voxel.solid_material() != Material::Air {
                materials.push(voxel.solid_material());
                occupancies.push(voxel.solid_occupancy());
            } else if voxel.liquid_occupancy() > 0.0 {
                materials.push(Material::Water);
                occupancies.push(voxel.liquid_occupancy());
            } else {
                materials.push(Material::Air);
                occupancies.push(0.0);
            }
        }
        Ok(VoxelData {
            size: cells.size,
            materials,
            occupancies,
        })
    }

    /// Replaces the complete voxel value of every cell in an aligned region.
    ///
    /// The write is atomic: a dimension mismatch or any invalid occupancy
    /// leaves the terrain unchanged.
    pub fn write_voxels(
        &mut self,
        region: Region3,
        resolution: f32,
        data: &VoxelData,
    ) -> Result<(), TerrainError> {
        let cells = region_cells(region, resolution)?;
        if data.size != cells.size {
            return Err(TerrainError::DimensionMismatch {
                expected: cells.size,
                actual: data.size,
            });
        }
        self.editable_grid()?;
        let volume = cells.volume();
        for index in 0..volume {
            self.grid.set(
                cells.cell(index),
                Voxel::from_legacy(data.materials[index], data.occupancies[index]),
            );
        }
        Ok(())
    }

    /// Reads one or more channels of an aligned region.
    pub fn read_voxel_channels(
        &self,
        region: Region3,
        resolution: f32,
        channels: &[VoxelChannel],
    ) -> Result<ChannelRead, TerrainError> {
        let cells = region_cells(region, resolution)?;
        let volume = cells.volume();
        let mut values = BTreeMap::new();
        for channel in channels {
            let data = match channel {
                VoxelChannel::SolidMaterial => {
                    let mut array = Vec::with_capacity(volume);
                    for index in 0..volume {
                        array.push(self.grid.get(cells.cell(index)).solid_material());
                    }
                    ChannelData::Materials(array)
                }
                VoxelChannel::SolidMaterialIndex => {
                    let mut array = Vec::with_capacity(volume);
                    for index in 0..volume {
                        let voxel = self.grid.get(cells.cell(index));
                        array.push(if voxel.is_solid() {
                            voxel.slot().unwrap_or(0)
                        } else {
                            0
                        });
                    }
                    ChannelData::Indices(array)
                }
                VoxelChannel::SolidOccupancy => {
                    let mut array = Vec::with_capacity(volume);
                    for index in 0..volume {
                        array.push(self.grid.get(cells.cell(index)).solid_occupancy());
                    }
                    ChannelData::Occupancies(array)
                }
                VoxelChannel::LiquidOccupancy => {
                    let mut array = Vec::with_capacity(volume);
                    for index in 0..volume {
                        array.push(self.grid.get(cells.cell(index)).liquid_occupancy());
                    }
                    ChannelData::Occupancies(array)
                }
            };
            values.insert(*channel, data);
        }
        Ok(ChannelRead {
            size: cells.size,
            values,
        })
    }

    /// Writes only the named channels of an aligned region.
    ///
    /// The write is atomic: every array is dimension- and value-checked
    /// before any cell changes.
    pub fn write_voxel_channels(
        &mut self,
        region: Region3,
        resolution: f32,
        channels: &ChannelWrite,
    ) -> Result<(), TerrainError> {
        let cells = region_cells(region, resolution)?;
        let volume = cells.volume();
        let supplied = [
            channels.solid_material.is_some(),
            channels.solid_material_index.is_some(),
            channels.solid_occupancy.is_some(),
            channels.liquid_occupancy.is_some(),
        ];
        if !supplied.iter().any(|present| *present) {
            return Err(TerrainError::EmptyChannelSet);
        }
        if channels.solid_material.is_some() && channels.solid_material_index.is_some() {
            return Err(TerrainError::ConflictingChannels);
        }
        for array in [
            channels.solid_material.as_ref().map(Vec::len),
            channels.solid_material_index.as_ref().map(Vec::len),
            channels.solid_occupancy.as_ref().map(Vec::len),
            channels.liquid_occupancy.as_ref().map(Vec::len),
        ]
        .into_iter()
        .flatten()
        {
            if array != volume {
                return Err(TerrainError::ArrayLength {
                    expected: volume,
                    actual: array,
                });
            }
        }
        if channels
            .solid_occupancy
            .as_ref()
            .is_some_and(|array| array.iter().any(|value| !value.is_finite()))
            || channels
                .liquid_occupancy
                .as_ref()
                .is_some_and(|array| array.iter().any(|value| !value.is_finite()))
        {
            return Err(TerrainError::NonFiniteOccupancy);
        }
        if let Some(indices) = &channels.solid_material_index
            && let Some(index) = indices.iter().find(|index| **index > 63)
        {
            return Err(TerrainError::InvalidSlot(*index));
        }
        self.editable_grid()?;
        for index in 0..volume {
            let cell = cells.cell(index);
            let mut voxel = self.grid.get(cell);
            apply_channels(&mut voxel, channels, index, &mut self.diagnostics);
            self.grid.set(cell, voxel);
        }
        Ok(())
    }

    /// Find-and-replace on the solid channel (or the legacy water view).
    pub fn replace_material(
        &mut self,
        region: Region3,
        resolution: f32,
        source: Material,
        target: Material,
    ) -> Result<(), TerrainError> {
        let cells = region_cells(region, resolution)?;
        self.editable_grid()?;
        let volume = cells.volume();
        for index in 0..volume {
            let cell = cells.cell(index);
            let voxel = self.grid.get(cell);
            let matches = if source == Material::Air {
                false
            } else if source == Material::Water {
                voxel.solid_material() == Material::Air && voxel.liquid_occupancy() > 0.0
            } else {
                voxel.solid_material() == source && voxel.solid_occupancy() > 0.0
            };
            if !matches {
                continue;
            }
            let replacement = if source == Material::Water {
                replace_water(voxel, target)
            } else {
                replace_solid(voxel, target)
            };
            self.grid.set(cell, replacement);
        }
        Ok(())
    }

    /// Copies an aligned cell region into an independent sparse snapshot.
    ///
    /// The region is half-open in cell coordinates. Only non-empty cells are
    /// stored, so copying `MaxExtents` is allowed.
    pub fn copy_region(&self, region: Region3int16) -> Result<TerrainRegion, TerrainError> {
        let minimum = [
            i32::from(region.min.x),
            i32::from(region.min.y),
            i32::from(region.min.z),
        ];
        let maximum = [
            i32::from(region.max.x),
            i32::from(region.max.y),
            i32::from(region.max.z),
        ];
        validate_cell_region(minimum, maximum)?;
        let mut cells = BTreeMap::new();
        self.grid.for_each_cell(|cell, voxel| {
            if (0..3).all(|axis| cell[axis] >= minimum[axis] && cell[axis] < maximum[axis]) {
                cells.insert(cell, voxel);
            }
        });
        Ok(TerrainRegion {
            extents_min: region.min,
            extents_max: region.max,
            cells,
        })
    }

    /// Pastes a snapshot at a cell corner.
    ///
    /// A non-empty source cell overwrites its destination completely. An
    /// empty source cell clears its destination when `paste_empty_cells` is
    /// true and leaves it alone otherwise. The destination must lie wholly
    /// inside `MaxExtents`.
    pub fn paste_region(
        &mut self,
        region: &TerrainRegion,
        corner: Vector3int16,
        paste_empty_cells: bool,
    ) -> Result<(), TerrainError> {
        let source_minimum = [
            i32::from(region.extents_min.x),
            i32::from(region.extents_min.y),
            i32::from(region.extents_min.z),
        ];
        let source_maximum = [
            i32::from(region.extents_max.x),
            i32::from(region.extents_max.y),
            i32::from(region.extents_max.z),
        ];
        validate_cell_region(source_minimum, source_maximum)?;
        let destination_minimum = [
            i32::from(corner.x),
            i32::from(corner.y),
            i32::from(corner.z),
        ];
        let mut destination_maximum = [0_i32; 3];
        for axis in 0..3 {
            destination_maximum[axis] =
                destination_minimum[axis] + (source_maximum[axis] - source_minimum[axis]);
        }
        validate_cell_region(destination_minimum, destination_maximum)?;
        self.editable_grid()?;
        for (cell, voxel) in &region.cells {
            let destination = [
                destination_minimum[0] + (cell[0] - source_minimum[0]),
                destination_minimum[1] + (cell[1] - source_minimum[1]),
                destination_minimum[2] + (cell[2] - source_minimum[2]),
            ];
            self.grid.set(destination, *voxel);
        }
        if paste_empty_cells {
            let mut clear = Vec::new();
            self.grid.for_each_cell(|cell, _| {
                let inside = (0..3).all(|axis| {
                    cell[axis] >= destination_minimum[axis]
                        && cell[axis] < destination_maximum[axis]
                });
                if !inside {
                    return;
                }
                let source_cell = [
                    cell[0] - destination_minimum[0] + source_minimum[0],
                    cell[1] - destination_minimum[1] + source_minimum[1],
                    cell[2] - destination_minimum[2] + source_minimum[2],
                ];
                if !region.cells.contains_key(&source_cell) {
                    clear.push(cell);
                }
            });
            for cell in clear {
                self.grid.set(cell, Voxel::EMPTY);
            }
        }
        Ok(())
    }
}

/// An independent sparse snapshot returned by [`Terrain::copy_region`].
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainRegion {
    extents_min: Vector3int16,
    extents_max: Vector3int16,
    cells: BTreeMap<[i32; 3], Voxel>,
}

impl TerrainRegion {
    /// Minimum copied cell, inclusive.
    pub const fn extents_min(&self) -> Vector3int16 {
        self.extents_min
    }

    /// Maximum copied cell, exclusive.
    pub const fn extents_max(&self) -> Vector3int16 {
        self.extents_max
    }

    /// The copied size in cells.
    pub fn size_in_cells(&self) -> Vector3 {
        Vector3::new(
            (i32::from(self.extents_max.x) - i32::from(self.extents_min.x)) as f32,
            (i32::from(self.extents_max.y) - i32::from(self.extents_min.y)) as f32,
            (i32::from(self.extents_max.z) - i32::from(self.extents_min.z)) as f32,
        )
    }

    /// Always `true`; the deprecated smooth flag.
    pub const fn is_smooth(&self) -> bool {
        true
    }

    /// Number of non-empty cells retained by the snapshot.
    pub fn count_cells(&self) -> usize {
        self.cells.len()
    }

    /// The retained voxel at an absolute source cell, or [`Voxel::EMPTY`].
    pub fn voxel_at(&self, cell: Vector3int16) -> Voxel {
        self.cells
            .get(&[cell.x as i32, cell.y as i32, cell.z as i32])
            .copied()
            .unwrap_or(Voxel::EMPTY)
    }
}

fn validate_cell_region(minimum: [i32; 3], maximum: [i32; 3]) -> Result<(), TerrainError> {
    for axis in 0..3 {
        if minimum[axis] >= maximum[axis] {
            return Err(TerrainError::EmptyExtents);
        }
        if minimum[axis] < MIN_CELL || maximum[axis] > MAX_CELL {
            return Err(TerrainError::OutsideMaxExtents);
        }
    }
    Ok(())
}

fn apply_channels(
    voxel: &mut Voxel,
    channels: &ChannelWrite,
    index: usize,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut solid_material = voxel.solid_material();
    let mut solid_q = voxel.solid_byte();
    let mut solid_present = solid_material != Material::Air;
    let mut slot = voxel.slot();
    let mut liquid_q = voxel.liquid_byte();

    if let Some(materials) = &channels.solid_material {
        let replacement = materials[index];
        if replacement == Material::Air {
            solid_material = Material::Air;
            solid_present = false;
            solid_q = 0;
            slot = None;
        } else {
            solid_material = replacement;
            slot = None;
        }
    }
    if let Some(indices) = &channels.solid_material_index {
        match indices[index] {
            0 => {
                solid_material = Material::Air;
                solid_present = false;
                solid_q = 0;
                slot = None;
            }
            1 => {
                let solid_share = if solid_present {
                    decode_occupancy(solid_q)
                } else {
                    0.0
                };
                let liquid_share = liquid_q.map_or(0.0, decode_occupancy);
                liquid_q = encode_occupancy((solid_share + liquid_share).min(1.0));
                solid_material = Material::Air;
                solid_present = false;
                solid_q = 0;
                slot = None;
            }
            value => slot = Some(value),
        }
    }
    if let Some(occupancies) = &channels.solid_occupancy {
        match encode_occupancy(occupancies[index]) {
            Some(value) => {
                if solid_material == Material::Air {
                    diagnostics.push(Diagnostic::DiscardedSolidOccupancy);
                } else {
                    solid_q = value;
                    solid_present = true;
                }
            }
            None => {
                solid_material = Material::Air;
                solid_present = false;
                solid_q = 0;
                slot = None;
            }
        }
    }
    if let Some(occupancies) = &channels.liquid_occupancy {
        liquid_q = encode_occupancy(occupancies[index]);
    }
    if !solid_present {
        solid_material = Material::Air;
        solid_q = 0;
        slot = None;
    }
    *voxel = Voxel::assemble(solid_material, solid_q, liquid_q, slot);
}

fn replace_solid(voxel: Voxel, target: Material) -> Voxel {
    match target {
        Material::Air => Voxel::assemble(Material::Air, 0, voxel.liquid_byte(), None),
        Material::Water => {
            let total = voxel.solid_occupancy() + voxel.liquid_occupancy();
            Voxel::assemble(Material::Air, 0, encode_occupancy(total.min(1.0)), None)
        }
        material => Voxel::assemble(material, voxel.solid_byte(), voxel.liquid_byte(), None),
    }
}

fn replace_water(voxel: Voxel, target: Material) -> Voxel {
    match target {
        Material::Air => Voxel::assemble(Material::Air, 0, None, None),
        Material::Water => voxel,
        material => {
            let solid = voxel.liquid_occupancy();
            Voxel::assemble(material, encode_occupancy(solid).unwrap_or(255), None, None)
        }
    }
}
