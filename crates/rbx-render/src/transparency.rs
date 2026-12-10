//! Effective transparency, decal opacity and render pass ordering.

/// The renderer's four ordered layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum RenderPass {
    /// The sky background, drawn first.
    #[default]
    Sky,
    /// Opaque surfaces; depth is written.
    Opaque,
    /// Transparent surfaces; depth is tested but not written.
    Transparent,
    /// Highlight outlines and fills.
    Overlays,
}

/// `t_eff = clamp(1 - (1 - Transparency) * (1 - LocalTransparencyModifier))`.
///
/// Inputs outside `[0, 1]` are clamped before combining, and the result is
/// clamped again. Non-finite inputs are treated as `0`.
pub fn effective_transparency(transparency: f32, local_transparency_modifier: f32) -> f32 {
    let transparency = if transparency.is_finite() {
        transparency.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let modifier = if local_transparency_modifier.is_finite() {
        local_transparency_modifier.clamp(0.0, 1.0)
    } else {
        0.0
    };
    (1.0 - (1.0 - transparency) * (1.0 - modifier)).clamp(0.0, 1.0)
}

/// A decal's opacity including its own modifier and the parent part's local
/// modifier. The parent's visual `Transparency` is deliberately excluded.
pub fn decal_effective_transparency(
    decal_transparency: f32,
    decal_local_transparency_modifier: f32,
    parent_local_transparency_modifier: f32,
) -> f32 {
    let transparency = if decal_transparency.is_finite() {
        decal_transparency.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let decal_modifier = if decal_local_transparency_modifier.is_finite() {
        decal_local_transparency_modifier.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let parent_modifier = if parent_local_transparency_modifier.is_finite() {
        parent_local_transparency_modifier.clamp(0.0, 1.0)
    } else {
        0.0
    };
    (1.0 - (1.0 - transparency) * (1.0 - decal_modifier) * (1.0 - parent_modifier)).clamp(0.0, 1.0)
}

/// The decal's alpha, `1 - effective transparency`.
pub fn decal_alpha(
    decal_transparency: f32,
    decal_local_transparency_modifier: f32,
    parent_local_transparency_modifier: f32,
) -> f32 {
    1.0 - decal_effective_transparency(
        decal_transparency,
        decal_local_transparency_modifier,
        parent_local_transparency_modifier,
    )
}

#[cfg(test)]
mod tests {
    use super::{decal_effective_transparency, effective_transparency};

    const TOL: f32 = 1e-6;

    #[test]
    fn documented_modifier_examples() {
        for (modifier, expected) in [
            (0.0, 0.5),
            (0.25, 0.625),
            (0.5, 0.75),
            (0.75, 0.875),
            (1.0, 1.0),
        ] {
            assert!((effective_transparency(0.5, modifier) - expected).abs() <= TOL);
        }
        assert!((effective_transparency(0.0, 1.0) - 1.0).abs() <= TOL);
        assert!((effective_transparency(1.0, 0.0) - 1.0).abs() <= TOL);
    }

    #[test]
    fn decal_modifier_combines_with_parent_local_modifier() {
        assert!((decal_effective_transparency(0.0, 0.0, 0.0)).abs() <= TOL);
        assert!((decal_effective_transparency(0.0, 0.0, 1.0) - 1.0).abs() <= TOL);
        assert!((decal_effective_transparency(0.5, 0.5, 0.0) - 0.75).abs() <= TOL);
    }
}
