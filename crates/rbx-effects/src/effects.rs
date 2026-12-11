//! The effect registry and the two frame phases: row-5 blast work and the
//! client visual effects phase.
//!
//! [`Effects::step`] is the single visual entry point. It advances every
//! effect in registry insertion order and returns [`FrameEffects`] in that
//! same order, with explosion bursts after the regular effects. The blast
//! phase is a separate row-5 call because it is simulation work rather than
//! visual work.

use std::collections::HashMap;

use rbx_math::{Color3, Vector3};

use crate::beam::{AttachmentPair, Beam, BeamProperties, BeamVisual};
use crate::emitter::{EmitterAnchor, EmitterVisual, ParticleEmitter};
use crate::enums::Side;
use crate::error::EffectError;
use crate::explosion::{BlastFrame, BlastWorld, BurstSpawn, Explosion, ExplosionProperties};
use crate::id::EffectId;
use crate::legacy::{Fire, LegacyVisual, Smoke, Sparkles};
use crate::scene::SceneInput;
use crate::texture::{BuiltinTexture, TextureId};
use crate::trail::{Trail, TrailProperties, TrailVisual};

/// The fixed duration of the explosion burst in effect seconds.
pub const EXPLOSION_BURST_DURATION: f32 = 1.2;

/// One emitter's frame output.
#[derive(Debug, Clone, PartialEq)]
pub struct EmitterFrame {
    /// The emitter instance.
    pub id: EffectId,
    /// Camera-agnostic particles.
    pub visual: EmitterVisual,
}

/// One beam's frame output.
#[derive(Debug, Clone, PartialEq)]
pub struct BeamFrame {
    /// The beam instance.
    pub id: EffectId,
    /// Its cross-sections.
    pub visual: BeamVisual,
}

/// One trail's frame output.
#[derive(Debug, Clone, PartialEq)]
pub struct TrailFrame {
    /// The trail instance.
    pub id: EffectId,
    /// Its ribbon.
    pub visual: TrailVisual,
}

/// One legacy effect's frame output.
#[derive(Debug, Clone, PartialEq)]
pub struct LegacyFrame {
    /// The legacy instance.
    pub id: EffectId,
    /// Its particles.
    pub visual: LegacyVisual,
}

/// One explosion burst sprite for a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BurstSprite {
    /// The procedural texture to draw.
    pub texture: TextureId,
    /// World-space centre.
    pub position: Vector3,
    /// Square world size in studs.
    pub size: f32,
    /// RGB tint.
    pub color: Color3,
    /// Effective alpha transparency.
    pub transparency: f32,
    /// Additive blend amount.
    pub light_emission: f32,
    /// Scene-light influence.
    pub light_influence: f32,
}

/// One explosion burst's frame output.
#[derive(Debug, Clone, PartialEq)]
pub struct BurstFrame {
    /// The explosion instance that queued it.
    pub id: EffectId,
    /// The burst centre, fixed at detonation.
    pub position: Vector3,
    /// Fireball first, then smoke puff.
    pub sprites: Vec<BurstSprite>,
}

/// One effect's output for a frame.
#[derive(Debug, Clone, PartialEq)]
pub enum EffectFrame {
    /// A `ParticleEmitter`.
    Emitter(EmitterFrame),
    /// A `Beam`.
    Beam(BeamFrame),
    /// A `Trail`.
    Trail(TrailFrame),
    /// `Fire`, `Smoke` or `Sparkles`.
    Legacy(LegacyFrame),
    /// An explosion's visual burst.
    Burst(BurstFrame),
}

/// All visual output of one effects phase, in registry order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FrameEffects {
    /// Ordered frames.
    pub frames: Vec<EffectFrame>,
}

impl FrameEffects {
    /// Whether the phase produced nothing.
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Emitter frames in order.
    pub fn emitters(&self) -> impl Iterator<Item = &EmitterFrame> {
        self.frames.iter().filter_map(|frame| match frame {
            EffectFrame::Emitter(frame) => Some(frame),
            _ => None,
        })
    }

    /// Beam frames in order.
    pub fn beams(&self) -> impl Iterator<Item = &BeamFrame> {
        self.frames.iter().filter_map(|frame| match frame {
            EffectFrame::Beam(frame) => Some(frame),
            _ => None,
        })
    }

    /// Trail frames in order.
    pub fn trails(&self) -> impl Iterator<Item = &TrailFrame> {
        self.frames.iter().filter_map(|frame| match frame {
            EffectFrame::Trail(frame) => Some(frame),
            _ => None,
        })
    }

    /// Legacy frames in order.
    pub fn legacy(&self) -> impl Iterator<Item = &LegacyFrame> {
        self.frames.iter().filter_map(|frame| match frame {
            EffectFrame::Legacy(frame) => Some(frame),
            _ => None,
        })
    }

    /// Burst frames in order.
    pub fn bursts(&self) -> impl Iterator<Item = &BurstFrame> {
        self.frames.iter().filter_map(|frame| match frame {
            EffectFrame::Burst(frame) => Some(frame),
            _ => None,
        })
    }
}

#[derive(Debug, Clone)]
struct Burst {
    explosion: EffectId,
    position: Vector3,
    elapsed: f64,
    time_scale: f32,
    local_transparency_modifier: f32,
}

#[derive(Debug, Clone)]
enum Slot {
    Emitter(Box<ParticleEmitter>),
    Beam(Beam),
    Trail(Trail),
    Fire(Fire),
    Smoke(Smoke),
    Sparkles(Sparkles),
    Explosion(Explosion),
}

#[derive(Debug, Clone)]
struct Entry {
    id: EffectId,
    slot: Slot,
}

/// A client- or server-side store of effect instances.
#[derive(Debug, Clone)]
pub struct Effects {
    session_seed: u64,
    side: Side,
    entries: Vec<Entry>,
    index: HashMap<EffectId, usize>,
    bursts: Vec<Burst>,
}

impl Effects {
    /// Builds a client-side store with the given session seed.
    pub fn new(session_seed: u64) -> Self {
        Self::with_side(session_seed, Side::Client)
    }

    /// Builds a store for an explicit peer.
    pub fn with_side(session_seed: u64, side: Side) -> Self {
        Self {
            session_seed,
            side,
            entries: Vec::new(),
            index: HashMap::new(),
            bursts: Vec::new(),
        }
    }

    /// The session effects seed.
    pub const fn session_seed(&self) -> u64 {
        self.session_seed
    }

    /// Which peer this store belongs to.
    pub const fn side(&self) -> Side {
        self.side
    }

    /// Registers a `ParticleEmitter`, seeding it from its full name.
    pub fn insert_emitter(&mut self, id: EffectId, full_name: &str) -> Result<(), EffectError> {
        self.insert_slot(
            id,
            Slot::Emitter(Box::new(ParticleEmitter::new(full_name, self.session_seed))),
        )
    }

    /// Registers a `Beam`.
    pub fn insert_beam(
        &mut self,
        id: EffectId,
        properties: BeamProperties,
    ) -> Result<(), EffectError> {
        self.insert_slot(id, Slot::Beam(Beam::new(properties)))
    }

    /// Registers a `Trail`.
    pub fn insert_trail(
        &mut self,
        id: EffectId,
        properties: TrailProperties,
    ) -> Result<(), EffectError> {
        self.insert_slot(id, Slot::Trail(Trail::new(properties)))
    }

    /// Registers a `Fire`.
    pub fn insert_fire(&mut self, id: EffectId, full_name: &str) -> Result<(), EffectError> {
        self.insert_slot(id, Slot::Fire(Fire::new(full_name, self.session_seed)))
    }

    /// Registers a `Smoke`.
    pub fn insert_smoke(&mut self, id: EffectId, full_name: &str) -> Result<(), EffectError> {
        self.insert_slot(id, Slot::Smoke(Smoke::new(full_name, self.session_seed)))
    }

    /// Registers a `Sparkles`.
    pub fn insert_sparkles(&mut self, id: EffectId, full_name: &str) -> Result<(), EffectError> {
        self.insert_slot(
            id,
            Slot::Sparkles(Sparkles::new(full_name, self.session_seed)),
        )
    }

    /// Registers an `Explosion`.
    pub fn insert_explosion(
        &mut self,
        id: EffectId,
        properties: ExplosionProperties,
    ) -> Result<(), EffectError> {
        self.insert_slot(id, Slot::Explosion(Explosion::new(properties)))
    }

    /// Removes an effect; its visual state disappears immediately.
    pub fn remove(&mut self, id: EffectId) -> bool {
        let Some(position) = self.index.remove(&id) else {
            return false;
        };
        self.entries.remove(position);
        for (position, entry) in self.entries.iter().enumerate() {
            self.index.insert(entry.id, position);
        }
        true
    }

    /// Whether an effect with this id exists.
    pub fn contains(&self, id: EffectId) -> bool {
        self.index.contains_key(&id)
    }

    /// An emitter by id.
    pub fn emitter(&self, id: EffectId) -> Option<&ParticleEmitter> {
        match &self.entry(id)?.slot {
            Slot::Emitter(emitter) => Some(emitter.as_ref()),
            _ => None,
        }
    }

    /// A mutable emitter by id.
    pub fn emitter_mut(&mut self, id: EffectId) -> Option<&mut ParticleEmitter> {
        match &mut self.entry_mut(id)?.slot {
            Slot::Emitter(emitter) => Some(emitter.as_mut()),
            _ => None,
        }
    }

    /// A beam by id.
    pub fn beam(&self, id: EffectId) -> Option<&Beam> {
        match &self.entry(id)?.slot {
            Slot::Beam(beam) => Some(beam),
            _ => None,
        }
    }

    /// A mutable beam by id.
    pub fn beam_mut(&mut self, id: EffectId) -> Option<&mut Beam> {
        match &mut self.entry_mut(id)?.slot {
            Slot::Beam(beam) => Some(beam),
            _ => None,
        }
    }

    /// A trail by id.
    pub fn trail(&self, id: EffectId) -> Option<&Trail> {
        match &self.entry(id)?.slot {
            Slot::Trail(trail) => Some(trail),
            _ => None,
        }
    }

    /// A mutable trail by id.
    pub fn trail_mut(&mut self, id: EffectId) -> Option<&mut Trail> {
        match &mut self.entry_mut(id)?.slot {
            Slot::Trail(trail) => Some(trail),
            _ => None,
        }
    }

    /// A fire by id.
    pub fn fire(&self, id: EffectId) -> Option<&Fire> {
        match &self.entry(id)?.slot {
            Slot::Fire(fire) => Some(fire),
            _ => None,
        }
    }

    /// A mutable fire by id.
    pub fn fire_mut(&mut self, id: EffectId) -> Option<&mut Fire> {
        match &mut self.entry_mut(id)?.slot {
            Slot::Fire(fire) => Some(fire),
            _ => None,
        }
    }

    /// A smoke by id.
    pub fn smoke(&self, id: EffectId) -> Option<&Smoke> {
        match &self.entry(id)?.slot {
            Slot::Smoke(smoke) => Some(smoke),
            _ => None,
        }
    }

    /// A mutable smoke by id.
    pub fn smoke_mut(&mut self, id: EffectId) -> Option<&mut Smoke> {
        match &mut self.entry_mut(id)?.slot {
            Slot::Smoke(smoke) => Some(smoke),
            _ => None,
        }
    }

    /// A sparkles effect by id.
    pub fn sparkles(&self, id: EffectId) -> Option<&Sparkles> {
        match &self.entry(id)?.slot {
            Slot::Sparkles(sparkles) => Some(sparkles),
            _ => None,
        }
    }

    /// A mutable sparkles effect by id.
    pub fn sparkles_mut(&mut self, id: EffectId) -> Option<&mut Sparkles> {
        match &mut self.entry_mut(id)?.slot {
            Slot::Sparkles(sparkles) => Some(sparkles),
            _ => None,
        }
    }

    /// An explosion by id.
    pub fn explosion(&self, id: EffectId) -> Option<&Explosion> {
        match &self.entry(id)?.slot {
            Slot::Explosion(explosion) => Some(explosion),
            _ => None,
        }
    }

    /// A mutable explosion by id.
    pub fn explosion_mut(&mut self, id: EffectId) -> Option<&mut Explosion> {
        match &mut self.entry_mut(id)?.slot {
            Slot::Explosion(explosion) => Some(explosion),
            _ => None,
        }
    }

    /// Sets an emitter's parent anchor.
    pub fn set_emitter_anchor(&mut self, id: EffectId, anchor: EmitterAnchor) -> bool {
        if let Some(emitter) = self.emitter_mut(id) {
            emitter.set_anchor(anchor);
            true
        } else {
            false
        }
    }

    /// Sets a legacy effect's parent anchor.
    pub fn set_legacy_anchor(&mut self, id: EffectId, anchor: EmitterAnchor) -> bool {
        match self.entry_mut(id).map(|entry| &mut entry.slot) {
            Some(Slot::Fire(fire)) => {
                fire.set_anchor(anchor);
                true
            }
            Some(Slot::Smoke(smoke)) => {
                smoke.set_anchor(anchor);
                true
            }
            Some(Slot::Sparkles(sparkles)) => {
                sparkles.set_anchor(anchor);
                true
            }
            _ => false,
        }
    }

    /// Sets a beam's attachment transforms.
    pub fn set_beam_attachments(
        &mut self,
        id: EffectId,
        attachments: Option<AttachmentPair>,
    ) -> bool {
        if let Some(beam) = self.beam_mut(id) {
            beam.set_attachments(attachments);
            true
        } else {
            false
        }
    }

    /// Sets a trail's attachment transforms.
    pub fn set_trail_attachments(
        &mut self,
        id: EffectId,
        attachments: Option<AttachmentPair>,
    ) -> bool {
        if let Some(trail) = self.trail_mut(id) {
            trail.set_attachments(attachments);
            true
        } else {
            false
        }
    }

    /// Updates an explosion's DataModel and Workspace membership.
    pub fn set_explosion_parenting(
        &mut self,
        id: EffectId,
        in_data_model: bool,
        in_workspace: bool,
    ) -> bool {
        if let Some(explosion) = self.explosion_mut(id) {
            explosion.set_parenting(in_data_model, in_workspace);
            true
        } else {
            false
        }
    }

    /// Implements `ParticleEmitter:Emit`; returns the number of particles
    /// actually created (a zero-lifetime sample consumes draws but creates
    /// none).
    pub fn emit(&mut self, id: EffectId, count: i32) -> usize {
        if self.side != Side::Client {
            return 0;
        }
        self.emitter_mut(id)
            .map_or(0, |emitter| emitter.emit(count))
    }

    /// Implements `ParticleEmitter:Emit` with its default count of 16.
    pub fn emit_default(&mut self, id: EffectId) -> usize {
        self.emit(id, 16)
    }

    /// Implements `ParticleEmitter:Clear` and `Trail:Clear`.
    pub fn clear(&mut self, id: EffectId) -> bool {
        if let Some(emitter) = self.emitter_mut(id) {
            emitter.clear();
            return true;
        }
        if let Some(trail) = self.trail_mut(id) {
            trail.clear();
            return true;
        }
        false
    }

    /// Advances an emitter or legacy effect by `num_frames` sixtieths of a
    /// second without producing output.
    pub fn fast_forward(&mut self, id: EffectId, num_frames: i32, scene: &SceneInput<'_>) {
        if self.side != Side::Client || num_frames <= 0 {
            return;
        }
        match self.entry_mut(id).map(|entry| &mut entry.slot) {
            Some(Slot::Emitter(emitter)) => {
                emitter.fast_forward(num_frames, scene.global_wind, scene.textures);
            }
            Some(Slot::Fire(fire)) => {
                for _ in 0..num_frames {
                    let _ = fire.step(1.0 / 60.0, scene.global_wind, scene.textures);
                }
            }
            Some(Slot::Smoke(smoke)) => {
                for _ in 0..num_frames {
                    let _ = smoke.step(1.0 / 60.0, scene.global_wind, scene.textures);
                }
            }
            Some(Slot::Sparkles(sparkles)) => {
                for _ in 0..num_frames {
                    let _ = sparkles.step(1.0 / 60.0, scene.global_wind, scene.textures);
                }
            }
            _ => {}
        }
    }

    /// Runs the client visual effects phase.
    pub fn step(&mut self, frame_delta: f64, scene: &SceneInput<'_>) -> FrameEffects {
        let mut frames = Vec::new();
        if self.side != Side::Client {
            return FrameEffects { frames };
        }
        let delta = if frame_delta > 0.0 { frame_delta } else { 0.0 };
        for entry in &mut self.entries {
            let id = entry.id;
            match &mut entry.slot {
                Slot::Emitter(emitter) => frames.push(EffectFrame::Emitter(EmitterFrame {
                    id,
                    visual: emitter.step(delta, scene.global_wind, scene.textures),
                })),
                Slot::Beam(beam) => {
                    if let Some(visual) = beam.step(delta, scene.camera, scene.textures) {
                        frames.push(EffectFrame::Beam(BeamFrame { id, visual }));
                    }
                }
                Slot::Trail(trail) => {
                    if let Some(visual) = trail.step(delta, scene.camera, scene.textures) {
                        frames.push(EffectFrame::Trail(TrailFrame { id, visual }));
                    }
                }
                Slot::Fire(fire) => frames.push(EffectFrame::Legacy(LegacyFrame {
                    id,
                    visual: fire.step(delta, scene.global_wind, scene.textures),
                })),
                Slot::Smoke(smoke) => frames.push(EffectFrame::Legacy(LegacyFrame {
                    id,
                    visual: smoke.step(delta, scene.global_wind, scene.textures),
                })),
                Slot::Sparkles(sparkles) => frames.push(EffectFrame::Legacy(LegacyFrame {
                    id,
                    visual: sparkles.step(delta, scene.global_wind, scene.textures),
                })),
                Slot::Explosion(_) => {}
            }
        }
        let live: Vec<(f32, f32)> = self
            .bursts
            .iter()
            .map(|burst| {
                self.explosion(burst.explosion)
                    .map(|explosion| {
                        (
                            clamp(explosion.properties().time_scale, 0.0, 1.0),
                            clamp(explosion.properties().local_transparency_modifier, 0.0, 1.0),
                        )
                    })
                    .unwrap_or((
                        clamp(burst.time_scale, 0.0, 1.0),
                        clamp(burst.local_transparency_modifier, 0.0, 1.0),
                    ))
            })
            .collect();
        for (burst, (time_scale, modifier)) in self.bursts.iter_mut().zip(live) {
            burst.time_scale = time_scale;
            burst.local_transparency_modifier = modifier;
            burst.elapsed += delta * f64::from(time_scale);
            if burst.elapsed <= f64::from(EXPLOSION_BURST_DURATION) {
                let visual = build_burst(burst, scene.textures);
                frames.push(EffectFrame::Burst(BurstFrame {
                    id: burst.explosion,
                    position: burst.position,
                    sprites: visual,
                }));
            }
        }
        self.bursts
            .retain(|burst| burst.elapsed <= f64::from(EXPLOSION_BURST_DURATION));
        FrameEffects { frames }
    }

    /// Runs the row-5 blast phase and returns records for the host to apply.
    pub fn blast_phase(&mut self, frame_delta: f64, world: &BlastWorld<'_>) -> BlastFrame {
        let mut events = Vec::new();
        for entry in &mut self.entries {
            let id = entry.id;
            if let Slot::Explosion(explosion) = &mut entry.slot {
                let (mut produced, burst) =
                    explosion.blast_step(id, frame_delta, world, self.side == Side::Client);
                events.append(&mut produced);
                if let Some(BurstSpawn {
                    position,
                    local_transparency_modifier,
                    time_scale,
                }) = burst
                {
                    self.bursts.push(Burst {
                        explosion: id,
                        position,
                        elapsed: 0.0,
                        time_scale,
                        local_transparency_modifier,
                    });
                }
            }
        }
        BlastFrame { events }
    }

    fn insert_slot(&mut self, id: EffectId, slot: Slot) -> Result<(), EffectError> {
        if self.index.contains_key(&id) {
            return Err(EffectError::DuplicateId(id.get()));
        }
        self.index.insert(id, self.entries.len());
        self.entries.push(Entry { id, slot });
        Ok(())
    }

    fn entry(&self, id: EffectId) -> Option<&Entry> {
        self.index
            .get(&id)
            .and_then(|position| self.entries.get(*position))
    }

    fn entry_mut(&mut self, id: EffectId) -> Option<&mut Entry> {
        let position = *self.index.get(&id)?;
        self.entries.get_mut(position)
    }
}

fn clamp(value: f32, min: f32, max: f32) -> f32 {
    if value.is_nan() {
        min
    } else {
        value.clamp(min, max)
    }
}

fn build_burst(burst: &Burst, textures: &crate::texture::TextureSet) -> Vec<BurstSprite> {
    let mut sprites = Vec::with_capacity(2);
    let effect_time = burst.elapsed as f32;
    let modifier = clamp(burst.local_transparency_modifier, 0.0, 1.0);
    if effect_time <= 0.6 {
        let t = (effect_time / 0.6).clamp(0.0, 1.0);
        let start = Color3::new(1.0, 0.85, 0.55);
        let middle = Color3::new(0.8, 0.25, 0.08);
        let end = Color3::new(0.15, 0.03, 0.02);
        let color = if t < 0.5 {
            start.lerp(middle, t * 2.0)
        } else {
            middle.lerp(end, (t - 0.5) * 2.0)
        };
        sprites.push(BurstSprite {
            texture: textures.builtin(BuiltinTexture::Flame),
            position: burst.position,
            size: 2.0 + 4.0 * t,
            color,
            transparency: modifier,
            light_emission: 1.0,
            light_influence: 0.0,
        });
    }
    if effect_time <= EXPLOSION_BURST_DURATION {
        let t = (effect_time / EXPLOSION_BURST_DURATION).clamp(0.0, 1.0);
        let alpha = 0.8 * (1.0 - t) * (1.0 - modifier);
        sprites.push(BurstSprite {
            texture: textures.builtin(BuiltinTexture::Smoke),
            position: burst.position,
            size: 4.0 + 6.0 * t,
            color: Color3::new(1.0, 1.0, 1.0),
            transparency: 1.0 - alpha,
            light_emission: 0.0,
            light_influence: 0.0,
        });
    }
    sprites
}
