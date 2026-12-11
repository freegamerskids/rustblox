//! The terrain value: sparse grid plus appearance state and diagnostics.

use rbx_math::{Color3, Region3int16, Vector3, Vector3int16};

use crate::colors::{DEFAULT_MATERIAL_COLORS, MATERIAL_COLORS_LEN, MaterialColors};
use crate::error::{Diagnostic, TerrainError};
use crate::grid::{
    MAX_EXTENTS, SparseGrid, cell_center_to_world, cell_corner_to_world, world_to_cell,
};
use crate::material::Material;
use crate::voxel::Voxel;
use crate::water::WaterProperties;

/// Raw blobs of a terrain whose voxel format this build does not decode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpaqueTerrain {
    pub(crate) smooth_grid: Vec<u8>,
    pub(crate) physics_grid: Vec<u8>,
    pub(crate) voxel_grid_asset_content_map: Vec<u8>,
}

/// A dom-independent smooth terrain value.
///
/// The value owns the sparse voxel grid, the `MaterialColors` palette, the
/// water appearance properties and any recognised or opaque serialised
/// blobs. Every mutating voxel API checks [`Terrain::is_editable`] first: a
/// terrain loaded from an unrecognised blob preserves that blob byte for
/// byte and refuses edits.
#[derive(Debug, Clone)]
pub struct Terrain {
    pub(crate) grid: SparseGrid,
    pub(crate) material_colors: MaterialColors,
    pub(crate) material_colors_raw: Option<Vec<u8>>,
    pub(crate) water: WaterProperties,
    pub(crate) opaque: Option<OpaqueTerrain>,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

impl Default for Terrain {
    fn default() -> Self {
        Self::new()
    }
}

impl Terrain {
    /// Creates an empty, editable terrain with default appearance.
    pub fn new() -> Self {
        Self {
            grid: SparseGrid::new(),
            material_colors: MaterialColors::default_palette(),
            material_colors_raw: None,
            water: WaterProperties::default(),
            opaque: None,
            diagnostics: Vec::new(),
        }
    }

    /// Whether voxel edits are accepted.
    ///
    /// An opaque terrain loaded from an unknown `SmoothGrid` or a non-empty
    /// `VoxelGridAssetContentMap` reports `false`.
    pub const fn is_editable(&self) -> bool {
        self.opaque.is_none()
    }

    /// Diagnostics accumulated since the last [`Terrain::clear_diagnostics`].
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// Drops all accumulated diagnostics.
    pub fn clear_diagnostics(&mut self) {
        self.diagnostics.clear();
    }

    /// The number of non-empty cells.
    ///
    /// A cell counts when it has solid occupancy or liquid occupancy.
    pub fn count_cells(&self) -> u64 {
        self.grid.len()
    }

    /// The cell at `cell`, or [`Voxel::EMPTY`] outside the stored grid.
    pub fn voxel_at(&self, cell: Vector3int16) -> Voxel {
        self.grid.get([cell.x as i32, cell.y as i32, cell.z as i32])
    }

    /// Removes every voxel. Appearance, water properties and slots are kept.
    pub fn clear(&mut self) -> Result<(), TerrainError> {
        self.editable_grid()?.clear();
        Ok(())
    }

    /// The canonical `MaterialColors` palette currently in effect.
    pub const fn material_colors(&self) -> &MaterialColors {
        &self.material_colors
    }

    /// The `MaterialColors` bytes to serialise.
    ///
    /// A loaded non-standard blob is preserved verbatim until a colour is
    /// assigned, which canonicalises the blob to 69 bytes.
    pub fn material_colors_bytes(&self) -> Vec<u8> {
        self.material_colors_raw
            .clone()
            .unwrap_or_else(|| self.material_colors.as_bytes().to_vec())
    }

    /// The palette colour of a terrain material.
    pub fn get_material_color(&self, material: Material) -> Result<Color3, TerrainError> {
        self.material_colors.color(material)
    }

    /// Sets the palette colour of a terrain material.
    ///
    /// The write canonicalises a previously non-standard blob to 69 bytes.
    pub fn set_material_color(
        &mut self,
        material: Material,
        color: Color3,
    ) -> Result<(), TerrainError> {
        self.material_colors.set_color(material, color)?;
        self.material_colors_raw = None;
        Ok(())
    }

    /// The lower-left-forward world corner of `cell`, `4 * cell`.
    pub fn cell_corner_to_world(&self, cell: Vector3int16) -> Vector3 {
        cell_corner_to_world(cell)
    }

    /// The world centre of `cell`, `4 * cell + 2`.
    pub fn cell_center_to_world(&self, cell: Vector3int16) -> Vector3 {
        cell_center_to_world(cell)
    }

    /// The cell containing `position`, using floor division.
    pub fn world_to_cell(&self, position: Vector3) -> Vector3int16 {
        world_to_cell(position)
    }

    /// The cell containing `position` as a `Vector3` with integral-valued
    /// components.
    pub fn world_to_cell_vector(&self, position: Vector3) -> Vector3 {
        crate::grid::world_to_cell_vector(position)
    }

    /// The first touching cell, in ascending lexicographic order, with solid
    /// occupancy greater than zero; falls back to [`Terrain::world_to_cell`].
    pub fn world_to_cell_prefer_solid(&self, position: Vector3) -> Vector3int16 {
        self.preferred_cell(position, true)
    }

    /// The first touching cell, in ascending lexicographic order, with zero
    /// solid occupancy; falls back to [`Terrain::world_to_cell`].
    pub fn world_to_cell_prefer_empty(&self, position: Vector3) -> Vector3int16 {
        self.preferred_cell(position, false)
    }

    /// The editable cell bounds.
    pub const fn max_extents(&self) -> Region3int16 {
        MAX_EXTENTS
    }

    fn preferred_cell(&self, position: Vector3, prefer_solid: bool) -> Vector3int16 {
        let base = world_to_cell(position);
        let base = [i32::from(base.x), i32::from(base.y), i32::from(base.z)];
        let mut axes = [[base[0]; 2], [base[1]; 2], [base[2]; 2]];
        let mut lengths = [1_usize; 3];
        for axis in 0..3 {
            let scaled = [position.x, position.y, position.z][axis] / 4.0;
            if scaled.is_finite() && scaled.fract() == 0.0 {
                axes[axis] = [base[axis] - 1, base[axis]];
                lengths[axis] = 2;
            }
        }
        for x in 0..lengths[0] {
            for y in 0..lengths[1] {
                for z in 0..lengths[2] {
                    let cell = [axes[0][x], axes[1][y], axes[2][z]];
                    let voxel = self.grid.get(cell);
                    if prefer_solid == voxel.is_solid() {
                        return Vector3int16::new(cell[0] as i16, cell[1] as i16, cell[2] as i16);
                    }
                }
            }
        }
        Vector3int16::new(base[0] as i16, base[1] as i16, base[2] as i16)
    }

    /// Obtains the mutable grid, refusing opaque storage.
    pub(crate) fn editable_grid(&mut self) -> Result<&mut SparseGrid, TerrainError> {
        if self.opaque.is_some() {
            self.diagnostics.push(Diagnostic::OpaqueStorage);
            return Err(TerrainError::OpaqueStorage);
        }
        Ok(&mut self.grid)
    }

    /// Builds a terrain from serialised blobs.
    pub(crate) fn from_blobs(
        smooth_grid: Vec<u8>,
        physics_grid: Vec<u8>,
        material_colors: Vec<u8>,
        voxel_grid_asset_content_map: Vec<u8>,
    ) -> Self {
        let mut terrain = Self::new();
        if material_colors.len() == MATERIAL_COLORS_LEN {
            if let Some(colors) = MaterialColors::from_bytes(&material_colors) {
                terrain.material_colors = colors;
            }
        } else if material_colors.is_empty() {
            // A missing property keeps the default palette.
        } else {
            terrain.material_colors_raw = Some(material_colors);
            terrain
                .diagnostics
                .push(Diagnostic::NonStandardMaterialColors);
        }
        if !voxel_grid_asset_content_map.is_empty() {
            terrain
                .diagnostics
                .push(Diagnostic::UnsupportedExpandedTerrain);
            terrain.opaque = Some(OpaqueTerrain {
                smooth_grid,
                physics_grid,
                voxel_grid_asset_content_map,
            });
            return terrain;
        }
        if smooth_grid.is_empty() {
            return terrain;
        }
        match crate::serial::decode_smooth_grid(&smooth_grid) {
            Some(grid) => terrain.grid = grid,
            None => {
                terrain.diagnostics.push(Diagnostic::UnsupportedSmoothGrid);
                terrain.opaque = Some(OpaqueTerrain {
                    smooth_grid,
                    physics_grid,
                    voxel_grid_asset_content_map,
                });
            }
        }
        terrain
    }

    /// Serialises the terrain into its opaque container blobs.
    pub(crate) fn blobs(&self) -> (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) {
        if let Some(opaque) = &self.opaque {
            return (
                opaque.smooth_grid.clone(),
                opaque.physics_grid.clone(),
                self.material_colors_bytes(),
                opaque.voxel_grid_asset_content_map.clone(),
            );
        }
        (
            crate::serial::encode_smooth_grid(&self.grid),
            Vec::new(),
            self.material_colors_bytes(),
            Vec::new(),
        )
    }
}

/// The default `MaterialColors` bytes.
pub const fn default_material_colors() -> &'static [u8; MATERIAL_COLORS_LEN] {
    &DEFAULT_MATERIAL_COLORS
}
