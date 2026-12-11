//! The legacy `Fire`, `Smoke` and `Sparkles` looks, mapped onto the same
//! particle motion, sequence and RNG machinery as `ParticleEmitter`.
//!
//! Their internal parameters are rustblox-original choices from
//! `docs/spec/effects.md` §3.9, not copies of engine data.

use std::f32::consts::TAU;

use rbx_math::{Color3, NumberRange, Vector2, Vector3};

use crate::emitter::{EmitterAnchor, apply_spread};
use crate::enums::{LegacyKind, ParticleOrientation};
use crate::particle::{FlipbookSample, ParticleInstance, ParticleLayers, combine_transparency};
use crate::rng::{SplitMix64, effect_seed};
use crate::texture::{BuiltinTexture, TextureSet};
use crate::vec3d::{DVec3, integrate_kinematics};

fn range(min: f32, max: f32) -> NumberRange {
    NumberRange::try_new(min, max).unwrap_or_else(|_| NumberRange::new(min))
}

fn clamp_finite(value: f32, min: f32, max: f32) -> f32 {
    if value.is_nan() {
        min
    } else {
        value.clamp(min, max)
    }
}

fn sanitize(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

/// The public properties of a `Fire`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FireProperties {
    /// Outer flame tint.
    pub color: Color3,
    /// Enables natural emission.
    pub enabled: bool,
    /// Controls direction and rate; clamped to `-25..=25`.
    pub heat: f32,
    /// Hidden local transparency modifier.
    pub local_transparency_modifier: f32,
    /// Inner flame tint.
    pub secondary_color: Color3,
    /// Overall scale; clamped to `2..=30`.
    pub size: f32,
    /// Effect-time multiplier.
    pub time_scale: f32,
}

impl Default for FireProperties {
    fn default() -> Self {
        Self {
            color: Color3::new(0.925_49, 0.545_098, 0.274_51),
            enabled: true,
            heat: 9.0,
            local_transparency_modifier: 0.0,
            secondary_color: Color3::new(0.545_098, 0.313_726, 0.215_686),
            size: 5.0,
            time_scale: 1.0,
        }
    }
}

impl FireProperties {
    /// The deprecated lowercase `size` alias.
    pub const fn size_alias(self) -> f32 {
        self.size
    }

    /// Writes the deprecated lowercase `size` alias.
    pub fn set_size_alias(&mut self, value: f32) {
        self.size = value;
    }
}

/// The public properties of a `Smoke`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmokeProperties {
    /// Particle tint.
    pub color: Color3,
    /// Enables natural emission.
    pub enabled: bool,
    /// Hidden local transparency modifier.
    pub local_transparency_modifier: f32,
    /// Inverse transparency, clamped to `0..=1`.
    pub opacity: f32,
    /// Rise velocity; clamped to `-25..=25`.
    pub rise_velocity: f32,
    /// Overall scale; clamped to `0.1..=100`.
    pub size: f32,
    /// Effect-time multiplier.
    pub time_scale: f32,
}

impl Default for SmokeProperties {
    fn default() -> Self {
        Self {
            color: Color3::new(1.0, 1.0, 1.0),
            enabled: true,
            local_transparency_modifier: 0.0,
            opacity: 0.5,
            rise_velocity: 1.0,
            size: 1.0,
            time_scale: 1.0,
        }
    }
}

/// The public properties of a `Sparkles`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SparklesProperties {
    /// Enables natural emission.
    pub enabled: bool,
    /// Hidden local transparency modifier.
    pub local_transparency_modifier: f32,
    /// Particle tint.
    pub sparkle_color: Color3,
    /// Effect-time multiplier.
    pub time_scale: f32,
}

impl Default for SparklesProperties {
    fn default() -> Self {
        Self {
            enabled: true,
            local_transparency_modifier: 0.0,
            sparkle_color: Color3::new(0.564_706, 0.098_039_2, 1.0),
            time_scale: 1.0,
        }
    }
}

impl SparklesProperties {
    /// The hidden `Color` alias.
    pub const fn color(self) -> Color3 {
        self.sparkle_color
    }

    /// Writes the hidden `Color` alias.
    pub fn set_color(&mut self, color: Color3) {
        self.sparkle_color = color;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LegacyParticleKind {
    FireOuter,
    FireInner,
    Smoke,
    Sparkle,
}

#[derive(Debug, Clone)]
struct LegacyParticle {
    kind: LegacyParticleKind,
    position: DVec3,
    velocity: DVec3,
    age: f64,
    lifetime: f64,
    size_birth: f32,
    size_death: f32,
    rotation: f32,
    rot_speed: f32,
    acceleration: DVec3,
    drag: f64,
    wind: bool,
    twinkle_phase: f32,
    light_emission: f32,
    light_influence: f32,
}

#[derive(Debug, Clone)]
struct LegacyCore {
    anchor: EmitterAnchor,
    rng: SplitMix64,
    credits: [f64; 2],
    particles: Vec<LegacyParticle>,
    was_active: bool,
    serial: u64,
}

impl LegacyCore {
    fn new(full_name: &str, session_seed: u64) -> Self {
        let seed = effect_seed(full_name, session_seed);
        Self {
            anchor: EmitterAnchor::inactive(),
            rng: SplitMix64::new(seed),
            credits: [0.0, 0.0],
            particles: Vec::new(),
            was_active: false,
            serial: 0,
        }
    }

    fn sync_active(&mut self) -> bool {
        if !self.anchor.active {
            self.particles.clear();
            self.credits = [0.0, 0.0];
            self.was_active = false;
            return false;
        }
        if !self.was_active {
            self.credits = [0.0, 0.0];
            self.was_active = true;
        }
        true
    }

    fn advance(&mut self, dt: f64, global_wind: Vector3) {
        for particle in &mut self.particles {
            particle.age += dt;
        }
        self.particles
            .retain(|particle| particle.age < particle.lifetime);
        let wind = DVec3::from_vector3(global_wind);
        for particle in &mut self.particles {
            let target = if particle.wind {
                wind
            } else {
                DVec3::default()
            };
            integrate_kinematics(
                &mut particle.position,
                &mut particle.velocity,
                dt,
                particle.acceleration,
                particle.drag,
                target,
            );
        }
    }

    fn emit(&mut self, layer: usize, rate: f32, dt: f64, spawn: &SpawnParams) {
        let rate = f64::from(clamp_finite(rate, 0.0, 400.0));
        self.credits[layer] += rate * dt;
        let count = (self.credits[layer] + 1e-9).floor();
        if count > 0.0 {
            self.credits[layer] -= count;
            for _ in 0..(count as u64) {
                self.spawn(spawn);
            }
        }
    }

    fn spawn(&mut self, spawn: &SpawnParams) {
        let lifetime = self.rng.range(spawn.lifetime.min(), spawn.lifetime.max());
        let lifetime = if lifetime.is_nan() {
            0.0
        } else {
            f64::from(lifetime.clamp(0.0, 20.0))
        };
        let speed = sanitize(self.rng.range(spawn.speed.min(), spawn.speed.max()));
        let spread = clamp_finite(spawn.spread, 0.0, 180.0);
        let spread_x = self.rng.range(-spread, spread);
        let spread_y = self.rng.range(-spread, spread);
        let rotation = sanitize(self.rng.range(spawn.rotation.min(), spawn.rotation.max()));
        let rot_speed = sanitize(self.rng.range(spawn.rot_speed.min(), spawn.rot_speed.max()));
        let mut size_birth = spawn.size_birth;
        let mut size_death = spawn.size_death;
        let mut twinkle_phase = 0.0;
        let mut offset = Vector3::new(0.0, 0.0, 0.0);
        if spawn.kind == LegacyParticleKind::Sparkle {
            size_birth = self.rng.range(0.15, 0.35);
            size_death = size_birth;
            twinkle_phase = self.rng.uniform_f32() * TAU;
            if let Some(part_size) = self.anchor.part_size {
                let half = part_size * 0.5;
                offset = Vector3::new(
                    (self.rng.uniform_f32() * 2.0 - 1.0) * half.x,
                    (self.rng.uniform_f32() * 2.0 - 1.0) * half.y,
                    (self.rng.uniform_f32() * 2.0 - 1.0) * half.z,
                );
            }
        }
        self.serial = self.serial.wrapping_add(1);
        if lifetime <= 0.0 {
            return;
        }
        let direction = apply_spread(Vector3::new(0.0, 1.0, 0.0), spread_x, spread_y);
        let position =
            if spawn.kind == LegacyParticleKind::Sparkle && self.anchor.part_size.is_some() {
                self.anchor.frame.point_to_world_space(offset)
            } else {
                self.anchor.frame.position()
            };
        self.particles.push(LegacyParticle {
            kind: spawn.kind,
            position: DVec3::from_vector3(position),
            velocity: DVec3::from_vector3(direction * speed),
            age: 0.0,
            lifetime,
            size_birth,
            size_death,
            rotation,
            rot_speed,
            acceleration: DVec3::from_vector3(spawn.acceleration),
            drag: f64::from(sanitize(spawn.drag)),
            wind: spawn.wind,
            twinkle_phase,
            light_emission: spawn.light_emission,
            light_influence: spawn.light_influence,
        });
    }
}

#[derive(Debug, Clone, Copy)]
struct SpawnParams {
    kind: LegacyParticleKind,
    lifetime: NumberRange,
    speed: NumberRange,
    spread: f32,
    rotation: NumberRange,
    rot_speed: NumberRange,
    size_birth: f32,
    size_death: f32,
    acceleration: Vector3,
    drag: f32,
    wind: bool,
    light_emission: f32,
    light_influence: f32,
}

/// The visual state of one legacy effect for a frame.
#[derive(Debug, Clone, PartialEq)]
pub struct LegacyVisual {
    /// The legacy class.
    pub kind: LegacyKind,
    /// The procedural texture used by its particles.
    pub texture: crate::texture::TextureId,
    /// Live particles in emission order.
    pub particles: Vec<ParticleInstance>,
}

fn build_visual(
    core: &LegacyCore,
    kind: LegacyKind,
    texture: crate::texture::TextureId,
    color: Color3,
    secondary: Color3,
    opacity: f32,
    local_transparency_modifier: f32,
) -> LegacyVisual {
    let particles = core
        .particles
        .iter()
        .map(|particle| {
            let fraction = if particle.lifetime > 0.0 {
                (particle.age / particle.lifetime).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            let particle_color = match particle.kind {
                LegacyParticleKind::FireOuter => color.lerp(scale_color(color, 0.25), fraction),
                LegacyParticleKind::FireInner => {
                    secondary.lerp(scale_color(secondary, 0.2), fraction)
                }
                LegacyParticleKind::Smoke => color,
                LegacyParticleKind::Sparkle => sparkle_color(color, fraction),
            };
            let transparency = match particle.kind {
                LegacyParticleKind::FireOuter => 1.0 - fire_alpha(fraction, 0.6),
                LegacyParticleKind::FireInner => 1.0 - fire_alpha(fraction, 0.5),
                LegacyParticleKind::Smoke => {
                    let alpha = clamp_finite(opacity, 0.0, 1.0) * (1.0 - fraction);
                    1.0 - alpha
                }
                LegacyParticleKind::Sparkle => {
                    let twinkle =
                        0.55 + 0.45 * (TAU * 3.0 * fraction + particle.twinkle_phase).sin();
                    let alpha = (1.0 - fraction) * twinkle;
                    1.0 - alpha
                }
            };
            let transparency = combine_transparency(transparency, local_transparency_modifier);
            let size = particle.size_birth + (particle.size_death - particle.size_birth) * fraction;
            ParticleInstance {
                position: particle.position.to_vector3(),
                size: Vector2::new(size, size),
                rotation: (particle.rotation + particle.rot_speed * particle.age as f32)
                    .rem_euclid(360.0),
                color: particle_color,
                transparency,
                frame: FlipbookSample::FULL,
                orientation: ParticleOrientation::FacingCamera,
                velocity: particle.velocity.to_vector3(),
                age: particle.age as f32,
                lifetime: particle.lifetime as f32,
                age_fraction: fraction,
                light_emission: particle.light_emission,
                light_influence: particle.light_influence,
                brightness: 1.0,
                z_offset: 0.0,
                layers: ParticleLayers::default(),
            }
        })
        .collect();
    LegacyVisual {
        kind,
        texture,
        particles,
    }
}

fn scale_color(color: Color3, scale: f32) -> Color3 {
    Color3::new(color.r * scale, color.g * scale, color.b * scale)
}

fn sparkle_color(color: Color3, fraction: f32) -> Color3 {
    let greenish = Vector3::new(0.90, 1.00, 0.90);
    let reddish = Vector3::new(1.00, 0.90, 0.90);
    let modulation = if fraction <= 0.5 {
        greenish.lerp(reddish, fraction * 2.0)
    } else {
        reddish.lerp(greenish, (fraction - 0.5) * 2.0)
    };
    Color3::new(
        color.r * modulation.x,
        color.g * modulation.y,
        color.b * modulation.z,
    )
}

fn fire_alpha(fraction: f32, knee: f32) -> f32 {
    if fraction <= knee {
        0.0
    } else {
        ((fraction - knee) / (1.0 - knee)).clamp(0.0, 1.0)
    }
}

/// A `Fire` instance.
#[derive(Debug, Clone)]
pub struct Fire {
    properties: FireProperties,
    core: LegacyCore,
}

impl Fire {
    /// Builds a fire seeded from its full name.
    pub fn new(full_name: &str, session_seed: u64) -> Self {
        Self {
            properties: FireProperties::default(),
            core: LegacyCore::new(full_name, session_seed),
        }
    }

    /// The fire's properties.
    pub const fn properties(&self) -> &FireProperties {
        &self.properties
    }

    /// Mutable properties.
    pub fn properties_mut(&mut self) -> &mut FireProperties {
        &mut self.properties
    }

    /// The current parent anchor.
    pub const fn anchor(&self) -> EmitterAnchor {
        self.core.anchor
    }

    /// Sets the parent anchor.
    pub fn set_anchor(&mut self, anchor: EmitterAnchor) {
        self.core.anchor = anchor;
    }

    /// The number of live particles.
    pub fn active_particle_count(&self) -> usize {
        self.core.particles.len()
    }

    /// Advances the fire and reports its particles.
    pub fn step(
        &mut self,
        frame_delta: f64,
        global_wind: Vector3,
        textures: &TextureSet,
    ) -> LegacyVisual {
        let texture = textures.builtin(BuiltinTexture::Flame);
        let dt = effect_delta(frame_delta, self.properties.time_scale);
        if !self.core.sync_active() {
            return build_visual(
                &self.core,
                LegacyKind::Fire,
                texture,
                self.properties.color,
                self.properties.secondary_color,
                0.0,
                self.properties.local_transparency_modifier,
            );
        }
        self.core.advance(dt, global_wind);
        if self.properties.enabled {
            let heat = clamp_finite(self.properties.heat, -25.0, 25.0);
            let magnitude = heat.abs();
            let size = clamp_finite(self.properties.size, 2.0, 30.0);
            let direction = if heat == 0.0 { 1.0 } else { heat.signum() };
            let outer = SpawnParams {
                kind: LegacyParticleKind::FireOuter,
                lifetime: range(0.55 + 0.03 * size, 0.85 + 0.05 * size),
                speed: range(2.0 + 0.1 * magnitude, 2.0 + 0.1 * magnitude),
                spread: 12.0,
                rotation: range(0.0, 360.0),
                rot_speed: range(-30.0, 30.0),
                size_birth: 0.45 * size,
                size_death: 0.45 * size,
                acceleration: Vector3::new(0.0, direction * (3.0 + 0.4 * magnitude), 0.0),
                drag: 1.0,
                wind: true,
                light_emission: 0.2,
                light_influence: 0.5,
            };
            let inner = SpawnParams {
                kind: LegacyParticleKind::FireInner,
                lifetime: range(1.20 + 0.06 * size, 1.80 + 0.08 * size),
                speed: range(1.0 + 0.15 * magnitude, 1.0 + 0.15 * magnitude),
                spread: 8.0,
                rotation: range(0.0, 360.0),
                rot_speed: range(-20.0, 20.0),
                size_birth: 0.25 * size,
                size_death: 0.25 * size,
                acceleration: Vector3::new(0.0, direction * (4.0 + 0.5 * magnitude), 0.0),
                drag: 1.0,
                wind: true,
                light_emission: 1.0,
                light_influence: 0.5,
            };
            self.core.emit(0, 6.0 + 2.0 * magnitude, dt, &outer);
            self.core.emit(1, 3.0 + magnitude, dt, &inner);
        } else {
            self.core.credits = [0.0, 0.0];
        }
        build_visual(
            &self.core,
            LegacyKind::Fire,
            texture,
            self.properties.color,
            self.properties.secondary_color,
            0.0,
            self.properties.local_transparency_modifier,
        )
    }
}

/// A `Smoke` instance.
#[derive(Debug, Clone)]
pub struct Smoke {
    properties: SmokeProperties,
    core: LegacyCore,
}

impl Smoke {
    /// Builds a smoke seeded from its full name.
    pub fn new(full_name: &str, session_seed: u64) -> Self {
        Self {
            properties: SmokeProperties::default(),
            core: LegacyCore::new(full_name, session_seed),
        }
    }

    /// The smoke's properties.
    pub const fn properties(&self) -> &SmokeProperties {
        &self.properties
    }

    /// Mutable properties.
    pub fn properties_mut(&mut self) -> &mut SmokeProperties {
        &mut self.properties
    }

    /// The current parent anchor.
    pub const fn anchor(&self) -> EmitterAnchor {
        self.core.anchor
    }

    /// Sets the parent anchor.
    pub fn set_anchor(&mut self, anchor: EmitterAnchor) {
        self.core.anchor = anchor;
    }

    /// The number of live particles.
    pub fn active_particle_count(&self) -> usize {
        self.core.particles.len()
    }

    /// Advances the smoke and reports its particles.
    pub fn step(
        &mut self,
        frame_delta: f64,
        global_wind: Vector3,
        textures: &TextureSet,
    ) -> LegacyVisual {
        let texture = textures.builtin(BuiltinTexture::Smoke);
        let dt = effect_delta(frame_delta, self.properties.time_scale);
        let visual = |core: &LegacyCore| {
            build_visual(
                core,
                LegacyKind::Smoke,
                texture,
                self.properties.color,
                self.properties.color,
                self.properties.opacity,
                self.properties.local_transparency_modifier,
            )
        };
        if !self.core.sync_active() {
            return visual(&self.core);
        }
        self.core.advance(dt, global_wind);
        if self.properties.enabled {
            let size = clamp_finite(self.properties.size, 0.1, 100.0);
            let rise = clamp_finite(self.properties.rise_velocity, -25.0, 25.0);
            let params = SpawnParams {
                kind: LegacyParticleKind::Smoke,
                lifetime: range(2.0, 4.0),
                speed: range(rise, rise),
                spread: 20.0,
                rotation: range(0.0, 360.0),
                rot_speed: range(-15.0, 15.0),
                size_birth: 0.6 * 2.5 * size,
                size_death: 1.2 * 2.5 * size,
                acceleration: Vector3::new(0.0, 0.0, 0.0),
                drag: 0.5,
                wind: true,
                light_emission: 0.0,
                light_influence: 0.8,
            };
            self.core.emit(0, 10.0, dt, &params);
        } else {
            self.core.credits = [0.0, 0.0];
        }
        visual(&self.core)
    }
}

/// A `Sparkles` instance.
#[derive(Debug, Clone)]
pub struct Sparkles {
    properties: SparklesProperties,
    core: LegacyCore,
}

impl Sparkles {
    /// Builds a sparkle effect seeded from its full name.
    pub fn new(full_name: &str, session_seed: u64) -> Self {
        Self {
            properties: SparklesProperties::default(),
            core: LegacyCore::new(full_name, session_seed),
        }
    }

    /// The sparkle's properties.
    pub const fn properties(&self) -> &SparklesProperties {
        &self.properties
    }

    /// Mutable properties.
    pub fn properties_mut(&mut self) -> &mut SparklesProperties {
        &mut self.properties
    }

    /// The current parent anchor.
    pub const fn anchor(&self) -> EmitterAnchor {
        self.core.anchor
    }

    /// Sets the parent anchor.
    pub fn set_anchor(&mut self, anchor: EmitterAnchor) {
        self.core.anchor = anchor;
    }

    /// The number of live particles.
    pub fn active_particle_count(&self) -> usize {
        self.core.particles.len()
    }

    /// Advances the sparkles and reports their particles.
    pub fn step(
        &mut self,
        frame_delta: f64,
        global_wind: Vector3,
        textures: &TextureSet,
    ) -> LegacyVisual {
        let texture = textures.builtin(BuiltinTexture::Sparkle);
        let dt = effect_delta(frame_delta, self.properties.time_scale);
        let visual = |core: &LegacyCore| {
            build_visual(
                core,
                LegacyKind::Sparkles,
                texture,
                self.properties.sparkle_color,
                self.properties.sparkle_color,
                1.0,
                self.properties.local_transparency_modifier,
            )
        };
        if !self.core.sync_active() {
            return visual(&self.core);
        }
        self.core.advance(dt, global_wind);
        if self.properties.enabled {
            let params = SpawnParams {
                kind: LegacyParticleKind::Sparkle,
                lifetime: range(0.6, 1.1),
                speed: range(0.2, 1.0),
                spread: 180.0,
                rotation: range(0.0, 0.0),
                rot_speed: range(0.0, 0.0),
                size_birth: 0.15,
                size_death: 0.15,
                acceleration: Vector3::new(0.0, 0.0, 0.0),
                drag: 0.0,
                wind: false,
                light_emission: 0.6,
                light_influence: 0.0,
            };
            self.core.emit(0, 25.0, dt, &params);
        } else {
            self.core.credits = [0.0, 0.0];
        }
        visual(&self.core)
    }
}

fn effect_delta(frame_delta: f64, time_scale: f32) -> f64 {
    let frame_delta = if frame_delta > 0.0 { frame_delta } else { 0.0 };
    frame_delta * f64::from(clamp_finite(time_scale, 0.0, 1.0))
}
