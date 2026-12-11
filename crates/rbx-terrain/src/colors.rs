//! The fixed 69-byte `MaterialColors` blob codec.

use rbx_math::Color3;

use crate::error::TerrainError;
use crate::material::Material;

/// Length in bytes of a canonical `MaterialColors` blob.
pub const MATERIAL_COLORS_LEN: usize = 69;

/// Byte offset of the first palette entry (two reserved three-byte groups).
const PALETTE_OFFSET: usize = 6;

/// The canonical default palette, in [`Material::TERRAIN_PALETTE`] order.
pub const DEFAULT_MATERIAL_COLORS: [u8; MATERIAL_COLORS_LEN] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // reserved
    0x6A, 0x7F, 0x3F, // Grass
    0x3F, 0x7F, 0x6B, // Slate
    0x7F, 0x66, 0x3F, // Concrete
    0x8A, 0x56, 0x3E, // Brick
    0x8F, 0x7E, 0x5F, // Sand
    0x8B, 0x6D, 0x4F, // WoodPlanks
    0x66, 0x6C, 0x6F, // Rock
    0x65, 0xB0, 0xEA, // Glacier
    0xC3, 0xC7, 0xDA, // Snow
    0x89, 0x5A, 0x47, // Sandstone
    0x3A, 0x2E, 0x24, // Mud
    0x1E, 0x1E, 0x25, // Basalt
    0x66, 0x5C, 0x3B, // Ground
    0xE8, 0x9C, 0x4A, // CrackedLava
    0x73, 0x7B, 0x6B, // Asphalt
    0x84, 0x7B, 0x5A, // Cobblestone
    0x81, 0xC2, 0xE0, // Ice
    0x73, 0x84, 0x4A, // LeafyGrass
    0xC6, 0xBD, 0xB5, // Salt
    0xCE, 0xAD, 0x94, // Limestone
    0x94, 0x94, 0x8C, // Pavement
];

/// The parsed 69-byte terrain material palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaterialColors {
    bytes: [u8; MATERIAL_COLORS_LEN],
}

impl Default for MaterialColors {
    fn default() -> Self {
        Self {
            bytes: DEFAULT_MATERIAL_COLORS,
        }
    }
}

impl MaterialColors {
    /// The documented default palette.
    pub const fn default_palette() -> Self {
        Self {
            bytes: DEFAULT_MATERIAL_COLORS,
        }
    }

    /// Parses a canonical 69-byte blob; any other length returns `None`.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let bytes: [u8; MATERIAL_COLORS_LEN] = bytes.try_into().ok()?;
        Some(Self { bytes })
    }

    /// The canonical 69 bytes.
    pub const fn as_bytes(&self) -> &[u8; MATERIAL_COLORS_LEN] {
        &self.bytes
    }

    /// The raw red, green and blue bytes for a palette material.
    pub fn color_bytes(&self, material: Material) -> Option<[u8; 3]> {
        let index = PALETTE_OFFSET + material.palette_index()? * 3;
        Some([
            self.bytes[index],
            self.bytes[index + 1],
            self.bytes[index + 2],
        ])
    }

    /// The colour of a palette material.
    ///
    /// `Air`, `Water` and materials outside the 21-entry palette return an
    /// error.
    pub fn color(&self, material: Material) -> Result<Color3, TerrainError> {
        let [red, green, blue] = self
            .color_bytes(material)
            .ok_or(TerrainError::MaterialHasNoColor(material))?;
        Ok(Color3::from_rgb(
            f32::from(red),
            f32::from(green),
            f32::from(blue),
        ))
    }

    /// Stores a colour, rounding each channel to the nearest byte with ties
    /// away from zero and clamping to `0..=255`.
    pub fn set_color(&mut self, material: Material, color: Color3) -> Result<(), TerrainError> {
        let index = material
            .palette_index()
            .ok_or(TerrainError::MaterialHasNoColor(material))?;
        if !color.r.is_finite() || !color.g.is_finite() || !color.b.is_finite() {
            return Err(TerrainError::NonFinite("color"));
        }
        let offset = PALETTE_OFFSET + index * 3;
        self.bytes[offset] = channel_byte(color.r);
        self.bytes[offset + 1] = channel_byte(color.g);
        self.bytes[offset + 2] = channel_byte(color.b);
        Ok(())
    }
}

fn channel_byte(channel: f32) -> u8 {
    (channel.clamp(0.0, 1.0) * 255.0).round() as u8
}
