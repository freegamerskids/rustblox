//! Voxel values and the 8-bit occupancy encoding.

use crate::material::Material;

/// Decodes a stored occupancy byte into `(q + 1) / 256`.
///
/// A byte of `0` decodes to `1/256`; only [`Material::Air`] or an absent
/// liquid channel represents a zero occupancy.
pub fn decode_occupancy(byte: u8) -> f32 {
    (f32::from(byte) + 1.0) / 256.0
}

/// Encodes a positive occupancy into its stored byte.
///
/// Values at or below zero, and `NaN`, return `None` (no stored channel).
/// Positive values are clamped to `1`, scaled by 256, rounded half away from
/// zero and reduced by one, matching the `(q + 1) / 256` decode.
pub fn encode_occupancy(value: f32) -> Option<u8> {
    if value <= 0.0 || value.is_nan() {
        return None;
    }
    let scaled = (value.clamp(0.0, 1.0) * 256.0).round();
    Some((scaled - 1.0).clamp(0.0, 255.0) as u8)
}

/// The read-back value of a written occupancy.
pub fn quantise_occupancy(value: f32) -> f32 {
    encode_occupancy(value).map_or(0.0, decode_occupancy)
}

/// One voxel cell: a solid material and occupancy, a liquid occupancy and an
/// optional material-slot reference.
///
/// The empty value is [`Material::Air`] with no liquid and no slot. A solid
/// material always carries an occupancy of at least `1/256`; there is no
/// material-only state. The liquid channel is independent and is clamped so
/// that solid and liquid shares never exceed one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Voxel {
    solid: Material,
    solid_q: u8,
    liquid_q: Option<u8>,
    slot: Option<u8>,
}

impl Voxel {
    /// The empty voxel.
    pub const EMPTY: Self = Self {
        solid: Material::Air,
        solid_q: 0,
        liquid_q: None,
        slot: None,
    };

    /// The solid material; [`Material::Air`] for an empty or water-only cell.
    pub const fn solid_material(self) -> Material {
        self.solid
    }

    /// The solid occupancy as stored, in `0..=1`.
    ///
    /// An air cell reports zero; every other material reports at least
    /// `1/256`.
    pub fn solid_occupancy(self) -> f32 {
        if self.solid == Material::Air {
            0.0
        } else {
            decode_occupancy(self.solid_q)
        }
    }

    /// The liquid occupancy as stored, in `0..=1`.
    pub fn liquid_occupancy(self) -> f32 {
        self.liquid_q.map_or(0.0, decode_occupancy)
    }

    /// The material-slot index, if the cell references one.
    pub const fn slot(self) -> Option<u8> {
        self.slot
    }

    /// Whether the cell stores nothing at all.
    pub const fn is_empty(self) -> bool {
        matches!(self.solid, Material::Air) && self.liquid_q.is_none()
    }

    /// Whether the cell has any solid matter.
    pub const fn is_solid(self) -> bool {
        !matches!(self.solid, Material::Air)
    }

    pub(crate) const fn with_solid(material: Material, solid_q: u8, slot: Option<u8>) -> Self {
        Self {
            solid: material,
            solid_q,
            liquid_q: None,
            slot,
        }
    }

    /// Assembles a cell from channel values and applies the capacity rule.
    pub(crate) fn assemble(
        material: Material,
        solid_q: u8,
        liquid_q: Option<u8>,
        slot: Option<u8>,
    ) -> Self {
        let mut voxel = Self {
            solid: material,
            solid_q: if material == Material::Air {
                0
            } else {
                solid_q
            },
            liquid_q,
            slot: if material == Material::Air {
                None
            } else {
                slot
            },
        };
        voxel.clamp_capacity();
        voxel
    }

    /// Applies the legacy `(material, occupancy)` write of `WriteVoxels`.
    pub(crate) fn from_legacy(material: Material, occupancy: f32) -> Self {
        match material {
            Material::Air => Self::EMPTY,
            Material::Water => match encode_occupancy(occupancy) {
                Some(byte) => Self {
                    solid: Material::Air,
                    solid_q: 0,
                    liquid_q: Some(byte),
                    slot: None,
                },
                None => Self::EMPTY,
            },
            solid => match encode_occupancy(occupancy) {
                Some(solid_q) => Self::with_solid(solid, solid_q, None),
                None => Self::EMPTY,
            },
        }
    }

    /// A full solid cell of `material`; `Air` produces [`Voxel::EMPTY`].
    pub(crate) fn full_solid(material: Material) -> Self {
        if material == Material::Air {
            Self::EMPTY
        } else {
            Self::with_solid(material, 255, None)
        }
    }

    /// Sets the liquid channel to full and applies the capacity rule.
    pub(crate) fn set_liquid_full(&mut self) {
        self.liquid_q = Some(255);
        self.clamp_capacity();
    }

    /// Rebuilds a cell from decoded storage bytes, rejecting impossible
    /// combinations.
    pub(crate) fn from_stored(
        material: Material,
        solid_q: u8,
        liquid_q: Option<u8>,
        slot: Option<u8>,
    ) -> Option<Self> {
        if material == Material::Air {
            if solid_q != 0 || slot.is_some() {
                return None;
            }
        } else if let Some(slot) = slot
            && !(2..=63).contains(&slot)
        {
            return None;
        }
        let voxel = Self {
            solid: material,
            solid_q,
            liquid_q,
            slot,
        };
        if !voxel.capacity_valid() {
            return None;
        }
        Some(voxel)
    }

    pub(crate) const fn solid_byte(self) -> u8 {
        self.solid_q
    }

    pub(crate) const fn liquid_byte(self) -> Option<u8> {
        self.liquid_q
    }

    fn capacity_valid(self) -> bool {
        if self.solid == Material::Air {
            return true;
        }
        match self.liquid_q {
            None => true,
            Some(_) if self.solid_q == 255 => false,
            Some(liquid) => liquid <= 254 - self.solid_q,
        }
    }

    fn clamp_capacity(&mut self) {
        if self.solid == Material::Air {
            return;
        }
        // `(solid_q + 1) / 256 + (liquid_q + 1) / 256 <= 1`.
        if self.solid_q == 255 {
            self.liquid_q = None;
            return;
        }
        let maximum = 254 - self.solid_q;
        if let Some(liquid) = self.liquid_q
            && liquid > maximum
        {
            self.liquid_q = Some(maximum);
        }
    }
}
