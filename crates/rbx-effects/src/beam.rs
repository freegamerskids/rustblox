//! `Beam` geometry: the cubic Bézier centreline, cross-sections, colour and
//! texture coordinates.

use rbx_math::{CFrame, Color3, ColorSequence, NumberSequence, Vector3};

use crate::enums::TextureMode;
use crate::scene::Camera;
use crate::sequence;
use crate::texture::{TextureId, TextureSet};

/// An attachment transform supplied by the host.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AttachmentSample {
    /// The attachment's instance id.
    pub id: u64,
    /// Its world CFrame.
    pub cframe: CFrame,
    /// Whether it is a Workspace descendant.
    pub in_workspace: bool,
}

impl AttachmentSample {
    /// Builds a Workspace attachment sample.
    pub const fn new(id: u64, cframe: CFrame) -> Self {
        Self {
            id,
            cframe,
            in_workspace: true,
        }
    }
}

/// The attachment pair of a beam or trail.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AttachmentPair {
    /// First attachment.
    pub a0: AttachmentSample,
    /// Second attachment.
    pub a1: AttachmentSample,
}

impl AttachmentPair {
    /// Builds a pair.
    pub const fn new(a0: AttachmentSample, a1: AttachmentSample) -> Self {
        Self { a0, a1 }
    }

    /// Whether both attachments are distinct Workspace descendants.
    pub fn is_valid(self) -> bool {
        self.a0.id != self.a1.id && self.a0.in_workspace && self.a1.in_workspace
    }
}

/// The public properties of a `Beam`.
#[derive(Debug, Clone, PartialEq)]
pub struct BeamProperties {
    /// Draws the beam when true.
    pub enabled: bool,
    /// Light-emission brightness.
    pub brightness: f32,
    /// RGB along the span.
    pub color: ColorSequence,
    /// Bézier control offset from attachment 0 along its +X axis.
    pub curve_size0: f32,
    /// Bézier control offset from attachment 1 along its -X axis.
    pub curve_size1: f32,
    /// Twist the ribbon to face the camera.
    pub face_camera: bool,
    /// Normal to additive blend.
    pub light_emission: f32,
    /// Scene-light influence.
    pub light_influence: f32,
    /// Hidden local transparency modifier.
    pub local_transparency_modifier: f32,
    /// Straight segments; clamped to `1..=100`.
    pub segments: i32,
    /// Texture repeat unit.
    pub texture_length: f32,
    /// Texture mode.
    pub texture_mode: TextureMode,
    /// Texture cycles per second.
    pub texture_speed: f32,
    /// Alpha along the span.
    pub transparency: NumberSequence,
    /// Total width at attachment 0.
    pub width0: f32,
    /// Total width at attachment 1.
    pub width1: f32,
    /// Camera-space depth bias.
    pub z_offset: f32,
    texture: String,
    texture_content: String,
}

impl BeamProperties {
    /// The legacy texture view.
    pub fn texture(&self) -> &str {
        &self.texture
    }

    /// The authoritative content view when non-empty.
    pub fn texture_content(&self) -> &str {
        &self.texture_content
    }

    /// Assigns the legacy view and mirrors it into the content view.
    pub fn set_texture(&mut self, value: impl Into<String>) {
        let value = value.into();
        self.texture.clone_from(&value);
        self.texture_content = value;
    }

    /// Assigns the content view; a non-empty value also updates the legacy
    /// view.
    pub fn set_texture_content(&mut self, value: impl Into<String>) {
        let value = value.into();
        if !value.is_empty() {
            self.texture.clone_from(&value);
        }
        self.texture_content = value;
    }

    fn resolved_texture_content(&self) -> &str {
        if self.texture_content.is_empty() {
            &self.texture
        } else {
            &self.texture_content
        }
    }
}

impl Default for BeamProperties {
    fn default() -> Self {
        Self {
            enabled: true,
            brightness: 1.0,
            color: ColorSequence::constant(Color3::new(1.0, 1.0, 1.0))
                .expect("white is an in-gamut Color3"),
            curve_size0: 0.0,
            curve_size1: 0.0,
            face_camera: false,
            light_emission: 0.0,
            light_influence: 0.0,
            local_transparency_modifier: 0.0,
            segments: 10,
            texture_length: 1.0,
            texture_mode: TextureMode::Stretch,
            texture_speed: 1.0,
            transparency: NumberSequence::constant(0.5),
            width0: 1.0,
            width1: 1.0,
            z_offset: 0.0,
            texture: String::new(),
            texture_content: String::new(),
        }
    }
}

/// One cross-section of a beam's drawn polyline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BeamCrossSection {
    /// Centreline position.
    pub position: Vector3,
    /// Normalised centreline tangent.
    pub tangent: Vector3,
    /// Normalised width axis.
    pub side: Vector3,
    /// Total width in studs.
    pub width: f32,
    /// Sampled RGB.
    pub color: Color3,
    /// Effective alpha transparency.
    pub transparency: f32,
    /// Texture coordinate along the span.
    pub uv_along: f32,
    /// One edge, `position + side * width / 2`.
    pub left: Vector3,
    /// The other edge, `position - side * width / 2`.
    pub right: Vector3,
}

/// The visual state of one beam for a frame.
#[derive(Debug, Clone, PartialEq)]
pub struct BeamVisual {
    /// The resolved texture; `None` draws a solid ribbon.
    pub texture: Option<TextureId>,
    /// Cross-sections from attachment 0 to attachment 1 (`Segments + 1`).
    pub cross_sections: Vec<BeamCrossSection>,
    /// Additive blend amount.
    pub light_emission: f32,
    /// Scene-light influence.
    pub light_influence: f32,
    /// Brightness multiplier.
    pub brightness: f32,
    /// Depth bias.
    pub z_offset: f32,
    /// Whether the width axis follows the camera.
    pub face_camera: bool,
}

/// A beam's animated texture phase and attachment pair.
#[derive(Debug, Clone)]
pub struct Beam {
    properties: BeamProperties,
    attachments: Option<AttachmentPair>,
    phase: f64,
    texture_offset: f32,
}

impl Beam {
    /// Builds a disabled-attachment beam with the default properties.
    pub fn new(properties: BeamProperties) -> Self {
        Self {
            properties,
            attachments: None,
            phase: 0.0,
            texture_offset: 0.0,
        }
    }

    /// The beam's properties.
    pub fn properties(&self) -> &BeamProperties {
        &self.properties
    }

    /// Mutable properties.
    pub fn properties_mut(&mut self) -> &mut BeamProperties {
        &mut self.properties
    }

    /// The current attachment pair.
    pub const fn attachments(&self) -> Option<AttachmentPair> {
        self.attachments
    }

    /// Replaces the attachment transforms for the next phase.
    pub fn set_attachments(&mut self, attachments: Option<AttachmentPair>) {
        self.attachments = attachments;
    }

    /// Implements `Beam:SetTextureOffset`.
    pub fn set_texture_offset(&mut self, offset: f32) {
        self.texture_offset = if offset.is_finite() { offset } else { 0.0 };
    }

    /// The stored `SetTextureOffset` value.
    pub const fn texture_offset(&self) -> f32 {
        self.texture_offset
    }

    /// The current texture phase in UV cycles.
    pub const fn texture_phase(&self) -> f64 {
        self.phase
    }

    /// Advances the beam and builds its cross-sections.
    ///
    /// Returns `None` when the beam is not drawn; in that case the texture
    /// phase does not advance.
    pub fn step(
        &mut self,
        frame_delta: f64,
        camera: Camera,
        textures: &TextureSet,
    ) -> Option<BeamVisual> {
        if !self.properties.enabled {
            return None;
        }
        let pair = self.attachments?;
        if !pair.is_valid() {
            return None;
        }
        let p0 = pair.a0.cframe.position();
        let p3 = pair.a1.cframe.position();
        let p1 = p0 + pair.a0.cframe.right_vector() * self.properties.curve_size0;
        let p2 = p3 - pair.a1.cframe.right_vector() * self.properties.curve_size1;
        let segments = self.properties.segments.clamp(1, 100) as usize;
        let points: Vec<Vector3> = (0..=segments)
            .map(|index| bezier(p0, p1, p2, p3, index as f32 / segments as f32))
            .collect();
        let mut cumulative = vec![0.0_f32; points.len()];
        for index in 1..points.len() {
            cumulative[index] =
                cumulative[index - 1] + (points[index] - points[index - 1]).magnitude();
        }
        let total_length = cumulative[points.len() - 1];
        if !total_length.is_finite() || total_length <= 1e-9 {
            return None;
        }
        let delta = if frame_delta > 0.0 { frame_delta } else { 0.0 };
        self.phase += f64::from(sanitize(self.properties.texture_speed)) * delta;
        let texture_length = effective_texture_length(self.properties.texture_length);
        let phase = self.phase as f32;
        let offset = self.texture_offset;
        let width0 = self.properties.width0.max(0.0);
        let width1 = self.properties.width1.max(0.0);
        let up0 = pair.a0.cframe.up_vector();
        let up1 = pair.a1.cframe.up_vector();
        let mut cross_sections = Vec::with_capacity(points.len());
        for (index, position) in points.iter().copied().enumerate() {
            let u = index as f32 / segments as f32;
            let tangent = if index == 0 {
                points[1] - points[0]
            } else if index == segments {
                points[index] - points[index - 1]
            } else {
                points[index + 1] - points[index - 1]
            };
            let tangent = normalize_or(tangent, Vector3::new(0.0, 0.0, 1.0));
            let side = if self.properties.face_camera {
                camera_side(camera, position, tangent)
            } else {
                let up = normalize_or(up0.lerp(up1, u), Vector3::new(0.0, 1.0, 0.0));
                let projected = up - tangent * up.dot(tangent);
                let projected = normalize_or(projected, Vector3::new(0.0, 0.0, 0.0));
                if projected.magnitude() > 0.0 {
                    projected
                } else {
                    camera_side(camera, position, tangent)
                }
            };
            let width = width0 + (width1 - width0) * u;
            let color = sequence::sample_color(&self.properties.color, u);
            let transparency = crate::particle::combine_transparency(
                sequence::sample_number(&self.properties.transparency, &[], u),
                self.properties.local_transparency_modifier,
            );
            let uv_along = match self.properties.texture_mode {
                TextureMode::Stretch => u * texture_length + phase - offset,
                TextureMode::Wrap | TextureMode::Static => {
                    cumulative[index] / texture_length + phase - offset
                }
            };
            cross_sections.push(BeamCrossSection {
                position,
                tangent,
                side,
                width,
                color,
                transparency,
                uv_along,
                left: position + side * (width * 0.5),
                right: position - side * (width * 0.5),
            });
        }
        let texture = textures.lookup(self.properties.resolved_texture_content());
        Some(BeamVisual {
            texture,
            cross_sections,
            light_emission: clamp(self.properties.light_emission, 0.0, 1.0),
            light_influence: clamp(self.properties.light_influence, 0.0, 1.0),
            brightness: clamp(self.properties.brightness, 0.0, 10_000.0),
            z_offset: self.properties.z_offset,
            face_camera: self.properties.face_camera,
        })
    }
}

fn bezier(p0: Vector3, p1: Vector3, p2: Vector3, p3: Vector3, u: f32) -> Vector3 {
    let one_minus = 1.0 - u;
    p0 * (one_minus * one_minus * one_minus)
        + p1 * (3.0 * one_minus * one_minus * u)
        + p2 * (3.0 * one_minus * u * u)
        + p3 * (u * u * u)
}

fn camera_side(camera: Camera, position: Vector3, tangent: Vector3) -> Vector3 {
    let view = normalize_or(camera.position - position, Vector3::new(0.0, 0.0, 1.0));
    let side = view.cross(tangent);
    let side = normalize_or(side, Vector3::new(0.0, 0.0, 0.0));
    if side.magnitude() > 0.0 {
        return side;
    }
    let up = camera.up_unit();
    let projected = up - tangent * up.dot(tangent);
    normalize_or(projected, arbitrary_perpendicular(tangent))
}

fn arbitrary_perpendicular(axis: Vector3) -> Vector3 {
    let candidate = if axis.x.abs() < 0.9 {
        Vector3::new(1.0, 0.0, 0.0)
    } else {
        Vector3::new(0.0, 1.0, 0.0)
    };
    normalize_or(candidate.cross(axis), Vector3::new(0.0, 1.0, 0.0))
}

pub(crate) fn normalize_or(vector: Vector3, fallback: Vector3) -> Vector3 {
    let magnitude = vector.magnitude();
    if magnitude > 0.0 && magnitude.is_finite() {
        vector / magnitude
    } else {
        fallback
    }
}

pub(crate) fn sanitize(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

pub(crate) fn clamp(value: f32, min: f32, max: f32) -> f32 {
    if value.is_nan() {
        min
    } else {
        value.clamp(min, max)
    }
}

pub(crate) fn effective_texture_length(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.001)
    } else {
        0.001
    }
}
