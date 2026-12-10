//! Material defaults and pairwise physical-property blending.
//!
//! Every material has a row of default physical properties. A part may
//! override the row with a [`PhysicalProperties`] value. Sections 3.2.1 and
//! 3.3 of `docs/spec/physics.md` define the resolution order, the clamps and
//! the pairwise blending formula.

/// The lowest density a physical-properties value may resolve to.
pub const MIN_DENSITY: f32 = 0.0001;
/// The highest density a physical-properties value may resolve to.
pub const MAX_DENSITY: f32 = 100.0;
/// The lowest friction coefficient a physical-properties value may resolve to.
pub const MIN_FRICTION: f32 = 0.0;
/// The highest friction coefficient a physical-properties value may resolve to.
pub const MAX_FRICTION: f32 = 2.0;
/// The lowest elasticity coefficient a physical-properties value may resolve
/// to.
pub const MIN_ELASTICITY: f32 = 0.0;
/// The highest elasticity coefficient a physical-properties value may resolve
/// to.
pub const MAX_ELASTICITY: f32 = 1.0;
/// The lowest blend weight a physical-properties value may resolve to.
pub const MIN_WEIGHT: f32 = 0.0;
/// The highest blend weight a physical-properties value may resolve to.
pub const MAX_WEIGHT: f32 = 100.0;

/// The physical properties the solver uses for one part.
///
/// The values are clamped by [`PhysicalProperties::clamped`]; a value read
/// back from a part is the clamped value, as section 3.2.1 requires.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhysicalProperties {
    /// Material density in RMU/stud³.
    pub density: f32,
    /// Coulomb friction coefficient.
    pub friction: f32,
    /// Coefficient of restitution.
    pub elasticity: f32,
    /// Share of the friction blend taken by this part.
    pub friction_weight: f32,
    /// Share of the elasticity blend taken by this part.
    pub elasticity_weight: f32,
}

impl PhysicalProperties {
    /// A value with the supplied fields, without clamping.
    pub const fn new(
        density: f32,
        friction: f32,
        elasticity: f32,
        friction_weight: f32,
        elasticity_weight: f32,
    ) -> Self {
        Self {
            density,
            friction,
            elasticity,
            friction_weight,
            elasticity_weight,
        }
    }

    /// A copy with every field clamped to the documented range.
    ///
    /// `NaN` is not a meaningful physical value and is left untouched so the
    /// caller's validation can reject it.
    pub fn clamped(self) -> Self {
        Self {
            density: self.density.clamp(MIN_DENSITY, MAX_DENSITY),
            friction: self.friction.clamp(MIN_FRICTION, MAX_FRICTION),
            elasticity: self.elasticity.clamp(MIN_ELASTICITY, MAX_ELASTICITY),
            friction_weight: self.friction_weight.clamp(MIN_WEIGHT, MAX_WEIGHT),
            elasticity_weight: self.elasticity_weight.clamp(MIN_WEIGHT, MAX_WEIGHT),
        }
    }

    /// Whether every field is finite.
    pub fn is_finite(self) -> bool {
        self.density.is_finite()
            && self.friction.is_finite()
            && self.elasticity.is_finite()
            && self.friction_weight.is_finite()
            && self.elasticity_weight.is_finite()
    }
}

impl Default for PhysicalProperties {
    /// The `Plastic` material defaults.
    fn default() -> Self {
        Material::Plastic.defaults()
    }
}

/// The effective friction of a contact between two parts.
///
/// Each part's friction is weighted by its `friction_weight`. A zero combined
/// weight yields `0`, the canonical decision in section 3.3.
pub fn blended_friction(first: &PhysicalProperties, second: &PhysicalProperties) -> f32 {
    let weight = first.friction_weight + second.friction_weight;
    if weight <= 0.0 {
        0.0
    } else {
        (first.friction * first.friction_weight + second.friction * second.friction_weight) / weight
    }
}

/// The effective coefficient of restitution of a contact between two parts.
///
/// Each part's elasticity is weighted by its `elasticity_weight`. A zero
/// combined weight yields `0`, the canonical decision in section 3.3.
pub fn blended_elasticity(first: &PhysicalProperties, second: &PhysicalProperties) -> f32 {
    let weight = first.elasticity_weight + second.elasticity_weight;
    if weight <= 0.0 {
        0.0
    } else {
        (first.elasticity * first.elasticity_weight + second.elasticity * second.elasticity_weight)
            / weight
    }
}

/// Resolves the physical properties of a part.
///
/// `custom` is the part's `CustomPhysicalProperties`; when it is absent the
/// material default is used. Custom values are clamped, so the result is
/// always within the documented ranges.
pub fn resolve_physical_properties(
    custom: Option<PhysicalProperties>,
    material: Material,
) -> PhysicalProperties {
    custom.unwrap_or_else(|| material.defaults()).clamped()
}

/// One material of `Enum.Material` with a default physical row.
///
/// The variant order matches the published default-properties table and is
/// not the numeric order of the engine enum; the script layer maps names to
/// these variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Material {
    /// Asphalt: dense, elastic.
    Asphalt,
    /// Basalt: dense, moderately slippery.
    Basalt,
    /// Brick: dense, grippy.
    Brick,
    /// Cardboard: light and springy.
    Cardboard,
    /// Carpet: soft and grippy.
    Carpet,
    /// CeramicTiles: dense and smooth.
    CeramicTiles,
    /// ClayRoofTiles: dense and smooth.
    ClayRoofTiles,
    /// Cobblestone: dense and grippy.
    Cobblestone,
    /// Concrete: dense and grippy.
    Concrete,
    /// CorrodedMetal: very dense.
    CorrodedMetal,
    /// CrackedLava: dense.
    CrackedLava,
    /// DiamondPlate: very dense.
    DiamondPlate,
    /// Fabric: light and soft.
    Fabric,
    /// Foil: metallic and smooth.
    Foil,
    /// ForceField: transparent and smooth.
    ForceField,
    /// Glacier: icy.
    Glacier,
    /// Glass: dense and smooth.
    Glass,
    /// Granite: dense.
    Granite,
    /// Grass: light.
    Grass,
    /// Ground: light.
    Ground,
    /// Ice: nearly frictionless.
    Ice,
    /// LeafyGrass: light.
    LeafyGrass,
    /// Leather: soft.
    Leather,
    /// Limestone: dense.
    Limestone,
    /// Marble: dense and smooth.
    Marble,
    /// Metal: very dense.
    Metal,
    /// Mud: light and sticky.
    Mud,
    /// Neon: light.
    Neon,
    /// Pavement: dense and grippy.
    Pavement,
    /// Pebble: dense.
    Pebble,
    /// Plaster: light and grippy.
    Plaster,
    /// Plastic: the default material.
    #[default]
    Plastic,
    /// Rock: dense.
    Rock,
    /// RoofShingles: dense and grippy.
    RoofShingles,
    /// Rubber: bouncy and very grippy.
    Rubber,
    /// Salt: dense and soft.
    Salt,
    /// Sand: light.
    Sand,
    /// Sandstone: dense.
    Sandstone,
    /// Slate: dense.
    Slate,
    /// SmoothPlastic: light and smooth.
    SmoothPlastic,
    /// Snow: light and slippery.
    Snow,
    /// Wood: light.
    Wood,
    /// WoodPlanks: light.
    WoodPlanks,
    /// Water: canonical row, see open question 1 of the spec.
    Water,
    /// Air: canonical row, see open question 1 of the spec.
    Air,
}

/// The fields of a default row: density, friction, friction weight,
/// elasticity and elasticity weight.
type Row = (f32, f32, f32, f32, f32);

impl Material {
    /// Every material, in table order.
    pub const ALL: [Material; 45] = [
        Material::Asphalt,
        Material::Basalt,
        Material::Brick,
        Material::Cardboard,
        Material::Carpet,
        Material::CeramicTiles,
        Material::ClayRoofTiles,
        Material::Cobblestone,
        Material::Concrete,
        Material::CorrodedMetal,
        Material::CrackedLava,
        Material::DiamondPlate,
        Material::Fabric,
        Material::Foil,
        Material::ForceField,
        Material::Glacier,
        Material::Glass,
        Material::Granite,
        Material::Grass,
        Material::Ground,
        Material::Ice,
        Material::LeafyGrass,
        Material::Leather,
        Material::Limestone,
        Material::Marble,
        Material::Metal,
        Material::Mud,
        Material::Neon,
        Material::Pavement,
        Material::Pebble,
        Material::Plaster,
        Material::Plastic,
        Material::Rock,
        Material::RoofShingles,
        Material::Rubber,
        Material::Salt,
        Material::Sand,
        Material::Sandstone,
        Material::Slate,
        Material::SmoothPlastic,
        Material::Snow,
        Material::Wood,
        Material::WoodPlanks,
        Material::Water,
        Material::Air,
    ];

    /// The material's name, matching the `Enum.Material` item name.
    pub fn name(self) -> &'static str {
        match self {
            Material::Asphalt => "Asphalt",
            Material::Basalt => "Basalt",
            Material::Brick => "Brick",
            Material::Cardboard => "Cardboard",
            Material::Carpet => "Carpet",
            Material::CeramicTiles => "CeramicTiles",
            Material::ClayRoofTiles => "ClayRoofTiles",
            Material::Cobblestone => "Cobblestone",
            Material::Concrete => "Concrete",
            Material::CorrodedMetal => "CorrodedMetal",
            Material::CrackedLava => "CrackedLava",
            Material::DiamondPlate => "DiamondPlate",
            Material::Fabric => "Fabric",
            Material::Foil => "Foil",
            Material::ForceField => "ForceField",
            Material::Glacier => "Glacier",
            Material::Glass => "Glass",
            Material::Granite => "Granite",
            Material::Grass => "Grass",
            Material::Ground => "Ground",
            Material::Ice => "Ice",
            Material::LeafyGrass => "LeafyGrass",
            Material::Leather => "Leather",
            Material::Limestone => "Limestone",
            Material::Marble => "Marble",
            Material::Metal => "Metal",
            Material::Mud => "Mud",
            Material::Neon => "Neon",
            Material::Pavement => "Pavement",
            Material::Pebble => "Pebble",
            Material::Plaster => "Plaster",
            Material::Plastic => "Plastic",
            Material::Rock => "Rock",
            Material::RoofShingles => "RoofShingles",
            Material::Rubber => "Rubber",
            Material::Salt => "Salt",
            Material::Sand => "Sand",
            Material::Sandstone => "Sandstone",
            Material::Slate => "Slate",
            Material::SmoothPlastic => "SmoothPlastic",
            Material::Snow => "Snow",
            Material::Wood => "Wood",
            Material::WoodPlanks => "WoodPlanks",
            Material::Water => "Water",
            Material::Air => "Air",
        }
    }

    /// Looks a material up by its `Enum.Material` name.
    ///
    /// The lookup is case-sensitive, matching the enum's item names.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|material| material.name() == name)
    }

    /// The material's published default physical properties.
    pub fn defaults(self) -> PhysicalProperties {
        let (density, friction, friction_weight, elasticity, elasticity_weight) = self.row();
        PhysicalProperties {
            density,
            friction,
            elasticity,
            friction_weight,
            elasticity_weight,
        }
    }

    /// The defaults expressed in the published column order.
    fn row(self) -> Row {
        match self {
            Material::Asphalt => (2.36, 0.8, 0.3, 0.2, 1.0),
            Material::Basalt => (2.691, 0.7, 0.3, 0.15, 1.0),
            Material::Brick => (1.922, 0.8, 0.3, 0.15, 1.0),
            Material::Cardboard => (0.7, 0.5, 1.0, 0.05, 2.0),
            Material::Carpet => (1.1, 0.4, 1.0, 0.25, 2.0),
            Material::CeramicTiles => (2.4, 0.51, 1.0, 0.2, 1.0),
            Material::ClayRoofTiles => (2.0, 0.51, 1.0, 0.2, 1.0),
            Material::Cobblestone => (2.691, 0.5, 1.0, 0.17, 1.0),
            Material::Concrete => (2.403, 0.7, 0.3, 0.2, 1.0),
            Material::CorrodedMetal => (7.85, 0.7, 1.0, 0.2, 1.0),
            Material::CrackedLava => (2.691, 0.65, 1.0, 0.15, 1.0),
            Material::DiamondPlate => (7.85, 0.35, 1.0, 0.25, 1.0),
            Material::Fabric => (0.7, 0.35, 1.0, 0.05, 1.0),
            Material::Foil => (2.7, 0.4, 1.0, 0.25, 1.0),
            Material::ForceField => (2.403, 0.25, 1.0, 0.2, 1.0),
            Material::Glacier => (0.919, 0.05, 2.0, 0.15, 1.0),
            Material::Glass => (2.403, 0.25, 1.0, 0.2, 1.0),
            Material::Granite => (2.691, 0.4, 1.0, 0.2, 1.0),
            Material::Grass => (0.9, 0.4, 1.0, 0.1, 1.5),
            Material::Ground => (0.9, 0.45, 1.0, 0.1, 1.0),
            Material::Ice => (0.919, 0.02, 3.0, 0.15, 1.0),
            Material::LeafyGrass => (0.9, 0.4, 2.0, 0.1, 2.0),
            Material::Leather => (0.86, 0.35, 1.0, 0.25, 1.0),
            Material::Limestone => (2.691, 0.5, 1.0, 0.15, 1.0),
            Material::Marble => (2.563, 0.2, 1.0, 0.17, 1.0),
            Material::Metal => (7.85, 0.4, 1.0, 0.25, 1.0),
            Material::Mud => (0.9, 0.3, 3.0, 0.07, 4.0),
            Material::Neon => (0.7, 0.3, 1.0, 0.2, 1.0),
            Material::Pavement => (2.691, 0.5, 0.3, 0.17, 1.0),
            Material::Pebble => (2.403, 0.4, 1.0, 0.17, 1.5),
            Material::Plaster => (0.75, 0.6, 0.3, 0.2, 1.0),
            Material::Plastic => (0.7, 0.3, 1.0, 0.5, 1.0),
            Material::Rock => (2.691, 0.5, 1.0, 0.17, 1.0),
            Material::RoofShingles => (2.36, 0.8, 0.3, 0.2, 1.0),
            Material::Rubber => (1.3, 1.5, 3.0, 0.95, 2.0),
            Material::Salt => (2.165, 0.5, 1.0, 0.05, 1.0),
            Material::Sand => (1.602, 0.5, 5.0, 0.05, 2.5),
            Material::Sandstone => (2.691, 0.5, 5.0, 0.15, 1.0),
            Material::Slate => (2.691, 0.4, 1.0, 0.2, 1.0),
            Material::SmoothPlastic => (0.7, 0.2, 1.0, 0.5, 1.0),
            Material::Snow => (0.9, 0.3, 3.0, 0.03, 4.0),
            Material::Wood => (0.35, 0.48, 1.0, 0.2, 1.0),
            Material::WoodPlanks => (0.35, 0.48, 1.0, 0.2, 1.0),
            Material::Water => (1.0, 0.0, 1.0, 0.0, 1.0),
            Material::Air => (0.001225, 0.0, 1.0, 0.0, 1.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_DENSITY, MIN_DENSITY, Material, PhysicalProperties, blended_elasticity,
        blended_friction, resolve_physical_properties,
    };

    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() <= 1e-5,
            "{actual} is not within 1e-5 of {expected}"
        );
    }

    #[test]
    fn every_material_has_a_row() {
        assert_eq!(Material::ALL.len(), 45);
        for material in Material::ALL {
            let defaults = material.defaults();
            assert!(defaults.is_finite(), "{material:?}");
            assert!(defaults.density > 0.0, "{material:?}");
            assert_eq!(Material::from_name(material.name()), Some(material));
        }
    }

    #[test]
    fn published_rows_are_exact() {
        let plastic = Material::Plastic.defaults();
        assert_eq!(plastic, PhysicalProperties::new(0.7, 0.3, 0.5, 1.0, 1.0));
        let ice = Material::Ice.defaults();
        assert_eq!(ice, PhysicalProperties::new(0.919, 0.02, 0.15, 3.0, 1.0));
        let rubber = Material::Rubber.defaults();
        assert_eq!(rubber, PhysicalProperties::new(1.3, 1.5, 0.95, 3.0, 2.0));
        let sand = Material::Sand.defaults();
        assert_eq!(sand, PhysicalProperties::new(1.602, 0.5, 0.05, 5.0, 2.5));
        let air = Material::Air.defaults();
        assert_close(air.density, 0.001225);
    }

    #[test]
    fn custom_values_clamp_on_resolution() {
        let custom = Some(PhysicalProperties::new(200.0, -1.0, 2.0, -5.0, 500.0));
        let resolved = resolve_physical_properties(custom, Material::Plastic);
        assert_close(resolved.density, MAX_DENSITY);
        assert_close(resolved.friction, 0.0);
        assert_close(resolved.elasticity, 1.0);
        assert_close(resolved.friction_weight, 0.0);
        assert_close(resolved.elasticity_weight, 100.0);

        let low = resolve_physical_properties(
            Some(PhysicalProperties::new(0.0, 0.0, 0.0, 0.0, 0.0)),
            Material::Plastic,
        );
        assert_close(low.density, MIN_DENSITY);
    }

    #[test]
    fn blending_uses_weight_share() {
        // Vector M19: Plastic against Ice.
        let plastic = Material::Plastic.defaults();
        let ice = Material::Ice.defaults();
        assert_close(blended_friction(&plastic, &ice), 0.09);
        assert_close(blended_elasticity(&plastic, &ice), 0.325);

        // Vector M20: Rubber against Plastic.
        let rubber = Material::Rubber.defaults();
        assert_close(blended_friction(&rubber, &plastic), 1.2);
        assert_close(blended_elasticity(&rubber, &plastic), 0.8);
    }

    #[test]
    fn zero_weight_blends_to_zero() {
        let zero = PhysicalProperties::new(1.0, 1.5, 0.5, 0.0, 0.0);
        let other = PhysicalProperties::new(1.0, 0.5, 0.5, 0.0, 0.0);
        assert_close(blended_friction(&zero, &other), 0.0);
        assert_close(blended_elasticity(&zero, &other), 0.0);
    }
}
