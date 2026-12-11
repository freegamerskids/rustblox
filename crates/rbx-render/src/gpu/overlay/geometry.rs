//! CPU geometry construction for the 2D overlay.
//!
//! [`OverlayFrame`] reuses its allocations between frames. Preparing a frame
//! resolves the clip stack, packs gradient ramps, lays out glyph quads from
//! the atlas and groups consecutive instances that share a texture and
//! scissor rectangle into draw batches.

use rbx_math::{Color3, Rect, Vector2};

use crate::text::{DEFAULT_TEXT_SIZE, FontSizeKey, GlyphCache, TextStyle as MetricsStyle};

use super::OverlayError;
use super::draw_list::{
    ImageHandle, OverlayCommand, OverlayCornerRadii, OverlayDrawList, OverlayGradient,
    OverlayGradientKind, OverlayGradientPaint, OverlayImage, OverlayRect, OverlayRotatedRect,
    OverlayStroke, OverlayText, OverlayTextRun, OverlayTileMode,
};

/// An image texture supplied by the caller for one frame.
#[derive(Debug)]
struct ImageTexture {
    handle: ImageHandle,
    view: wgpu::TextureView,
}

/// The caller-owned RGBA textures referenced by image commands.
///
/// The handle and view are supplied by the integration layer; tiling and
/// nine-slicing are already resolved into placements, so one placement maps to
/// one handle. Replacing a handle keeps its position, which keeps batch order
/// deterministic.
#[derive(Debug, Default)]
pub struct OverlayTextures {
    entries: Vec<ImageTexture>,
}

impl OverlayTextures {
    /// An empty texture set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds or replaces the view for `handle`.
    pub fn insert(&mut self, handle: ImageHandle, view: wgpu::TextureView) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.handle == handle) {
            entry.view = view;
        } else {
            self.entries.push(ImageTexture { handle, view });
        }
    }

    /// The view for `handle`.
    pub fn get(&self, handle: ImageHandle) -> Option<&wgpu::TextureView> {
        self.entries
            .iter()
            .find(|entry| entry.handle == handle)
            .map(|entry| &entry.view)
    }

    /// Removes every supplied texture.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// The number of supplied textures.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no texture was supplied.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// A reusable overlay frame: the CPU instances, batches and packed ramps.
///
/// [`OverlayFrame::prepare`] clears and refills the frame, retaining vector
/// capacity across frames.
#[derive(Debug, Default)]
pub struct OverlayFrame {
    geometry: OverlayGeometry,
}

impl OverlayFrame {
    /// Creates an empty frame.
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves a draw list into GPU-ready geometry.
    ///
    /// `viewport` is the physical pixel size of the target. `glyphs` receives
    /// every glyph the text commands need; its atlas generation changes when a
    /// new glyph is packed, so the caller uploads the atlas after preparing.
    pub fn prepare(
        &mut self,
        draw_list: &OverlayDrawList,
        glyphs: &mut GlyphCache,
        viewport: Vector2,
    ) -> Result<(), OverlayError> {
        self.geometry.build(draw_list, glyphs, viewport)
    }

    /// Whether the frame has no instances.
    pub fn is_empty(&self) -> bool {
        self.geometry.instances.is_empty()
    }

    /// The number of prepared instances.
    pub fn instance_count(&self) -> usize {
        self.geometry.instances.len()
    }

    /// The number of draw batches.
    pub fn batch_count(&self) -> usize {
        self.geometry.batches.len()
    }

    /// The number of packed clip shapes.
    pub fn clip_shape_count(&self) -> usize {
        self.geometry.clips.len() / 3
    }

    /// The number of packed gradient ramp points.
    pub fn stop_count(&self) -> usize {
        self.geometry.stops.len()
    }

    pub(crate) fn geometry(&self) -> &OverlayGeometry {
        &self.geometry
    }
}

/// The texture family a batch samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextureKey {
    /// The one-pixel white texture used by fills and strokes.
    White,
    /// The glyph atlas uploaded from the caller's glyph cache.
    Atlas,
    /// A caller-supplied image, with its sampling mode.
    Image {
        /// The image texture.
        handle: ImageHandle,
        /// Whether the sampler must use nearest-neighbour filtering.
        pixelated: bool,
    },
}

/// One contiguous draw batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OverlayBatch {
    pub texture: TextureKey,
    pub start: u32,
    pub end: u32,
    pub scissor: [u32; 4],
}

/// Fragment flags stored in `clip_index.z`.
pub(crate) const FLAG_TEXTURE: u32 = 1;
pub(crate) const FLAG_GRADIENT: u32 = 2;
pub(crate) const FLAG_STROKE: u32 = 4;
pub(crate) const FLAG_TEXT: u32 = 8;
pub(crate) const FLAG_ELEMENT_CLIP: u32 = 16;

/// One instanced rounded rect.
///
/// The field layout is fixed by the vertex shader's attribute table in
/// `shaders/overlay.wgsl`; [`OverlayInstance::layout`] documents the pairing.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct OverlayInstance {
    pub center_half: [f32; 4],
    pub rot_mode: [f32; 4],
    pub uv_rect: [f32; 4],
    pub corners: [f32; 4],
    pub inner_half: [f32; 4],
    pub inner_corners: [f32; 4],
    pub color: [f32; 4],
    pub gradient: [f32; 4],
    pub gradient_frame: [f32; 4],
    pub gradient_rot_offset: [f32; 4],
    pub stop_index: [u32; 4],
    pub clip_index: [u32; 4],
    pub element: [f32; 4],
    pub element_meta: [f32; 4],
    pub element_rot: [f32; 4],
}

impl OverlayInstance {
    /// The vertex attributes this instance feeds, in shader-location order.
    pub(crate) const LAYOUT: &'static [(u32, wgpu::VertexFormat, usize)] = &[
        (1, wgpu::VertexFormat::Float32x4, 0),
        (2, wgpu::VertexFormat::Float32x4, 16),
        (3, wgpu::VertexFormat::Float32x4, 32),
        (4, wgpu::VertexFormat::Float32x4, 48),
        (5, wgpu::VertexFormat::Float32x4, 64),
        (6, wgpu::VertexFormat::Float32x4, 80),
        (7, wgpu::VertexFormat::Float32x4, 96),
        (8, wgpu::VertexFormat::Float32x4, 112),
        (9, wgpu::VertexFormat::Float32x4, 128),
        (10, wgpu::VertexFormat::Float32x4, 144),
        (11, wgpu::VertexFormat::Uint32x4, 160),
        (12, wgpu::VertexFormat::Uint32x4, 176),
        (13, wgpu::VertexFormat::Float32x4, 192),
        (14, wgpu::VertexFormat::Float32x4, 208),
        (15, wgpu::VertexFormat::Float32x4, 224),
    ];

    /// The byte stride of one instance.
    pub(crate) const STRIDE: u64 = std::mem::size_of::<Self>() as u64;
}

/// The packed CPU geometry of one overlay frame.
#[derive(Debug, Default)]
pub(crate) struct OverlayGeometry {
    pub(crate) instances: Vec<OverlayInstance>,
    pub(crate) batches: Vec<OverlayBatch>,
    pub(crate) clips: Vec<[f32; 4]>,
    pub(crate) stops: Vec<[f32; 4]>,
}

impl OverlayGeometry {
    fn build(
        &mut self,
        draw_list: &OverlayDrawList,
        glyphs: &mut GlyphCache,
        viewport: Vector2,
    ) -> Result<(), OverlayError> {
        let width = viewport.x.round();
        let height = viewport.y.round();
        if !width.is_finite()
            || !height.is_finite()
            || width < 1.0
            || height < 1.0
            || width > 16_384.0
            || height > 16_384.0
        {
            return Err(OverlayError::InvalidViewport {
                width: viewport.x,
                height: viewport.y,
            });
        }
        self.instances.clear();
        self.batches.clear();
        self.clips.clear();
        self.stops.clear();
        let viewport = [width as u32, height as u32];
        let mut builder = Builder::new(self, glyphs, viewport);
        builder.run(draw_list)
    }
}

/// A resolved clip region: packed shapes plus the scissor it reduces to.
#[derive(Debug, Clone, Copy)]
struct ClipSlot {
    base: u32,
    count: u32,
    scissor: [u32; 4],
}

/// A paint-ready instance before the active clip is attached.
#[derive(Debug, Clone, Copy)]
struct InstanceSpec {
    rect: OverlayRotatedRect,
    corner: OverlayCornerRadii,
    uv: [f32; 4],
    color: [f32; 4],
    flags: u32,
    inner_half: [f32; 2],
    inner_corners: OverlayCornerRadii,
    gradient: [f32; 4],
    gradient_frame: [f32; 4],
    gradient_rot_offset: [f32; 4],
    stops: [u32; 4],
    element: Option<(OverlayRotatedRect, OverlayCornerRadii)>,
    element_rotation: f32,
    clip_base: u32,
    clip_count: u32,
}

impl InstanceSpec {
    fn new(rect: OverlayRotatedRect) -> Self {
        let (origin, size) = rect_frame(rect);
        Self {
            rect,
            corner: OverlayCornerRadii::default(),
            uv: [0.0, 0.0, 1.0, 1.0],
            color: [1.0, 1.0, 1.0, 1.0],
            flags: 0,
            inner_half: [0.0, 0.0],
            inner_corners: OverlayCornerRadii::default(),
            gradient: [0.0; 4],
            gradient_frame: [origin.x, origin.y, size.x, size.y],
            gradient_rot_offset: [rect.rotation.to_radians(), 0.0, 0.0, 0.0],
            stops: [0; 4],
            element: None,
            element_rotation: 0.0,
            clip_base: 0,
            clip_count: 0,
        }
    }

    fn into_instance(self) -> OverlayInstance {
        let half = Vector2::new(
            self.rect.half_size.x.max(0.0),
            self.rect.half_size.y.max(0.0),
        );
        let (element_center, element_half, element_corners) = match self.element {
            Some((rect, corners)) => (
                [rect.center.x, rect.center.y],
                [rect.half_size.x.max(0.0), rect.half_size.y.max(0.0)],
                corners,
            ),
            None => ([0.0; 2], [0.0; 2], OverlayCornerRadii::default()),
        };
        OverlayInstance {
            center_half: [self.rect.center.x, self.rect.center.y, half.x, half.y],
            rot_mode: [self.rect.rotation.to_radians(), 0.0, 0.0, 0.0],
            uv_rect: self.uv,
            corners: radii_storage(self.corner, half),
            inner_half: [self.inner_half[0], self.inner_half[1], 0.0, 0.0],
            inner_corners: radii_storage(
                self.inner_corners,
                Vector2::new(self.inner_half[0], self.inner_half[1]),
            ),
            color: self.color,
            gradient: self.gradient,
            gradient_frame: self.gradient_frame,
            gradient_rot_offset: self.gradient_rot_offset,
            stop_index: self.stops,
            clip_index: [self.clip_base, self.clip_count, self.flags, 0],
            element: [
                element_center[0],
                element_center[1],
                element_half[0],
                element_half[1],
            ],
            element_meta: [
                element_corners.top_left,
                element_corners.top_right,
                element_corners.bottom_right,
                element_corners.bottom_left,
            ],
            element_rot: [self.element_rotation, 0.0, 0.0, 0.0],
        }
    }
}

/// A gradient ready to attach to instances.
#[derive(Debug, Clone, Copy)]
struct GradientSpec {
    params: [f32; 4],
    frame: [f32; 4],
    rot_offset: [f32; 4],
    stops: [u32; 4],
}

struct Builder<'a> {
    geometry: &'a mut OverlayGeometry,
    glyphs: &'a mut GlyphCache,
    viewport: [u32; 2],
    full_scissor: [u32; 4],
    resolved_clips: Vec<Option<ClipSlot>>,
    active: Option<ClipSlot>,
}

impl<'a> Builder<'a> {
    fn new(
        geometry: &'a mut OverlayGeometry,
        glyphs: &'a mut GlyphCache,
        viewport: [u32; 2],
    ) -> Self {
        let full_scissor = [0, 0, viewport[0], viewport[1]];
        let resolved_clips = Vec::new();
        Self {
            geometry,
            glyphs,
            viewport,
            full_scissor,
            resolved_clips,
            active: None,
        }
    }

    fn run(&mut self, draw_list: &OverlayDrawList) -> Result<(), OverlayError> {
        for clip in &draw_list.clips {
            let slot = self.pack_clip(clip);
            self.resolved_clips.push(slot);
        }
        for command in &draw_list.commands {
            match command {
                OverlayCommand::Clip(command) => {
                    if command.0.0 >= self.resolved_clips.len() {
                        return Err(OverlayError::ClipOutOfRange {
                            clip: command.0.0,
                            clips: self.resolved_clips.len(),
                        });
                    }
                    self.active = self.resolved_clips[command.0.0];
                }
                OverlayCommand::Rect(draw) => self.rect(draw)?,
                OverlayCommand::Gradient(draw) => self.gradient(draw)?,
                OverlayCommand::Image(draw) => self.image(draw)?,
                OverlayCommand::Text(draw) => self.text(draw)?,
                OverlayCommand::Stroke(draw) => self.stroke(draw)?,
            }
        }
        Ok(())
    }

    fn pack_clip(&mut self, clip: &super::draw_list::OverlayClip) -> Option<ClipSlot> {
        if clip.shapes.is_empty() {
            return None;
        }
        let base = self.geometry.clips.len() as u32;
        let mut scissor = self.full_scissor;
        for shape in &clip.shapes {
            let half = Vector2::new(
                shape.rect.half_size.x.max(0.0),
                shape.rect.half_size.y.max(0.0),
            );
            if half.x <= 0.0 || half.y <= 0.0 {
                scissor = [0, 0, 0, 0];
            }
            let corners = radii_storage(shape.corner, half);
            self.geometry
                .clips
                .push([shape.rect.center.x, shape.rect.center.y, half.x, half.y]);
            self.geometry.clips.push([
                shape.rect.rotation.to_radians(),
                corners[0],
                corners[1],
                corners[2],
            ]);
            self.geometry.clips.push([corners[3], 0.0, 0.0, 0.0]);
            let shape_scissor = scissor_from_aabb(shape.rect.aabb(), self.viewport);
            scissor = intersect_scissor(scissor, shape_scissor);
        }
        Some(ClipSlot {
            base,
            count: clip.shapes.len() as u32,
            scissor,
        })
    }

    fn push_spec(
        &mut self,
        texture: TextureKey,
        mut spec: InstanceSpec,
    ) -> Result<(), OverlayError> {
        let (base, count, scissor) = match self.active {
            Some(slot) => (slot.base, slot.count, slot.scissor),
            None => (0, 0, self.full_scissor),
        };
        if scissor[2] == 0 || scissor[3] == 0 {
            return Ok(());
        }
        spec.clip_base = base;
        spec.clip_count = count;
        let instance = spec.into_instance();
        let index = self.geometry.instances.len() as u32;
        let extends = self.geometry.batches.last().is_some_and(|batch| {
            batch.texture == texture && batch.scissor == scissor && batch.end == index
        });
        self.geometry.instances.push(instance);
        if extends {
            if let Some(batch) = self.geometry.batches.last_mut() {
                batch.end += 1;
            }
        } else {
            self.geometry.batches.push(OverlayBatch {
                texture,
                start: index,
                end: index + 1,
                scissor,
            });
        }
        Ok(())
    }

    fn rect(&mut self, draw: &OverlayRect) -> Result<(), OverlayError> {
        if draw.rect.half_size.x <= 0.0 || draw.rect.half_size.y <= 0.0 {
            return Ok(());
        }
        let mut spec = InstanceSpec::new(draw.rect);
        spec.corner = clamped_corners(draw.corner, draw.rect.half_size);
        spec.color = premultiplied(draw.color, draw.transparency);
        self.push_spec(TextureKey::White, spec)
    }

    fn gradient(&mut self, draw: &OverlayGradient) -> Result<(), OverlayError> {
        if draw.rect.half_size.x <= 0.0 || draw.rect.half_size.y <= 0.0 {
            return Ok(());
        }
        let gradient = self.gradient_spec(&draw.paint, draw.rect);
        let mut spec = InstanceSpec::new(draw.rect);
        spec.corner = clamped_corners(draw.corner, draw.rect.half_size);
        spec.flags |= FLAG_GRADIENT;
        self.apply_gradient(&mut spec, gradient);
        self.push_spec(TextureKey::White, spec)
    }

    fn image(&mut self, draw: &OverlayImage) -> Result<(), OverlayError> {
        if !draw.texture_size.x.is_finite()
            || !draw.texture_size.y.is_finite()
            || draw.texture_size.x <= 0.0
            || draw.texture_size.y <= 0.0
        {
            return Err(OverlayError::InvalidTextureSize {
                texture: draw.texture,
            });
        }
        if draw.rect.half_size.x <= 0.0 || draw.rect.half_size.y <= 0.0 {
            return Ok(());
        }
        let (origin, size) = rect_frame(draw.clip);
        let mut spec = InstanceSpec::new(draw.rect);
        spec.corner = clamped_corners(draw.corner, draw.rect.half_size);
        spec.uv = [
            draw.source.min().x / draw.texture_size.x,
            draw.source.min().y / draw.texture_size.y,
            draw.source.max().x / draw.texture_size.x,
            draw.source.max().y / draw.texture_size.y,
        ];
        spec.color = premultiplied(draw.color, draw.transparency);
        spec.flags |= FLAG_TEXTURE | FLAG_ELEMENT_CLIP;
        spec.element = Some((draw.clip, clamped_corners(draw.corner, draw.clip.half_size)));
        spec.element_rotation = draw.clip.rotation.to_radians();
        spec.gradient_frame = [origin.x, origin.y, size.x, size.y];
        spec.gradient_rot_offset = [draw.clip.rotation.to_radians(), 0.0, 0.0, 0.0];
        if let Some(paint) = &draw.gradient {
            let gradient = self.gradient_spec(paint, draw.clip);
            spec.flags |= FLAG_GRADIENT;
            self.apply_gradient(&mut spec, gradient);
        }
        self.push_spec(
            TextureKey::Image {
                handle: draw.texture,
                pixelated: draw.resample == super::draw_list::OverlayResample::Pixelated,
            },
            spec,
        )
    }

    fn stroke(&mut self, draw: &OverlayStroke) -> Result<(), OverlayError> {
        if draw.outer.half_size.x <= 0.0 || draw.outer.half_size.y <= 0.0 {
            return Ok(());
        }
        let inner_half = Vector2::new(
            draw.inner.half_size.x.max(0.0),
            draw.inner.half_size.y.max(0.0),
        );
        let outer_size = draw.outer.size();
        let inner_size = inner_half * 2.0;
        let shrink = ((outer_size.x - inner_size.x) * 0.5)
            .max((outer_size.y - inner_size.y) * 0.5)
            .max(0.0);
        let inner_corners = OverlayCornerRadii {
            top_left: (draw.corner.top_left - shrink).max(0.0),
            top_right: (draw.corner.top_right - shrink).max(0.0),
            bottom_right: (draw.corner.bottom_right - shrink).max(0.0),
            bottom_left: (draw.corner.bottom_left - shrink).max(0.0),
        };
        let mut spec = InstanceSpec::new(draw.outer);
        spec.corner = clamped_corners(draw.corner, draw.outer.half_size);
        spec.inner_half = [inner_half.x, inner_half.y];
        spec.inner_corners = inner_corners;
        spec.color = premultiplied(draw.color, draw.transparency);
        spec.flags |= FLAG_STROKE;
        if let Some(paint) = &draw.gradient {
            let gradient = self.gradient_spec(paint, draw.outer);
            spec.flags |= FLAG_GRADIENT;
            self.apply_gradient(&mut spec, gradient);
        }
        self.push_spec(TextureKey::White, spec)
    }

    fn text(&mut self, draw: &OverlayText) -> Result<(), OverlayError> {
        let Some(bounds) = text_bounds(draw) else {
            return Ok(());
        };
        let rotation = draw.rotation.to_radians();
        let (origin, size) = rotated_frame(bounds, draw.pivot, draw.rotation);
        let element = (draw.clip, clamped_corners(draw.corner, draw.clip.half_size));
        let gradient = draw
            .gradient
            .as_ref()
            .map(|paint| self.gradient_spec_at(paint, origin, size, rotation));
        for run in &draw.runs {
            let size_px = run_size(run);
            let size_key = FontSizeKey::from_px(size_px);
            let face = run.style.font.clone();
            let metrics = MetricsStyle {
                font: face.clone(),
                size: Some(size_px),
            };
            let ascent = self.glyphs.ascent(&metrics).max(0.0);
            let baseline = run.position.y + ascent;
            let glyph_color = premultiplied(
                run.style.color.unwrap_or(Color3::new(1.0, 1.0, 1.0)),
                run.style.transparency.unwrap_or(0.0),
            );
            if let Some(mark) = run.style.mark
                && mark.transparency < 1.0
                && run.width > 0.0
            {
                let local = Rect::new(
                    run.position,
                    run.position + Vector2::new(run.width, size_px * 1.25),
                );
                let rect = rotated_rect(local, draw.pivot, draw.rotation);
                let mut spec = InstanceSpec::new(rect);
                spec.color = premultiplied(mark.color, mark.transparency);
                spec.flags |= FLAG_ELEMENT_CLIP;
                spec.element = Some(element);
                spec.element_rotation = element.0.rotation.to_radians();
                self.push_spec(TextureKey::White, spec)?;
            }
            let stroke = draw.stroke.or(run.style.stroke);
            if let Some(stroke) = stroke
                && stroke.transparency < 1.0
                && stroke.thickness > 0.0
            {
                let thickness = matched_thickness(stroke, size_px);
                if thickness > 0.0 && thickness.is_finite() {
                    let stroke_color = premultiplied(stroke.color, stroke.transparency);
                    for (dx, dy) in STROKE_DIRECTIONS {
                        self.run_glyphs(
                            run,
                            &face,
                            size_key,
                            baseline,
                            stroke_color,
                            Vector2::new(dx * thickness, dy * thickness),
                            rotation,
                            draw.pivot,
                            None,
                            element,
                        )?;
                    }
                }
            }
            self.run_glyphs(
                run,
                &face,
                size_key,
                baseline,
                glyph_color,
                Vector2::ZERO,
                rotation,
                draw.pivot,
                gradient,
                element,
            )?;
            if run.style.underline && run.width > 0.0 {
                let thickness = (size_px * 0.05).max(0.5);
                let y = baseline + size_px * 0.08;
                let local = Rect::new(
                    Vector2::new(run.position.x, y - thickness * 0.5),
                    Vector2::new(run.position.x + run.width, y + thickness * 0.5),
                );
                let rect = rotated_rect(local, draw.pivot, draw.rotation);
                let mut spec = InstanceSpec::new(rect);
                spec.color = glyph_color;
                spec.flags |= FLAG_ELEMENT_CLIP;
                spec.element = Some(element);
                spec.element_rotation = element.0.rotation.to_radians();
                self.push_spec(TextureKey::White, spec)?;
            }
            if run.style.strikethrough && run.width > 0.0 {
                let thickness = (size_px * 0.05).max(0.5);
                let y = baseline - size_px * 0.3;
                let local = Rect::new(
                    Vector2::new(run.position.x, y - thickness * 0.5),
                    Vector2::new(run.position.x + run.width, y + thickness * 0.5),
                );
                let rect = rotated_rect(local, draw.pivot, draw.rotation);
                let mut spec = InstanceSpec::new(rect);
                spec.color = glyph_color;
                spec.flags |= FLAG_ELEMENT_CLIP;
                spec.element = Some(element);
                spec.element_rotation = element.0.rotation.to_radians();
                self.push_spec(TextureKey::White, spec)?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn run_glyphs(
        &mut self,
        run: &OverlayTextRun,
        face: &crate::text::FontFace,
        size: FontSizeKey,
        baseline: f32,
        color: [f32; 4],
        offset: Vector2,
        rotation: f32,
        pivot: Vector2,
        gradient: Option<GradientSpec>,
        element: (OverlayRotatedRect, OverlayCornerRadii),
    ) -> Result<(), OverlayError> {
        // A shaped run is drawn from its substituted glyph ids and advances;
        // the per-character path below is the fallback for providers without
        // run shaping (and for runs no single face covers).
        if let Some(shaped) = self.glyphs.shape(face, size, &run.text) {
            let mut pen = run.position.x;
            for glyph in shaped {
                if let Some(entry) = self.glyphs.glyph_id(face, size, glyph.glyph_id)?
                    && entry.size[0] > 0.0
                    && entry.size[1] > 0.0
                {
                    self.push_glyph(
                        entry,
                        Vector2::new(
                            pen + entry.offset[0] + offset.x + glyph.x_offset,
                            baseline + entry.offset[1] + offset.y + glyph.y_offset,
                        ),
                        color,
                        rotation,
                        pivot,
                        gradient,
                        element,
                    )?;
                }
                pen += glyph.advance;
            }
            return Ok(());
        }
        let mut pen = run.position.x;
        for character in run.text.chars() {
            let advance = self.glyphs.advance_char(character, face, size);
            if let Some(entry) = self.glyphs.glyph(face, size, character)?
                && entry.size[0] > 0.0
                && entry.size[1] > 0.0
            {
                self.push_glyph(
                    entry,
                    Vector2::new(
                        pen + entry.offset[0] + offset.x,
                        baseline + entry.offset[1] + offset.y,
                    ),
                    color,
                    rotation,
                    pivot,
                    gradient,
                    element,
                )?;
            }
            pen += advance;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn push_glyph(
        &mut self,
        entry: crate::text::AtlasEntry,
        top_left: Vector2,
        color: [f32; 4],
        rotation: f32,
        pivot: Vector2,
        gradient: Option<GradientSpec>,
        element: (OverlayRotatedRect, OverlayCornerRadii),
    ) -> Result<(), OverlayError> {
        let half = Vector2::new(entry.size[0] * 0.5, entry.size[1] * 0.5);
        let center = rotate_about(top_left + half, pivot, rotation.to_degrees());
        let mut spec = InstanceSpec::new(OverlayRotatedRect {
            center,
            half_size: half,
            rotation: rotation.to_degrees(),
        });
        spec.uv = entry.uv;
        spec.color = color;
        spec.flags |= FLAG_TEXT | FLAG_ELEMENT_CLIP;
        spec.element = Some(element);
        spec.element_rotation = element.0.rotation.to_radians();
        if let Some(gradient) = gradient {
            spec.flags |= FLAG_GRADIENT;
            self.apply_gradient(&mut spec, gradient);
        }
        self.push_spec(TextureKey::Atlas, spec)
    }

    fn gradient_spec(
        &mut self,
        paint: &OverlayGradientPaint,
        frame_rect: OverlayRotatedRect,
    ) -> GradientSpec {
        let (origin, size) = rect_frame(frame_rect);
        self.gradient_spec_at(paint, origin, size, frame_rect.rotation.to_radians())
    }

    fn gradient_spec_at(
        &mut self,
        paint: &OverlayGradientPaint,
        origin: Vector2,
        size: Vector2,
        frame_rotation: f32,
    ) -> GradientSpec {
        let kind = match paint.kind {
            OverlayGradientKind::Linear => 0.0,
            OverlayGradientKind::Radial => 1.0,
            OverlayGradientKind::Elliptical => 2.0,
            OverlayGradientKind::Conical => 3.0,
        };
        let tile = match paint.tile_mode {
            OverlayTileMode::Clamp => 0.0,
            OverlayTileMode::Repeat => 1.0,
            OverlayTileMode::Mirror => 2.0,
        };
        let scale = if paint.scale.is_finite() {
            paint.scale
        } else {
            1.0
        };
        let offset = Vector2::new(
            finite_or(paint.offset.x, 0.0) * size.x,
            finite_or(paint.offset.y, 0.0) * size.y,
        );
        GradientSpec {
            params: [kind, paint.rotation.to_radians(), scale, tile],
            frame: [origin.x, origin.y, size.x, size.y],
            rot_offset: [frame_rotation, offset.x, offset.y, 0.0],
            stops: self.pack_stops(paint),
        }
    }

    fn pack_stops(&mut self, paint: &OverlayGradientPaint) -> [u32; 4] {
        let color_base = self.geometry.stops.len() as u32;
        for keypoint in paint.color.keypoints() {
            let color = keypoint.value();
            self.geometry.stops.push([
                finite_clamp(color.r),
                finite_clamp(color.g),
                finite_clamp(color.b),
                finite_clamp(keypoint.time()),
            ]);
        }
        let color_count = self.geometry.stops.len() as u32 - color_base;
        let (color_base, color_count) = if color_count == 0 {
            let base = self.geometry.stops.len() as u32;
            self.geometry.stops.push([1.0, 1.0, 1.0, 0.0]);
            self.geometry.stops.push([1.0, 1.0, 1.0, 1.0]);
            (base, 2)
        } else {
            (color_base, color_count)
        };
        let trans_base = self.geometry.stops.len() as u32;
        for keypoint in paint.transparency.keypoints() {
            let value = finite_clamp(keypoint.value());
            self.geometry
                .stops
                .push([value, value, value, finite_clamp(keypoint.time())]);
        }
        let trans_count = self.geometry.stops.len() as u32 - trans_base;
        let (trans_base, trans_count) = if trans_count == 0 {
            let base = self.geometry.stops.len() as u32;
            self.geometry.stops.push([0.0, 0.0, 0.0, 0.0]);
            self.geometry.stops.push([0.0, 0.0, 0.0, 1.0]);
            (base, 2)
        } else {
            (trans_base, trans_count)
        };
        [color_base, color_count, trans_base, trans_count]
    }

    fn apply_gradient(&self, spec: &mut InstanceSpec, gradient: GradientSpec) {
        spec.gradient = gradient.params;
        spec.gradient_frame = gradient.frame;
        spec.gradient_rot_offset = gradient.rot_offset;
        spec.stops = gradient.stops;
    }
}

const STROKE_DIRECTIONS: [(f32, f32); 8] = [
    (1.0, 0.0),
    (0.707_106_77, 0.707_106_77),
    (0.0, 1.0),
    (-0.707_106_77, 0.707_106_77),
    (-1.0, 0.0),
    (-0.707_106_77, -0.707_106_77),
    (0.0, -1.0),
    (0.707_106_77, -0.707_106_77),
];

fn finite_clamp(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

fn premultiplied(color: Color3, transparency: f32) -> [f32; 4] {
    let alpha = 1.0 - finite_or(transparency, 1.0).clamp(0.0, 1.0);
    let r = finite_clamp(color.r) * alpha;
    let g = finite_clamp(color.g) * alpha;
    let b = finite_clamp(color.b) * alpha;
    [r, g, b, alpha]
}

fn rect_frame(rect: OverlayRotatedRect) -> (Vector2, Vector2) {
    let (sin, cos) = rect.rotation.to_radians().sin_cos();
    let half = rect.half_size;
    let origin =
        rect.center + Vector2::new(-half.x * cos + half.y * sin, -half.x * sin - half.y * cos);
    (origin, Vector2::new(half.x.abs() * 2.0, half.y.abs() * 2.0))
}

fn rotated_frame(bounds: Rect, pivot: Vector2, degrees: f32) -> (Vector2, Vector2) {
    (
        rotate_about(bounds.min(), pivot, degrees),
        Vector2::new(bounds.width(), bounds.height()),
    )
}

fn rotate_about(point: Vector2, pivot: Vector2, degrees: f32) -> Vector2 {
    let radians = degrees.to_radians();
    if radians == 0.0 {
        return point;
    }
    let (sin, cos) = radians.sin_cos();
    let delta = point - pivot;
    pivot + Vector2::new(delta.x * cos - delta.y * sin, delta.x * sin + delta.y * cos)
}

fn rotated_rect(local: Rect, pivot: Vector2, degrees: f32) -> OverlayRotatedRect {
    let half = Vector2::new(local.width() * 0.5, local.height() * 0.5);
    let center = (local.min() + local.max()) * 0.5;
    OverlayRotatedRect {
        center: rotate_about(center, pivot, degrees),
        half_size: half,
        rotation: degrees,
    }
}

fn clamped_corners(radii: OverlayCornerRadii, half: Vector2) -> OverlayCornerRadii {
    let limit = half.x.abs().min(half.y.abs()).max(0.0);
    OverlayCornerRadii {
        top_left: finite_clamp_radius(radii.top_left, limit),
        top_right: finite_clamp_radius(radii.top_right, limit),
        bottom_right: finite_clamp_radius(radii.bottom_right, limit),
        bottom_left: finite_clamp_radius(radii.bottom_left, limit),
    }
}

fn finite_clamp_radius(value: f32, limit: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, limit)
    } else {
        0.0
    }
}

fn radii_storage(radii: OverlayCornerRadii, half: Vector2) -> [f32; 4] {
    let clamped = clamped_corners(radii, half);
    [
        clamped.top_left,
        clamped.top_right,
        clamped.bottom_right,
        clamped.bottom_left,
    ]
}

fn scissor_from_aabb(bounds: Rect, viewport: [u32; 2]) -> [u32; 4] {
    let width = viewport[0] as f32;
    let height = viewport[1] as f32;
    if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        return [0, 0, 0, 0];
    }
    let x0 = bounds.min().x.floor().clamp(0.0, width) as u32;
    let y0 = bounds.min().y.floor().clamp(0.0, height) as u32;
    let x1 = bounds.max().x.ceil().clamp(0.0, width) as u32;
    let y1 = bounds.max().y.ceil().clamp(0.0, height) as u32;
    if x1 <= x0 || y1 <= y0 {
        return [0, 0, 0, 0];
    }
    [x0, y0, x1 - x0, y1 - y0]
}

fn intersect_scissor(left: [u32; 4], right: [u32; 4]) -> [u32; 4] {
    if left[2] == 0 || left[3] == 0 || right[2] == 0 || right[3] == 0 {
        return [0, 0, 0, 0];
    }
    let x0 = left[0].max(right[0]);
    let y0 = left[1].max(right[1]);
    let x1 = (left[0] + left[2]).min(right[0] + right[2]);
    let y1 = (left[1] + left[3]).min(right[1] + right[3]);
    if x1 <= x0 || y1 <= y0 {
        return [0, 0, 0, 0];
    }
    [x0, y0, x1 - x0, y1 - y0]
}

fn text_bounds(draw: &OverlayText) -> Option<Rect> {
    let mut min = Vector2::new(f32::INFINITY, f32::INFINITY);
    let mut max = Vector2::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut any = false;
    for run in &draw.runs {
        if !run.position.x.is_finite()
            || !run.position.y.is_finite()
            || !run.width.is_finite()
            || run.width <= 0.0
        {
            continue;
        }
        let size = run_size(run);
        let run_max = run.position + Vector2::new(run.width, size * 1.25);
        min = Vector2::new(min.x.min(run.position.x), min.y.min(run.position.y));
        max = Vector2::new(max.x.max(run_max.x), max.y.max(run_max.y));
        any = true;
    }
    any.then(|| Rect::new(min, max))
}

fn run_size(run: &OverlayTextRun) -> f32 {
    let size = run.style.size.unwrap_or(DEFAULT_TEXT_SIZE);
    if size.is_finite() && size > 0.0 {
        size.clamp(1.0, 4096.0)
    } else {
        DEFAULT_TEXT_SIZE
    }
}

fn matched_thickness(stroke: super::draw_list::OverlayTextStroke, size: f32) -> f32 {
    match stroke.sizing {
        super::draw_list::OverlayStrokeSizing::ScaledSize => stroke.thickness * size,
        super::draw_list::OverlayStrokeSizing::FixedSize => stroke.thickness,
    }
}

#[cfg(test)]
mod tests {
    use rbx_math::{Color3, ColorSequence, NumberSequence, Rect, Vector2};

    use super::{OverlayFrame, OverlayTextures};
    use crate::gpu::overlay::OverlayError;
    use crate::gpu::overlay::draw_list::{
        OverlayClip, OverlayClipCommand, OverlayClipId, OverlayClipShape, OverlayCommand,
        OverlayCornerRadii, OverlayDrawList, OverlayGradient, OverlayGradientKind,
        OverlayGradientPaint, OverlayImage, OverlayRect, OverlayResample, OverlayRotatedRect,
        OverlayText, OverlayTextRun, OverlayTextStyle, OverlayTileMode,
    };
    use crate::text::{
        FontFace, FontSizeKey, GlyphAtlas, GlyphCache, GlyphProvider, RasterGlyph, ShapedGlyph,
        TextError,
    };

    #[derive(Debug)]
    struct Synthetic;

    impl GlyphProvider for Synthetic {
        fn advance_char(&self, _character: char, _face: &FontFace, size: FontSizeKey) -> f32 {
            size.to_px() * 0.5
        }

        fn ascent(&self, _face: &FontFace, size: FontSizeKey) -> f32 {
            size.to_px() * 0.8
        }

        fn rasterize(
            &self,
            _face: &FontFace,
            _size: FontSizeKey,
            character: char,
        ) -> Result<Option<RasterGlyph>, TextError> {
            if character.is_whitespace() {
                return Ok(None);
            }
            Ok(Some(RasterGlyph {
                width: 4,
                height: 5,
                left: 0,
                top: -5,
                advance: 4.0,
                coverage: vec![255; 20],
            }))
        }
    }

    fn glyphs() -> GlyphCache {
        GlyphCache::new(
            Box::new(Synthetic),
            GlyphAtlas::new(128, 128, 1).expect("atlas is valid"),
        )
    }

    fn white() -> Color3 {
        Color3::new(1.0, 1.0, 1.0)
    }

    fn rect(x: f32, y: f32, width: f32, height: f32) -> OverlayRotatedRect {
        OverlayRotatedRect::axis_aligned(Rect::from_corners(x, y, x + width, y + height))
    }

    #[test]
    fn nested_clips_apply_every_ancestor_shape() {
        let draw = OverlayRect {
            rect: rect(10.0, 10.0, 10.0, 10.0),
            color: white(),
            transparency: 0.0,
            corner: Default::default(),
            z_index: 0,
        };
        let outer = OverlayClipShape {
            rect: rect(0.0, 0.0, 100.0, 100.0),
            corner: Default::default(),
        };
        let inner = OverlayClipShape {
            rect: rect(5.0, 5.0, 90.0, 90.0),
            corner: Default::default(),
        };
        let list = OverlayDrawList {
            commands: vec![
                OverlayCommand::Clip(OverlayClipCommand(OverlayClipId(0))),
                OverlayCommand::Rect(draw),
                OverlayCommand::Clip(OverlayClipCommand(OverlayClipId(1))),
                OverlayCommand::Rect(draw),
                OverlayCommand::Clip(OverlayClipCommand(OverlayClipId(2))),
                OverlayCommand::Rect(draw),
            ],
            clips: vec![
                OverlayClip {
                    shapes: vec![outer],
                },
                OverlayClip {
                    shapes: vec![outer, inner],
                },
                OverlayClip::default(),
            ],
        };
        let mut glyphs = glyphs();
        let mut frame = OverlayFrame::new();
        frame
            .prepare(&list, &mut glyphs, Vector2::new(200.0, 200.0))
            .expect("frame prepares");
        assert_eq!(frame.instance_count(), 3);
        assert_eq!(frame.clip_shape_count(), 3);
        let geometry = &frame.geometry;
        assert_eq!(geometry.instances[0].clip_index[0..2], [0, 1]);
        assert_eq!(geometry.instances[1].clip_index[0..2], [3, 2]);
        assert_eq!(geometry.instances[2].clip_index[0..2], [0, 0]);
    }

    #[test]
    fn out_of_range_clip_is_reported() {
        let list = OverlayDrawList {
            commands: vec![OverlayCommand::Clip(OverlayClipCommand(OverlayClipId(4)))],
            clips: Vec::new(),
        };
        let mut glyphs = glyphs();
        let mut frame = OverlayFrame::new();
        let error = frame
            .prepare(&list, &mut glyphs, Vector2::new(100.0, 100.0))
            .expect_err("missing region is an error");
        assert_eq!(error, OverlayError::ClipOutOfRange { clip: 4, clips: 0 });
    }

    #[test]
    fn gradient_stops_match_the_ramps() {
        let paint = OverlayGradientPaint {
            color: ColorSequence::linear(white(), Color3::new(0.0, 0.0, 1.0))
                .expect("endpoints are in gamut"),
            transparency: NumberSequence::linear(0.0, 1.0),
            kind: OverlayGradientKind::Linear,
            rotation: 0.0,
            offset: Vector2::ZERO,
            scale: 1.0,
            tile_mode: OverlayTileMode::Clamp,
        };
        let list = OverlayDrawList {
            commands: vec![OverlayCommand::Gradient(OverlayGradient {
                rect: rect(0.0, 0.0, 20.0, 20.0),
                corner: Default::default(),
                paint,
                z_index: 0,
            })],
            clips: Vec::new(),
        };
        let mut glyphs = glyphs();
        let mut frame = OverlayFrame::new();
        frame
            .prepare(&list, &mut glyphs, Vector2::new(100.0, 100.0))
            .expect("frame prepares");
        assert_eq!(frame.stop_count(), 4);
        assert_eq!(frame.instance_count(), 1);
        let instance = &frame.geometry.instances[0];
        assert_eq!(instance.stop_index, [0, 2, 2, 2]);
        assert_ne!(instance.clip_index[2] & super::FLAG_GRADIENT, 0);
    }

    #[test]
    fn text_runs_become_atlas_instances() {
        let style = OverlayTextStyle {
            size: Some(20.0),
            ..Default::default()
        };
        let list = OverlayDrawList {
            commands: vec![OverlayCommand::Text(OverlayText {
                runs: vec![OverlayTextRun {
                    text: "AB".to_owned(),
                    style,
                    position: Vector2::new(10.0, 10.0),
                    width: 20.0,
                }],
                gradient: None,
                stroke: None,
                rotation: 0.0,
                pivot: Vector2::ZERO,
                clip: OverlayRotatedRect::axis_aligned(Rect::from_corners(0.0, 0.0, 100.0, 100.0)),
                corner: OverlayCornerRadii::default(),
                z_index: 0,
            })],
            clips: Vec::new(),
        };
        let mut glyphs = glyphs();
        let mut frame = OverlayFrame::new();
        frame
            .prepare(&list, &mut glyphs, Vector2::new(100.0, 100.0))
            .expect("frame prepares");
        assert_eq!(frame.instance_count(), 2);
        assert_eq!(frame.batch_count(), 1);
        assert!(matches!(
            frame.geometry.batches[0].texture,
            super::TextureKey::Atlas
        ));
        assert_ne!(
            frame.geometry.instances[0].clip_index[2] & super::FLAG_TEXT,
            0
        );
    }

    #[derive(Debug)]
    struct LigatureGlyphs;

    impl GlyphProvider for LigatureGlyphs {
        fn advance_char(&self, _character: char, _face: &FontFace, _size: FontSizeKey) -> f32 {
            10.0
        }

        fn ascent(&self, _face: &FontFace, size: FontSizeKey) -> f32 {
            size.to_px() * 0.8
        }

        fn rasterize(
            &self,
            _face: &FontFace,
            _size: FontSizeKey,
            _character: char,
        ) -> Result<Option<RasterGlyph>, TextError> {
            Ok(Some(RasterGlyph {
                width: 4,
                height: 5,
                left: 0,
                top: -5,
                advance: 10.0,
                coverage: vec![255; 20],
            }))
        }

        fn shape(
            &self,
            _face: &FontFace,
            _size: FontSizeKey,
            text: &str,
        ) -> Option<Vec<ShapedGlyph>> {
            (text == "AB").then(|| {
                vec![ShapedGlyph {
                    glyph_id: 42,
                    advance: 20.0,
                    x_offset: 0.0,
                    y_offset: 0.0,
                    cluster: 0,
                }]
            })
        }

        fn rasterize_glyph(
            &self,
            _face: &FontFace,
            _size: FontSizeKey,
            glyph_id: u32,
        ) -> Result<Option<RasterGlyph>, TextError> {
            Ok((glyph_id == 42).then(|| RasterGlyph {
                width: 6,
                height: 7,
                left: 0,
                top: -7,
                advance: 20.0,
                coverage: vec![255; 42],
            }))
        }
    }

    #[test]
    fn shaped_runs_draw_one_ligature_glyph_inside_the_text_clip() {
        let style = OverlayTextStyle {
            size: Some(20.0),
            ..Default::default()
        };
        let clip = OverlayRotatedRect::axis_aligned(Rect::from_corners(0.0, 0.0, 100.0, 100.0));
        let list = OverlayDrawList {
            commands: vec![OverlayCommand::Text(OverlayText {
                runs: vec![OverlayTextRun {
                    text: "AB".to_owned(),
                    style,
                    position: Vector2::new(10.0, 10.0),
                    width: 20.0,
                }],
                gradient: None,
                stroke: None,
                rotation: 0.0,
                pivot: Vector2::ZERO,
                clip,
                corner: OverlayCornerRadii::default(),
                z_index: 0,
            })],
            clips: Vec::new(),
        };
        let mut glyphs = GlyphCache::new(
            Box::new(LigatureGlyphs),
            GlyphAtlas::new(64, 64, 1).expect("atlas is valid"),
        );
        let mut frame = OverlayFrame::new();
        frame
            .prepare(&list, &mut glyphs, Vector2::new(100.0, 100.0))
            .expect("frame prepares");
        assert_eq!(
            frame.instance_count(),
            1,
            "the ligature replaces both characters with one glyph"
        );
        let instance = &frame.geometry.instances[0];
        assert_ne!(
            instance.clip_index[2] & super::FLAG_ELEMENT_CLIP,
            0,
            "text is clipped to its content rectangle"
        );
        assert_eq!(instance.element, [50.0, 50.0, 50.0, 50.0]);
    }

    #[test]
    fn pixelated_images_do_not_batch_with_smooth_images() {
        let image = |pixelated: bool| {
            OverlayCommand::Image(OverlayImage {
                rect: rect(0.0, 0.0, 10.0, 10.0),
                clip: rect(0.0, 0.0, 10.0, 10.0),
                source: Rect::from_corners(0.0, 0.0, 10.0, 10.0),
                texture_size: Vector2::new(10.0, 10.0),
                texture: super::ImageHandle(1),
                color: white(),
                transparency: 0.0,
                corner: OverlayCornerRadii::default(),
                resample: if pixelated {
                    OverlayResample::Pixelated
                } else {
                    OverlayResample::Default
                },
                gradient: None,
                z_index: 0,
            })
        };
        let list = OverlayDrawList {
            commands: vec![image(false), image(true)],
            clips: Vec::new(),
        };
        let mut glyphs = glyphs();
        let mut frame = OverlayFrame::new();
        frame
            .prepare(&list, &mut glyphs, Vector2::new(100.0, 100.0))
            .expect("frame prepares");
        assert_eq!(frame.batch_count(), 2);
        assert!(matches!(
            frame.geometry.batches[0].texture,
            super::TextureKey::Image {
                pixelated: false,
                ..
            }
        ));
        assert!(matches!(
            frame.geometry.batches[1].texture,
            super::TextureKey::Image {
                pixelated: true,
                ..
            }
        ));
    }

    #[test]
    fn empty_clip_scissor_drops_instances() {
        let list = OverlayDrawList {
            commands: vec![
                OverlayCommand::Clip(OverlayClipCommand(OverlayClipId(0))),
                OverlayCommand::Rect(OverlayRect {
                    rect: rect(0.0, 0.0, 10.0, 10.0),
                    color: white(),
                    transparency: 0.0,
                    corner: Default::default(),
                    z_index: 0,
                }),
            ],
            clips: vec![OverlayClip {
                shapes: vec![OverlayClipShape {
                    rect: rect(20.0, 20.0, 5.0, 5.0),
                    corner: Default::default(),
                }],
            }],
        };
        let mut glyphs = glyphs();
        let mut frame = OverlayFrame::new();
        frame
            .prepare(&list, &mut glyphs, Vector2::new(10.0, 10.0))
            .expect("frame prepares");
        assert!(frame.is_empty());
        assert_eq!(frame.batch_count(), 0);
    }

    #[test]
    fn empty_texture_table_has_no_views() {
        let textures = OverlayTextures::new();
        assert!(textures.is_empty());
        assert!(textures.get(crate::gpu::overlay::ImageHandle(1)).is_none());
    }

    #[test]
    fn rotation_moves_glyph_centres_about_the_pivot() {
        let style = OverlayTextStyle {
            size: Some(20.0),
            ..Default::default()
        };
        let list = OverlayDrawList {
            commands: vec![OverlayCommand::Text(OverlayText {
                runs: vec![OverlayTextRun {
                    text: "A".to_owned(),
                    style,
                    position: Vector2::new(0.0, 0.0),
                    width: 10.0,
                }],
                gradient: None,
                stroke: None,
                rotation: 90.0,
                pivot: Vector2::new(0.0, 0.0),
                clip: OverlayRotatedRect::axis_aligned(Rect::from_corners(0.0, 0.0, 100.0, 100.0)),
                corner: OverlayCornerRadii::default(),
                z_index: 0,
            })],
            clips: Vec::new(),
        };
        let mut glyphs = glyphs();
        let mut frame = OverlayFrame::new();
        frame
            .prepare(&list, &mut glyphs, Vector2::new(100.0, 100.0))
            .expect("frame prepares");
        let instance = &frame.geometry.instances[0];
        let rotation = instance.rot_mode[0];
        assert!((rotation - std::f32::consts::FRAC_PI_2).abs() <= 1e-5);
        // The glyph centre started near (2, 13.5); a quarter turn sends it to
        // approximately (-13.5, 2).
        assert!(instance.center_half[0] < 0.0);
        assert!(instance.center_half[1] > 0.0);
    }
}
