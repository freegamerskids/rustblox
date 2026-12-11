//! Particle billboards and beam/trail ribbon geometry for the effects pass.
//!
//! The integration maps the effect simulation's camera-agnostic state onto
//! these draw items before the immutable snapshot is built. A vertex carries
//! its world position and normal, the sampled texture coordinates (including
//! a flipbook crossfade pair), the shaded RGB and alpha, and the per-effect
//! blend and depth-bias parameters. The effects shader in
//! `gpu::shaders` applies scene lighting with `LightInfluence`, the
//! `LightEmission` blend and the camera-space `ZOffset`.

use std::sync::Arc;

use rbx_math::{Vector2, Vector3};

use crate::RenderId;
use crate::scene::TextureData;

/// One vertex of a particle billboard or a beam/trail ribbon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EffectVertex {
    /// World-space position.
    pub position: Vector3,
    /// World-space outward normal used by scene lighting.
    pub normal: Vector3,
    /// Base texture coordinate.
    pub uv: Vector2,
    /// Shaded RGB and coverage alpha, before texture sampling.
    pub color: [f32; 4],
    /// `(LightEmission, LightInfluence, Brightness, ZOffset)`.
    pub params: [f32; 4],
    /// The flipbook frame being crossfaded toward; equal to [`Self::uv`]
    /// when no crossfade is active.
    pub uv_next: Vector2,
    /// Flipbook crossfade fraction in `0..=1`.
    pub blend: f32,
}

impl EffectVertex {
    /// Builds a vertex with a single texture frame.
    pub fn new(
        position: Vector3,
        normal: Vector3,
        uv: Vector2,
        color: [f32; 4],
        params: [f32; 4],
    ) -> Self {
        Self {
            position,
            normal,
            uv,
            color,
            params,
            uv_next: uv,
            blend: 0.0,
        }
    }

    /// The vertex with a flipbook crossfade pair.
    pub fn with_flipbook(mut self, uv_next: Vector2, blend: f32) -> Self {
        self.uv_next = uv_next;
        self.blend = blend.clamp(0.0, 1.0);
        self
    }
}

/// One effect draw item: a textured batch of triangles sharing a blend setup.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectDraw {
    /// Stable instance id of the emitting effect.
    pub id: RenderId,
    /// Full instance path, used for deterministic ordering.
    pub path: String,
    /// Creation order, the final deterministic tie-break.
    pub creation_order: u64,
    /// The resolved base texture; `None` draws a solid colour.
    pub texture: Option<Arc<TextureData>>,
    /// Vertices in triangle order.
    pub vertices: Vec<EffectVertex>,
    /// Triangle indices into [`Self::vertices`].
    pub indices: Vec<u32>,
}

impl EffectDraw {
    /// An empty draw item for one effect instance.
    pub fn new(id: RenderId, path: impl Into<String>, creation_order: u64) -> Self {
        Self {
            id,
            path: path.into(),
            creation_order,
            texture: None,
            vertices: Vec::new(),
            indices: Vec::new(),
        }
    }

    /// Whether the item has no triangles.
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// The number of triangles the item draws.
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// Appends a quad as two triangles.
    ///
    /// `corners` are in counter-clockwise order seen from the front. The
    /// same shaded colour and parameters apply to all four corners.
    #[allow(clippy::too_many_arguments)]
    pub fn push_quad(
        &mut self,
        corners: [Vector3; 4],
        normal: Vector3,
        uvs: [Vector2; 4],
        uvs_next: [Vector2; 4],
        blend: f32,
        color: [f32; 4],
        params: [f32; 4],
    ) {
        let base = self.vertices.len() as u32;
        for index in 0..4 {
            self.vertices.push(
                EffectVertex::new(corners[index], normal, uvs[index], color, params)
                    .with_flipbook(uvs_next[index], blend),
            );
        }
        self.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    /// Appends a two-edge ribbon segment between `left`/`right` cross-sections.
    ///
    /// Each cross-section provides its left and right edge position, texture
    /// coordinate along the ribbon, and shaded RGBA. `normal` is the ribbon's
    /// front normal for both edges.
    #[allow(clippy::too_many_arguments)]
    pub fn push_strip_segment(
        &mut self,
        left0: Vector3,
        right0: Vector3,
        uv_along0: f32,
        color0: [f32; 4],
        left1: Vector3,
        right1: Vector3,
        uv_along1: f32,
        color1: [f32; 4],
        normal: Vector3,
        params: [f32; 4],
    ) {
        let base = self.vertices.len() as u32;
        self.vertices.push(EffectVertex::new(
            left0,
            normal,
            Vector2::new(0.0, uv_along0),
            color0,
            params,
        ));
        self.vertices.push(EffectVertex::new(
            right0,
            normal,
            Vector2::new(1.0, uv_along0),
            color0,
            params,
        ));
        self.vertices.push(EffectVertex::new(
            left1,
            normal,
            Vector2::new(0.0, uv_along1),
            color1,
            params,
        ));
        self.vertices.push(EffectVertex::new(
            right1,
            normal,
            Vector2::new(1.0, uv_along1),
            color1,
            params,
        ));
        self.indices
            .extend_from_slice(&[base, base + 1, base + 2, base + 1, base + 3, base + 2]);
    }
}

/// The total number of draw items with triangles.
pub(crate) fn non_empty_count(draws: &[EffectDraw]) -> usize {
    draws.iter().filter(|draw| !draw.is_empty()).count()
}

#[cfg(test)]
mod tests {
    use super::EffectDraw;
    use crate::RenderId;
    use rbx_math::{Vector2, Vector3};

    #[test]
    fn quad_appends_two_triangles() {
        let mut draw = EffectDraw::new(RenderId(1), "Workspace.ParticleEmitter", 1);
        draw.push_quad(
            [
                Vector3::new(-1.0, -1.0, 0.0),
                Vector3::new(1.0, -1.0, 0.0),
                Vector3::new(1.0, 1.0, 0.0),
                Vector3::new(-1.0, 1.0, 0.0),
            ],
            Vector3::new(0.0, 0.0, 1.0),
            [Vector2::ZERO; 4],
            [Vector2::ZERO; 4],
            0.0,
            [1.0, 1.0, 1.0, 1.0],
            [0.0, 0.0, 1.0, 0.0],
        );
        assert_eq!(draw.vertices.len(), 4);
        assert_eq!(draw.triangle_count(), 2);
        assert!(!draw.is_empty());
    }
}
