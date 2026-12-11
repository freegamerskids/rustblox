//! `Trail` recording: cross-section history, lifetime, width scaling, camera
//! orientation and texture coordinates.

use rbx_math::{Color3, ColorSequence, NumberSequence, Vector3};

use crate::beam::{AttachmentPair, clamp, effective_texture_length, normalize_or, sanitize};
use crate::enums::TextureMode;
use crate::scene::{Camera, unit_or};
use crate::sequence;
use crate::texture::{TextureId, TextureSet};

/// The public properties of a `Trail`.
#[derive(Debug, Clone, PartialEq)]
pub struct TrailProperties {
    /// Records new cross-sections while true.
    pub enabled: bool,
    /// Light-emission brightness.
    pub brightness: f32,
    /// RGB over each cross-section's life.
    pub color: ColorSequence,
    /// Twist the ribbon to face the camera.
    pub face_camera: bool,
    /// Cross-section age limit in seconds.
    pub lifetime: f32,
    /// Normal to additive blend.
    pub light_emission: f32,
    /// Scene-light influence.
    pub light_influence: f32,
    /// Hidden local transparency modifier.
    pub local_transparency_modifier: f32,
    /// Maximum centreline length; zero is unlimited.
    pub max_length: f32,
    /// Minimum attachment movement before a new cross-section.
    pub min_length: f32,
    /// Texture repeat unit.
    pub texture_length: f32,
    /// Texture mode.
    pub texture_mode: TextureMode,
    /// Alpha over each cross-section's life.
    pub transparency: NumberSequence,
    /// Width multiplier over each cross-section's life.
    pub width_scale: NumberSequence,
    texture: String,
    texture_content: String,
}

impl TrailProperties {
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

impl Default for TrailProperties {
    fn default() -> Self {
        Self {
            enabled: true,
            brightness: 1.0,
            color: ColorSequence::constant(Color3::new(1.0, 1.0, 1.0))
                .expect("white is an in-gamut Color3"),
            face_camera: false,
            lifetime: 2.0,
            light_emission: 0.0,
            light_influence: 0.0,
            local_transparency_modifier: 0.0,
            max_length: 0.0,
            min_length: 0.1,
            texture_length: 1.0,
            texture_mode: TextureMode::Stretch,
            transparency: NumberSequence::constant(0.5),
            width_scale: NumberSequence::linear(1.0, 1.0),
            texture: String::new(),
            texture_content: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
struct RecordedCrossSection {
    a0: Vector3,
    a1: Vector3,
    birth: f64,
    stored_s: f32,
}

/// One drawn cross-section of a trail.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrailCrossSection {
    /// Midpoint of the attachment pair.
    pub position: Vector3,
    /// First attachment position.
    pub a0: Vector3,
    /// Second attachment position.
    pub a1: Vector3,
    /// One edge, `position + side * width / 2`.
    pub left: Vector3,
    /// The other edge.
    pub right: Vector3,
    /// Scaled width in studs.
    pub width: f32,
    /// Sampled RGB.
    pub color: Color3,
    /// Effective alpha transparency.
    pub transparency: f32,
    /// Texture coordinate along the trail.
    pub uv_along: f32,
    /// `(now - birth) / Lifetime` in `0..=1`.
    pub age_fraction: f32,
}

/// A segment between two consecutive cross-sections.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrailSegment {
    /// Index of the older cross-section.
    pub start: usize,
    /// Index of the newer cross-section.
    pub end: usize,
    /// Centreline length between the midpoints.
    pub length: f32,
}

/// The visual state of one trail for a frame.
#[derive(Debug, Clone, PartialEq)]
pub struct TrailVisual {
    /// The resolved texture; `None` draws a solid ribbon.
    pub texture: Option<TextureId>,
    /// Cross-sections from oldest to newest.
    pub cross_sections: Vec<TrailCrossSection>,
    /// Segments between consecutive cross-sections.
    pub segments: Vec<TrailSegment>,
    /// Additive blend amount.
    pub light_emission: f32,
    /// Scene-light influence.
    pub light_influence: f32,
    /// Brightness multiplier.
    pub brightness: f32,
    /// Whether the ribbon follows the camera.
    pub face_camera: bool,
}

/// A trail's recorded cross-sections and attachment pair.
#[derive(Debug, Clone)]
pub struct Trail {
    properties: TrailProperties,
    attachments: Option<AttachmentPair>,
    cross_sections: Vec<RecordedCrossSection>,
    time: f64,
    needs_baseline: bool,
    was_enabled: bool,
}

impl Trail {
    /// Builds an empty trail with the given properties.
    pub fn new(properties: TrailProperties) -> Self {
        Self {
            properties,
            attachments: None,
            cross_sections: Vec::new(),
            time: 0.0,
            needs_baseline: true,
            was_enabled: false,
        }
    }

    /// The trail's properties.
    pub fn properties(&self) -> &TrailProperties {
        &self.properties
    }

    /// Mutable properties.
    pub fn properties_mut(&mut self) -> &mut TrailProperties {
        &mut self.properties
    }

    /// The current attachment pair.
    pub const fn attachments(&self) -> Option<AttachmentPair> {
        self.attachments
    }

    /// Replaces the attachment pair, clearing history when either attachment
    /// changes.
    pub fn set_attachments(&mut self, attachments: Option<AttachmentPair>) {
        let previous = self.attachments.map(|pair| (pair.a0.id, pair.a1.id));
        let next = attachments.map(|pair| (pair.a0.id, pair.a1.id));
        if previous != next {
            self.cross_sections.clear();
            self.needs_baseline = true;
        }
        self.attachments = attachments;
    }

    /// Removes every recorded cross-section; the next update records a new
    /// baseline.
    pub fn clear(&mut self) {
        self.cross_sections.clear();
        self.needs_baseline = true;
    }

    /// The number of recorded cross-sections.
    pub fn cross_section_count(&self) -> usize {
        self.cross_sections.len()
    }

    /// Advances the trail and builds its ribbon.
    ///
    /// Returns `None` when the trail is not drawing.
    pub fn step(
        &mut self,
        frame_delta: f64,
        camera: Camera,
        textures: &TextureSet,
    ) -> Option<TrailVisual> {
        let delta = if frame_delta > 0.0 { frame_delta } else { 0.0 };
        self.time += delta;
        let pair = self.attachments;
        let active = self.properties.enabled && pair.is_some_and(AttachmentPair::is_valid);
        if !active {
            self.cross_sections.clear();
            self.needs_baseline = true;
            self.was_enabled = false;
            return None;
        }
        let pair = pair?;
        if !self.was_enabled {
            self.cross_sections.clear();
            self.needs_baseline = true;
        }
        self.was_enabled = true;
        let lifetime = clamp(self.properties.lifetime, 0.01, 20.0) as f64;
        self.cross_sections
            .retain(|cross_section| self.time - cross_section.birth < lifetime);
        let a0 = pair.a0.cframe.position();
        let a1 = pair.a1.cframe.position();
        if self.needs_baseline || self.cross_sections.is_empty() {
            self.cross_sections.clear();
            self.cross_sections.push(RecordedCrossSection {
                a0,
                a1,
                birth: self.time,
                stored_s: 0.0,
            });
            self.needs_baseline = false;
        } else {
            let last = self.cross_sections.last().cloned()?;
            let d = (a0 - last.a0).magnitude().max((a1 - last.a1).magnitude());
            let minimum = sanitize(self.properties.min_length).max(0.0);
            if d >= minimum && d > 1e-9 {
                let stored_s = self.current_total_length();
                self.cross_sections.push(RecordedCrossSection {
                    a0,
                    a1,
                    birth: self.time,
                    stored_s,
                });
            }
        }
        self.trim_to_max_length();
        Some(self.build_visual(camera, textures))
    }

    fn current_total_length(&self) -> f32 {
        self.cross_sections
            .windows(2)
            .map(|pair| {
                (midpoint(pair[1].a0, pair[1].a1) - midpoint(pair[0].a0, pair[0].a1)).magnitude()
            })
            .sum()
    }

    fn trim_to_max_length(&mut self) {
        let maximum = self.properties.max_length;
        if maximum.is_nan() || maximum <= 0.0 {
            return;
        }
        loop {
            if self.cross_sections.len() <= 2 {
                break;
            }
            let total: f32 = self
                .cross_sections
                .windows(2)
                .map(|pair| {
                    (midpoint(pair[0].a0, pair[0].a1) - midpoint(pair[1].a0, pair[1].a1))
                        .magnitude()
                })
                .sum();
            if total <= maximum {
                break;
            }
            self.cross_sections.remove(0);
        }
    }

    fn build_visual(&self, camera: Camera, textures: &TextureSet) -> TrailVisual {
        let lifetime = clamp(self.properties.lifetime, 0.01, 20.0);
        let texture_length = effective_texture_length(self.properties.texture_length);
        let mut cumulative = vec![0.0_f32; self.cross_sections.len()];
        for index in 1..self.cross_sections.len() {
            let previous = midpoint(
                self.cross_sections[index - 1].a0,
                self.cross_sections[index - 1].a1,
            );
            let current = midpoint(self.cross_sections[index].a0, self.cross_sections[index].a1);
            cumulative[index] = cumulative[index - 1] + (current - previous).magnitude();
        }
        let total = cumulative.last().copied().unwrap_or(0.0);
        let width_scale = &self.properties.width_scale;
        let mut cross_sections = Vec::with_capacity(self.cross_sections.len());
        for (index, recorded) in self.cross_sections.iter().enumerate() {
            let middle = midpoint(recorded.a0, recorded.a1);
            let age_fraction = if lifetime > 0.0 {
                ((self.time - recorded.birth) / f64::from(lifetime)).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            let width = (recorded.a1 - recorded.a0).magnitude()
                * clamp(
                    sequence::sample_number(width_scale, &[], age_fraction),
                    0.0,
                    1.0,
                );
            let side = if self.properties.face_camera {
                let direction = segment_direction(&self.cross_sections, index, &middle);
                camera_side(camera, middle, direction)
            } else {
                let width_direction = recorded.a1 - recorded.a0;
                normalize_or(width_direction, Vector3::new(0.0, 0.0, 1.0))
            };
            let transparency = crate::particle::combine_transparency(
                sequence::sample_number(&self.properties.transparency, &[], age_fraction),
                self.properties.local_transparency_modifier,
            );
            let uv_along = match self.properties.texture_mode {
                TextureMode::Stretch => {
                    if total > 0.0 {
                        cumulative[index] / total * texture_length
                    } else {
                        0.0
                    }
                }
                TextureMode::Wrap => cumulative[index] / texture_length,
                TextureMode::Static => recorded.stored_s / texture_length,
            };
            cross_sections.push(TrailCrossSection {
                position: middle,
                a0: recorded.a0,
                a1: recorded.a1,
                left: middle + side * (width * 0.5),
                right: middle - side * (width * 0.5),
                width,
                color: sequence::sample_color(&self.properties.color, age_fraction),
                transparency,
                uv_along,
                age_fraction,
            });
        }
        let segments = (0..cross_sections.len().saturating_sub(1))
            .map(|index| TrailSegment {
                start: index,
                end: index + 1,
                length: (cross_sections[index + 1].position - cross_sections[index].position)
                    .magnitude(),
            })
            .collect();
        TrailVisual {
            texture: textures.lookup(self.properties.resolved_texture_content()),
            cross_sections,
            segments,
            light_emission: clamp(self.properties.light_emission, 0.0, 1.0),
            light_influence: clamp(self.properties.light_influence, 0.0, 1.0),
            brightness: clamp(self.properties.brightness, 0.0, 10_000.0),
            face_camera: self.properties.face_camera,
        }
    }
}

fn midpoint(a0: Vector3, a1: Vector3) -> Vector3 {
    (a0 + a1) * 0.5
}

fn segment_direction(
    cross_sections: &[RecordedCrossSection],
    index: usize,
    middle: &Vector3,
) -> Vector3 {
    let next = cross_sections
        .get(index + 1)
        .map(|next| midpoint(next.a0, next.a1));
    let previous = index
        .checked_sub(1)
        .and_then(|previous| cross_sections.get(previous))
        .map(|previous| midpoint(previous.a0, previous.a1));
    let direction = match (previous, next) {
        (Some(previous), Some(next)) => next - previous,
        (None, Some(next)) => next - *middle,
        (Some(previous), None) => *middle - previous,
        (None, None) => Vector3::new(0.0, 0.0, 0.0),
    };
    normalize_or(direction, Vector3::new(0.0, 0.0, 1.0))
}

fn camera_side(camera: Camera, position: Vector3, direction: Vector3) -> Vector3 {
    let view = unit_or(camera.position - position, Vector3::new(0.0, 0.0, 1.0));
    let side = normalize_or(view.cross(direction), Vector3::new(0.0, 0.0, 0.0));
    if side.magnitude() > 0.0 {
        return side;
    }
    let up = camera.up_unit();
    let projected = up - direction * up.dot(direction);
    normalize_or(projected, Vector3::new(0.0, 1.0, 0.0))
}
