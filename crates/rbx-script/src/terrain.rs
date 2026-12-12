//! The `Terrain` value API boundary between the script host and the terrain
//! subsystem.
//!
//! `rbx-script` owns no voxel grid. The integration layer installs a
//! [`TerrainProvider`] on a [`crate::ScriptContext`]; the host validates the
//! Luau arguments, converts the 3-D arrays of `ReadVoxels`/`WriteVoxels` and
//! the channel dictionaries, and delegates the cell math to the provider.
//!
//! The material values crossing this boundary are `Enum.Material` numeric
//! values, exactly as they are stored on a `BasePart`. The provider maps them
//! onto its own terrain material set. Occupancies are the quantised values the
//! terrain model stores.

use std::error::Error;
use std::fmt;

use rbx_math::{CFrame, Region3, Region3int16, Vector3, Vector3int16};

/// Why a terrain operation was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerrainApiError {
    /// A human-readable reason, raised as a Luau runtime error.
    pub message: String,
}

impl TerrainApiError {
    /// Builds an error with `message`.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for TerrainApiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl Error for TerrainApiError {}

/// A flat x-major, then y, then z array of voxel values.
///
/// `size` is the region's cell size. Index `(x, y, z)` maps to
/// `(x * size.y + y) * size.z + z`, which matches the Luau
/// `materials[x][y][z]` layout with one-based Luau indices.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TerrainVoxels {
    /// Region size in cells.
    pub size: Vector3int16,
    /// One `Enum.Material` value per cell.
    pub materials: Vec<u32>,
    /// One occupancy per cell.
    pub occupancies: Vec<f32>,
}

/// One channel selectable by `ReadVoxelChannels`/`WriteVoxelChannels`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TerrainChannel {
    /// The base solid material.
    SolidMaterial,
    /// The material slot index, `0..=63`.
    SolidMaterialIndex,
    /// The solid occupancy.
    SolidOccupancy,
    /// The liquid occupancy.
    LiquidOccupancy,
}

impl TerrainChannel {
    /// The channel's documented identifier.
    pub const fn name(self) -> &'static str {
        match self {
            Self::SolidMaterial => "SolidMaterial",
            Self::SolidMaterialIndex => "SolidMaterialIndex",
            Self::SolidOccupancy => "SolidOccupancy",
            Self::LiquidOccupancy => "LiquidOccupancy",
        }
    }

    /// Looks up a channel by its documented identifier.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "SolidMaterial" => Some(Self::SolidMaterial),
            "SolidMaterialIndex" => Some(Self::SolidMaterialIndex),
            "SolidOccupancy" => Some(Self::SolidOccupancy),
            "LiquidOccupancy" => Some(Self::LiquidOccupancy),
            _ => None,
        }
    }
}

/// The channel values one `ReadVoxelChannels` call returns.
///
/// Only the requested channels are `Some`; every array is x-major and has
/// exactly `size.x * size.y * size.z` entries.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TerrainChannelRead {
    /// Region size in cells.
    pub size: Vector3int16,
    /// The `SolidMaterial` array.
    pub solid_material: Option<Vec<u32>>,
    /// The `SolidMaterialIndex` array.
    pub solid_material_index: Option<Vec<u32>>,
    /// The `SolidOccupancy` array.
    pub solid_occupancy: Option<Vec<f32>>,
    /// The `LiquidOccupancy` array.
    pub liquid_occupancy: Option<Vec<f32>>,
}

/// The channel values one `WriteVoxelChannels` call supplies.
///
/// A channel that is `None` keeps its previous value.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TerrainChannelWrite {
    /// The `SolidMaterial` array.
    pub solid_material: Option<Vec<u32>>,
    /// The `SolidMaterialIndex` array.
    pub solid_material_index: Option<Vec<u32>>,
    /// The `SolidOccupancy` array.
    pub solid_occupancy: Option<Vec<f32>>,
    /// The `LiquidOccupancy` array.
    pub liquid_occupancy: Option<Vec<f32>>,
}

/// One non-empty cell of a `TerrainRegion` snapshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainRegionCell {
    /// Absolute cell coordinate in the source terrain.
    pub cell: Vector3int16,
    /// The solid `Enum.Material` value, or `Air`.
    pub material: u32,
    /// The solid occupancy.
    pub solid_occupancy: f32,
    /// The liquid occupancy.
    pub liquid_occupancy: f32,
    /// The material slot, when one is stored.
    pub slot: Option<u8>,
}

/// An independent `TerrainRegion` snapshot returned by `CopyRegion`.
///
/// The snapshot carries the world identity it was copied from so
/// `PasteRegion` can reject a region from another world. It stores only
/// non-empty cells, matching the sparse copy rule.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TerrainRegionSnapshot {
    /// Minimum copied cell, inclusive.
    pub extents_min: Vector3int16,
    /// Maximum copied cell, exclusive.
    pub extents_max: Vector3int16,
    /// The non-empty cells.
    pub cells: Vec<TerrainRegionCell>,
    /// The opaque `SmoothGrid` view of the copy, when the provider offers one.
    pub smooth_grid: Vec<u8>,
    /// The identity of the world the region was copied from.
    pub world: u64,
    /// A provider-private handle for the sparse snapshot.
    pub handle: u64,
}

impl TerrainRegionSnapshot {
    /// The copied size in cells.
    pub fn size_in_cells(&self) -> Vector3 {
        Vector3::new(
            f32::from(self.extents_max.x - self.extents_min.x),
            f32::from(self.extents_max.y - self.extents_min.y),
            f32::from(self.extents_max.z - self.extents_min.z),
        )
    }

    /// The number of stored non-empty cells.
    pub fn count_cells(&self) -> usize {
        self.cells.len()
    }
}

/// The terrain operations the `Terrain` instance exposes to scripts.
///
/// Implementations are installed on a [`crate::ScriptContext`] by the engine
/// wiring. Every method receives already type-checked arguments; the provider
/// owns the grid, the range limits, the material palette and the serialised
/// property writes that follow an edit.
///
/// The host drops its own instance-tree borrow before calling, so a provider
/// may write the tree.
pub trait TerrainProvider {
    /// An identity compared by `PasteRegion` to reject another world's copy.
    fn world_id(&self) -> u64;

    /// `Terrain.MaxExtents`, in cell coordinates.
    fn max_extents(&mut self) -> Region3int16;

    /// `Terrain:FillBlock(cframe, size, material)`.
    fn fill_block(
        &mut self,
        cframe: CFrame,
        size: Vector3,
        material: u32,
    ) -> Result<(), TerrainApiError>;

    /// `Terrain:FillBall(center, radius, material)`.
    fn fill_ball(
        &mut self,
        center: Vector3,
        radius: f32,
        material: u32,
    ) -> Result<(), TerrainApiError>;

    /// `Terrain:FillCylinder(cframe, height, radius, material)`.
    fn fill_cylinder(
        &mut self,
        cframe: CFrame,
        height: f32,
        radius: f32,
        material: u32,
    ) -> Result<(), TerrainApiError>;

    /// `Terrain:FillWedge(cframe, size, material)`.
    fn fill_wedge(
        &mut self,
        cframe: CFrame,
        size: Vector3,
        material: u32,
    ) -> Result<(), TerrainApiError>;

    /// `Terrain:FillRegion(region, resolution, material)`.
    fn fill_region(
        &mut self,
        region: Region3,
        resolution: f32,
        material: u32,
    ) -> Result<(), TerrainApiError>;

    /// `Terrain:Clear()`.
    fn clear(&mut self) -> Result<(), TerrainApiError>;

    /// `Terrain:CountCells()`.
    fn count_cells(&mut self) -> u64;

    /// `Terrain:ReplaceMaterial(region, resolution, source, target)`.
    fn replace_material(
        &mut self,
        region: Region3,
        resolution: f32,
        source: u32,
        target: u32,
    ) -> Result<(), TerrainApiError>;

    /// `Terrain:ReadVoxels(region, resolution)`.
    fn read_voxels(
        &mut self,
        region: Region3,
        resolution: f32,
    ) -> Result<TerrainVoxels, TerrainApiError>;

    /// `Terrain:WriteVoxels(region, resolution, materials, occupancies)`.
    fn write_voxels(
        &mut self,
        region: Region3,
        resolution: f32,
        materials: &[u32],
        occupancies: &[f32],
    ) -> Result<(), TerrainApiError>;

    /// `Terrain:ReadVoxelChannels(region, resolution, channels)`.
    fn read_voxel_channels(
        &mut self,
        region: Region3,
        resolution: f32,
        channels: &[TerrainChannel],
    ) -> Result<TerrainChannelRead, TerrainApiError>;

    /// `Terrain:WriteVoxelChannels(region, resolution, channels)`.
    fn write_voxel_channels(
        &mut self,
        region: Region3,
        resolution: f32,
        channels: &TerrainChannelWrite,
    ) -> Result<(), TerrainApiError>;

    /// `Terrain:CopyRegion(region)`.
    fn copy_region(
        &mut self,
        region: Region3int16,
    ) -> Result<TerrainRegionSnapshot, TerrainApiError>;

    /// `Terrain:PasteRegion(region, corner, pasteEmptyCells)`.
    fn paste_region(
        &mut self,
        region: &TerrainRegionSnapshot,
        corner: Vector3int16,
        paste_empty_cells: bool,
    ) -> Result<(), TerrainApiError>;

    /// `Terrain:CellCornerToWorld(x, y, z)`.
    fn cell_corner_to_world(&mut self, cell: Vector3int16) -> Vector3;

    /// `Terrain:CellCenterToWorld(x, y, z)`.
    fn cell_center_to_world(&mut self, cell: Vector3int16) -> Vector3;

    /// `Terrain:WorldToCell(position)`.
    fn world_to_cell(&mut self, position: Vector3) -> Vector3;

    /// `Terrain:WorldToCellPreferSolid(position)`.
    fn world_to_cell_prefer_solid(&mut self, position: Vector3) -> Vector3;

    /// `Terrain:WorldToCellPreferEmpty(position)`.
    fn world_to_cell_prefer_empty(&mut self, position: Vector3) -> Vector3;

    /// `Terrain:GetCell(x, y, z)`: the legacy cell view as
    /// `(CellMaterial, CellBlock, CellOrientation)` values.
    fn get_cell(&mut self, cell: Vector3int16) -> Result<(u32, u32, u32), TerrainApiError>;

    /// `Terrain:SetCell(x, y, z, material)`: the legacy whole-cell write.
    fn set_cell(&mut self, cell: Vector3int16, material: u32) -> Result<(), TerrainApiError>;

    /// `Terrain:SetCells(region, material)`.
    fn set_cells(&mut self, region: Region3int16, material: u32) -> Result<(), TerrainApiError>;

    /// `Terrain:GetWaterCell(x, y, z)` as
    /// `(has_water, WaterForce, WaterDirection)` values.
    fn get_water_cell(&mut self, cell: Vector3int16) -> Result<(bool, u32, u32), TerrainApiError>;

    /// `Terrain:SetWaterCell(x, y, z)`: full water occupancy in one cell.
    fn set_water_cell(&mut self, cell: Vector3int16) -> Result<(), TerrainApiError>;

    /// `Terrain:GetMaterialSlot(slotIndex)`: `(Material, variant, colour)`,
    /// or `None` for a reserved or unset slot.
    fn get_material_slot(
        &mut self,
        slot: u32,
    ) -> Result<Option<(u32, String, rbx_math::Color3)>, TerrainApiError>;

    /// `Terrain:SetMaterialSlot(slotIndex, baseMaterial, variant, colour)`.
    fn set_material_slot(
        &mut self,
        slot: u32,
        base_material: u32,
        variant: &str,
        color: rbx_math::Color3,
    ) -> Result<(), TerrainApiError>;

    /// `Terrain:ResetMaterialSlot(slotIndex)`.
    fn reset_material_slot(&mut self, slot: u32) -> Result<(), TerrainApiError>;

    /// `Terrain:GetMaterialColor(material)`.
    fn get_material_color(&mut self, material: u32) -> Result<rbx_math::Color3, TerrainApiError>;

    /// `Terrain:SetMaterialColor(material, color)`.
    fn set_material_color(
        &mut self,
        material: u32,
        color: rbx_math::Color3,
    ) -> Result<(), TerrainApiError>;
}
