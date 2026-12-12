//! Material categories and their canonical PBR baselines.
//!
//! The public reference describes material families qualitatively; the
//! numeric roughness, metalness, albedo multiplier and reflection response in
//! `docs/spec/rendering.md` §3.5.3 are the canonical rustblox values. Ranges
//! are resolved deterministically from the material enum value so the same
//! place renders identically on every run.

/// The broad visual family of a material.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MaterialCategory {
    /// `Plastic` and `SmoothPlastic`.
    SmoothPlastic,
    /// `Wood` and `WoodPlanks`.
    Wood,
    /// Stone and masonry materials.
    Stone,
    /// `CrackedLava`.
    Lava,
    /// Metal materials.
    Metal,
    /// Grass, sand, fabric, snow, mud and similar materials.
    Organic,
    /// Ceramic tile and plaster materials.
    Ceramic,
    /// `Ice` and `Glacier`.
    Ice,
    /// `Glass`.
    Glass,
    /// `Neon` and `ForceField`.
    Emissive,
    /// Terrain-only values used on a part.
    TerrainOnly,
}

/// The material enum values that apply to a part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Material {
    /// Value `256`; the default part material.
    #[default]
    Plastic,
    /// Value `272`.
    SmoothPlastic,
    /// Value `288`; unlit and emissive.
    Neon,
    /// Value `512`.
    Wood,
    /// Value `528`.
    WoodPlanks,
    /// Value `784`.
    Marble,
    /// Value `788`.
    Basalt,
    /// Value `800`.
    Slate,
    /// Value `804`.
    CrackedLava,
    /// Value `816`.
    Concrete,
    /// Value `820`.
    Limestone,
    /// Value `832`.
    Granite,
    /// Value `836`.
    Pavement,
    /// Value `848`.
    Brick,
    /// Value `864`.
    Pebble,
    /// Value `880`.
    Cobblestone,
    /// Value `896`.
    Rock,
    /// Value `912`.
    Sandstone,
    /// Value `1040`.
    CorrodedMetal,
    /// Value `1056`.
    DiamondPlate,
    /// Value `1072`.
    Foil,
    /// Value `1088`.
    Metal,
    /// Value `1280`.
    Grass,
    /// Value `1284`.
    LeafyGrass,
    /// Value `1296`.
    Sand,
    /// Value `1312`.
    Fabric,
    /// Value `1328`.
    Snow,
    /// Value `1344`.
    Mud,
    /// Value `1360`.
    Ground,
    /// Value `1376`.
    Asphalt,
    /// Value `1392`.
    Salt,
    /// Value `1536`.
    Ice,
    /// Value `1552`.
    Glacier,
    /// Value `1568`.
    Glass,
    /// Value `1584`.
    ForceField,
    /// Value `1792`; terrain-only, falls back to `SmoothPlastic` on a part.
    Air,
    /// Value `2048`; terrain-only, falls back to `SmoothPlastic` on a part.
    Water,
    /// Value `2304`.
    Cardboard,
    /// Value `2305`.
    Carpet,
    /// Value `2306`.
    CeramicTiles,
    /// Value `2307`.
    ClayRoofTiles,
    /// Value `2308`.
    RoofShingles,
    /// Value `2309`.
    Leather,
    /// Value `2310`.
    Plaster,
    /// Value `2311`.
    Rubber,
}

/// The canonical PBR baseline of a material.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaterialProperties {
    /// Surface roughness in `[0, 1]`.
    pub roughness: f32,
    /// Metalness in `[0, 1]`.
    pub metalness: f32,
    /// Multiplier applied to the part colour.
    pub albedo_multiplier: f32,
    /// Environment-reflection response in `[0, 1]`.
    pub reflection_response: f32,
}

fn ranged(value: u16, low: f32, high: f32) -> f32 {
    let within = (u32::from(value) / 16 % 8) as f32 / 7.0;
    low + within * (high - low)
}

fn properties(roughness: f32, metalness: f32, albedo: f32, reflection: f32) -> MaterialProperties {
    MaterialProperties {
        roughness,
        metalness,
        albedo_multiplier: albedo,
        reflection_response: reflection,
    }
}

impl Material {
    /// Maps the reflection enum value to a material.
    pub const fn from_enum_value(value: u16) -> Option<Self> {
        match value {
            256 => Some(Self::Plastic),
            272 => Some(Self::SmoothPlastic),
            288 => Some(Self::Neon),
            512 => Some(Self::Wood),
            528 => Some(Self::WoodPlanks),
            784 => Some(Self::Marble),
            788 => Some(Self::Basalt),
            800 => Some(Self::Slate),
            804 => Some(Self::CrackedLava),
            816 => Some(Self::Concrete),
            820 => Some(Self::Limestone),
            832 => Some(Self::Granite),
            836 => Some(Self::Pavement),
            848 => Some(Self::Brick),
            864 => Some(Self::Pebble),
            880 => Some(Self::Cobblestone),
            896 => Some(Self::Rock),
            912 => Some(Self::Sandstone),
            1040 => Some(Self::CorrodedMetal),
            1056 => Some(Self::DiamondPlate),
            1072 => Some(Self::Foil),
            1088 => Some(Self::Metal),
            1280 => Some(Self::Grass),
            1284 => Some(Self::LeafyGrass),
            1296 => Some(Self::Sand),
            1312 => Some(Self::Fabric),
            1328 => Some(Self::Snow),
            1344 => Some(Self::Mud),
            1360 => Some(Self::Ground),
            1376 => Some(Self::Asphalt),
            1392 => Some(Self::Salt),
            1536 => Some(Self::Ice),
            1552 => Some(Self::Glacier),
            1568 => Some(Self::Glass),
            1584 => Some(Self::ForceField),
            1792 => Some(Self::Air),
            2048 => Some(Self::Water),
            2304 => Some(Self::Cardboard),
            2305 => Some(Self::Carpet),
            2306 => Some(Self::CeramicTiles),
            2307 => Some(Self::ClayRoofTiles),
            2308 => Some(Self::RoofShingles),
            2309 => Some(Self::Leather),
            2310 => Some(Self::Plaster),
            2311 => Some(Self::Rubber),
            _ => None,
        }
    }

    /// The reflection enum value.
    pub const fn enum_value(self) -> u16 {
        match self {
            Self::Plastic => 256,
            Self::SmoothPlastic => 272,
            Self::Neon => 288,
            Self::Wood => 512,
            Self::WoodPlanks => 528,
            Self::Marble => 784,
            Self::Basalt => 788,
            Self::Slate => 800,
            Self::CrackedLava => 804,
            Self::Concrete => 816,
            Self::Limestone => 820,
            Self::Granite => 832,
            Self::Pavement => 836,
            Self::Brick => 848,
            Self::Pebble => 864,
            Self::Cobblestone => 880,
            Self::Rock => 896,
            Self::Sandstone => 912,
            Self::CorrodedMetal => 1040,
            Self::DiamondPlate => 1056,
            Self::Foil => 1072,
            Self::Metal => 1088,
            Self::Grass => 1280,
            Self::LeafyGrass => 1284,
            Self::Sand => 1296,
            Self::Fabric => 1312,
            Self::Snow => 1328,
            Self::Mud => 1344,
            Self::Ground => 1360,
            Self::Asphalt => 1376,
            Self::Salt => 1392,
            Self::Ice => 1536,
            Self::Glacier => 1552,
            Self::Glass => 1568,
            Self::ForceField => 1584,
            Self::Air => 1792,
            Self::Water => 2048,
            Self::Cardboard => 2304,
            Self::Carpet => 2305,
            Self::CeramicTiles => 2306,
            Self::ClayRoofTiles => 2307,
            Self::RoofShingles => 2308,
            Self::Leather => 2309,
            Self::Plaster => 2310,
            Self::Rubber => 2311,
        }
    }

    /// The material's visual family.
    pub const fn category(self) -> MaterialCategory {
        match self {
            Self::Plastic | Self::SmoothPlastic => MaterialCategory::SmoothPlastic,
            Self::Wood | Self::WoodPlanks => MaterialCategory::Wood,
            Self::Marble
            | Self::Basalt
            | Self::Slate
            | Self::Concrete
            | Self::Limestone
            | Self::Granite
            | Self::Pavement
            | Self::Brick
            | Self::Pebble
            | Self::Cobblestone
            | Self::Rock
            | Self::Sandstone
            | Self::Salt => MaterialCategory::Stone,
            Self::CrackedLava => MaterialCategory::Lava,
            Self::CorrodedMetal | Self::DiamondPlate | Self::Foil | Self::Metal => {
                MaterialCategory::Metal
            }
            Self::Grass
            | Self::LeafyGrass
            | Self::Sand
            | Self::Fabric
            | Self::Snow
            | Self::Mud
            | Self::Ground
            | Self::Asphalt
            | Self::Cardboard
            | Self::Carpet
            | Self::Leather
            | Self::Rubber => MaterialCategory::Organic,
            Self::CeramicTiles | Self::ClayRoofTiles | Self::RoofShingles | Self::Plaster => {
                MaterialCategory::Ceramic
            }
            Self::Ice | Self::Glacier => MaterialCategory::Ice,
            Self::Glass => MaterialCategory::Glass,
            Self::Neon | Self::ForceField => MaterialCategory::Emissive,
            Self::Air | Self::Water => MaterialCategory::TerrainOnly,
        }
    }

    /// The canonical roughness, metalness, albedo multiplier and reflection
    /// response. Terrain-only values on a part behave as `SmoothPlastic`.
    pub fn properties(self) -> MaterialProperties {
        let value = self.enum_value();
        match self {
            Self::Plastic => properties(0.60, 0.0, 1.0, 0.50),
            Self::SmoothPlastic | Self::Air | Self::Water => properties(0.45, 0.0, 1.0, 0.50),
            Self::Neon => properties(0.30, 0.0, 1.0, 0.0),
            Self::Wood | Self::WoodPlanks => properties(ranged(value, 0.65, 0.70), 0.0, 0.95, 0.25),
            Self::Marble
            | Self::Basalt
            | Self::Slate
            | Self::Concrete
            | Self::Limestone
            | Self::Granite
            | Self::Pavement
            | Self::Brick
            | Self::Pebble
            | Self::Cobblestone
            | Self::Rock
            | Self::Sandstone
            | Self::Salt => properties(
                ranged(value, 0.35, 0.85),
                0.0,
                ranged(value, 0.90, 1.0),
                0.25,
            ),
            Self::CrackedLava => properties(0.80, 0.0, 1.0, 0.25),
            Self::CorrodedMetal => properties(0.55, 0.90, 0.90, 1.0),
            Self::DiamondPlate => properties(0.40, 1.0, 1.0, 1.0),
            Self::Foil => properties(0.15, 1.0, 1.0, 1.0),
            Self::Metal => properties(0.25, 1.0, 1.0, 1.0),
            Self::Grass | Self::LeafyGrass => properties(0.85, 0.0, 0.90, 0.25),
            Self::Sand => properties(0.90, 0.0, 1.0, 0.25),
            Self::Fabric | Self::Carpet => properties(0.95, 0.0, 0.95, 0.25),
            Self::Snow => properties(0.70, 0.0, 1.0, 0.25),
            Self::Mud | Self::Ground | Self::Asphalt => properties(0.90, 0.0, 0.90, 0.25),
            Self::Cardboard | Self::Leather | Self::Rubber => {
                properties(ranged(value, 0.60, 0.90), 0.0, 0.95, 0.25)
            }
            Self::CeramicTiles | Self::ClayRoofTiles | Self::RoofShingles | Self::Plaster => {
                properties(ranged(value, 0.20, 0.80), 0.0, 0.95, 0.25)
            }
            Self::Ice => properties(0.10, 0.0, 1.0, 1.0),
            Self::Glacier => properties(0.20, 0.0, 1.0, 1.0),
            Self::Glass => properties(0.05, 0.0, 1.0, 1.0),
            Self::ForceField => properties(0.40, 0.0, 1.0, 0.0),
        }
    }

    /// The minimum effective transparency the material forces for drawing.
    ///
    /// `Glass` never looks more opaque than `0.5`; `ForceField` is an
    /// additive overlay whose effective transparency is at least `0.65`.
    /// Other materials return `0`.
    pub const fn transparency_floor(self) -> f32 {
        match self {
            Self::Glass => 0.5,
            Self::ForceField => 0.65,
            _ => 0.0,
        }
    }

    /// Whether the material ignores lighting.
    pub const fn is_unlit(self) -> bool {
        matches!(self, Self::Neon)
    }

    /// Whether the material may cast a shadow.
    pub const fn casts_shadow(self) -> bool {
        !matches!(self, Self::Neon | Self::ForceField)
    }

    /// Every material in atlas order.
    pub const ALL: [Material; 45] = [
        Self::Plastic,
        Self::SmoothPlastic,
        Self::Neon,
        Self::Wood,
        Self::WoodPlanks,
        Self::Marble,
        Self::Basalt,
        Self::Slate,
        Self::CrackedLava,
        Self::Concrete,
        Self::Limestone,
        Self::Granite,
        Self::Pavement,
        Self::Brick,
        Self::Pebble,
        Self::Cobblestone,
        Self::Rock,
        Self::Sandstone,
        Self::CorrodedMetal,
        Self::DiamondPlate,
        Self::Foil,
        Self::Metal,
        Self::Grass,
        Self::LeafyGrass,
        Self::Sand,
        Self::Fabric,
        Self::Snow,
        Self::Mud,
        Self::Ground,
        Self::Asphalt,
        Self::Salt,
        Self::Ice,
        Self::Glacier,
        Self::Glass,
        Self::ForceField,
        Self::Air,
        Self::Water,
        Self::Cardboard,
        Self::Carpet,
        Self::CeramicTiles,
        Self::ClayRoofTiles,
        Self::RoofShingles,
        Self::Leather,
        Self::Plaster,
        Self::Rubber,
    ];

    /// The tile slot of this material in a [`crate::MaterialTextures`] atlas.
    pub const fn atlas_index(self) -> u32 {
        match self {
            Self::Plastic => 0,
            Self::SmoothPlastic => 1,
            Self::Neon => 2,
            Self::Wood => 3,
            Self::WoodPlanks => 4,
            Self::Marble => 5,
            Self::Basalt => 6,
            Self::Slate => 7,
            Self::CrackedLava => 8,
            Self::Concrete => 9,
            Self::Limestone => 10,
            Self::Granite => 11,
            Self::Pavement => 12,
            Self::Brick => 13,
            Self::Pebble => 14,
            Self::Cobblestone => 15,
            Self::Rock => 16,
            Self::Sandstone => 17,
            Self::CorrodedMetal => 18,
            Self::DiamondPlate => 19,
            Self::Foil => 20,
            Self::Metal => 21,
            Self::Grass => 22,
            Self::LeafyGrass => 23,
            Self::Sand => 24,
            Self::Fabric => 25,
            Self::Snow => 26,
            Self::Mud => 27,
            Self::Ground => 28,
            Self::Asphalt => 29,
            Self::Salt => 30,
            Self::Ice => 31,
            Self::Glacier => 32,
            Self::Glass => 33,
            Self::ForceField => 34,
            Self::Air => 35,
            Self::Water => 36,
            Self::Cardboard => 37,
            Self::Carpet => 38,
            Self::CeramicTiles => 39,
            Self::ClayRoofTiles => 40,
            Self::RoofShingles => 41,
            Self::Leather => 42,
            Self::Plaster => 43,
            Self::Rubber => 44,
        }
    }

    /// The world size in studs covered by one material texture tile.
    ///
    /// The classic material maps are authored as small repeating tiles; these
    /// scales keep them looking like the official client's surfaces.
    pub const fn texture_studs(self) -> f32 {
        match self {
            Self::Metal
            | Self::DiamondPlate
            | Self::Foil
            | Self::CorrodedMetal
            | Self::CeramicTiles
            | Self::ClayRoofTiles
            | Self::RoofShingles => 2.0,
            Self::Ice | Self::Glacier | Self::Water => 8.0,
            Self::Fabric | Self::Carpet | Self::Leather | Self::Plastic => 3.0,
            _ => 4.0,
        }
    }

    /// Whether the material samples its atlas tile with the generated pattern.
    pub const fn has_texture(self) -> bool {
        !matches!(
            self,
            Self::SmoothPlastic | Self::Neon | Self::Glass | Self::ForceField | Self::Air
        )
    }

    /// The canonical material name, matching `Enum.Material`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Plastic => "Plastic",
            Self::SmoothPlastic => "SmoothPlastic",
            Self::Neon => "Neon",
            Self::Wood => "Wood",
            Self::WoodPlanks => "WoodPlanks",
            Self::Marble => "Marble",
            Self::Basalt => "Basalt",
            Self::Slate => "Slate",
            Self::CrackedLava => "CrackedLava",
            Self::Concrete => "Concrete",
            Self::Limestone => "Limestone",
            Self::Granite => "Granite",
            Self::Pavement => "Pavement",
            Self::Brick => "Brick",
            Self::Pebble => "Pebble",
            Self::Cobblestone => "Cobblestone",
            Self::Rock => "Rock",
            Self::Sandstone => "Sandstone",
            Self::CorrodedMetal => "CorrodedMetal",
            Self::DiamondPlate => "DiamondPlate",
            Self::Foil => "Foil",
            Self::Metal => "Metal",
            Self::Grass => "Grass",
            Self::LeafyGrass => "LeafyGrass",
            Self::Sand => "Sand",
            Self::Fabric => "Fabric",
            Self::Snow => "Snow",
            Self::Mud => "Mud",
            Self::Ground => "Ground",
            Self::Asphalt => "Asphalt",
            Self::Salt => "Salt",
            Self::Ice => "Ice",
            Self::Glacier => "Glacier",
            Self::Glass => "Glass",
            Self::ForceField => "ForceField",
            Self::Air => "Air",
            Self::Water => "Water",
            Self::Cardboard => "Cardboard",
            Self::Carpet => "Carpet",
            Self::CeramicTiles => "CeramicTiles",
            Self::ClayRoofTiles => "ClayRoofTiles",
            Self::RoofShingles => "RoofShingles",
            Self::Leather => "Leather",
            Self::Plaster => "Plaster",
            Self::Rubber => "Rubber",
        }
    }

    /// The classic content-package folder for this material's maps.
    ///
    /// The official client's `PlatformContent/pc/textures/` layout names a few
    /// families differently from the enum (`rust` for `CorrodedMetal`,
    /// `diamondplate`, `woodplanks`, and so on). Materials without a shipped
    /// map return `None` and use the generated atlas tile.
    pub const fn texture_slug(self) -> Option<&'static str> {
        match self {
            Self::Plastic => Some("plastic"),
            Self::Wood => Some("wood"),
            Self::WoodPlanks => Some("woodplanks"),
            Self::Marble => Some("marble"),
            Self::Slate => Some("slate"),
            Self::Concrete => Some("concrete"),
            Self::Granite => Some("granite"),
            Self::Brick => Some("brick"),
            Self::Pebble => Some("pebble"),
            Self::Cobblestone => Some("cobblestone"),
            Self::CorrodedMetal => Some("rust"),
            Self::DiamondPlate => Some("diamondplate"),
            Self::Foil => Some("aluminum"),
            Self::Metal => Some("metal"),
            Self::Grass | Self::LeafyGrass => Some("grass"),
            Self::Sand | Self::Sandstone => Some("sand"),
            Self::Fabric | Self::Carpet => Some("fabric"),
            Self::Ice | Self::Glacier => Some("ice"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Material;

    #[test]
    fn material_values_round_trip() {
        let values = [
            256_u16, 272, 288, 512, 528, 784, 788, 800, 804, 816, 820, 832, 836, 848, 864, 880,
            896, 912, 1040, 1056, 1072, 1088, 1280, 1284, 1296, 1312, 1328, 1344, 1360, 1376, 1392,
            1536, 1552, 1568, 1584, 1792, 2048, 2304, 2305, 2306, 2307, 2308, 2309, 2310, 2311,
        ];
        for value in values {
            let material = Material::from_enum_value(value).unwrap();
            assert_eq!(material.enum_value(), value);
        }
        assert!(Material::from_enum_value(0).is_none());
    }

    #[test]
    fn stone_roughness_is_deterministic_within_range() {
        let first = Material::Marble.properties().roughness;
        let second = Material::Marble.properties().roughness;
        assert_eq!(first, second);
        assert!((0.35..=0.85).contains(&first));
    }

    #[test]
    fn terrain_materials_fall_back_to_smooth_plastic() {
        assert_eq!(
            Material::Water.properties(),
            Material::SmoothPlastic.properties()
        );
        assert_eq!(
            Material::Air.properties(),
            Material::SmoothPlastic.properties()
        );
    }
}
