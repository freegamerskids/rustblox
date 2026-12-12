//! Terrain material detail: the top, side and bottom projections of a
//! terrain material's texture.
//!
//! `terrain.wgsl` projects a solid terrain surface three ways (top: world XZ,
//! side: the dominant vertical plane, bottom: world XZ) and blends the
//! samples by the surface normal with a height bias. Each projection samples
//! the material's tile from its own atlas, so a terrain material can carry
//! separate top, side and bottom maps. Until an axis map loads, that axis
//! reuses the material's ordinary diffuse tile, which is what a stock install
//! renders.
//!
//! The reference data is the pinned client's
//! `PlatformContent/pc/terrain/materials.json`, which gives every terrain
//! material's `texture_top`/`texture_side`/`texture_bottom` entry a `tiling`,
//! a `detiling` and a `blend` triple. `docs/spec/render.md` section 2.16
//! records those values and how this module's projection uses them. The
//! projection ratios below are the common `tiling` relationships in that
//! table: a side map repeats at 1.25x the top map's world scale and a bottom
//! map at 0.556x. The height-blend strength is our documented approximation;
//! the reference's exact blend use is an open question.

use std::sync::Arc;

use crate::material::Material;
use crate::material_texture::{MATERIAL_ATLAS_COLUMNS, MATERIAL_TILE_SIZE};
use crate::scene::TextureData;

/// Which of the three terrain projections a map belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TerrainAxis {
    /// The upward projection, sampled in world XZ.
    Top,
    /// The vertical projection, sampled in the dominant vertical plane.
    Side,
    /// The downward projection, sampled in world XZ.
    Bottom,
}

impl TerrainAxis {
    /// The role's index in the terrain bind group.
    pub const fn role(self) -> usize {
        match self {
            Self::Top => 0,
            Self::Side => 1,
            Self::Bottom => 2,
        }
    }

    /// The content file suffix this axis looks for.
    pub const fn suffix(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Side => "side",
            Self::Bottom => "bottom",
        }
    }
}

/// The world-space tiling ratio of each projection relative to the top map.
///
/// The values are the reference manifest's common `tiling` ratio between the
/// top and side/bottom entries; `docs/spec/render.md` section 2.16 records the
/// per-material table.
pub const TERRAIN_SIDE_TILING_RATIO: f32 = 1.25;
/// The bottom map's tiling ratio relative to the top map.
pub const TERRAIN_BOTTOM_TILING_RATIO: f32 = 0.556;

/// The strength of the height bias in the top/side/bottom blend.
pub const TERRAIN_HEIGHT_BLEND: f32 = 0.35;

/// The materials whose terrain appearance has a top/side/bottom projection.
///
/// These are the classic terrain materials of the reference manifest; other
/// materials keep their part-material tile and single projection.
pub const TERRAIN_MATERIALS: &[Material] = &[
    Material::Grass,
    Material::LeafyGrass,
    Material::Sand,
    Material::Sandstone,
    Material::Rock,
    Material::Slate,
    Material::Concrete,
    Material::Mud,
    Material::Snow,
    Material::Glacier,
    Material::Ice,
    Material::CrackedLava,
    Material::Basalt,
    Material::Asphalt,
    Material::Cobblestone,
    Material::Pavement,
    Material::Granite,
    Material::Brick,
    Material::WoodPlanks,
    Material::Metal,
    Material::Fabric,
    Material::Ground,
    Material::Salt,
    Material::Limestone,
    Material::Pebble,
];

/// Whether a material uses the terrain top/side/bottom projection.
pub fn has_terrain_projection(material: Material) -> bool {
    TERRAIN_MATERIALS.contains(&material)
}

/// The top, side and bottom maps of one terrain material, as atlases with the
/// same 8×8 tile grid as [`crate::MaterialTextures`].
#[derive(Debug, Clone)]
pub struct TerrainDetailMaps {
    top: Option<Arc<TextureData>>,
    side: Option<Arc<TextureData>>,
    bottom: Option<Arc<TextureData>>,
}

impl TerrainDetailMaps {
    /// The empty set: every axis reuses the part-material diffuse atlas.
    pub const fn new() -> Self {
        Self {
            top: None,
            side: None,
            bottom: None,
        }
    }

    /// Whether any axis map has loaded.
    pub fn is_empty(&self) -> bool {
        self.top.is_none() && self.side.is_none() && self.bottom.is_none()
    }

    /// The loaded atlas for one axis, if any.
    pub fn map(&self, axis: TerrainAxis) -> Option<&Arc<TextureData>> {
        match axis {
            TerrainAxis::Top => self.top.as_ref(),
            TerrainAxis::Side => self.side.as_ref(),
            TerrainAxis::Bottom => self.bottom.as_ref(),
        }
    }

    /// The map for one axis, or `fallback` (the material diffuse atlas) when
    /// the axis has no loaded map.
    pub fn map_or(&self, axis: TerrainAxis, fallback: &Arc<TextureData>) -> Arc<TextureData> {
        self.map(axis)
            .cloned()
            .unwrap_or_else(|| Arc::clone(fallback))
    }

    /// Replaces one material's tile in one axis atlas.
    ///
    /// The first replacement for an axis seeds that atlas from `base` (the
    /// part-material diffuse atlas), so unset materials keep their ordinary
    /// tile. The map is resampled to the tile size, matching
    /// [`crate::MaterialTextures::set_tile`].
    pub fn set_tile(
        &mut self,
        material: Material,
        axis: TerrainAxis,
        map: &TextureData,
        base: &Arc<TextureData>,
    ) {
        let atlas = match axis {
            TerrainAxis::Top => &mut self.top,
            TerrainAxis::Side => &mut self.side,
            TerrainAxis::Bottom => &mut self.bottom,
        };
        let atlas = atlas.get_or_insert_with(|| Arc::clone(base));
        let pixels = crate::material_texture::resample_tile(map);
        let origin = (
            (material.atlas_index() % MATERIAL_ATLAS_COLUMNS) * MATERIAL_TILE_SIZE,
            (material.atlas_index() / MATERIAL_ATLAS_COLUMNS) * MATERIAL_TILE_SIZE,
        );
        let image = Arc::make_mut(atlas);
        let stride = MATERIAL_TILE_SIZE as usize * 4;
        for row in 0..MATERIAL_TILE_SIZE as usize {
            let destination =
                ((origin.1 as usize + row) * image.width as usize + origin.0 as usize) * 4;
            image.rgba[destination..destination + stride]
                .copy_from_slice(&pixels[row * stride..(row + 1) * stride]);
        }
    }
}

impl Default for TerrainDetailMaps {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::material_texture::MATERIAL_ATLAS_ROWS;

    const TERRAIN_ATLAS_WIDTH: u32 = MATERIAL_TILE_SIZE * MATERIAL_ATLAS_COLUMNS;
    const TERRAIN_ATLAS_HEIGHT: u32 = MATERIAL_TILE_SIZE * MATERIAL_ATLAS_ROWS;

    fn solid(width: u32, height: u32, value: u8) -> TextureData {
        TextureData::new(
            width,
            height,
            [value, value, value, 255].repeat((width * height) as usize),
        )
        .expect("texture")
    }

    #[test]
    fn empty_maps_fall_back_to_the_material_tile() {
        let base = Arc::new(solid(TERRAIN_ATLAS_WIDTH, TERRAIN_ATLAS_HEIGHT, 64));
        let maps = TerrainDetailMaps::new();
        assert!(maps.is_empty());
        for axis in [TerrainAxis::Top, TerrainAxis::Side, TerrainAxis::Bottom] {
            assert!(Arc::ptr_eq(&maps.map_or(axis, &base), &base));
        }
    }

    #[test]
    fn one_axis_map_does_not_replace_the_others() {
        let base = Arc::new(solid(TERRAIN_ATLAS_WIDTH, TERRAIN_ATLAS_HEIGHT, 64));
        let mut maps = TerrainDetailMaps::new();
        let side = solid(16, 16, 200);
        maps.set_tile(Material::Grass, TerrainAxis::Side, &side, &base);
        assert!(!maps.is_empty());
        let loaded = maps.map_or(TerrainAxis::Side, &base);
        assert!(!Arc::ptr_eq(&loaded, &base));
        assert!(Arc::ptr_eq(&maps.map_or(TerrainAxis::Top, &base), &base));
        assert!(Arc::ptr_eq(&maps.map_or(TerrainAxis::Bottom, &base), &base));
        // The grass tile of the side atlas changed, another material's did not.
        let grass = Material::Grass.atlas_index();
        let brick = Material::Brick.atlas_index();
        let grass_origin = (
            (grass % MATERIAL_ATLAS_COLUMNS) * MATERIAL_TILE_SIZE,
            (grass / MATERIAL_ATLAS_COLUMNS) * MATERIAL_TILE_SIZE,
        );
        let brick_origin = (
            (brick % MATERIAL_ATLAS_COLUMNS) * MATERIAL_TILE_SIZE,
            (brick / MATERIAL_ATLAS_COLUMNS) * MATERIAL_TILE_SIZE,
        );
        let pixel = |image: &TextureData, (x, y): (u32, u32)| {
            let index = ((y * image.width + x) * 4) as usize;
            image.rgba[index]
        };
        assert_eq!(pixel(&loaded, grass_origin), 200);
        assert_eq!(pixel(&loaded, brick_origin), 64);
    }

    #[test]
    fn terrain_material_list_matches_the_manifest_families() {
        assert!(has_terrain_projection(Material::Grass));
        assert!(has_terrain_projection(Material::LeafyGrass));
        assert!(!has_terrain_projection(Material::Neon));
        assert!(!has_terrain_projection(Material::Water));
    }
}
