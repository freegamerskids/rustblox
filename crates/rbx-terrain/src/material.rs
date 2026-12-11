//! The `Enum.Material` value set and the terrain palette ordering.

use std::fmt;

/// One value of the engine's `Material` enumeration.
///
/// The variant order is alphabetical including `Air`, and doubles as the
/// stable one-byte index used by this crate's grid blob. The numeric
/// [`Material::enum_value`] values are the engine enum values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
#[repr(u8)]
pub enum Material {
    /// No solid material; the empty-cell material.
    #[default]
    Air,
    /// Asphalt.
    Asphalt,
    /// Basalt.
    Basalt,
    /// Brick.
    Brick,
    /// Cardboard.
    Cardboard,
    /// Carpet.
    Carpet,
    /// Ceramic tiles.
    CeramicTiles,
    /// Clay roof tiles.
    ClayRoofTiles,
    /// Cobblestone.
    Cobblestone,
    /// Concrete.
    Concrete,
    /// Corroded metal.
    CorrodedMetal,
    /// Cracked lava.
    CrackedLava,
    /// Diamond plate.
    DiamondPlate,
    /// Fabric.
    Fabric,
    /// Foil.
    Foil,
    /// Force field.
    ForceField,
    /// Glacier ice.
    Glacier,
    /// Glass.
    Glass,
    /// Granite.
    Granite,
    /// Grass.
    Grass,
    /// Ground.
    Ground,
    /// Ice.
    Ice,
    /// Leafy grass.
    LeafyGrass,
    /// Leather.
    Leather,
    /// Limestone.
    Limestone,
    /// Marble.
    Marble,
    /// Metal.
    Metal,
    /// Mud.
    Mud,
    /// Neon.
    Neon,
    /// Pavement.
    Pavement,
    /// Pebble.
    Pebble,
    /// Plaster.
    Plaster,
    /// Plastic.
    Plastic,
    /// Rock.
    Rock,
    /// Roof shingles.
    RoofShingles,
    /// Rubber.
    Rubber,
    /// Salt.
    Salt,
    /// Sand.
    Sand,
    /// Sandstone.
    Sandstone,
    /// Slate.
    Slate,
    /// Smooth plastic.
    SmoothPlastic,
    /// Snow.
    Snow,
    /// Water; stored in the liquid channel, not as a solid material.
    Water,
    /// Wood.
    Wood,
    /// Wood planks.
    WoodPlanks,
}

impl Material {
    /// Every material, in blob-index order (`Air` first).
    pub const ALL: [Self; 45] = [
        Self::Air,
        Self::Asphalt,
        Self::Basalt,
        Self::Brick,
        Self::Cardboard,
        Self::Carpet,
        Self::CeramicTiles,
        Self::ClayRoofTiles,
        Self::Cobblestone,
        Self::Concrete,
        Self::CorrodedMetal,
        Self::CrackedLava,
        Self::DiamondPlate,
        Self::Fabric,
        Self::Foil,
        Self::ForceField,
        Self::Glacier,
        Self::Glass,
        Self::Granite,
        Self::Grass,
        Self::Ground,
        Self::Ice,
        Self::LeafyGrass,
        Self::Leather,
        Self::Limestone,
        Self::Marble,
        Self::Metal,
        Self::Mud,
        Self::Neon,
        Self::Pavement,
        Self::Pebble,
        Self::Plaster,
        Self::Plastic,
        Self::Rock,
        Self::RoofShingles,
        Self::Rubber,
        Self::Salt,
        Self::Sand,
        Self::Sandstone,
        Self::Slate,
        Self::SmoothPlastic,
        Self::Snow,
        Self::Water,
        Self::Wood,
        Self::WoodPlanks,
    ];

    /// The 21 solid materials of the terrain palette, in `MaterialColors`
    /// entry order.
    pub const TERRAIN_PALETTE: [Self; 21] = [
        Self::Grass,
        Self::Slate,
        Self::Concrete,
        Self::Brick,
        Self::Sand,
        Self::WoodPlanks,
        Self::Rock,
        Self::Glacier,
        Self::Snow,
        Self::Sandstone,
        Self::Mud,
        Self::Basalt,
        Self::Ground,
        Self::CrackedLava,
        Self::Asphalt,
        Self::Cobblestone,
        Self::Ice,
        Self::LeafyGrass,
        Self::Salt,
        Self::Limestone,
        Self::Pavement,
    ];

    /// The engine's spelling of this material.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Air => "Air",
            Self::Asphalt => "Asphalt",
            Self::Basalt => "Basalt",
            Self::Brick => "Brick",
            Self::Cardboard => "Cardboard",
            Self::Carpet => "Carpet",
            Self::CeramicTiles => "CeramicTiles",
            Self::ClayRoofTiles => "ClayRoofTiles",
            Self::Cobblestone => "Cobblestone",
            Self::Concrete => "Concrete",
            Self::CorrodedMetal => "CorrodedMetal",
            Self::CrackedLava => "CrackedLava",
            Self::DiamondPlate => "DiamondPlate",
            Self::Fabric => "Fabric",
            Self::Foil => "Foil",
            Self::ForceField => "ForceField",
            Self::Glacier => "Glacier",
            Self::Glass => "Glass",
            Self::Granite => "Granite",
            Self::Grass => "Grass",
            Self::Ground => "Ground",
            Self::Ice => "Ice",
            Self::LeafyGrass => "LeafyGrass",
            Self::Leather => "Leather",
            Self::Limestone => "Limestone",
            Self::Marble => "Marble",
            Self::Metal => "Metal",
            Self::Mud => "Mud",
            Self::Neon => "Neon",
            Self::Pavement => "Pavement",
            Self::Pebble => "Pebble",
            Self::Plaster => "Plaster",
            Self::Plastic => "Plastic",
            Self::Rock => "Rock",
            Self::RoofShingles => "RoofShingles",
            Self::Rubber => "Rubber",
            Self::Salt => "Salt",
            Self::Sand => "Sand",
            Self::Sandstone => "Sandstone",
            Self::Slate => "Slate",
            Self::SmoothPlastic => "SmoothPlastic",
            Self::Snow => "Snow",
            Self::Water => "Water",
            Self::Wood => "Wood",
            Self::WoodPlanks => "WoodPlanks",
        }
    }

    /// Looks up a material by its engine spelling.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|material| material.name() == name)
    }

    /// The engine's numeric `Enum.Material` value.
    pub const fn enum_value(self) -> u16 {
        match self {
            Self::Air => 1792,
            Self::Asphalt => 1376,
            Self::Basalt => 788,
            Self::Brick => 848,
            Self::Cardboard => 2304,
            Self::Carpet => 2305,
            Self::CeramicTiles => 2306,
            Self::ClayRoofTiles => 2307,
            Self::Cobblestone => 880,
            Self::Concrete => 816,
            Self::CorrodedMetal => 1040,
            Self::CrackedLava => 804,
            Self::DiamondPlate => 1056,
            Self::Fabric => 1312,
            Self::Foil => 1072,
            Self::ForceField => 1584,
            Self::Glacier => 1552,
            Self::Glass => 1568,
            Self::Granite => 832,
            Self::Grass => 1280,
            Self::Ground => 1360,
            Self::Ice => 1536,
            Self::LeafyGrass => 1284,
            Self::Leather => 2309,
            Self::Limestone => 820,
            Self::Marble => 784,
            Self::Metal => 1088,
            Self::Mud => 1344,
            Self::Neon => 288,
            Self::Pavement => 836,
            Self::Pebble => 864,
            Self::Plaster => 2310,
            Self::Plastic => 256,
            Self::Rock => 896,
            Self::RoofShingles => 2308,
            Self::Rubber => 2311,
            Self::Salt => 1392,
            Self::Sand => 1296,
            Self::Sandstone => 912,
            Self::Slate => 800,
            Self::SmoothPlastic => 272,
            Self::Snow => 1328,
            Self::Water => 2048,
            Self::Wood => 512,
            Self::WoodPlanks => 528,
        }
    }

    /// Position in [`Material::TERRAIN_PALETTE`], or `None` for `Air`,
    /// `Water` and materials outside the palette.
    pub const fn palette_index(self) -> Option<usize> {
        match self {
            Self::Grass => Some(0),
            Self::Slate => Some(1),
            Self::Concrete => Some(2),
            Self::Brick => Some(3),
            Self::Sand => Some(4),
            Self::WoodPlanks => Some(5),
            Self::Rock => Some(6),
            Self::Glacier => Some(7),
            Self::Snow => Some(8),
            Self::Sandstone => Some(9),
            Self::Mud => Some(10),
            Self::Basalt => Some(11),
            Self::Ground => Some(12),
            Self::CrackedLava => Some(13),
            Self::Asphalt => Some(14),
            Self::Cobblestone => Some(15),
            Self::Ice => Some(16),
            Self::LeafyGrass => Some(17),
            Self::Salt => Some(18),
            Self::Limestone => Some(19),
            Self::Pavement => Some(20),
            _ => None,
        }
    }

    /// The six-bit index used by this crate's `SmoothGrid` framing.
    pub const fn blob_index(self) -> u8 {
        self as u8
    }

    /// Resolves a six-bit blob material index.
    pub fn from_blob_index(index: u8) -> Option<Self> {
        Self::ALL.get(usize::from(index)).copied()
    }
}

impl fmt::Display for Material {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}
