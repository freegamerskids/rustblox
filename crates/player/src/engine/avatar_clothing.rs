//! 2D clothing compositing for avatar characters.
//!
//! Classic `Shirt`, `Pants` and `ShirtGraphic` items are 2D atlases wrapped
//! over a body. The official client composites them into a per-body-part
//! texture using unwrap meshes shipped in `content-avatar.zip`
//! (`compositing/R15Composit*.mesh`, `Composit*.mesh`). This module performs
//! the same bake on the CPU with those runtime assets:
//!
//! - The R15 body meshes carry UVs into the per-part texture layout, so a
//!   baked texture is attached to every part of a group (`UpperTorso` and
//!   `LowerTorso` share the torso texture, and so on) through the content
//!   host's per-part texture map.
//! - Face labels are the atlas sampling coordinates. The destination vertex
//!   positions are texture-space pixels with a bottom-up origin, so the
//!   rasterizer flips `y` to the image's top-left origin.
//! - For R6, the block faces sample their own `0..1` UVs and the body meshes
//!   are primitives, so the module synthesizes one overlay per face from the
//!   classic atlas rectangles and lets the ordinary decal pass draw them. Pants
//!   draw under the shirt, a T-shirt draws over the shirt, and unclothed areas
//!   show the part's body colour.
//!
//! Layered clothing is out of scope: its records are stored by
//! `HumanoidDescription` but it does not render.

use std::sync::Arc;

use rbx_dom::Instance;
use rbx_math::{Color3, NormalId, Vector2, Vector3};
use rbx_render::{DecalPlacement, DecalUv, OverlayPlacement, RenderId, ResampleMode, TextureData};

/// The largest baked texture edge.
const MAX_TEXTURE_EDGE: usize = 1024;

/// Pixels with alpha at or below this are not clothing.
const ALPHA_CUTOFF: f32 = 0.02;

/// A decoded RGBA image.
struct Atlas {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

impl Atlas {
    /// Samples one texel, returning straight RGBA in `0..=1`.
    fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        if self.width == 0 || self.height == 0 {
            return [0.0; 4];
        }
        let x = (u * self.width as f32)
            .floor()
            .clamp(0.0, (self.width - 1) as f32) as usize;
        let y = (v * self.height as f32)
            .floor()
            .clamp(0.0, (self.height - 1) as f32) as usize;
        let index = (y * self.width + x) * 4;
        [
            f32::from(self.rgba[index]) / 255.0,
            f32::from(self.rgba[index + 1]) / 255.0,
            f32::from(self.rgba[index + 2]) / 255.0,
            f32::from(self.rgba[index + 3]) / 255.0,
        ]
    }
}

/// The clothing atlas roles, in draw order.
const LAYERS: usize = 3;

/// The per-layer descriptor under a model.
fn clothing_layer(model: &Instance, class: &str) -> Option<String> {
    let child = model
        .children()
        .into_iter()
        .find(|child| child.class_name() == class)?;
    let properties: &[&str] = match class {
        "Shirt" => &["ShirtTemplateContent", "ShirtTemplate"],
        "Pants" => &["PantsTemplateContent", "PantsTemplate"],
        "ShirtGraphic" => &["TextureContent", "Graphic"],
        _ => return None,
    };
    super::scene::effective_content_reference(&child, properties)
}

/// Bakes the R15 clothing textures of one character model.
///
/// The result maps each body-part name to the texture its body mesh samples:
/// the whole torso group shares one texture, and each arm and leg group has
/// its own. The caller caches the map on the model referent; an empty map
/// means the model has no 2D clothing.
pub fn bake_model(
    model: &Instance,
    content: &mut super::assets::ContentHost,
) -> std::collections::HashMap<String, Arc<TextureData>> {
    let mut textures = std::collections::HashMap::new();
    let atlases = load_atlases(model, content);
    if atlases.iter().all(Option::is_none) {
        return textures;
    }
    let groups: [(&[&str], &str); 5] = [
        (
            &["UpperTorso", "LowerTorso"],
            "avatar/compositing/R15CompositTorsoBase.mesh",
        ),
        (
            &["LeftUpperArm", "LeftLowerArm", "LeftHand"],
            "avatar/compositing/R15CompositLeftArmBase.mesh",
        ),
        (
            &["RightUpperArm", "RightLowerArm", "RightHand"],
            "avatar/compositing/R15CompositRightArmBase.mesh",
        ),
        (
            &["LeftUpperLeg", "LeftLowerLeg", "LeftFoot"],
            "avatar/compositing/R15CompositLeftArmBase.mesh",
        ),
        (
            &["RightUpperLeg", "RightLowerLeg", "RightFoot"],
            "avatar/compositing/R15CompositRightArmBase.mesh",
        ),
    ];
    for (index, (parts, mesh_path)) in groups.into_iter().enumerate() {
        let mesh = content.ensure_raw_mesh(&format!("rbxasset://{mesh_path}"));
        let Some(mesh) = mesh else {
            continue;
        };
        // Legs reuse the arm unwrap with the leg strips of the atlas: the
        // classic template places the leg strips exactly 0.494 to the left of
        // the mirrored arm strips.
        let u_shift = match index {
            3 => Some(-0.494),
            4 => Some(0.494),
            _ => None,
        };
        let Some(first) = parts
            .iter()
            .find_map(|name| super::avatar::find_part(model, name))
        else {
            continue;
        };
        let fill = match first.get_property("Color") {
            Some(rbx_variant::Variant::Color3(color)) => color,
            _ => Color3::new(0.639, 0.635, 0.647),
        };
        let Some(texture) = bake(&mesh, &atlases, u_shift, fill, index == 0) else {
            continue;
        };
        let texture = Arc::new(texture);
        for name in parts {
            textures.insert((*name).to_owned(), Arc::clone(&texture));
        }
    }
    textures
}

/// A signature of everything the bake depends on.
///
/// Two calls with the same signature can reuse the cached textures. The
/// signature covers the three atlas content references and the first part
/// colour of each group (the bake fills unclothed pixels with it).
pub fn texture_signature(model: &Instance) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut mix = |text: &str| {
        for byte in text.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= u64::from(b'|');
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    };
    for (class, properties) in [
        ("Shirt", &["ShirtTemplateContent", "ShirtTemplate"][..]),
        ("Pants", &["PantsTemplateContent", "PantsTemplate"][..]),
        ("ShirtGraphic", &["TextureContent", "Graphic"][..]),
    ] {
        let Some(child) = model
            .children()
            .into_iter()
            .find(|child| child.class_name() == class)
        else {
            continue;
        };
        mix(class);
        if let Some(reference) = super::scene::effective_content_reference(&child, properties) {
            mix(&reference);
        }
    }
    for name in [
        "UpperTorso",
        "LeftUpperArm",
        "RightUpperArm",
        "LeftUpperLeg",
        "RightUpperLeg",
    ] {
        if let Some(part) = super::avatar::find_part(model, name)
            && let Some(rbx_variant::Variant::Color3(color)) = part.get_property("Color")
        {
            mix(&format!("{:.4},{:.4},{:.4}", color.r, color.g, color.b));
        }
    }
    hash
}

/// Loads the three clothing atlases.
fn load_atlases(
    model: &Instance,
    content: &mut super::assets::ContentHost,
) -> [Option<Atlas>; LAYERS] {
    let roles = [
        ("Shirt", "ShirtTemplate"),
        ("Pants", "PantsTemplate"),
        ("ShirtGraphic", "Graphic"),
    ];
    let mut atlases: [Option<Atlas>; LAYERS] = [None, None, None];
    for (index, (class, _)) in roles.into_iter().enumerate() {
        let Some(reference) = clothing_layer(model, class) else {
            continue;
        };
        let image = content.load_image_rgba_sync(&reference);
        if let Some((width, height, rgba)) = image {
            atlases[index] = Some(Atlas {
                width: width as usize,
                height: height as usize,
                rgba,
            });
        }
    }
    atlases
}

/// Rasterizes the unwrap mesh into a part texture.
///
/// `layer_strip` selects which atlas each surface samples (the unwrap mesh's
/// `v` coordinates are shared by the shirt and pants templates). `torso` adds
/// the T-shirt overlay, whose own quad already carries the torso-front
/// coordinates.
fn bake(
    mesh: &rbx_assets::Mesh,
    atlases: &[Option<Atlas>; LAYERS],
    u_shift: Option<f32>,
    fill: Color3,
    torso: bool,
) -> Option<TextureData> {
    let unit = mesh.positions();
    if unit.is_empty() || mesh.indices().len() < 3 {
        return None;
    }
    // `Mesh::positions` are normalised to the unit box; the unwrap layout is
    // in the asset's source pixels, which `bounds` preserves.
    let bounds = mesh.bounds();
    let extent = mesh.extent();
    let positions: Vec<Vector3> = unit
        .iter()
        .map(|position| {
            Vector3::new(
                bounds.min.x + (position.x + 0.5) * extent.x,
                bounds.min.y + (position.y + 0.5) * extent.y,
                bounds.min.z + (position.z + 0.5) * extent.z,
            )
        })
        .collect();
    let mut width = 1usize;
    let mut height = 1usize;
    for position in &positions {
        width = width.max(position.x.ceil() as usize);
        height = height.max(position.y.ceil() as usize);
    }
    width = width.clamp(1, MAX_TEXTURE_EDGE);
    height = height.clamp(1, MAX_TEXTURE_EDGE);
    let mut rgba = vec![0u8; width * height * 4];
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel[0] = (fill.r.clamp(0.0, 1.0) * 255.0).round() as u8;
        pixel[1] = (fill.g.clamp(0.0, 1.0) * 255.0).round() as u8;
        pixel[2] = (fill.b.clamp(0.0, 1.0) * 255.0).round() as u8;
        pixel[3] = 255;
    }
    for triangle in mesh.indices().as_chunks::<3>().0 {
        let Some(a) = positions.get(triangle[0] as usize) else {
            continue;
        };
        let Some(b) = positions.get(triangle[1] as usize) else {
            continue;
        };
        let Some(c) = positions.get(triangle[2] as usize) else {
            continue;
        };
        let uv = |index: u32| mesh.uv(index as usize).unwrap_or(Vector2::ZERO);
        let (ua, ub, uc) = (uv(triangle[0]), uv(triangle[1]), uv(triangle[2]));
        let layers: [Option<&Atlas>; LAYERS] = [atlases[0].as_ref(), atlases[1].as_ref(), None];
        rasterize(
            [*a, *b, *c],
            [ua, ub, uc],
            u_shift,
            &layers,
            &mut rgba,
            width,
            height,
        );
    }
    if torso {
        // The T-shirt image covers the torso-front atlas region. The unwrap
        // triangles whose atlas coordinates fall inside that region are
        // drawn again with their UVs remapped to the T-shirt image, so the
        // overlay lands on the right unwrap area for either rig layout.
        if let Some(graphic) = &atlases[2] {
            const FRONT: AtlasRect = AtlasRect {
                u0: 0.395,
                v0: 0.132,
                u1: 0.614,
                v1: 0.361,
            };
            let width_uv = FRONT.u1 - FRONT.u0;
            let height_uv = FRONT.v1 - FRONT.v0;
            for triangle in mesh.indices().as_chunks::<3>().0 {
                let uv = |index: u32| mesh.uv(index as usize).unwrap_or(Vector2::ZERO);
                let corners = [uv(triangle[0]), uv(triangle[1]), uv(triangle[2])];
                let centroid = Vector2::new(
                    (corners[0].x + corners[1].x + corners[2].x) / 3.0,
                    (corners[0].y + corners[1].y + corners[2].y) / 3.0,
                );
                if centroid.x < FRONT.u0
                    || centroid.x > FRONT.u1
                    || centroid.y < FRONT.v0
                    || centroid.y > FRONT.v1
                {
                    continue;
                }
                let mapped = corners.map(|corner| {
                    Vector2::new(
                        (corner.x - FRONT.u0) / width_uv,
                        (corner.y - FRONT.v0) / height_uv,
                    )
                });
                let triangle_positions = [
                    source_position(triangle[0], &positions),
                    source_position(triangle[1], &positions),
                    source_position(triangle[2], &positions),
                ];
                rasterize(
                    triangle_positions,
                    mapped,
                    None,
                    &[None, None, Some(graphic)],
                    &mut rgba,
                    width,
                    height,
                );
            }
        }
    }
    TextureData::new(width as u32, height as u32, rgba)
}

/// The source-space position of a mesh vertex.
fn source_position(index: u32, positions: &[Vector3]) -> Vector3 {
    positions
        .get(index as usize)
        .copied()
        .unwrap_or(Vector3::ZERO)
}

/// Fills one triangle of the part texture with the layered clothing.
fn rasterize(
    positions: [Vector3; 3],
    uvs: [Vector2; 3],
    u_shift: Option<f32>,
    atlases: &[Option<&Atlas>],
    destination: &mut [u8],
    width: usize,
    height: usize,
) {
    // The unwrap meshes use a bottom-up texture origin.
    let x = [positions[0].x, positions[1].x, positions[2].x];
    let y = [
        height as f32 - positions[0].y,
        height as f32 - positions[1].y,
        height as f32 - positions[2].y,
    ];
    let min_x = x.iter().copied().fold(f32::MAX, f32::min).floor().max(0.0) as usize;
    let max_x =
        (x.iter().copied().fold(f32::MIN, f32::max).ceil() as usize).min(width.saturating_sub(1));
    let min_y = y.iter().copied().fold(f32::MAX, f32::min).floor().max(0.0) as usize;
    let max_y =
        (y.iter().copied().fold(f32::MIN, f32::max).ceil() as usize).min(height.saturating_sub(1));
    if max_x < min_x || max_y < min_y {
        return;
    }
    let denominator = (x[1] - x[0]) * (y[2] - y[0]) - (y[1] - y[0]) * (x[2] - x[0]);
    if denominator.abs() < 1.0e-9 {
        return;
    }
    for py in min_y..=max_y {
        for px in min_x..=max_x {
            let fx = px as f32 + 0.5;
            let fy = py as f32 + 0.5;
            let w0 = ((x[1] - fx) * (y[2] - fy) - (y[1] - fy) * (x[2] - fx)) / denominator;
            let w1 = ((x[2] - fx) * (y[0] - fy) - (y[2] - fy) * (x[0] - fx)) / denominator;
            let w2 = 1.0 - w0 - w1;
            if w0 < -1.0e-5 || w1 < -1.0e-5 || w2 < -1.0e-5 {
                continue;
            }
            let u = w0 * uvs[0].x + w1 * uvs[1].x + w2 * uvs[2].x;
            let v = w0 * uvs[0].y + w1 * uvs[1].y + w2 * uvs[2].y;
            let u = u_shift.map_or(u, |shift| u + shift);
            let mut color = [
                f32::from(destination[(py * width + px) * 4]) / 255.0,
                f32::from(destination[(py * width + px) * 4 + 1]) / 255.0,
                f32::from(destination[(py * width + px) * 4 + 2]) / 255.0,
            ];
            let mut painted = false;
            for atlas in atlases.iter().flatten() {
                let texel = atlas.sample(u, v);
                if texel[3] <= ALPHA_CUTOFF {
                    continue;
                }
                for channel in 0..3 {
                    color[channel] = texel[channel] * texel[3] + color[channel] * (1.0 - texel[3]);
                }
                painted = true;
            }
            if !painted {
                continue;
            }
            let index = (py * width + px) * 4;
            destination[index] = (color[0].clamp(0.0, 1.0) * 255.0).round() as u8;
            destination[index + 1] = (color[1].clamp(0.0, 1.0) * 255.0).round() as u8;
            destination[index + 2] = (color[2].clamp(0.0, 1.0) * 255.0).round() as u8;
            destination[index + 3] = 255;
        }
    }
}

/// The classic clothing atlas rectangle for one R6 body face.
///
/// `(u0, v0, u1, v1)` in the atlas image. The rectangles come from the
/// classic shirt/pants templates as laid out by the official compositing
/// meshes: the front and back of each body part, four limb strips, and the
/// end caps. The left side of the atlas holds the character's right arm and
/// leg; the right side holds the left ones.
#[derive(Clone, Copy)]
pub struct AtlasRect {
    /// Left edge.
    pub u0: f32,
    /// Top edge.
    pub v0: f32,
    /// Right edge.
    pub u1: f32,
    /// Bottom edge.
    pub v1: f32,
}

const TORSO_RECTS: [AtlasRect; 6] = [
    // Front, Back, Top, Bottom, Left, Right
    AtlasRect {
        u0: 0.395,
        v0: 0.132,
        u1: 0.614,
        v1: 0.361,
    },
    AtlasRect {
        u0: 0.730,
        v0: 0.132,
        u1: 0.949,
        v1: 0.361,
    },
    AtlasRect {
        u0: 0.282,
        v0: 0.132,
        u1: 0.391,
        v1: 0.361,
    },
    AtlasRect {
        u0: 0.282,
        v0: 0.132,
        u1: 0.391,
        v1: 0.361,
    },
    AtlasRect {
        u0: 0.617,
        v0: 0.132,
        u1: 0.726,
        v1: 0.361,
    },
    AtlasRect {
        u0: 0.617,
        v0: 0.132,
        u1: 0.726,
        v1: 0.361,
    },
];

const LIMB_RECTS: [AtlasRect; 6] = [
    AtlasRect {
        u0: 0.371,
        v0: 0.635,
        u1: 0.480,
        v1: 0.864,
    },
    AtlasRect {
        u0: 0.258,
        v0: 0.635,
        u1: 0.368,
        v1: 0.864,
    },
    AtlasRect {
        u0: 0.371,
        v0: 0.868,
        u1: 0.480,
        v1: 0.982,
    },
    AtlasRect {
        u0: 0.371,
        v0: 0.517,
        u1: 0.480,
        v1: 0.631,
    },
    AtlasRect {
        u0: 0.145,
        v0: 0.635,
        u1: 0.255,
        v1: 0.864,
    },
    AtlasRect {
        u0: 0.032,
        v0: 0.635,
        u1: 0.142,
        v1: 0.864,
    },
];

/// The atlas rectangles of one R6 body part.
///
/// The returned order is the six block faces in `NormalId` order
/// (`Front, Back, Bottom, Top, Left, Right`), shifted to the atlas side of the
/// part.
pub fn r6_rects(part_name: &str) -> Option<[AtlasRect; 6]> {
    let (base, shift) = match part_name {
        "Torso" => (TORSO_RECTS, 0.0),
        "Left Arm" => (LIMB_RECTS, 0.0),
        "Right Arm" => (LIMB_RECTS, 0.494),
        "Left Leg" => (LIMB_RECTS, 0.0),
        "Right Leg" => (LIMB_RECTS, 0.494),
        _ => return None,
    };
    let mut rects = base;
    if shift != 0.0 {
        for rect in &mut rects {
            rect.u0 += shift;
            rect.u1 += shift;
        }
    }
    // NormalId order is Front(5), Back(2), Bottom(1), Top(4), Left(0),
    // Right(3) in the renderer's `face_corners` convention; the table above is
    // Front, Back, Top, Bottom, Left, Right.
    Some([rects[0], rects[1], rects[3], rects[2], rects[4], rects[5]])
}

/// Builds the R6 clothing overlays for a part, in draw order.
///
/// Each overlay is a decal placement with an explicit atlas rectangle. A
/// `None` texture yields no placement. `depth_bias` separates the pants and
/// shirt layers so both survive the depth test.
pub fn r6_overlays(
    part: &Instance,
    layer: usize,
    texture: Option<Arc<TextureData>>,
    depth_bias: f32,
) -> Vec<DecalPlacement> {
    let Some(texture) = texture else {
        return Vec::new();
    };
    let Some(rects) = r6_rects(&part.name()) else {
        return Vec::new();
    };
    let faces = [
        NormalId::Front,
        NormalId::Back,
        NormalId::Bottom,
        NormalId::Top,
        NormalId::Left,
        NormalId::Right,
    ];
    let mut overlays = Vec::with_capacity(6);
    for (index, face) in faces.into_iter().enumerate() {
        let rect = rects[index];
        overlays.push(DecalPlacement {
            id: RenderId(part.referent().get().wrapping_add(layer as u64 + 1)),
            path: format!("{}#clothing{layer}", part.get_full_name()),
            creation_order: part.referent().get().wrapping_add(layer as u64 + 1),
            face,
            face_scale: Vector2::ONE,
            placement: OverlayPlacement::Decal(DecalUv {
                rotation: 0.0,
                uv_scale: Vector2::new(rect.u1 - rect.u0, rect.v1 - rect.v0),
                uv_offset: Vector2::new(rect.u0, rect.v0),
            }),
            color: Color3::new(1.0, 1.0, 1.0),
            transparency: 0.0,
            local_transparency_modifier: 0.0,
            z_index: layer as i32,
            resample_mode: ResampleMode::Default,
            texture_id: None,
            texture: Some(Arc::clone(&texture)),
            depth_bias,
        });
    }
    overlays
}

/// The T-shirt overlay for one R6 part: the torso front only.
pub fn r6_tshirt_overlay(
    part: &Instance,
    texture: Option<Arc<TextureData>>,
) -> Option<DecalPlacement> {
    let texture = texture?;
    if part.name() != "Torso" {
        return None;
    }
    Some(DecalPlacement {
        id: RenderId(part.referent().get().wrapping_add(100)),
        path: format!("{}#tshirt", part.get_full_name()),
        creation_order: part.referent().get().wrapping_add(100),
        face: NormalId::Front,
        face_scale: Vector2::ONE,
        placement: OverlayPlacement::Decal(DecalUv {
            rotation: 0.0,
            uv_scale: Vector2::ONE,
            uv_offset: Vector2::ZERO,
        }),
        color: Color3::new(1.0, 1.0, 1.0),
        transparency: 0.0,
        local_transparency_modifier: 0.0,
        z_index: 2,
        resample_mode: ResampleMode::Default,
        texture_id: None,
        texture: Some(texture),
        depth_bias: 0.002,
    })
}
