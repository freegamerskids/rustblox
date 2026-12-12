//! Adapter from `rbx-gui`'s layout output to `rbx-render`'s 2D overlay.
//!
//! The windowed player owns the GUI pipeline: [`GuiFrame`] maps client 1's
//! `PlayerGui`, lays it out with real system-font metrics and syncs the
//! computed `Absolute*` properties. [`GuiOverlay`] then converts the ordered
//! `rbx_gui::DrawList` into [`rbx_render::gpu::OverlayDrawList`], prepares the
//! glyph atlas and image textures and hands the frame to the renderer's
//! surface present.
//!
//! Images are the only external content: [`ImageAssetResolver`] is the seam
//! between a decoded asset and the overlay. The default [`NullImageResolver`]
//! resolves nothing, so an image label draws no pixels rather than a
//! placeholder or a network request.
//!
//! The adapter is GPU-free until [`GuiOverlay::upload_images`]; layout,
//! conversion and glyph preparation are deterministically testable without a
//! window or adapter.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use rbx_dom::Dom;
use rbx_gui::{
    BorderStrokePosition, ClipRegion, CornerRadii, DrawCommand, DrawList, FontMetrics,
    GradientDraw, GradientPaint, GradientType, GuiLayout, ImageDraw, LineJoinMode, MarkStyle,
    NodeId, PlacedRun, RectDraw, RotatedRect, StrokeDraw, StrokeSizingMode, TextDirection,
    TextDraw, TextStrokeStyle, TextStyle as GuiTextStyle, TileMode, Viewport,
};
use rbx_math::Vector2;
use rbx_render::gpu::{
    GpuError, GpuRenderer, ImageHandle, OverlayBorderStrokePosition, OverlayClip,
    OverlayClipCommand, OverlayClipId, OverlayClipShape, OverlayCommand, OverlayCornerRadii,
    OverlayDrawList, OverlayError, OverlayFrame, OverlayGradient, OverlayGradientKind,
    OverlayGradientPaint, OverlayImage, OverlayLineJoin, OverlayMark, OverlayRect, OverlayResample,
    OverlayRotatedRect, OverlayStroke, OverlayStrokeSizing, OverlaySubmission, OverlayText,
    OverlayTextDirection, OverlayTextRun, OverlayTextStroke, OverlayTextStyle, OverlayTileMode,
    WorldGuiContent, WorldGuiItem, WorldGuiSubmission,
};
use rbx_render::text::{
    DEFAULT_TEXT_SIZE, FontSizeKey, GlyphAtlas, GlyphCache, GlyphProvider, RasterGlyph, TextError,
    TextMetrics,
};

use crate::engine::{
    GuiScene, MonospaceFontMetrics, PackageFonts, PlayerGuiHitTest, ReflectionMetadata,
};

/// Glyph atlas width for the windowed GUI overlay.
const GLYPH_ATLAS_WIDTH: u32 = 2048;
/// Glyph atlas height for the windowed GUI overlay.
const GLYPH_ATLAS_HEIGHT: u32 = 2048;
/// Transparent padding kept around every packed glyph.
const GLYPH_ATLAS_PADDING: u32 = 1;

/// One decoded RGBA8 image supplied to the overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageAsset {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Tightly packed RGBA8 pixels, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

/// Resolves an `ImageLabel`/`ImageButton` content id to decoded pixels.
///
/// The host decides how an id becomes bytes. No implementation in this crate
/// performs network I/O or embeds an asset; an unresolved id returns `None`
/// and its image command is dropped from the overlay.
pub trait ImageAssetResolver: fmt::Debug {
    /// Decodes one content id, or returns `None` when it is unavailable.
    fn resolve(&mut self, asset: &str) -> Option<ImageAsset>;
}

/// An [`ImageAssetResolver`] backed by the engine's content directory.
///
/// A reference resolves only after the content phase reports `Success`; while
/// it is loading or failed, the image command is dropped exactly like the
/// null resolver. The content host owns the decoded cache, so repeated frames
/// do not re-read the file.
pub struct StoreImageResolver {
    host: crate::engine::SharedContentHost,
}

impl StoreImageResolver {
    /// Wraps a shared content host.
    pub fn new(host: crate::engine::SharedContentHost) -> Self {
        Self { host }
    }
}

impl fmt::Debug for StoreImageResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("StoreImageResolver").finish()
    }
}

impl ImageAssetResolver for StoreImageResolver {
    fn resolve(&mut self, asset: &str) -> Option<ImageAsset> {
        let (width, height, rgba) = self.host.borrow_mut().ensure_image_rgba(asset)?;
        Some(ImageAsset {
            width,
            height,
            rgba,
        })
    }
}

/// An [`ImageAssetResolver`] that resolves nothing.
///
/// Every image command is dropped, so an image label draws only its layout
/// box (and any background), never a placeholder.
#[derive(Debug, Default, Clone, Copy)]
pub struct NullImageResolver;

impl ImageAssetResolver for NullImageResolver {
    fn resolve(&mut self, _asset: &str) -> Option<ImageAsset> {
        None
    }
}

/// `rbx-gui`'s font-metrics trait over `rbx-render`'s system font set.
///
/// The live layout measures with the same faces and sizes the overlay uses to
/// rasterise glyphs, so text bounds and clipping track the drawn pixels.
#[derive(Debug, Clone)]
pub struct SystemFontMetrics {
    metrics: TextMetrics,
}

impl SystemFontMetrics {
    /// Loads the platform font set.
    pub fn load() -> Result<Self, TextError> {
        Ok(Self {
            metrics: TextMetrics::new()?,
        })
    }

    /// Wraps an existing system-font metrics adapter.
    pub fn from_metrics(metrics: TextMetrics) -> Self {
        Self { metrics }
    }

    /// The underlying renderer metrics.
    pub fn metrics(&self) -> &TextMetrics {
        &self.metrics
    }

    /// Builds a glyph cache over the same font set.
    pub fn glyph_cache(&self, atlas: GlyphAtlas) -> GlyphCache {
        GlyphCache::new(Box::new(Arc::clone(self.metrics.fonts())), atlas)
    }
}

impl FontMetrics for SystemFontMetrics {
    fn advance(&self, cluster: &str, style: &GuiTextStyle) -> f32 {
        self.metrics.advance(cluster, &metrics_style(style))
    }
}

/// The layout font: real system metrics, or the deterministic fallback.
#[derive(Debug)]
enum LayoutFont {
    System(SystemFontMetrics),
    Package(PackageFonts),
    Monospace(MonospaceFontMetrics),
}

impl FontMetrics for LayoutFont {
    fn advance(&self, cluster: &str, style: &GuiTextStyle) -> f32 {
        match self {
            Self::System(metrics) => metrics.advance(cluster, style),
            Self::Package(metrics) => FontMetrics::advance(metrics, cluster, style),
            Self::Monospace(metrics) => FontMetrics::advance(metrics, cluster, style),
        }
    }

    fn shaped_advance(&self, text: &str, style: &GuiTextStyle) -> Option<f32> {
        match self {
            Self::System(metrics) => metrics.shaped_advance(text, style),
            Self::Package(metrics) => FontMetrics::shaped_advance(metrics, text, style),
            Self::Monospace(metrics) => FontMetrics::shaped_advance(metrics, text, style),
        }
    }
}

/// A deterministic advance used when no system font set is available.
#[derive(Debug)]
struct EmptyGlyphs;

impl GlyphProvider for EmptyGlyphs {
    fn advance_char(
        &self,
        _character: char,
        _face: &rbx_render::text::FontFace,
        size: FontSizeKey,
    ) -> f32 {
        size.to_px() * 0.5
    }

    fn ascent(&self, _face: &rbx_render::text::FontFace, size: FontSizeKey) -> f32 {
        size.to_px() * 0.8
    }

    fn rasterize(
        &self,
        _face: &rbx_render::text::FontFace,
        _size: FontSizeKey,
        _character: char,
    ) -> Result<Option<RasterGlyph>, TextError> {
        Ok(None)
    }
}

/// Wall-clock cost of building one GUI frame.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct GuiBuildPhases {
    /// Style resolution.
    pub style: std::time::Duration,
    /// Style-sheet discovery walk.
    pub style_walk: std::time::Duration,
    /// Catalog construction.
    pub style_catalog: std::time::Duration,
    /// Explicit-property computation.
    pub style_explicit: std::time::Duration,
    /// Cascade resolution.
    pub style_resolve: std::time::Duration,
    /// Pseudo-instance mapping.
    pub style_overlays: std::time::Duration,
    /// Mapping the DOM tree into plain GUI nodes.
    pub map: std::time::Duration,
    /// Laying the tree out.
    pub layout: std::time::Duration,
    /// Writing computed properties back to the DOM.
    pub sync: std::time::Duration,
    /// Flattening the layout into a draw list.
    pub draw_list: std::time::Duration,
    /// Building the hit tester.
    pub hit_test: std::time::Duration,
    /// Installing the hit tester on the client input runtime.
    pub install: std::time::Duration,
    /// The whole build, including root discovery and hit-tester installation.
    pub total: std::time::Duration,
}

/// One frame of GUI mapped from client 1's `PlayerGui`.
///
/// The layout is built once at the logical viewport with the supplied GUI
/// inset, its computed `Absolute*` properties are written back to the tree,
/// and the hit tester is ready to install on the client's input runtime.
pub struct GuiFrame {
    /// The ordered screen-space draw list for this frame.
    pub draw_list: DrawList,
    /// World-space layers, already projected for this frame's camera.
    pub world_layers: Vec<WorldLayerDraws>,
    /// The hit tester for the next input batch.
    pub hit_test: PlayerGuiHitTest,
    /// The `Image` content id of each screen image command, in draw order.
    pub image_owners: Vec<Option<String>>,
}

/// One world-space GUI canvas ready for the renderer.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldLayerDraws {
    /// Layer node identity, used as the renderer's cache key.
    pub key: u64,
    /// Logical canvas size in pixels.
    pub canvas_size: Vector2,
    /// The layer's commands in paint order.
    pub draw_list: DrawList,
    /// The `Image` content id of each image command.
    pub image_owners: Vec<Option<String>>,
    /// World-space corners in top-left, top-right, bottom-right,
    /// bottom-left order.
    pub corners: [[f32; 3]; 4],
    /// Whether the quad ignores scene depth.
    pub always_on_top: bool,
    /// Canvas colour multiplier.
    pub brightness: f32,
    /// Blend towards the world light factor.
    pub light_influence: f32,
    /// Display-space world light factor.
    pub light: [f32; 3],
    /// Camera distance to the canvas in studs.
    pub distance: f32,
    /// Maximum camera distance, or a non-positive value for no limit.
    pub max_distance: f32,
    /// The newest change epoch in this layer's own instance subtree.
    pub revision: u64,
}

impl fmt::Debug for GuiFrame {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GuiFrame")
            .field("draws", &self.draw_list.commands.len())
            .field("world_layers", &self.world_layers.len())
            .field("images", &self.image_owners.len())
            .finish_non_exhaustive()
    }
}

impl GuiFrame {
    /// Builds the GUI frame for one client tree.
    ///
    /// `viewport` is the logical client area and `inset` is the top-left GUI
    /// inset the input layer subtracts before hit testing. The returned hit
    /// tester adds it back, so input sees the same layer coordinates as the
    /// layout. Use [`Self::build_with_selection`] to append the gamepad
    /// selection outline.
    pub fn build(
        dom: &Dom,
        font: &dyn FontMetrics,
        viewport: &Viewport,
        inset: Vector2,
    ) -> Result<Self, rbx_dom::DomError> {
        Self::build_with_selection(dom, font, viewport, inset, None)
    }

    /// Builds the GUI frame with the gamepad selection outline appended.
    pub fn build_with_selection(
        dom: &Dom,
        font: &dyn FontMetrics,
        viewport: &Viewport,
        inset: Vector2,
        selected: Option<NodeId>,
    ) -> Result<Self, rbx_dom::DomError> {
        Self::build_with_selection_profiled(dom, font, viewport, inset, selected, None)
    }

    /// Builds the GUI frame, filling the optional phase timings.
    ///
    /// The clock is only read when `phases` is `Some`, so an unprofiled frame
    /// pays one option check per phase.
    pub fn build_with_selection_profiled(
        dom: &Dom,
        font: &dyn FontMetrics,
        viewport: &Viewport,
        inset: Vector2,
        selected: Option<NodeId>,
        mut phases: Option<&mut GuiBuildPhases>,
    ) -> Result<Self, rbx_dom::DomError> {
        let mut scene_phases = crate::engine::GuiScenePhases::default();
        let scene = GuiScene::from_dom_profiled(dom, viewport.size, Some(&mut scene_phases));
        Self::add_scene_phases(&mut phases, scene_phases);
        Self::compose(scene, font, viewport, inset, selected, phases)
    }

    /// Builds the GUI frame with a per-tree style cache.
    ///
    /// The cache skips the whole-tree style discovery while the DOM's change
    /// tag is unchanged; the mapping and layout still run every frame.
    pub fn build_with_cache(
        cache: &mut crate::engine::GuiSceneCache,
        dom: &Dom,
        font: &dyn FontMetrics,
        viewport: &Viewport,
        inset: Vector2,
        selected: Option<NodeId>,
        mut phases: Option<&mut GuiBuildPhases>,
    ) -> Result<Self, rbx_dom::DomError> {
        let mut scene_phases = crate::engine::GuiScenePhases::default();
        let scene = cache.scene(dom, viewport.size, Some(&mut scene_phases));
        Self::add_scene_phases(&mut phases, scene_phases);
        Self::compose(scene, font, viewport, inset, selected, phases)
    }

    /// Records the scene-building phases into the build timings.
    fn add_scene_phases(
        phases: &mut Option<&mut GuiBuildPhases>,
        scene: crate::engine::GuiScenePhases,
    ) {
        if let Some(phases) = phases.as_deref_mut() {
            phases.style += scene.style;
            phases.style_walk += scene.style_walk;
            phases.style_catalog += scene.style_catalog;
            phases.style_explicit += scene.style_explicit;
            phases.style_resolve += scene.style_resolve;
            phases.style_overlays += scene.style_overlays;
            phases.map += scene.map;
        }
    }

    /// Lays out a mapped scene, writes computed properties and builds the
    /// draw list and hit tester.
    #[allow(clippy::too_many_arguments)]
    fn compose(
        scene: GuiScene,
        font: &dyn FontMetrics,
        viewport: &Viewport,
        inset: Vector2,
        selected: Option<NodeId>,
        mut phases: Option<&mut GuiBuildPhases>,
    ) -> Result<Self, rbx_dom::DomError> {
        let layout_start = std::time::Instant::now();
        let mut layout = scene.layout(viewport, font);
        if let Some(phases) = phases.as_deref_mut() {
            phases.layout += layout_start.elapsed();
        }
        let sync_start = std::time::Instant::now();
        let mut written = scene.sync_absolute_properties(&layout)?;
        scene.sync_layer_properties(viewport, &layout, &mut written)?;
        if let Some(phases) = phases.as_deref_mut() {
            phases.sync += sync_start.elapsed();
        }
        let image_owners = scene.image_owners_for_screen(&layout);
        let world_layers = world_layers(&scene, &layout);
        if let Some(selected) = selected {
            scene.append_selection_outline(&mut layout, selected);
        }
        let draw_start = std::time::Instant::now();
        let draw_list = layout.screen_draw_list();
        if let Some(phases) = phases.as_deref_mut() {
            phases.draw_list += draw_start.elapsed();
        }
        let hit_start = std::time::Instant::now();
        let hit_test =
            scene.hit_tester_with_defaults_at(layout, &ReflectionMetadata::default(), inset);
        if let Some(phases) = phases {
            phases.hit_test += hit_start.elapsed();
        }
        Ok(Self {
            draw_list,
            world_layers,
            hit_test,
            image_owners,
        })
    }

    /// The ordered screen-space draw list for this frame.
    pub fn draw_list(&self) -> &DrawList {
        &self.draw_list
    }

    /// The world-space layers for this frame.
    pub fn world_layers(&self) -> &[WorldLayerDraws] {
        &self.world_layers
    }
}

/// The live overlay: draw-list conversion, glyph atlas and image textures.
#[derive(Debug)]
pub struct GuiOverlay {
    font: LayoutFont,
    glyphs: GlyphCache,
    frame: OverlayFrame,
    draw_list: OverlayDrawList,
    images: ImageCache,
    resolver: Box<dyn ImageAssetResolver>,
    fallback: Option<String>,
    world_canvases: HashMap<u64, WorldCanvasCache>,
    prepared_world: Vec<PreparedWorldLayer>,
}

/// One cached world-space canvas.
#[derive(Debug)]
struct WorldCanvasCache {
    frame: OverlayFrame,
    revision: u64,
    size: [u32; 2],
}

/// One frame's world layer metadata, ready for the renderer submission.
#[derive(Debug, Clone, Copy)]
struct PreparedWorldLayer {
    key: u64,
    size: [u32; 2],
    corners: [[f32; 3]; 4],
    always_on_top: bool,
    brightness: f32,
    light_influence: f32,
    light: [f32; 3],
    distance: f32,
    max_distance: f32,
    dirty: bool,
}

impl GuiOverlay {
    /// Loads the system font set and creates an empty overlay.
    ///
    /// A platform without any system fonts falls back to the deterministic
    /// monospace metrics; text commands then draw no glyphs but the rest of
    /// the GUI still renders. [`Self::fallback_reason`] reports that case.
    pub fn new(resolver: Box<dyn ImageAssetResolver>) -> Result<Self, TextError> {
        let atlas = || GlyphAtlas::new(GLYPH_ATLAS_WIDTH, GLYPH_ATLAS_HEIGHT, GLYPH_ATLAS_PADDING);
        let (font, glyphs, fallback) = match SystemFontMetrics::load() {
            Ok(metrics) => (
                LayoutFont::System(metrics.clone()),
                metrics.glyph_cache(atlas()?),
                None,
            ),
            Err(error) => (
                LayoutFont::Monospace(MonospaceFontMetrics::default()),
                GlyphCache::new(Box::new(EmptyGlyphs), atlas()?),
                Some(error.to_string()),
            ),
        };
        Ok(Self {
            font,
            glyphs,
            frame: OverlayFrame::new(),
            draw_list: OverlayDrawList::new(),
            images: ImageCache::new(),
            resolver,
            fallback,
            world_canvases: HashMap::new(),
            prepared_world: Vec::new(),
        })
    }

    /// Creates an overlay over package-backed fonts and glyphs.
    ///
    /// The font set also measures the layout, so `TextBounds` and the glyphs
    /// the atlas rasterises come from the same faces.
    pub fn with_fonts(
        resolver: Box<dyn ImageAssetResolver>,
        fonts: PackageFonts,
    ) -> Result<Self, TextError> {
        let atlas = GlyphAtlas::new(GLYPH_ATLAS_WIDTH, GLYPH_ATLAS_HEIGHT, GLYPH_ATLAS_PADDING)?;
        let glyphs = GlyphCache::new(Box::new(fonts.clone()), atlas);
        let fallback = fonts.fallback_reason().map(str::to_owned);
        Ok(Self {
            font: LayoutFont::Package(fonts),
            glyphs,
            frame: OverlayFrame::new(),
            draw_list: OverlayDrawList::new(),
            images: ImageCache::new(),
            resolver,
            fallback,
            world_canvases: HashMap::new(),
            prepared_world: Vec::new(),
        })
    }

    /// The layout font provider.
    pub fn font(&self) -> &dyn FontMetrics {
        &self.font
    }

    /// Why the system font set was replaced by the fallback, if it was.
    pub fn fallback_reason(&self) -> Option<&str> {
        self.fallback.as_deref()
    }

    /// The last converted draw list.
    pub fn draw_list(&self) -> &OverlayDrawList {
        &self.draw_list
    }

    /// The last prepared overlay frame.
    pub fn frame(&self) -> &OverlayFrame {
        &self.frame
    }

    /// The glyph cache the frame was prepared from.
    pub fn glyphs(&self) -> &GlyphCache {
        &self.glyphs
    }

    /// Converts a GUI draw list into renderer commands.
    ///
    /// `image_owners` is aligned with the image commands in list order; a
    /// `None` owner or an id the resolver cannot decode drops that image
    /// command. `scale` converts logical layout pixels to physical target
    /// pixels; a non-finite or non-positive scale is treated as `1.0`.
    pub fn convert(
        &mut self,
        draw_list: &DrawList,
        image_owners: &[Option<String>],
        scale: f32,
    ) -> OverlayDrawList {
        let scale = sanitize_scale(scale);
        let mut owners = image_owners.iter();
        convert_draw_list(
            draw_list,
            &mut owners,
            scale,
            &mut self.images,
            self.resolver.as_mut(),
        )
    }

    /// Converts the draw list and prepares the overlay for a physical viewport.
    pub fn prepare(
        &mut self,
        draw_list: &DrawList,
        image_owners: &[Option<String>],
        scale: f32,
        viewport: Vector2,
    ) -> Result<(), OverlayError> {
        self.draw_list = self.convert(draw_list, image_owners, scale);
        self.frame
            .prepare(&self.draw_list, &mut self.glyphs, viewport)
    }

    /// Prepares every world-space canvas for the renderer.
    ///
    /// `scale` converts logical layout pixels to physical texture pixels. A
    /// canvas keeps its texture when its own subtree's change epoch and its
    /// physical size are unchanged, so camera motion over an offset-sized
    /// billboard costs no rasterisation. A canvas whose billboard uses scale
    /// sizing changes physical size with distance and is rebuilt.
    pub fn prepare_world(
        &mut self,
        layers: &[WorldLayerDraws],
        scale: f32,
    ) -> Result<(), OverlayError> {
        let scale = sanitize_scale(scale);
        let mut prepared = Vec::with_capacity(layers.len());
        let mut live = std::collections::HashSet::with_capacity(layers.len());
        for layer in layers {
            live.insert(layer.key);
            let width = (layer.canvas_size.x * scale).ceil().clamp(1.0, 8192.0) as u32;
            let height = (layer.canvas_size.y * scale).ceil().clamp(1.0, 8192.0) as u32;
            let size = [width, height];
            let dirty = self
                .world_canvases
                .get(&layer.key)
                .is_none_or(|canvas| canvas.revision != layer.revision || canvas.size != size);
            if dirty {
                let draw_list = self.convert(&layer.draw_list, &layer.image_owners, scale);
                let mut canvas =
                    self.world_canvases
                        .remove(&layer.key)
                        .unwrap_or_else(|| WorldCanvasCache {
                            frame: OverlayFrame::new(),
                            revision: layer.revision,
                            size,
                        });
                canvas.frame.prepare(
                    &draw_list,
                    &mut self.glyphs,
                    Vector2::new(width as f32, height as f32),
                )?;
                canvas.revision = layer.revision;
                canvas.size = size;
                self.world_canvases.insert(layer.key, canvas);
            }
            prepared.push(PreparedWorldLayer {
                key: layer.key,
                size,
                corners: layer.corners,
                always_on_top: layer.always_on_top,
                brightness: layer.brightness,
                light_influence: layer.light_influence,
                light: layer.light,
                distance: layer.distance,
                max_distance: layer.max_distance,
                dirty,
            });
        }
        self.world_canvases.retain(|key, _| live.contains(key));
        self.prepared_world = prepared;
        Ok(())
    }

    /// The world-space submission for the renderer.
    pub fn world_submission(&self) -> WorldGuiSubmission<'_> {
        let items = self
            .prepared_world
            .iter()
            .map(|layer| {
                let content = if layer.dirty {
                    self.world_canvases
                        .get(&layer.key)
                        .map(|canvas| WorldGuiContent {
                            frame: &canvas.frame,
                        })
                } else {
                    None
                };
                WorldGuiItem {
                    key: layer.key,
                    canvas_size: layer.size,
                    corners: layer.corners,
                    always_on_top: layer.always_on_top,
                    brightness: layer.brightness,
                    light_influence: layer.light_influence,
                    light: layer.light,
                    distance: layer.distance,
                    max_distance: layer.max_distance,
                    content,
                }
            })
            .collect();
        WorldGuiSubmission {
            items,
            glyphs: &self.glyphs,
        }
    }

    /// Uploads images resolved since the previous call.
    ///
    /// The decoded bytes are dropped after a successful upload; a failure
    /// keeps them so the next call can retry.
    pub fn upload_images(&mut self, renderer: &mut GpuRenderer) -> Result<(), GpuError> {
        self.images.upload(renderer)
    }

    /// The submission to pass to `GpuRenderer::render_to_surface_with_overlay`.
    pub fn submission(&self) -> OverlaySubmission<'_> {
        OverlaySubmission {
            frame: &self.frame,
            glyphs: &self.glyphs,
        }
    }
}

/// One resolved image texture.
#[derive(Debug)]
struct CachedImage {
    handle: ImageHandle,
    width: u32,
    height: u32,
    /// Decoded RGBA bytes until the first upload.
    rgba: Option<Vec<u8>>,
    uploaded: bool,
}

/// Content-id to texture-handle cache.
#[derive(Debug)]
struct ImageCache {
    entries: HashMap<String, CachedImage>,
    next_handle: u64,
}

impl ImageCache {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            next_handle: 1,
        }
    }

    /// Returns the handle and pixel size for one content id.
    fn lookup(
        &mut self,
        asset: &str,
        resolver: &mut dyn ImageAssetResolver,
    ) -> Option<(ImageHandle, Vector2)> {
        if let Some(cached) = self.entries.get(asset) {
            return Some((cached.handle, size_vector(cached.width, cached.height)));
        }
        let resolved = resolver.resolve(asset)?;
        if resolved.width == 0 || resolved.height == 0 {
            return None;
        }
        let expected = (resolved.width as usize)
            .checked_mul(resolved.height as usize)?
            .checked_mul(4)?;
        if resolved.rgba.len() != expected {
            return None;
        }
        let handle = ImageHandle(self.next_handle);
        self.next_handle = self.next_handle.checked_add(1)?;
        let width = resolved.width;
        let height = resolved.height;
        self.entries.insert(
            asset.to_owned(),
            CachedImage {
                handle,
                width,
                height,
                rgba: Some(resolved.rgba),
                uploaded: false,
            },
        );
        Some((handle, size_vector(width, height)))
    }

    fn upload(&mut self, renderer: &mut GpuRenderer) -> Result<(), GpuError> {
        for cached in self.entries.values_mut() {
            if cached.uploaded {
                continue;
            }
            let Some(rgba) = cached.rgba.take() else {
                continue;
            };
            match renderer.upload_overlay_image(cached.handle, cached.width, cached.height, &rgba) {
                Ok(()) => cached.uploaded = true,
                Err(error) => {
                    cached.rgba = Some(rgba);
                    return Err(error);
                }
            }
        }
        Ok(())
    }
}

/// The `Image` content id of every image command, in paint order.
/// The screen layers' image owners, in paint order.
#[cfg(test)]
fn image_owners(scene: &GuiScene, layout: &GuiLayout) -> Vec<Option<String>> {
    scene.image_owners_for_screen(layout)
}

/// Projects every visible world-space layer for the renderer.
fn world_layers(scene: &GuiScene, layout: &GuiLayout) -> Vec<WorldLayerDraws> {
    let Some(camera) = scene.world_camera() else {
        return Vec::new();
    };
    let light = scene.world_light();
    let mut layers = Vec::new();
    for (index, layer) in layout.layers.iter().enumerate() {
        let (corners, distance, max_distance, always_on_top, brightness, light_influence) =
            match layer.world {
                rbx_gui::LayerWorld::Surface(placement) => {
                    if placement.canvas_size.x <= 0.0 || placement.canvas_size.y <= 0.0 {
                        continue;
                    }
                    let corners = placement.world_corners();
                    let centre = (corners[0] + corners[1] + corners[2] + corners[3]) / 4.0;
                    let distance = (centre - camera.position()).magnitude();
                    if placement.max_distance > 0.0 && distance > placement.max_distance {
                        continue;
                    }
                    (
                        corners,
                        distance,
                        placement.max_distance,
                        placement.always_on_top,
                        placement.brightness,
                        placement.light_influence,
                    )
                }
                rbx_gui::LayerWorld::Billboard(placement) => {
                    let Some(corners) = placement.world_corners(camera) else {
                        continue;
                    };
                    (
                        corners,
                        placement.distance_to(camera),
                        placement.max_distance,
                        placement.always_on_top,
                        placement.brightness,
                        placement.light_influence,
                    )
                }
                rbx_gui::LayerWorld::Screen => continue,
            };
        let Some(draw_list) = layout.layer_draw_list(index) else {
            continue;
        };
        if draw_list.commands.is_empty() {
            continue;
        }
        let mut revision = scene
            .instance(layer.id)
            .map(|instance| instance.last_change_epoch())
            .unwrap_or(0);
        for &node_index in &layer.paint {
            if let Some(instance) = scene.instance(layout.nodes[node_index].id) {
                revision = revision.max(instance.last_change_epoch());
            }
        }
        layers.push(WorldLayerDraws {
            key: layer.id.0,
            canvas_size: Vector2::new(layer.canvas.width(), layer.canvas.height()),
            draw_list,
            image_owners: scene.image_owners_for_layer(layout, index),
            corners: corners.map(|corner| [corner.x, corner.y, corner.z]),
            always_on_top,
            brightness,
            light_influence,
            light,
            distance,
            max_distance,
            revision,
        });
    }
    layers
}

/// Converts one draw list command by command.
fn convert_draw_list(
    draw_list: &DrawList,
    image_owners: &mut std::slice::Iter<'_, Option<String>>,
    scale: f32,
    images: &mut ImageCache,
    resolver: &mut dyn ImageAssetResolver,
) -> OverlayDrawList {
    let clips: Vec<OverlayClip> = draw_list
        .clips
        .iter()
        .map(|clip| convert_clip(clip, scale))
        .collect();
    let mut commands = Vec::with_capacity(draw_list.commands.len());
    for command in &draw_list.commands {
        let converted = match command {
            DrawCommand::Clip(clip) => Some(OverlayCommand::Clip(OverlayClipCommand(
                OverlayClipId(clip.0.0),
            ))),
            DrawCommand::Rect(rect) => Some(OverlayCommand::Rect(convert_rect(rect, scale))),
            DrawCommand::Gradient(gradient) => {
                Some(OverlayCommand::Gradient(convert_gradient(gradient, scale)))
            }
            DrawCommand::Image(image) => image_owners
                .next()
                .and_then(|owner| owner.as_deref())
                .and_then(|asset| images.lookup(asset, resolver))
                .map(|(texture, texture_size)| {
                    OverlayCommand::Image(convert_image(image, scale, texture, texture_size))
                }),
            DrawCommand::Text(text) => Some(OverlayCommand::Text(convert_text(text, scale))),
            DrawCommand::Stroke(stroke) => {
                Some(OverlayCommand::Stroke(convert_stroke(stroke, scale)))
            }
        };
        if let Some(command) = converted {
            commands.push(command);
        }
    }
    OverlayDrawList { commands, clips }
}

fn convert_clip(clip: &ClipRegion, scale: f32) -> OverlayClip {
    OverlayClip {
        shapes: clip
            .shapes
            .iter()
            .map(|shape| OverlayClipShape {
                rect: convert_rotated_rect(*shape, scale),
                corner: OverlayCornerRadii::default(),
            })
            .collect(),
    }
}

fn convert_rect(rect: &RectDraw, scale: f32) -> OverlayRect {
    OverlayRect {
        rect: convert_rotated_rect(rect.rect, scale),
        color: rect.color,
        transparency: rect.transparency,
        corner: convert_corner(rect.corner, scale),
        z_index: rect.z_index,
    }
}

fn convert_gradient(gradient: &GradientDraw, scale: f32) -> OverlayGradient {
    OverlayGradient {
        rect: convert_rotated_rect(gradient.rect, scale),
        corner: convert_corner(gradient.corner, scale),
        paint: convert_paint(&gradient.paint),
        z_index: gradient.z_index,
    }
}

fn convert_image(
    image: &ImageDraw,
    scale: f32,
    texture: ImageHandle,
    texture_size: Vector2,
) -> OverlayImage {
    OverlayImage {
        rect: convert_rotated_rect(image.rect, scale),
        clip: convert_rotated_rect(image.clip, scale),
        source: image.source,
        texture_size,
        texture,
        color: image.color,
        transparency: image.transparency,
        corner: convert_corner(image.corner, scale),
        resample: match image.resample {
            rbx_gui::ResampleMode::Default => OverlayResample::Default,
            rbx_gui::ResampleMode::Pixelated => OverlayResample::Pixelated,
        },
        gradient: image.gradient.as_ref().map(convert_paint),
        z_index: image.z_index,
    }
}

fn convert_text(text: &TextDraw, scale: f32) -> OverlayText {
    OverlayText {
        runs: text
            .runs
            .iter()
            .map(|run| convert_text_run(run, scale))
            .collect(),
        gradient: text.gradient.as_ref().map(convert_paint),
        stroke: text
            .stroke
            .as_ref()
            .map(|stroke| convert_text_stroke(stroke, scale)),
        rotation: text.rotation,
        pivot: text.pivot * scale,
        clip: convert_rotated_rect(text.clip, scale),
        corner: convert_corner(text.corner, scale),
        z_index: text.z_index,
    }
}

fn convert_text_run(run: &PlacedRun, scale: f32) -> OverlayTextRun {
    OverlayTextRun {
        text: run.text.clone(),
        style: convert_text_style(&run.style, scale),
        position: run.position * scale,
        width: run.width * scale,
    }
}

fn convert_text_style(style: &GuiTextStyle, scale: f32) -> OverlayTextStyle {
    OverlayTextStyle {
        font: convert_font(&style.font),
        size: Some(style.size.unwrap_or(DEFAULT_TEXT_SIZE).max(0.0) * scale),
        color: style.color,
        transparency: style.transparency,
        underline: style.underline,
        strikethrough: style.strikethrough,
        uppercase: style.uppercase,
        smallcaps: style.smallcaps,
        stroke: style
            .stroke
            .as_ref()
            .map(|stroke| convert_text_stroke(stroke, scale)),
        mark: style.mark.as_ref().map(convert_mark),
        direction: convert_direction(style.direction),
    }
}

fn convert_text_stroke(stroke: &TextStrokeStyle, scale: f32) -> OverlayTextStroke {
    OverlayTextStroke {
        color: stroke.color,
        transparency: stroke.transparency,
        thickness: stroke.thickness * scale,
        join: convert_join(stroke.join),
        sizing: convert_sizing(stroke.sizing),
    }
}

fn convert_mark(mark: &MarkStyle) -> OverlayMark {
    OverlayMark {
        color: mark.color,
        transparency: mark.transparency,
    }
}

fn convert_stroke(stroke: &StrokeDraw, scale: f32) -> OverlayStroke {
    OverlayStroke {
        outer: convert_rotated_rect(stroke.outer, scale),
        inner: convert_rotated_rect(stroke.inner, scale),
        color: stroke.color,
        transparency: stroke.transparency,
        join: convert_join(stroke.join),
        position: convert_border_position(stroke.position),
        corner: convert_corner(stroke.corner, scale),
        gradient: stroke.gradient.as_ref().map(convert_paint),
        z_index: stroke.z_index,
    }
}

fn convert_rotated_rect(rect: RotatedRect, scale: f32) -> OverlayRotatedRect {
    OverlayRotatedRect {
        center: rect.center * scale,
        half_size: rect.half_size * scale,
        rotation: rect.rotation,
    }
}

fn convert_corner(corner: CornerRadii, scale: f32) -> OverlayCornerRadii {
    OverlayCornerRadii {
        top_left: corner.top_left * scale,
        top_right: corner.top_right * scale,
        bottom_right: corner.bottom_right * scale,
        bottom_left: corner.bottom_left * scale,
    }
}

fn convert_paint(paint: &GradientPaint) -> OverlayGradientPaint {
    OverlayGradientPaint {
        color: paint.color.clone(),
        transparency: paint.transparency.clone(),
        kind: match paint.kind {
            GradientType::Linear => OverlayGradientKind::Linear,
            GradientType::Radial => OverlayGradientKind::Radial,
            GradientType::Elliptical => OverlayGradientKind::Elliptical,
            GradientType::Conical => OverlayGradientKind::Conical,
        },
        rotation: paint.rotation,
        offset: paint.offset,
        scale: paint.scale,
        tile_mode: match paint.tile_mode {
            TileMode::Clamp => OverlayTileMode::Clamp,
            TileMode::Repeat => OverlayTileMode::Repeat,
            TileMode::Mirror => OverlayTileMode::Mirror,
        },
    }
}

fn convert_join(join: LineJoinMode) -> OverlayLineJoin {
    match join {
        LineJoinMode::Round => OverlayLineJoin::Round,
        LineJoinMode::Bevel => OverlayLineJoin::Bevel,
        LineJoinMode::Miter => OverlayLineJoin::Miter,
    }
}

fn convert_border_position(position: BorderStrokePosition) -> OverlayBorderStrokePosition {
    match position {
        BorderStrokePosition::Outer => OverlayBorderStrokePosition::Outer,
        BorderStrokePosition::Inner => OverlayBorderStrokePosition::Inner,
        BorderStrokePosition::Center => OverlayBorderStrokePosition::Center,
    }
}

fn convert_sizing(sizing: StrokeSizingMode) -> OverlayStrokeSizing {
    match sizing {
        StrokeSizingMode::FixedSize => OverlayStrokeSizing::FixedSize,
        StrokeSizingMode::ScaledSize => OverlayStrokeSizing::ScaledSize,
    }
}

fn convert_direction(direction: TextDirection) -> OverlayTextDirection {
    match direction {
        TextDirection::Auto => OverlayTextDirection::Auto,
        TextDirection::LeftToRight => OverlayTextDirection::LeftToRight,
        TextDirection::RightToLeft => OverlayTextDirection::RightToLeft,
    }
}

/// Converts an `rbx-gui` face to the renderer's matching request.
fn convert_font(face: &rbx_gui::FontFace) -> rbx_render::text::FontFace {
    rbx_render::text::FontFace {
        family: match &face.family {
            rbx_gui::FontFamily::Default => rbx_render::text::FontFamily::Default,
            rbx_gui::FontFamily::Named(name) => rbx_render::text::FontFamily::Named(name.clone()),
        },
        weight: rbx_render::text::FontWeight(face.weight.0),
        italic: face.italic,
    }
}

/// Converts the metrics-only shape of a layout text style.
fn metrics_style(style: &GuiTextStyle) -> rbx_render::text::TextStyle {
    rbx_render::text::TextStyle {
        font: convert_font(&style.font),
        size: style.size,
    }
}

fn size_vector(width: u32, height: u32) -> Vector2 {
    Vector2::new(width as f32, height as f32)
}

fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::{
        GuiFrame, GuiOverlay, ImageAsset, ImageAssetResolver, NullImageResolver, SystemFontMetrics,
        image_owners,
    };
    use rbx_dom::Dom;
    use rbx_gui::{
        ClipCommand, ClipId, ClipRegion, CornerRadii, DrawCommand, DrawList, FontMetrics,
        GradientDraw, GradientPaint, GradientType, ImageDraw, LineJoinMode, MarkStyle, PlacedRun,
        RectDraw, RotatedRect, StrokeDraw, StrokeSizingMode, TextDirection, TextDraw,
        TextStrokeStyle, TextStyle, TileMode,
    };
    use rbx_math::{Color3, ColorSequence, NumberSequence, Rect, Vector2, Vector3};
    use rbx_render::gpu::{ImageHandle, OverlayCommand, OverlayLineJoin, OverlayTextDirection};
    use rbx_variant::Variant;

    use crate::engine::{MonospaceFontMetrics, PlaceClasses};

    fn rect(min: f32, min_y: f32, max: f32, max_y: f32) -> RotatedRect {
        RotatedRect::axis_aligned(Rect::from_corners(min, min_y, max, max_y))
    }

    fn sample_draw_list() -> DrawList {
        DrawList {
            commands: vec![
                DrawCommand::Clip(ClipCommand(ClipId(0))),
                DrawCommand::Rect(RectDraw {
                    rect: rect(10.0, 20.0, 110.0, 70.0),
                    color: Color3::new(1.0, 0.5, 0.25),
                    transparency: 0.25,
                    corner: CornerRadii::new(4.0, 4.0, 4.0, 4.0, Vector2::new(100.0, 50.0)),
                    z_index: 2,
                }),
                DrawCommand::Gradient(GradientDraw {
                    rect: rect(0.0, 0.0, 50.0, 50.0),
                    corner: CornerRadii::default(),
                    paint: GradientPaint {
                        color: ColorSequence::constant(Color3::new(0.0, 0.0, 0.0))
                            .expect("color sequence"),
                        transparency: NumberSequence::constant(0.0),
                        kind: GradientType::Radial,
                        rotation: 45.0,
                        offset: Vector2::new(0.1, 0.2),
                        scale: 2.0,
                        tile_mode: TileMode::Mirror,
                    },
                    z_index: 3,
                }),
                DrawCommand::Image(ImageDraw {
                    rect: rect(0.0, 0.0, 20.0, 20.0),
                    clip: rect(0.0, 0.0, 10.0, 10.0),
                    source: Rect::from_corners(0.0, 0.0, 32.0, 32.0),
                    color: Color3::new(1.0, 1.0, 1.0),
                    transparency: 0.0,
                    corner: CornerRadii::default(),
                    resample: rbx_gui::ResampleMode::Pixelated,
                    gradient: None,
                    z_index: 4,
                }),
                DrawCommand::Text(TextDraw {
                    runs: vec![PlacedRun {
                        text: "Hello".to_owned(),
                        style: TextStyle {
                            size: Some(16.0),
                            color: Some(Color3::new(0.0, 1.0, 0.0)),
                            transparency: Some(0.1),
                            underline: true,
                            strikethrough: false,
                            uppercase: false,
                            smallcaps: false,
                            stroke: Some(TextStrokeStyle {
                                color: Color3::new(0.0, 0.0, 0.0),
                                transparency: 0.0,
                                thickness: 2.0,
                                join: LineJoinMode::Bevel,
                                sizing: StrokeSizingMode::ScaledSize,
                            }),
                            mark: Some(MarkStyle {
                                color: Color3::new(1.0, 1.0, 0.0),
                                transparency: 0.1,
                            }),
                            direction: TextDirection::LeftToRight,
                            ..TextStyle::default()
                        },
                        position: Vector2::new(5.0, 6.0),
                        width: 30.0,
                    }],
                    gradient: None,
                    stroke: None,
                    rotation: 10.0,
                    pivot: Vector2::new(1.0, 2.0),
                    clip: rect(0.0, 0.0, 100.0, 40.0),
                    corner: CornerRadii::new(2.0, 2.0, 2.0, 2.0, Vector2::new(100.0, 40.0)),
                    z_index: 5,
                }),
                DrawCommand::Stroke(StrokeDraw {
                    outer: rect(0.0, 0.0, 12.0, 12.0),
                    inner: rect(1.0, 1.0, 11.0, 11.0),
                    color: Color3::new(0.0, 0.0, 1.0),
                    transparency: 0.5,
                    join: LineJoinMode::Miter,
                    position: rbx_gui::BorderStrokePosition::Center,
                    corner: CornerRadii::default(),
                    gradient: None,
                    z_index: 6,
                }),
            ],
            clips: vec![ClipRegion {
                shapes: vec![rect(0.0, 0.0, 100.0, 100.0)],
            }],
        }
    }

    fn overlay() -> GuiOverlay {
        GuiOverlay::new(Box::new(NullImageResolver)).expect("overlay")
    }

    #[test]
    fn images_carry_resample_and_text_carries_its_clip() {
        #[derive(Debug, Clone, Copy)]
        struct SolidResolver;

        impl ImageAssetResolver for SolidResolver {
            fn resolve(&mut self, _asset: &str) -> Option<ImageAsset> {
                Some(ImageAsset {
                    width: 1,
                    height: 1,
                    rgba: vec![255, 255, 255, 255],
                })
            }
        }

        let mut overlay = GuiOverlay::new(Box::new(SolidResolver)).expect("overlay");
        let list = overlay.convert(
            &sample_draw_list(),
            &[Some("rbxassetid://42".to_owned())],
            1.0,
        );
        let image = list
            .commands
            .iter()
            .find_map(|command| match command {
                OverlayCommand::Image(image) => Some(image),
                _ => None,
            })
            .expect("image command");
        assert_eq!(image.resample, rbx_render::gpu::OverlayResample::Pixelated);
        let text = list
            .commands
            .iter()
            .find_map(|command| match command {
                OverlayCommand::Text(text) => Some(text),
                _ => None,
            })
            .expect("text command");
        assert_eq!(text.clip.center, Vector2::new(50.0, 20.0));
        assert_eq!(text.clip.half_size, Vector2::new(50.0, 20.0));
        assert!((text.corner.top_left - 2.0).abs() < 1e-4);
    }

    #[test]
    fn rectangles_gradients_and_strokes_scale() {
        let mut overlay = overlay();
        let list = overlay.convert(
            &sample_draw_list(),
            &[Some("rbxassetid://42".to_owned())],
            2.0,
        );
        assert_eq!(list.len(), 5);
        assert!(!list.clips[0].shapes.is_empty());
        match &list.commands[1] {
            OverlayCommand::Rect(rect) => {
                assert_eq!(rect.rect.center, Vector2::new(120.0, 90.0));
                assert_eq!(rect.rect.half_size, Vector2::new(100.0, 50.0));
                assert_eq!(rect.corner.top_left, 8.0);
                assert_eq!(rect.color, Color3::new(1.0, 0.5, 0.25));
                assert_eq!(rect.transparency, 0.25);
                assert_eq!(rect.z_index, 2);
            }
            other => panic!("expected a rect, got {other:?}"),
        }
        match &list.commands[2] {
            OverlayCommand::Gradient(gradient) => {
                assert_eq!(gradient.rect.center, Vector2::new(50.0, 50.0));
                assert_eq!(
                    gradient.paint.kind,
                    rbx_render::gpu::OverlayGradientKind::Radial
                );
                assert_eq!(
                    gradient.paint.tile_mode,
                    rbx_render::gpu::OverlayTileMode::Mirror
                );
            }
            other => panic!("expected a gradient, got {other:?}"),
        }
        match &list.commands[4] {
            OverlayCommand::Stroke(stroke) => {
                assert_eq!(stroke.outer.center, Vector2::new(12.0, 12.0));
                assert_eq!(stroke.join, OverlayLineJoin::Miter);
            }
            other => panic!("expected a stroke, got {other:?}"),
        }
    }

    #[test]
    fn text_runs_scale_positions_sizes_and_strokes() {
        let mut overlay = overlay();
        let list = overlay.convert(&sample_draw_list(), &[], 2.0);
        match &list.commands[3] {
            OverlayCommand::Text(text) => {
                let run = &text.runs[0];
                assert_eq!(run.position, Vector2::new(10.0, 12.0));
                assert_eq!(run.width, 60.0);
                assert_eq!(run.style.size, Some(32.0));
                assert!(run.style.underline);
                assert_eq!(run.style.direction, OverlayTextDirection::LeftToRight);
                let stroke = run.style.stroke.expect("run stroke");
                assert_eq!(stroke.thickness, 4.0);
                assert_eq!(stroke.join, OverlayLineJoin::Bevel);
                assert_eq!(run.style.mark.expect("mark").transparency, 0.1);
                assert_eq!(text.pivot, Vector2::new(2.0, 4.0));
            }
            other => panic!("expected text, got {other:?}"),
        }
    }

    #[derive(Debug)]
    struct CountingResolver {
        calls: usize,
    }

    impl ImageAssetResolver for CountingResolver {
        fn resolve(&mut self, asset: &str) -> Option<ImageAsset> {
            self.calls += 1;
            (asset == "asset://pixel").then(|| ImageAsset {
                width: 1,
                height: 1,
                rgba: vec![255, 0, 0, 255],
            })
        }
    }

    #[test]
    fn unresolved_images_drop_and_resolved_images_reuse_a_handle() {
        let mut overlay =
            GuiOverlay::new(Box::new(CountingResolver { calls: 0 })).expect("overlay");
        let first = overlay.convert(&sample_draw_list(), &[Some("missing".to_owned())], 1.0);
        assert!(
            !first
                .commands
                .iter()
                .any(|command| matches!(command, OverlayCommand::Image(_)))
        );
        let second = overlay.convert(
            &sample_draw_list(),
            &[Some("asset://pixel".to_owned())],
            1.0,
        );
        let handle = second
            .commands
            .iter()
            .find_map(|command| match command {
                OverlayCommand::Image(image) => Some((image.texture, image.texture_size)),
                _ => None,
            })
            .expect("resolved image");
        assert_eq!(handle.0, ImageHandle(1));
        assert_eq!(handle.1, Vector2::new(1.0, 1.0));
        let third = overlay.convert(
            &sample_draw_list(),
            &[Some("asset://pixel".to_owned())],
            1.0,
        );
        let again = third
            .commands
            .iter()
            .find_map(|command| match command {
                OverlayCommand::Image(image) => Some(image.texture),
                _ => None,
            })
            .expect("cached image");
        assert_eq!(again, ImageHandle(1));
    }

    #[test]
    fn image_owners_follow_layout_paint_order() {
        let dom = Dom::new(PlaceClasses::default());
        let root = dom.root();
        let screen = dom.new_instance("ScreenGui").expect("screen gui");
        screen.set_parent(Some(&root)).expect("parent");
        let label = dom.new_instance("ImageLabel").expect("image label");
        label.set_parent(Some(&screen)).expect("parent");
        label
            .set_property(
                "Size",
                Variant::UDim2(rbx_math::UDim2::from_offset(100.0, 100.0)),
            )
            .expect("size");
        label
            .set_property("ImageRectSize", Variant::Vector2(Vector2::new(32.0, 32.0)))
            .expect("rect size");
        label
            .set_property(
                "Image",
                Variant::ContentId(rbx_variant::ContentId("asset://pixel".to_owned())),
            )
            .expect("image");
        let scene = crate::engine::GuiScene::from_roots(&[screen]);
        let layout = scene.layout(
            &rbx_gui::Viewport::new(Vector2::new(200.0, 200.0), rbx_gui::Insets::default()),
            &MonospaceFontMetrics::default(),
        );
        let owners = image_owners(&scene, &layout);
        assert_eq!(owners, vec![Some("asset://pixel".to_owned())]);
    }

    #[test]
    fn a_gui_frame_syncs_absolute_properties_and_builds_a_hit_tester() {
        let dom = Dom::new(PlaceClasses::default());
        let root = dom.root();
        let screen = dom.new_instance("ScreenGui").expect("screen gui");
        let starter_gui = root
            .get_service("StarterGui")
            .expect("starter gui lookup")
            .expect("starter gui service");
        screen.set_parent(Some(&starter_gui)).expect("parent");
        let frame = dom.new_instance("Frame").expect("frame");
        frame.set_parent(Some(&screen)).expect("parent");
        frame
            .set_property(
                "Size",
                Variant::UDim2(rbx_math::UDim2::from_offset(80.0, 40.0)),
            )
            .expect("size");
        let viewport =
            rbx_gui::Viewport::new(Vector2::new(200.0, 200.0), rbx_gui::Insets::default());
        let gui_frame = GuiFrame::build(
            &dom,
            &MonospaceFontMetrics::default(),
            &viewport,
            Vector2::ZERO,
        )
        .expect("gui frame");
        assert!(!gui_frame.draw_list().commands.is_empty());
        assert_eq!(
            frame.get_property("AbsoluteSize"),
            Some(Variant::Vector2(Vector2::new(80.0, 40.0)))
        );
    }

    #[test]
    #[ignore = "requires a GPU adapter; renders Frame + TextLabel through the overlay"]
    fn a_screen_gui_renders_through_the_overlay() {
        use rbx_render::gpu::{GpuOptions, open_default_device};
        use rbx_render::{Camera, FrameInput};

        let dom = Dom::new(PlaceClasses::default());
        let root = dom.root();
        let starter_gui = root
            .get_service("StarterGui")
            .expect("starter gui lookup")
            .expect("starter gui service");
        let screen = dom.new_instance("ScreenGui").expect("screen gui");
        screen.set_parent(Some(&starter_gui)).expect("parent");
        let frame = dom.new_instance("Frame").expect("frame");
        frame.set_parent(Some(&screen)).expect("parent");
        frame
            .set_property(
                "Size",
                Variant::UDim2(rbx_math::UDim2::from_offset(32.0, 32.0)),
            )
            .expect("size");
        frame
            .set_property(
                "BackgroundColor3",
                Variant::Color3(Color3::new(1.0, 0.0, 0.0)),
            )
            .expect("background");
        let label = dom.new_instance("TextLabel").expect("label");
        label.set_parent(Some(&screen)).expect("parent");
        label
            .set_property(
                "Position",
                Variant::UDim2(rbx_math::UDim2::from_offset(40.0, 40.0)),
            )
            .expect("position");
        label
            .set_property(
                "Size",
                Variant::UDim2(rbx_math::UDim2::from_offset(20.0, 20.0)),
            )
            .expect("size");
        label
            .set_property("BackgroundTransparency", Variant::Float32(1.0))
            .expect("transparency");
        label
            .set_property("Text", Variant::String("GUI".to_owned()))
            .expect("text");
        label
            .set_property("TextSize", Variant::Float32(12.0))
            .expect("text size");

        let viewport = rbx_gui::Viewport::new(Vector2::new(64.0, 64.0), rbx_gui::Insets::default());
        let gui_frame = GuiFrame::build(
            &dom,
            &MonospaceFontMetrics::default(),
            &viewport,
            Vector2::ZERO,
        )
        .expect("gui frame");
        let mut overlay = GuiOverlay::new(Box::new(NullImageResolver)).expect("overlay");
        overlay
            .prepare(
                gui_frame.draw_list(),
                &gui_frame.image_owners,
                1.0,
                Vector2::new(64.0, 64.0),
            )
            .expect("prepare");

        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("skipping: no GPU adapter");
            return;
        };
        let mut renderer = rbx_render::gpu::GpuRenderer::new(device, queue);
        overlay.upload_images(&mut renderer).expect("uploads");
        let camera = Camera {
            cframe: rbx_math::CFrame::look_at(Vector3::new(0.0, 0.0, 10.0), Vector3::ZERO),
            ..Camera::with_viewport(Vector2::new(64.0, 64.0))
        };
        let snapshot = FrameInput {
            camera: Some(camera),
            ..FrameInput::default()
        }
        .build()
        .expect("snapshot");
        let pixels = renderer
            .render_to_rgba_with_overlay(&snapshot, 64, 64, Some(overlay.submission()))
            .expect("render");
        assert_eq!(pixels.len(), 64 * 64 * 4);
        let pixel = |x: u32, y: u32| {
            let index = ((y * 64 + x) * 4) as usize;
            [
                pixels[index],
                pixels[index + 1],
                pixels[index + 2],
                pixels[index + 3],
            ]
        };
        let [red, green, _, alpha] = pixel(4, 4);
        assert!(red > 180, "the GUI frame fill is missing: {red}");
        assert!(green < 120, "the GUI frame fill is not red: {green}");
        assert_eq!(alpha, 255);
    }

    #[test]
    fn the_system_font_adapter_uses_the_renderer_metrics() {
        let Ok(metrics) = SystemFontMetrics::load() else {
            return;
        };
        let style = TextStyle {
            size: Some(20.0),
            ..TextStyle::default()
        };
        let advance = FontMetrics::advance(&metrics, "W", &style);
        assert!(advance.is_finite());
        assert!(advance >= 0.0);
    }
}
