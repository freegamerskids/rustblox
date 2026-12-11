//! Visual effects simulation: particles, beams, trails, legacy
//! `Fire`/`Smoke`/`Sparkles` and explosions (dom-independent).
//!
//! The crate implements `docs/spec/effects.md` over plain ids. A host maps
//! instance trees onto [`EffectId`]s, supplies attachment and part anchors,
//! and applies the [`explosion::BlastEvent`] records during the row-5 blast
//! phase. The single visual entry point is [`Effects::step`], which returns
//! [`FrameEffects`] in registry insertion order for the render snapshot.
//!
//! - [`rng`] is the SplitMix64/FNV-1a-64 policy and [`rng::SplitMix64`] the
//!   deterministic stream.
//! - [`sequence`] samples number and colour sequences with per-particle
//!   envelope offsets.
//! - [`emitter`] holds `ParticleEmitter` properties, shape sampling, motion,
//!   appearance and flipbooks.
//! - [`beam`], [`trail`] and [`legacy`] build the other effect visuals.
//! - [`explosion`] detonates blasts and produces the host-applied records.
//! - [`texture`] generates the five 64×64 procedural defaults and samples
//!   RGBA8 images.

#![warn(missing_docs)]

pub mod beam;
pub mod effects;
pub mod emitter;
pub mod enums;
pub mod error;
pub mod explosion;
pub mod id;
pub mod legacy;
pub mod particle;
pub mod rng;
pub mod scene;
pub mod sequence;
pub mod texture;
pub mod trail;

mod vec3d;

pub use beam::{
    AttachmentPair, AttachmentSample, Beam, BeamCrossSection, BeamProperties, BeamVisual,
};
pub use effects::{
    BeamFrame, BurstFrame, BurstSprite, EffectFrame, Effects, EmitterFrame, FrameEffects,
    LegacyFrame, TrailFrame,
};
pub use emitter::{EmitterAnchor, EmitterVisual, ParticleEmitter, ParticleEmitterProperties};
pub use enums::{
    ExplosionType, LegacyKind, ParticleEmitterShape, ParticleEmitterShapeInOut,
    ParticleEmitterShapeStyle, ParticleFlipbookLayout, ParticleFlipbookMode, ParticleOrientation,
    Side, TextureMode,
};
pub use error::EffectError;
pub use explosion::{
    AssemblyId, BLAST_IMPULSE_DIVISOR, BlastEvent, BlastFrame, BlastWorld, Explosion,
    ExplosionProperties, JointId, JointKind, JointSnapshot, PartId, PartSnapshot,
};
pub use id::EffectId;
pub use legacy::{
    Fire, FireProperties, LegacyVisual, Smoke, SmokeProperties, Sparkles, SparklesProperties,
};
pub use particle::{
    FlipbookSample, ParticleInstance, ParticleLayers, combine_transparency, shade_particle,
    squash_scales,
};
pub use rng::{SplitMix64, effect_seed, fnv1a64};
pub use scene::{Camera, SceneInput};
pub use sequence::{
    EnvelopeLayout, SequenceSample, SequenceSlot, draw_sequence_offsets, integrate_number,
    sample_color, sample_number,
};
pub use texture::{
    Addressing, BuiltinTexture, DEFAULT_PARTICLE_TEXTURE, DefaultTextures, PROCEDURAL_TEXTURE_SIZE,
    Texture, TextureId, TextureSet, UvRect, sample_layered_texture,
};
pub use trail::{Trail, TrailCrossSection, TrailProperties, TrailSegment, TrailVisual};
