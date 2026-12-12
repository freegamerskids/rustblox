//! GPU resources and frame planning for local-light shadow maps.
//!
//! `docs/spec/render.md` §2.7 describes the pass: a `PointLight` renders six
//! cube faces into one depth layer each, a `SpotLight` one perspective map;
//! a horizontal EVSM pass reads the depth layer and writes the positive
//! moment pair, a vertical blur finishes it, and the scene/terrain shaders
//! reconstruct visibility from the pair. The budget (slot count, map size,
//! blur radius) comes from [`crate::local_shadow`].

use bytemuck::bytes_of;
use rbx_math::Vector3;
use wgpu::util::DeviceExt;

use crate::local_light::{LocalLight, LocalLightKind};
use crate::local_shadow::{
    LOCAL_SHADOW_FACE_DIRECTIONS, LOCAL_SHADOW_LAYERS, LOCAL_SHADOW_NEAR,
    LOCAL_SPOT_MAX_HALF_ANGLE_DEGREES, LocalShadowBudget, face_count, select_lights,
};
use crate::scene::RenderSnapshot;

use super::math::{Mat4, light_view_projection};
use super::pipelines::PassLayouts;
use super::uniforms::{
    LOCAL_SHADOW_LAYERS_PER_SLOT, LOCAL_SHADOW_SLOTS, LOCAL_SHADOW_TRANSFORMS,
    LocalShadowBlurUniforms, LocalShadowUniforms,
};

/// The texture format of one local shadow moment pair.
pub(crate) const MOMENTS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;

/// One face's depth pass and blur passes for a frame.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LocalShadowFace {
    /// Texture-array layer the face renders into.
    pub layer: u32,
}

/// The local shadow work for one frame.
#[derive(Debug, Clone, Default)]
pub(crate) struct LocalShadowPlan {
    /// Whether any light owns a slot.
    pub active: bool,
    /// Indices into `RenderSnapshot::lights`, one per slot.
    pub slots: Vec<usize>,
    /// Faces in draw order: six per point light, one per spot light.
    pub faces: Vec<LocalShadowFace>,
}

#[derive(Debug)]
struct LocalShadowTargets {
    size: u32,
    depth_layers: Vec<wgpu::TextureView>,
    moments_a_layers: Vec<wgpu::TextureView>,
    moments_b_view: wgpu::TextureView,
    moments_b_layers: Vec<wgpu::TextureView>,
}

/// The local shadow resources shared across frames.
#[derive(Debug)]
pub(crate) struct LocalShadowPass {
    uniforms: wgpu::Buffer,
    /// Bound as the horizontal pass's unused moments input so its output
    /// texture is not also a resource in the same pass, and as the frame's
    /// moments texture while no slot is active.
    placeholder_view: wgpu::TextureView,
    targets: Option<LocalShadowTargets>,
    matrix_buffers: Vec<wgpu::Buffer>,
    matrix_bind_groups: Vec<wgpu::BindGroup>,
    blur_uniforms: Vec<[wgpu::Buffer; 2]>,
    blur_bind_groups: Vec<[wgpu::BindGroup; 2]>,
    plan: LocalShadowPlan,
    /// Bumped whenever the depth/moment textures are reallocated, so the
    /// frame bind group can be rebuilt for the new moment view.
    generation: u64,
}

impl LocalShadowPass {
    /// Creates the fixed resources.
    ///
    /// The per-size depth and moment textures are allocated lazily by
    /// [`Self::prepare`] the first time a light actually casts.
    pub(crate) fn new(device: &wgpu::Device, layouts: &PassLayouts) -> Self {
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rbx-render local shadow uniforms"),
            size: std::mem::size_of::<LocalShadowUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let placeholder = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rbx-render local shadow placeholder"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: MOMENTS_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
        });
        let placeholder_view = placeholder.create_view(&wgpu::TextureViewDescriptor {
            label: Some("rbx-render local shadow placeholder"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let matrix_layout = &layouts.shadow;
        let mut matrix_buffers = Vec::with_capacity(LOCAL_SHADOW_TRANSFORMS);
        let mut matrix_bind_groups = Vec::with_capacity(LOCAL_SHADOW_TRANSFORMS);
        let identity = Mat4::IDENTITY;
        for _ in 0..LOCAL_SHADOW_TRANSFORMS {
            let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("rbx-render local shadow matrix"),
                contents: bytes_of(&identity.columns),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("rbx-render local shadow matrix"),
                layout: matrix_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            });
            matrix_buffers.push(buffer);
            matrix_bind_groups.push(bind_group);
        }
        let blur_uniforms = (0..LOCAL_SHADOW_LAYERS)
            .map(|_| {
                let buffer = |label: &str| {
                    device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some(label),
                        size: std::mem::size_of::<LocalShadowBlurUniforms>() as u64,
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    })
                };
                [
                    buffer("rbx-render local shadow blur h"),
                    buffer("rbx-render local shadow blur v"),
                ]
            })
            .collect();
        Self {
            uniforms,
            placeholder_view,
            targets: None,
            matrix_buffers,
            matrix_bind_groups,
            blur_uniforms,
            blur_bind_groups: Vec::new(),
            plan: LocalShadowPlan::default(),
            generation: 0,
        }
    }

    /// The current frame's plan.
    pub(crate) fn plan(&self) -> &LocalShadowPlan {
        &self.plan
    }

    /// The matrix/parameters uniform the frame bind group carries.
    pub(crate) fn uniform_buffer(&self) -> &wgpu::Buffer {
        &self.uniforms
    }

    /// The blurred moments array the frame bind group carries, or the 1×1
    /// placeholder while no slot is active.
    pub(crate) fn texture_view(&self) -> &wgpu::TextureView {
        self.targets
            .as_ref()
            .map_or(&self.placeholder_view, |targets| &targets.moments_b_view)
    }

    /// A counter that changes whenever the moment view changes.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// The depth view of one face's layer.
    pub(crate) fn depth_layer(&self, layer: u32) -> Option<&wgpu::TextureView> {
        self.targets
            .as_ref()
            .and_then(|targets| targets.depth_layers.get(layer as usize))
    }

    /// The matrix bind group of one face.
    pub(crate) fn matrix_bind_group(&self, face: usize) -> Option<&wgpu::BindGroup> {
        self.matrix_bind_groups.get(face)
    }

    /// The blur bind group of one face, horizontal or vertical.
    pub(crate) fn blur_bind_group(&self, face: usize, vertical: bool) -> Option<&wgpu::BindGroup> {
        self.blur_bind_groups
            .get(face)
            .map(|pair| &pair[usize::from(vertical)])
    }

    /// The moments view written by one face's vertical blur.
    pub(crate) fn blurred_layer(&self, layer: u32) -> Option<&wgpu::TextureView> {
        self.targets
            .as_ref()
            .and_then(|targets| targets.moments_b_layers.get(layer as usize))
    }

    /// The intermediate moments view written by one face's horizontal blur.
    pub(crate) fn intermediate_layer(&self, layer: u32) -> Option<&wgpu::TextureView> {
        self.targets
            .as_ref()
            .and_then(|targets| targets.moments_a_layers.get(layer as usize))
    }

    /// Plans the frame's shadow slots and uploads every per-frame buffer.
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        snapshot: &RenderSnapshot,
        layouts: &PassLayouts,
    ) {
        let budget =
            LocalShadowBudget::resolve(&snapshot.quality, snapshot.lighting.shadow_softness);
        let Some(budget) = budget else {
            self.plan = LocalShadowPlan::default();
            return;
        };
        let focus = snapshot.camera.focus_position();
        let selected = select_lights(&snapshot.lights, focus, budget);
        if selected.is_empty() {
            self.plan = LocalShadowPlan::default();
            return;
        }
        self.ensure_targets(device, layouts, budget.map_size);
        let mut uniforms = LocalShadowUniforms {
            transform: [Mat4::IDENTITY.columns; LOCAL_SHADOW_TRANSFORMS],
            params: [[0.0; 4]; LOCAL_SHADOW_SLOTS],
        };
        let mut plan = LocalShadowPlan {
            active: true,
            slots: selected.clone(),
            faces: Vec::new(),
        };
        let mut face_index = 0_usize;
        for (slot, &light_index) in selected.iter().enumerate() {
            let light = &snapshot.lights[light_index];
            let faces = face_count(light.kind);
            uniforms.params[slot][0] = faces as f32;
            for face in 0..faces {
                let matrix = light_face_matrix(light, face);
                uniforms.transform[slot * LOCAL_SHADOW_LAYERS_PER_SLOT + face] = matrix.columns;
                let layer = (slot * LOCAL_SHADOW_LAYERS_PER_SLOT + face) as u32;
                if let (Some(buffer), Some(targets)) =
                    (self.matrix_buffers.get(face_index), self.targets.as_ref())
                {
                    queue.write_buffer(buffer, 0, bytes_of(&matrix.columns));
                    self.write_blur_uniforms(queue, face_index, targets.size, layer, budget);
                }
                plan.faces.push(LocalShadowFace { layer });
                face_index += 1;
            }
        }
        queue.write_buffer(&self.uniforms, 0, bytes_of(&uniforms));
        self.plan = plan;
    }

    fn write_blur_uniforms(
        &self,
        queue: &wgpu::Queue,
        face: usize,
        size: u32,
        layer: u32,
        budget: LocalShadowBudget,
    ) {
        let Some(buffers) = self.blur_uniforms.get(face) else {
            return;
        };
        let texel = 1.0 / size.max(1) as f32;
        for (index, direction) in [[1.0_f32, 0.0_f32], [0.0, 1.0]].into_iter().enumerate() {
            let uniforms = LocalShadowBlurUniforms {
                params: [
                    direction[0],
                    direction[1],
                    budget.blur_radius as f32,
                    index as f32,
                ],
                texel: [texel, texel, size as f32, size as f32],
                layer: [layer, 0, 0, 0],
            };
            queue.write_buffer(&buffers[index], 0, bytes_of(&uniforms));
        }
    }

    fn ensure_targets(&mut self, device: &wgpu::Device, layouts: &PassLayouts, size: u32) {
        if self
            .targets
            .as_ref()
            .is_some_and(|targets| targets.size == size)
        {
            return;
        }
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let size = size.max(1);
        let layers = LOCAL_SHADOW_LAYERS as u32;
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rbx-render local shadow depth"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: layers,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: super::pipelines::DEPTH_FORMAT,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
        });
        let depth_view = depth.create_view(&wgpu::TextureViewDescriptor {
            label: Some("rbx-render local shadow depth"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let depth_layers = layer_views(&depth, layers as usize, "rbx-render local shadow depth");
        let moments = |label: &str| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: layers,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: MOMENTS_FORMAT,
                usage,
                view_formats: &[],
                texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some(label),
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            });
            let layer_views = layer_views(&texture, layers as usize, label);
            (texture, view, layer_views)
        };
        let (_moments_a, moments_a_view, moments_a_layers) =
            moments("rbx-render local shadow moments a");
        let (_moments_b, moments_b_view, moments_b_layers) =
            moments("rbx-render local shadow moments b");
        self.blur_bind_groups = (0..LOCAL_SHADOW_LAYERS)
            .map(|face| {
                let buffers = &self.blur_uniforms[face];
                let horizontal = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("rbx-render local shadow blur h"),
                    layout: &layouts.local_shadow_blur,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buffers[0].as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&depth_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&self.placeholder_view),
                        },
                    ],
                });
                let vertical = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("rbx-render local shadow blur v"),
                    layout: &layouts.local_shadow_blur,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buffers[1].as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&depth_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&moments_a_view),
                        },
                    ],
                });
                [horizontal, vertical]
            })
            .collect();
        self.targets = Some(LocalShadowTargets {
            size,
            depth_layers,
            moments_a_layers,
            moments_b_view,
            moments_b_layers,
        });
        self.generation = self.generation.wrapping_add(1);
    }
}

fn layer_views(texture: &wgpu::Texture, layers: usize, label: &str) -> Vec<wgpu::TextureView> {
    (0..layers)
        .map(|layer| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some(label),
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: layer as u32,
                array_layer_count: Some(1),
                ..Default::default()
            })
        })
        .collect()
}

/// The view-projection of one face of a local light's shadow map.
fn light_face_matrix(light: &LocalLight, face: usize) -> Mat4 {
    let position = light.position();
    let range = light.range_value().max(LOCAL_SHADOW_NEAR + 0.5);
    match light.kind {
        LocalLightKind::Point => {
            let direction = LOCAL_SHADOW_FACE_DIRECTIONS
                .get(face)
                .copied()
                .unwrap_or(Vector3::Y_AXIS);
            let up = if direction.y.abs() > 0.99 {
                Vector3::Z_AXIS
            } else {
                Vector3::Y_AXIS
            };
            light_view_projection(position, direction, up, 1.0, LOCAL_SHADOW_NEAR, range)
                .unwrap_or(Mat4::IDENTITY)
        }
        LocalLightKind::Spot => {
            let half = (light.angle_value() * 0.5)
                .clamp(0.5, LOCAL_SPOT_MAX_HALF_ANGLE_DEGREES)
                .to_radians();
            let axis = light.axis();
            let up = if axis.y.abs() > 0.99 {
                Vector3::Z_AXIS
            } else {
                Vector3::Y_AXIS
            };
            light_view_projection(position, axis, up, half.tan(), LOCAL_SHADOW_NEAR, range)
                .unwrap_or(Mat4::IDENTITY)
        }
        LocalLightKind::SurfacePart | LocalLightKind::SurfaceAttachment => Mat4::IDENTITY,
    }
}

#[cfg(test)]
mod tests {
    use super::{LOCAL_SHADOW_FACE_DIRECTIONS, light_face_matrix};
    use crate::local_light::{LocalLight, LocalLightKind};
    use rbx_math::{CFrame, Vector3};

    #[test]
    fn point_faces_project_their_own_cube_face() {
        let light = LocalLight {
            kind: LocalLightKind::Point,
            cframe: CFrame::new(0.0, 9.0, 0.0),
            range: 22.0,
            ..LocalLight::default()
        };
        for (face, direction) in LOCAL_SHADOW_FACE_DIRECTIONS.iter().enumerate() {
            let matrix = light_face_matrix(&light, face);
            let point = Vector3::new(0.0, 9.0, 0.0) + *direction * 5.0;
            let clip = matrix.transform_point(point);
            assert!(clip[3] > 0.0, "face {face} put its own direction behind it");
            let ndc = [clip[0] / clip[3], clip[1] / clip[3], clip[2] / clip[3]];
            assert!(
                ndc[0].abs() < 1.0e-4 && ndc[1].abs() < 1.0e-4,
                "face {face}'s axis is not at its centre: {ndc:?}"
            );
            assert!(
                (0.0..=1.0).contains(&ndc[2]),
                "face {face}'s axis depth is outside the map: {ndc:?}"
            );
            let behind = matrix.transform_point(Vector3::new(0.0, 9.0, 0.0) - *direction * 5.0);
            assert!(behind[3] <= 0.0, "face {face} saw a point behind the light");
        }
    }

    #[test]
    fn a_point_below_the_light_lands_on_the_minus_y_face() {
        let light = LocalLight {
            kind: LocalLightKind::Point,
            cframe: CFrame::new(0.0, 9.0, 0.0),
            range: 22.0,
            ..LocalLight::default()
        };
        let matrix = light_face_matrix(&light, 3);
        let clip = matrix.transform_point(Vector3::new(0.5, 3.0, 0.5));
        assert!(clip[3] > 0.0);
        let ndc = [clip[0] / clip[3], clip[1] / clip[3], clip[2] / clip[3]];
        assert!(ndc[0].abs() < 1.0 && ndc[1].abs() < 1.0 && (0.0..1.0).contains(&ndc[2]));
    }

    #[test]
    fn spot_matrix_is_centred_on_the_light_axis() {
        let light = LocalLight {
            kind: LocalLightKind::Spot,
            cframe: CFrame::look_at(Vector3::new(0.0, 9.0, 0.0), Vector3::ZERO),
            range: 22.0,
            angle: 80.0,
            ..LocalLight::default()
        };
        let matrix = light_face_matrix(&light, 0);
        let point = light.position() + light.axis() * 5.0;
        let clip = matrix.transform_point(point);
        assert!(clip[3] > 0.0);
        let ndc = [clip[0] / clip[3], clip[1] / clip[3], clip[2] / clip[3]];
        assert!(ndc[0].abs() < 1.0e-3 && ndc[1].abs() < 1.0e-3);
        assert!((0.0..1.0).contains(&ndc[2]));
    }
}
