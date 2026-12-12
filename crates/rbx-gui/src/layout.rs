//! The layout pipeline: geometry, layers, paint order, clipping and draw-list
//! generation.
//!
//! [`Gui::layout`] resolves every enabled layer into [`ResolvedObject`]
//! values in absolute logical pixels, computes paint order, and emits the
//! ordered [`DrawCommand`] list. [`GuiLayout::hit_test`] returns the reverse
//! paint-ordered hit list described by `docs/spec/gui-layout.md` section 5.2.

use std::cmp::Ordering;

use rbx_math::{Rect, UDim, UDim2, Vector2};

use crate::draw::{
    ClipCommand, ClipId, DrawCommand, DrawList, GradientDraw, ImageDraw, PlacedRun, RectDraw,
    StrokeDraw, TextDraw,
};
use crate::enums::{
    AutomaticSize, BorderStrokePosition, FillDirection, GuiKind, HorizontalAlignment,
    ItemLineAlignment, LineJoinMode, ScreenInsets, SortOrder, TableMajorAxis, UIFlexAlignment,
    VerticalAlignment, ZIndexBehavior,
};
use crate::geometry::{ClipRegion, CornerRadii, Edges, RotatedRect, StrokeGeometry};
use crate::gradient::GradientPaint;
use crate::image::ImageLayout;
use crate::node::{
    AspectRatioConstraint, Content, Corner, FlexItem, GridLayout, Gui, Layer, ListLayout, Node,
    NodeId, ObjectNode, Padding, PageLayout, SizeConstraint, TableLayout, TextSizeConstraint,
    Viewport,
};
use crate::rich_text::TextStrokeStyle;
use crate::text::{FontMetrics, TextLayout};
use crate::world::{LayerWorld, SurfacePointerHit, WorldCamera};

const EPSILON: f32 = 1e-4;

/// The class of a resolved layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LayerClass {
    /// A `ScreenGui`.
    Screen,
    /// A `SurfaceGui`.
    Surface,
    /// A `BillboardGui`.
    Billboard,
}

/// One layer collector after layout.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedLayer {
    /// The layer identity.
    pub id: NodeId,
    /// The layer class.
    pub class: LayerClass,
    /// The canvas rectangle in logical pixels.
    pub canvas: Rect,
    /// The rectangle a hit test must fall inside, if the layer clips hits.
    ///
    /// `ScreenGui` layers using the inset area clip to the content rectangle;
    /// an `IgnoreGuiInset` layer does not, so its children may be hit at
    /// negative coordinates. Surface and billboard canvases always clip.
    pub hit_clip: Option<Rect>,
    /// The billboard anchor point, if this is a billboard.
    pub anchor_point: Option<Vector2>,
    /// The billboard pixels-per-stud conversion, if this is a billboard.
    pub pixels_per_stud: Option<f32>,
    /// The world-space placement of the layer.
    pub world: LayerWorld,
    /// Node indices in paint order, back to front.
    pub paint: Vec<usize>,
    /// This layer's commands inside [`GuiLayout::draws`].
    pub draw_range: std::ops::Range<usize>,
}

/// One resolved `UIStroke` band.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedStroke {
    /// The band geometry.
    pub geometry: StrokeGeometry,
    /// Stroke colour.
    pub color: rbx_math::Color3,
    /// Stroke transparency.
    pub transparency: f32,
    /// Join style.
    pub join: LineJoinMode,
    /// Border position.
    pub position: BorderStrokePosition,
    /// Sibling stroke ordering key.
    pub z_index: i32,
    /// The resolved thickness after `StrokeSizingMode` and `UIScale`.
    pub thickness: f32,
    /// The stroke's sizing mode.
    pub sizing: crate::enums::StrokeSizingMode,
    /// Whether the stroke targets text glyphs or the border.
    pub apply_mode: crate::enums::ApplyStrokeMode,
    /// A gradient applied to the stroke.
    pub gradient: Option<GradientPaint>,
}

/// One `GuiObject` after layout.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedObject {
    /// The node identity.
    pub id: NodeId,
    /// The layer index in [`GuiLayout::layers`].
    pub layer: usize,
    /// The parent node index, if any.
    pub parent: Option<usize>,
    /// The class.
    pub kind: GuiKind,
    /// Whether the object is painted and hit-tested.
    pub visible: bool,
    /// Whether descendants clip to this object.
    pub clips_descendants: bool,
    /// The flattened alpha inherited from this object and its `CanvasGroup`
    /// ancestors (`GroupTransparency` composed down the subtree).
    pub group_transparency: f32,
    /// The class's `ZIndex`.
    pub z_index: i32,
    /// The class's `LayoutOrder`.
    pub layout_order: i32,
    /// The unrotated top-left in layer space.
    pub absolute_position: Vector2,
    /// The unrotated size after scale, automatic size, layout and constraints.
    pub absolute_size: Vector2,
    /// The product of this object's `UIScale` children.
    pub scale: f32,
    /// The sum of this object's and its ancestors' rotations.
    pub absolute_rotation: f32,
    /// The centre of the rendered (rotated) quad after ancestor rotations.
    pub render_center: Vector2,
    /// The content rectangle origin after padding, scrolling and layout.
    pub content_origin: Vector2,
    /// The content rectangle size after padding and scrolling gutters.
    pub content_size: Vector2,
    /// The resolved `UIPadding`.
    pub padding: Edges,
    /// The `AbsoluteContentSize` reported by an attached layout, or zero.
    pub layout_content_size: Vector2,
    /// `UIGridLayout.AbsoluteCellSize`.
    pub grid_cell_size: Option<Vector2>,
    /// `UIGridLayout.AbsoluteCellCount`.
    pub grid_cell_count: Option<(u32, u32)>,
    /// `ScrollingFrame.AbsoluteCanvasSize`.
    pub canvas_size: Option<Vector2>,
    /// `ScrollingFrame.AbsoluteWindowSize`.
    pub window_size: Option<Vector2>,
    /// The clamped `ScrollingFrame.CanvasPosition`.
    pub canvas_position: Option<Vector2>,
    /// The page index when a `UIPageLayout` positions this object.
    pub page_index: Option<usize>,
    /// Whether this object is the current page.
    pub page_current: bool,
    /// The measured text, for text objects.
    pub text: Option<TextLayout>,
    /// The mapped image placements, for image objects.
    pub image: Option<ImageLayout>,
    /// The resolved rounded corners, when a `UICorner` is attached.
    pub corner: Option<CornerRadii>,
    /// The background fill, when the class draws one.
    pub background: Option<crate::node::Background>,
    /// The border, when the class draws one.
    pub border: Option<crate::node::Border>,
    /// The UIGradient applied to this object's own fill.
    pub gradient: Option<GradientPaint>,
    /// The image colour multiplier.
    pub image_color: rbx_math::Color3,
    /// The image transparency.
    pub image_transparency: f32,
    /// The image texture sampling mode.
    pub image_resample: crate::enums::ResampleMode,
    /// Enabled `UIStroke` bands.
    pub strokes: Vec<ResolvedStroke>,
    /// Enabled `UIShadow` silhouettes, paint-order sorted.
    pub shadows: Vec<ResolvedShadow>,
    /// The clip region applied to this object's own drawing and hit area.
    pub clip: ClipId,
    /// Resolved child node indices in insertion order.
    pub children: Vec<usize>,
}

/// One enabled `UIShadow`, with its `UDim` values resolved to pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedShadow {
    /// Shadow colour.
    pub color: rbx_math::Color3,
    /// Shadow transparency at the silhouette's core.
    pub transparency: f32,
    /// Blur radius in pixels.
    pub blur: f32,
    /// Per-axis spread inset in pixels (negative values shrink).
    pub spread: Vector2,
    /// Offset in pixels.
    pub offset: Vector2,
    /// Paint-order key.
    pub z_index: i32,
}

impl ResolvedObject {
    /// The unrotated absolute rectangle.
    pub fn rect(&self) -> Rect {
        Rect::new(
            self.absolute_position,
            self.absolute_position + self.absolute_size,
        )
    }

    /// The rendered rectangle, including rotation about its centre.
    pub fn quad(&self) -> RotatedRect {
        RotatedRect {
            center: self.render_center,
            half_size: Vector2::new(self.absolute_size.x * 0.5, self.absolute_size.y * 0.5),
            rotation: self.absolute_rotation,
        }
    }

    /// The rendered axis-aligned bounding box.
    pub fn rendered_bounds(&self) -> Rect {
        self.quad().aabb()
    }

    /// Whether the point is inside this object's own rendered shape.
    ///
    /// Rounded corners apply; `ScrollingFrame` ignores its corners and uses
    /// its rectangular window. Ancestor clips are not checked here; use
    /// [`GuiLayout::hit_test`].
    pub fn contains(&self, point: Vector2) -> bool {
        let quad = self.quad();
        if !quad.contains(point) {
            return false;
        }
        if self.kind == GuiKind::ScrollingFrame {
            return true;
        }
        match self.corner {
            Some(corner) if !corner.is_zero() => {
                corner.contains(quad.to_local(point), self.absolute_size)
            }
            _ => true,
        }
    }
}

/// The result of a layout pass.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GuiLayout {
    /// Layers in paint order, back to front.
    pub layers: Vec<ResolvedLayer>,
    /// Every resolved `GuiObject`.
    pub nodes: Vec<ResolvedObject>,
    /// Clip regions referenced by [`DrawCommand::Clip`].
    pub clips: Vec<ClipRegion>,
    /// The flat draw list.
    pub draws: Vec<DrawCommand>,
    /// Node indices in global paint order, back to front.
    pub paint_order: Vec<usize>,
}

impl GuiLayout {
    /// Finds a node by its identity.
    pub fn node(&self, id: NodeId) -> Option<&ResolvedObject> {
        self.nodes.iter().find(|node| node.id == id)
    }

    /// The ordered screen-space hit list for a point, front-most first.
    ///
    /// World-space layers (`SurfaceGui`, `BillboardGui`) are excluded because
    /// their canvas is not in screen space; use [`Self::hit_test_with_world`]
    /// to include them.
    pub fn hit_test(&self, point: Vector2) -> Vec<&ResolvedObject> {
        let mut hits = Vec::new();
        for &index in self.paint_order.iter().rev() {
            let node = &self.nodes[index];
            if self.layers[node.layer].class != LayerClass::Screen {
                continue;
            }
            if !node.visible || !rect_contains(self.layers[node.layer].canvas, point) {
                continue;
            }
            if !node.contains(point) {
                continue;
            }
            if !self.clips[node.clip.0].contains(point) {
                continue;
            }
            hits.push(node);
        }
        hits
    }

    /// The ordered hit identities for a screen-space point, front-most first.
    pub fn hit_ids(&self, point: Vector2) -> Vec<NodeId> {
        self.hit_test(point)
            .into_iter()
            .map(|node| node.id)
            .collect()
    }

    /// The ordered hit list for a point, including world-space layers.
    ///
    /// Screen layers are in front of every world canvas because the overlay is
    /// composited after the scene. World layers follow, nearest canvas first,
    /// and each layer's objects in reverse paint order. `camera` projects the
    /// billboard rectangles and casts the surface ray.
    pub fn hit_test_with_world(&self, camera: WorldCamera, point: Vector2) -> Vec<&ResolvedObject> {
        let mut hits = self.hit_test(point);
        let mut world = self.world_layer_hits(camera, point);
        world.sort_by(|left, right| {
            left.depth
                .total_cmp(&right.depth)
                .then_with(|| left.layer.cmp(&right.layer))
        });
        for hit in world {
            hits.extend(self.hit_test_layer(hit.layer, hit.point));
        }
        hits
    }

    /// The ordered hit identities for a point, including world-space layers.
    pub fn hit_ids_with_world(&self, camera: WorldCamera, point: Vector2) -> Vec<NodeId> {
        self.hit_test_with_world(camera, point)
            .into_iter()
            .map(|node| node.id)
            .collect()
    }

    /// The ordered hit list for a point inside one layer's canvas.
    pub fn hit_test_layer(&self, layer: usize, point: Vector2) -> Vec<&ResolvedObject> {
        let Some(resolved) = self.layers.get(layer) else {
            return Vec::new();
        };
        if !rect_contains(resolved.canvas, point) {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for &index in resolved.paint.iter().rev() {
            let node = &self.nodes[index];
            if !node.visible || !node.contains(point) {
                continue;
            }
            if !self.clips[node.clip.0].contains(point) {
                continue;
            }
            hits.push(node);
        }
        hits
    }

    /// The world layers under a screen point.
    ///
    /// A `SurfaceGui` candidate comes from its face raycast and a
    /// `BillboardGui` candidate from its projected rectangle. Only layers with
    /// `Active` participate; `MaxDistance` gates both. The result is
    /// unsorted and excludes screen layers.
    pub fn world_layer_hits(&self, camera: WorldCamera, point: Vector2) -> Vec<SurfacePointerHit> {
        let ray = camera.ray(point);
        let mut hits = Vec::new();
        for (index, layer) in self.layers.iter().enumerate() {
            match layer.world {
                LayerWorld::Screen => {}
                LayerWorld::Surface(placement) => {
                    if !placement.active {
                        continue;
                    }
                    if let Some(hit) = placement.ray_hit(ray) {
                        hits.push(SurfacePointerHit {
                            layer: index,
                            point: hit.canvas,
                            depth: hit.depth,
                        });
                    }
                }
                LayerWorld::Billboard(placement) => {
                    if !placement.active {
                        continue;
                    }
                    if let Some(canvas) = placement.screen_to_canvas(camera, point) {
                        hits.push(SurfacePointerHit {
                            layer: index,
                            point: canvas,
                            depth: placement.distance_to(camera),
                        });
                    }
                }
            }
        }
        hits
    }

    /// One layer's commands.
    pub fn layer_draw_list(&self, layer: usize) -> Option<DrawList> {
        let resolved = self.layers.get(layer)?;
        Some(DrawList {
            commands: self.draws[resolved.draw_range.clone()].to_vec(),
            clips: self.clips.clone(),
        })
    }

    /// The screen layers' commands, in paint order.
    ///
    /// Commands appended after layout, such as the gamepad selection outline,
    /// follow the layers and are included.
    pub fn screen_draw_list(&self) -> DrawList {
        let mut commands = Vec::new();
        for layer in &self.layers {
            if layer.class == LayerClass::Screen {
                commands.extend_from_slice(&self.draws[layer.draw_range.clone()]);
            }
        }
        let end = self
            .layers
            .iter()
            .map(|layer| layer.draw_range.end)
            .max()
            .unwrap_or(0)
            .min(self.draws.len());
        commands.extend_from_slice(&self.draws[end..]);
        DrawList {
            commands,
            clips: self.clips.clone(),
        }
    }

    /// The flat draw list.
    pub fn draw_list(&self) -> DrawList {
        DrawList {
            commands: self.draws.clone(),
            clips: self.clips.clone(),
        }
    }
}

impl Gui {
    /// Resolves every enabled layer against a viewport.
    pub fn layout(&self, viewport: &Viewport, font: &dyn FontMetrics) -> GuiLayout {
        let mut builder = Builder {
            gui: self,
            viewport,
            font,
            nodes: Vec::new(),
            clips: vec![ClipRegion::default()],
            layers: Vec::new(),
        };
        builder.run();
        builder.finish()
    }
}

#[derive(Debug, Clone, Copy)]
struct Slot {
    origin: Vector2,
    size: Option<Vector2>,
    page: Option<(usize, bool)>,
}

impl Slot {
    fn positioned(origin: Vector2) -> Self {
        Self {
            origin,
            size: None,
            page: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Placement {
    /// The parent's content size: `Position` and `Size` scale components
    /// resolve against this, so `UIPadding` insets both the origin and the
    /// space a child may occupy.
    base_size: Vector2,
    origin_base: Vector2,
    content_size: Vector2,
    rotation: f32,
    clip: ClipId,
    slot: Option<Slot>,
    parent_render_center: Vector2,
    parent_layout_center: Vector2,
    /// Total `CanvasPosition` of the scrolling ancestors above this object.
    ///
    /// A clipping rectangle inside a scrolling canvas is expressed in canvas
    /// coordinates so it moves with the content, while the scrolling frame's
    /// window already clips to the viewport. Adding this offset back to the
    /// object's rendered position recovers that canvas-space rectangle.
    canvas_offset: Vector2,
}

#[derive(Debug, Clone, Copy)]
struct ItemInput<'a> {
    node: &'a ObjectNode,
    natural: Vector2,
}

#[derive(Debug, Clone, Default)]
struct LayoutRun {
    content_size: Vector2,
    cell_size: Option<Vector2>,
    cell_count: Option<(u32, u32)>,
    slots: Vec<(usize, Slot)>,
}

struct Builder<'a> {
    gui: &'a Gui,
    viewport: &'a Viewport,
    font: &'a dyn FontMetrics,
    nodes: Vec<ResolvedObject>,
    clips: Vec<ClipRegion>,
    layers: Vec<ResolvedLayer>,
}

impl<'a> Builder<'a> {
    fn run(&mut self) {
        let order = self.layer_order();
        for layer_index in order {
            let class = match &self.gui.layers[layer_index] {
                Layer::Screen(_) => LayerClass::Screen,
                Layer::Surface(_) => LayerClass::Surface,
                Layer::Billboard(_) => LayerClass::Billboard,
            };
            let (id, canvas, anchor_point, pixels_per_stud) = self.layer_geometry(layer_index);
            let hit_clip = match &self.gui.layers[layer_index] {
                Layer::Screen(layer) => {
                    if layer.ignore_gui_inset || layer.screen_insets == ScreenInsets::None {
                        None
                    } else {
                        Some(canvas)
                    }
                }
                Layer::Surface(_) | Layer::Billboard(_) => Some(canvas),
            };
            let world = self.layer_world(layer_index);
            let mut resolved_layer = ResolvedLayer {
                id,
                class,
                canvas,
                hit_clip,
                anchor_point,
                pixels_per_stud,
                world,
                paint: Vec::new(),
                draw_range: 0..0,
            };
            let layer_slot = self.layers.len();
            let behavior = self.z_index_behavior(layer_index);
            let mut layer_clip = ClipId(0);
            if class != LayerClass::Screen && self.layer_clips_descendants(layer_index) {
                layer_clip = self.push_clip(ClipId(0), Some(RotatedRect::new(canvas, 0.0)));
            }
            let placement = Placement {
                base_size: rect_size(canvas),
                origin_base: canvas.min(),
                content_size: rect_size(canvas),
                rotation: 0.0,
                clip: layer_clip,
                slot: None,
                parent_render_center: (canvas.min() + canvas.max()) * 0.5,
                parent_layout_center: (canvas.min() + canvas.max()) * 0.5,
                canvas_offset: Vector2::ZERO,
            };
            let mut roots = Vec::new();
            for node in self.gui.layers[layer_index].children() {
                if let Node::Object(object) = node {
                    // Invisible objects are resolved too: their
                    // `AbsolutePosition`/`AbsoluteSize` stay observable even
                    // though layout items, paint order and hit testing ignore
                    // them.
                    roots.push(self.resolve_object(object, layer_slot, None, placement, false));
                }
            }
            resolved_layer.paint = self.paint_for_layer(behavior, layer_slot, &roots);
            self.layers.push(resolved_layer);
        }
    }

    fn layer_order(&self) -> Vec<usize> {
        let mut indices: Vec<usize> = self
            .gui
            .layers
            .iter()
            .enumerate()
            .filter(|(_, layer)| layer.enabled())
            .map(|(index, _)| index)
            .collect();
        indices.sort_by_key(|&index| match &self.gui.layers[index] {
            Layer::Screen(layer) => (1, layer.paint_layer, layer.display_order, 0, index),
            Layer::Surface(_) => (0, 0, 0, 0, index),
            Layer::Billboard(layer) => (
                0,
                0,
                layer.z_offset as i32,
                i32::from(layer.always_on_top),
                index,
            ),
        });
        indices
    }

    fn layer_geometry(&self, layer_index: usize) -> (NodeId, Rect, Option<Vector2>, Option<f32>) {
        match &self.gui.layers[layer_index] {
            Layer::Screen(layer) => (layer.id, self.viewport.screen_rect(layer), None, None),
            Layer::Surface(layer) => {
                let size = layer.canvas_size();
                (layer.id, Rect::new(Vector2::ZERO, size), None, None)
            }
            Layer::Billboard(layer) => (
                layer.id,
                Rect::new(Vector2::ZERO, layer.canvas_size()),
                Some(layer.anchor_point()),
                Some(layer.pixels_per_stud),
            ),
        }
    }

    fn layer_world(&self, layer_index: usize) -> LayerWorld {
        match &self.gui.layers[layer_index] {
            Layer::Screen(_) => LayerWorld::Screen,
            Layer::Surface(layer) => LayerWorld::Surface(layer.placement()),
            Layer::Billboard(layer) => LayerWorld::Billboard(layer.placement()),
        }
    }

    fn paint_for_layer(
        &self,
        behavior: ZIndexBehavior,
        layer: usize,
        roots: &[usize],
    ) -> Vec<usize> {
        match behavior {
            ZIndexBehavior::Sibling => {
                let mut paint = Vec::new();
                for &root in roots {
                    self.paint_sibling(root, &mut paint);
                }
                paint
            }
            ZIndexBehavior::Global => {
                let start = roots.first().copied().unwrap_or(self.nodes.len());
                let mut paint: Vec<usize> = (start..self.nodes.len())
                    .filter(|&index| self.nodes[index].layer == layer && self.nodes[index].visible)
                    .collect();
                paint.sort_by_key(|&index| self.nodes[index].z_index);
                paint
            }
        }
    }

    fn z_index_behavior(&self, layer: usize) -> ZIndexBehavior {
        match &self.gui.layers[layer] {
            Layer::Screen(screen) => screen.z_index_behavior,
            Layer::Surface(_) | Layer::Billboard(_) => ZIndexBehavior::Sibling,
        }
    }

    fn paint_sibling(&self, index: usize, paint: &mut Vec<usize>) {
        // An invisible object removes its whole subtree from paint order, but
        // the subtree is still resolved for script-visible absolute values.
        if !self.nodes[index].visible {
            return;
        }
        paint.push(index);
        let mut children = self.nodes[index].children.clone();
        children.sort_by_key(|&child| self.nodes[child].z_index);
        for child in children {
            self.paint_sibling(child, paint);
        }
    }

    fn resolve_object(
        &mut self,
        node: &'a ObjectNode,
        layer: usize,
        parent: Option<usize>,
        placement: Placement,
        skip_children: bool,
    ) -> usize {
        let scale = scale_product(node);
        let base = resolve_udim2(node.size, placement.base_size);
        let mut unscaled = base;
        if node.automatic_size != AutomaticSize::None {
            let tentative = Vector2::new(base.x * scale, base.y * scale);
            let extent = self.measure_content(node, tentative, placement.content_size);
            let pads = padding_edges(node, tentative);
            if node.automatic_size.has_x() {
                unscaled.x = base
                    .x
                    .max(((extent.x + pads.horizontal()) / safe_scale(scale)).ceil());
            }
            if node.automatic_size.has_y() {
                unscaled.y = base
                    .y
                    .max(((extent.y + pads.vertical()) / safe_scale(scale)).ceil());
            }
        }
        if let Some(size) = placement.slot.and_then(|slot| slot.size) {
            unscaled = size;
        }
        let mut constrained = unscaled;
        if let Some(constraint) = size_constraint(node) {
            constrained = constraint.clamp(constrained);
        }
        if let Some(aspect) = aspect_constraint(node) {
            constrained = fit_aspect(constrained, placement.content_size, aspect);
        }
        let absolute_size = Vector2::new(
            (constrained.x * scale).max(0.0),
            (constrained.y * scale).max(0.0),
        );
        let absolute_position = match placement.slot {
            Some(slot) => slot.origin,
            None => {
                placement.origin_base + resolve_udim2(node.position, placement.base_size)
                    - Vector2::new(
                        node.anchor_point.x * absolute_size.x,
                        node.anchor_point.y * absolute_size.y,
                    )
            }
        };
        let absolute_rotation = placement.rotation + node.rotation;
        let layout_center = absolute_position + absolute_size * 0.5;
        let render_center = placement.parent_render_center
            + rotate_vector(
                layout_center - placement.parent_layout_center,
                placement.rotation,
            );
        let padding = padding_edges(node, absolute_size);
        let mut content_origin = absolute_position + Vector2::new(padding.left, padding.top);
        let mut content_size = Vector2::new(
            (absolute_size.x - padding.horizontal()).max(0.0),
            (absolute_size.y - padding.vertical()).max(0.0),
        );
        let mut canvas_size = None;
        let mut window_size = None;
        let mut canvas_position = None;
        let scrolling = matches!(&node.content, Content::Scrolling(_));
        let clip_offset = if scrolling {
            Vector2::ZERO
        } else {
            placement.canvas_offset
        };
        let mut child_clip = self.push_clip(
            placement.clip,
            node.clips_descendants.then(|| {
                rotated_quad(
                    Rect::new(
                        absolute_position + clip_offset,
                        absolute_position + absolute_size + clip_offset,
                    ),
                    layout_center + clip_offset,
                    render_center + clip_offset,
                    absolute_rotation,
                )
            }),
        );
        if let Content::Scrolling(scrolling) = &node.content {
            let (window, canvas, position) =
                self.scrolling_geometry(node, scrolling, absolute_size);
            content_origin = absolute_position - position + Vector2::new(padding.left, padding.top);
            content_size = Vector2::new(
                (window.x - padding.horizontal()).max(0.0),
                (window.y - padding.vertical()).max(0.0),
            );
            child_clip = self.push_clip(
                placement.clip,
                Some(rotated_quad(
                    Rect::new(absolute_position, absolute_position + window),
                    layout_center,
                    render_center,
                    absolute_rotation,
                )),
            );
            if node.clips_descendants {
                child_clip = self.push_clip(
                    child_clip,
                    Some(rotated_quad(
                        Rect::new(absolute_position, absolute_position + absolute_size),
                        layout_center,
                        render_center,
                        absolute_rotation,
                    )),
                );
            }
            canvas_size = Some(canvas);
            window_size = Some(window);
            canvas_position = Some(position);
        }

        let index = self.nodes.len();
        self.nodes.push(ResolvedObject {
            id: node.id,
            layer,
            parent,
            kind: node.kind,
            visible: node.visible && parent.is_none_or(|parent| self.nodes[parent].visible),
            clips_descendants: node.clips_descendants,
            group_transparency: {
                let inherited = parent.map_or(0.0, |parent| self.nodes[parent].group_transparency);
                let own = node.group_transparency.unwrap_or(0.0).clamp(0.0, 1.0);
                1.0 - (1.0 - inherited) * (1.0 - own)
            },
            z_index: node.z_index,
            layout_order: node.layout_order,
            absolute_position,
            absolute_size,
            scale,
            absolute_rotation,
            render_center,
            content_origin,
            content_size,
            padding,
            layout_content_size: Vector2::ZERO,
            grid_cell_size: None,
            grid_cell_count: None,
            canvas_size,
            window_size,
            canvas_position,
            page_index: placement.slot.and_then(|slot| slot.page).map(|page| page.0),
            page_current: placement
                .slot
                .and_then(|slot| slot.page)
                .is_some_and(|page| page.1),
            text: None,
            image: None,
            corner: None,
            background: node.background,
            border: node.border,
            gradient: None,
            image_color: rbx_math::Color3::new(1.0, 1.0, 1.0),
            image_transparency: 0.0,
            image_resample: crate::enums::ResampleMode::Default,
            strokes: Vec::new(),
            shadows: Vec::new(),
            clip: placement.clip,
            children: Vec::new(),
        });

        if !skip_children {
            let layout = child_layout(node);
            let mut child_indices = Vec::new();
            if let Some(LayoutRef::Table(table)) = &layout {
                child_indices = self.resolve_table_children(
                    node,
                    table,
                    TableContext {
                        layer,
                        parent: index,
                        abs_size: absolute_size,
                        content_size,
                        origin: content_origin,
                        rotation: absolute_rotation,
                        clip: child_clip,
                        layout_center,
                        render_center,
                    },
                );
            } else {
                // Only visible siblings are layout items, but every object
                // child is resolved: a hidden subtree still has observable
                // absolute geometry, it is just not laid out or painted.
                let mut run = LayoutRun::default();
                let mut slot_for_position: Vec<Option<Slot>> = vec![None; node.children.len()];
                if let Some(layout) = &layout {
                    let mut items = Vec::new();
                    let mut item_positions = Vec::new();
                    for (position, child) in node.children.iter().enumerate() {
                        if let Node::Object(object) = child
                            && object.visible
                        {
                            let natural = self.natural_abs(object, content_size);
                            items.push(ItemInput {
                                node: object,
                                natural,
                            });
                            item_positions.push(position);
                        }
                    }
                    run = self.run_layout(
                        layout,
                        content_origin,
                        content_size,
                        absolute_size,
                        &items,
                        false,
                    );
                    for (item, slot) in run.slots.iter() {
                        slot_for_position[item_positions[*item]] = Some(*slot);
                    }
                }
                for (position, child) in node.children.iter().enumerate() {
                    let Node::Object(object) = child else {
                        continue;
                    };
                    let child_placement = Placement {
                        // A child's scale components resolve against the padded
                        // content rectangle, so a full-size child stays inside
                        // its parent's padding.
                        base_size: content_size,
                        origin_base: content_origin,
                        content_size,
                        rotation: absolute_rotation,
                        clip: child_clip,
                        slot: slot_for_position[position],
                        parent_render_center: render_center,
                        parent_layout_center: layout_center,
                        canvas_offset: canvas_position.unwrap_or(Vector2::ZERO),
                    };
                    child_indices.push(self.resolve_object(
                        object,
                        layer,
                        Some(index),
                        child_placement,
                        false,
                    ));
                }
                let node = &mut self.nodes[index];
                node.layout_content_size = run.content_size;
                node.grid_cell_size = run.cell_size;
                node.grid_cell_count = run.cell_count;
            }
            self.nodes[index].children = child_indices;
        }

        self.finish_object(node, index);
        index
    }

    fn finish_object(&mut self, node: &'a ObjectNode, index: usize) {
        // Text shaping, image placement and stroke geometry are paint data.
        // An invisible object (including one under an invisible ancestor)
        // never paints, so only its geometry above needs resolving. This
        // keeps AbsolutePosition/AbsoluteSize observable without shaping the
        // hidden UI pages' text every frame.
        if !self.nodes[index].visible {
            return;
        }
        let absolute_size = self.nodes[index].absolute_size;
        let scale = self.nodes[index].scale;
        let content_size = self.nodes[index].content_size;
        let absolute_rotation = self.nodes[index].absolute_rotation;
        let centre = self.nodes[index].render_center;
        let mut text = None;
        let mut image = None;
        let mut image_color = rbx_math::Color3::new(1.0, 1.0, 1.0);
        let mut image_transparency = 0.0;
        let mut image_resample = crate::enums::ResampleMode::Default;
        if let Content::Text(props) = &node.content {
            let constraint = text_size_constraint(node);
            let layout = TextLayout::compute_scaled(
                props,
                content_size,
                constraint,
                false,
                scale,
                self.font,
            );
            text = Some(layout);
        } else if let Content::Image(props) = &node.content {
            image = Some(ImageLayout::compute(props, absolute_size));
            image_color = props.color;
            image_transparency = props.transparency;
            image_resample = props.resample;
        }
        let corner = corner_node(node).map(|corner| {
            let shorter = absolute_size.x.min(absolute_size.y);
            let radius = |value: UDim| {
                (value.scale * shorter + value.offset as f32).clamp(0.0, shorter * 0.5)
            };
            CornerRadii::new(
                radius(corner.top_left),
                radius(corner.top_right),
                radius(corner.bottom_right),
                radius(corner.bottom_left),
                absolute_size,
            )
        });
        let mut strokes = Vec::new();
        for child in &node.children {
            if let Node::Stroke(stroke) = child {
                if !stroke.enabled {
                    continue;
                }
                let thickness = match stroke.sizing_mode {
                    crate::enums::StrokeSizingMode::ScaledSize => {
                        stroke.thickness * absolute_size.x.min(absolute_size.y)
                    }
                    crate::enums::StrokeSizingMode::FixedSize => stroke.thickness * scale,
                };
                let border_offset =
                    resolve_udim(stroke.border_offset, absolute_size.x.min(absolute_size.y));
                strokes.push(ResolvedStroke {
                    geometry: StrokeGeometry::new(
                        centre,
                        absolute_size,
                        absolute_rotation,
                        thickness,
                        stroke.border_position,
                        border_offset,
                    ),
                    color: stroke.color,
                    transparency: stroke.transparency,
                    join: stroke.line_join,
                    position: stroke.border_position,
                    z_index: stroke.z_index,
                    thickness,
                    sizing: stroke.sizing_mode,
                    apply_mode: stroke.apply_mode,
                    gradient: stroke
                        .gradient
                        .as_ref()
                        .filter(|gradient| gradient.enabled)
                        .map(GradientPaint::from),
                });
            }
        }
        strokes.sort_by_key(|stroke| stroke.z_index);
        let mut shadows: Vec<ResolvedShadow> = node
            .children
            .iter()
            .filter_map(|child| match child {
                Node::Shadow(shadow) if shadow.enabled && shadow.transparency < 1.0 => {
                    let shorter = absolute_size.x.min(absolute_size.y);
                    Some(ResolvedShadow {
                        color: shadow.color,
                        transparency: shadow.transparency,
                        blur: resolve_udim(shadow.blur, shorter),
                        spread: resolve_udim2(shadow.spread, absolute_size),
                        offset: resolve_udim2(shadow.offset, absolute_size),
                        z_index: shadow.z_index,
                    })
                }
                _ => None,
            })
            .collect();
        shadows.sort_by_key(|shadow| shadow.z_index);
        let node_ref = &mut self.nodes[index];
        node_ref.text = text;
        node_ref.image = image;
        node_ref.corner = corner;
        node_ref.gradient = (!matches!(node.kind, GuiKind::ScrollingFrame | GuiKind::TextBox))
            .then(|| node_gradient(node))
            .flatten();
        node_ref.image_color = image_color;
        node_ref.image_transparency = image_transparency;
        node_ref.image_resample = image_resample;
        node_ref.strokes = strokes;
        node_ref.shadows = shadows;
    }

    /// Emits the layered rounded rects that approximate a `UIShadow`.
    fn shadow_draws(&self, node: &ResolvedObject, commands: &mut Vec<DrawCommand>) {
        if node.shadows.is_empty() {
            return;
        }
        let base_corner = node.corner.unwrap_or_default();
        for shadow in &node.shadows {
            let spread = shadow.spread;
            let mut min = node.rect().min() + spread + shadow.offset;
            let mut max = node.rect().max() - spread + shadow.offset;
            if max.x <= min.x || max.y <= min.y {
                continue;
            }
            let _ = (&mut min, &mut max);
            let rect = Rect::new(min, max);
            let blur = shadow.blur.max(0.0);
            let _ = &rect;
            const LAYERS: usize = 8;
            let alpha = 1.0 - shadow.transparency.clamp(0.0, 1.0);
            let per_layer = 1.0 - (1.0 - alpha).powf(1.0 / LAYERS as f32);
            for layer in (0..LAYERS).rev() {
                let t = layer as f32 / (LAYERS - 1) as f32;
                let grow = blur * t;
                let layer_rect = Rect::new(
                    rect.min() - Vector2::new(grow, grow),
                    rect.max() + Vector2::new(grow, grow),
                );
                if layer_rect.width() <= 0.0 || layer_rect.height() <= 0.0 {
                    continue;
                }
                let radii = CornerRadii::new(
                    base_corner.top_left + grow,
                    base_corner.top_right + grow,
                    base_corner.bottom_right + grow,
                    base_corner.bottom_left + grow,
                    Vector2::new(layer_rect.width(), layer_rect.height()),
                );
                commands.push(DrawCommand::Rect(RectDraw {
                    rect: RotatedRect::axis_aligned(layer_rect),
                    color: shadow.color,
                    transparency: 1.0 - per_layer,
                    corner: radii,
                    z_index: shadow.z_index,
                }));
            }
        }
    }
}

/// Composes a draw's own transparency with a flattened group alpha.
fn compose_alpha(transparency: f32, group: f32) -> f32 {
    if group <= 0.0 {
        return transparency;
    }
    1.0 - (1.0 - transparency.clamp(0.0, 1.0)) * (1.0 - group)
}

// Second half of the layout engine: measurement, layouts, tables, drawing.

impl<'a> Builder<'a> {
    fn layer_clips_descendants(&self, layer: usize) -> bool {
        match &self.gui.layers[layer] {
            Layer::Screen(_) => false,
            Layer::Surface(surface) => surface.clips_descendants,
            Layer::Billboard(billboard) => billboard.clips_descendants,
        }
    }

    fn push_clip(&mut self, base: ClipId, shape: Option<RotatedRect>) -> ClipId {
        match shape {
            None => base,
            Some(shape) => {
                let mut region = self.clips[base.0].clone();
                region.shapes.push(shape);
                let id = ClipId(self.clips.len());
                self.clips.push(region);
                id
            }
        }
    }

    fn scrolling_geometry(
        &self,
        node: &ObjectNode,
        scrolling: &crate::node::ScrollingProps,
        absolute_size: Vector2,
    ) -> (Vector2, Vector2, Vector2) {
        let thickness = scrolling.scroll_bar_thickness.max(0.0);
        let mut window = absolute_size;
        if scrolling.vertical_scroll_bar_inset == crate::enums::ScrollBarInset::Always {
            window.x = (window.x - thickness).max(0.0);
        }
        if scrolling.horizontal_scroll_bar_inset == crate::enums::ScrollBarInset::Always {
            window.y = (window.y - thickness).max(0.0);
        }
        let base_canvas = resolve_udim2(scrolling.canvas_size, absolute_size);
        let mut canvas = base_canvas;
        if scrolling.automatic_canvas_size != AutomaticSize::None {
            let pads = padding_edges(node, absolute_size);
            let content_size = Vector2::new(
                (absolute_size.x - pads.horizontal()).max(0.0),
                (absolute_size.y - pads.vertical()).max(0.0),
            );
            let extent = self.measure_canvas_content(node, absolute_size, content_size);
            if scrolling.automatic_canvas_size.has_x() {
                canvas.x = base_canvas.x.max(extent.x + pads.horizontal());
            }
            if scrolling.automatic_canvas_size.has_y() {
                canvas.y = base_canvas.y.max(extent.y + pads.vertical());
            }
        }
        let vertical_bar = scrolling.scrolling_enabled
            && scrolling.scrolling_direction.has_y()
            && canvas.y > window.y + EPSILON;
        let horizontal_bar = scrolling.scrolling_enabled
            && scrolling.scrolling_direction.has_x()
            && canvas.x > window.x + EPSILON;
        if vertical_bar
            && scrolling.vertical_scroll_bar_inset == crate::enums::ScrollBarInset::ScrollBar
        {
            window.x = (window.x - thickness).max(0.0);
        }
        if horizontal_bar
            && scrolling.horizontal_scroll_bar_inset == crate::enums::ScrollBarInset::ScrollBar
        {
            window.y = (window.y - thickness).max(0.0);
        }
        let position = Vector2::new(
            scrolling
                .canvas_position
                .x
                .clamp(0.0, (canvas.x - window.x).max(0.0)),
            scrolling
                .canvas_position
                .y
                .clamp(0.0, (canvas.y - window.y).max(0.0)),
        );
        (window, canvas, position)
    }

    fn measure_content(
        &self,
        node: &ObjectNode,
        absolute_size: Vector2,
        parent_content_size: Vector2,
    ) -> Vector2 {
        // An automatic-sized container starts from a zero tentative size.
        // Its scale-sized children then resolve to zero, so a wrapped label
        // would collapse to its padding. Offer the enclosing content width
        // instead; that is the space the container will occupy once its
        // automatic size settles.
        let available_size =
            if node.automatic_size.has_x() && absolute_size.x == 0.0 && parent_content_size.x > 0.0
            {
                Vector2::new(parent_content_size.x, absolute_size.y)
            } else {
                absolute_size
            };
        let pads = padding_edges(node, available_size);
        let content_size = Vector2::new(
            (available_size.x - pads.horizontal()).max(0.0),
            (available_size.y - pads.vertical()).max(0.0),
        );
        match &node.content {
            Content::Text(props) => {
                // An automatically sized, unwrapped label takes its natural
                // glyph width; measuring it in a zero-width box would wrap or
                // truncate every line to nothing. A wrapped label measures
                // inside the width its parent offers.
                let mut measure_size = content_size;
                if node.automatic_size.has_x() {
                    measure_size.x = if props.wrapped {
                        // Wrapped text wraps inside the width its parent
                        // offers. With no parent bound available (an
                        // automatic-sized ancestor still at its tentative
                        // size), measure the natural line instead of wrapping
                        // every character into a one-column box.
                        if parent_content_size.x > 0.0 {
                            parent_content_size.x
                        } else {
                            1.0e6
                        }
                    } else {
                        1.0e6
                    };
                }
                TextLayout::compute_scaled(
                    props,
                    measure_size,
                    text_size_constraint(node),
                    node.automatic_size.has_y(),
                    scale_product(node),
                    self.font,
                )
                .text_bounds
            }
            Content::Image(props) => {
                let source = props.source_rect();
                let scale = scale_product(node);
                let image = Vector2::new(source.width() * scale, source.height() * scale);
                if node.automatic_size == AutomaticSize::None {
                    image
                } else {
                    // An image's automatic size is driven by its children (the
                    // settings menu sizes ImageButtons this way); the image
                    // source is the floor so an icon-only label still has a
                    // size.
                    let children = self.measure_children(
                        node,
                        available_size,
                        content_size,
                        parent_content_size,
                    );
                    Vector2::new(children.x.max(image.x), children.y.max(image.y))
                }
            }
            Content::Scrolling(_) => {
                self.measure_children(node, available_size, content_size, parent_content_size)
            }
            Content::None => {
                self.measure_children(node, available_size, content_size, parent_content_size)
            }
        }
    }

    fn measure_canvas_content(
        &self,
        node: &ObjectNode,
        absolute_size: Vector2,
        content_size: Vector2,
    ) -> Vector2 {
        let layout = child_layout(node);
        let mut items = Vec::new();
        for child in &node.children {
            if let Node::Object(object) = child
                && object.visible
            {
                items.push(ItemInput {
                    node: object,
                    natural: self.natural_abs(object, content_size),
                });
            }
        }
        if let Some(LayoutRef::Table(table)) = &layout {
            let groups = visible_objects(node);
            let cells = groups
                .iter()
                .map(|group| visible_objects(group))
                .collect::<Vec<_>>();
            return table_build(
                table,
                &groups,
                &cells,
                absolute_size,
                Rect::new(Vector2::ZERO, content_size),
            )
            .block;
        }
        if let Some(layout) = &layout {
            return self
                .run_layout(
                    layout,
                    Vector2::ZERO,
                    content_size,
                    absolute_size,
                    &items,
                    true,
                )
                .content_size;
        }
        let mut extent = Vector2::ZERO;
        for item in &items {
            // The content extent uses the child's rendered top-left, so an
            // anchor point moves what the canvas must contain. Negative
            // positions never move the canvas origin.
            let position = resolve_udim2(item.node.position, content_size)
                - Vector2::new(
                    item.node.anchor_point.x * item.natural.x,
                    item.node.anchor_point.y * item.natural.y,
                );
            extent.x = extent.x.max((position.x + item.natural.x).max(0.0));
            extent.y = extent.y.max((position.y + item.natural.y).max(0.0));
        }
        extent
    }

    fn measure_children(
        &self,
        node: &ObjectNode,
        absolute_size: Vector2,
        content_size: Vector2,
        _parent_content_size: Vector2,
    ) -> Vector2 {
        let layout = child_layout(node);
        let mut items = Vec::new();
        for child in &node.children {
            if let Node::Object(object) = child
                && object.visible
            {
                items.push(ItemInput {
                    node: object,
                    natural: self.natural_abs(object, content_size),
                });
            }
        }
        if let Some(LayoutRef::Table(table)) = &layout {
            let groups = visible_objects(node);
            let cells = groups
                .iter()
                .map(|group| visible_objects(group))
                .collect::<Vec<_>>();
            let build = table_build(
                table,
                &groups,
                &cells,
                absolute_size,
                Rect::new(Vector2::ZERO, content_size),
            );
            return build.block;
        }
        if let Some(layout) = &layout {
            return self
                .run_layout(
                    layout,
                    Vector2::ZERO,
                    content_size,
                    absolute_size,
                    &items,
                    true,
                )
                .content_size;
        }
        let mut extent = Vector2::ZERO;
        for item in &items {
            // Child coordinates are content-local: `Position` scales resolve
            // against the padded content rectangle, so the padding is already
            // accounted for by the caller adding it around the extent.
            let local = resolve_udim2(item.node.position, content_size)
                - Vector2::new(
                    item.node.anchor_point.x * item.natural.x,
                    item.node.anchor_point.y * item.natural.y,
                );
            extent.x = extent.x.max((local.x + item.natural.x).max(0.0));
            extent.y = extent.y.max((local.y + item.natural.y).max(0.0));
        }
        extent
    }

    fn natural_abs(&self, node: &ObjectNode, parent_content_size: Vector2) -> Vector2 {
        let scale = scale_product(node);
        let base = resolve_udim2(node.size, parent_content_size);
        let mut unscaled = base;
        if node.automatic_size != AutomaticSize::None {
            let tentative = Vector2::new(base.x * scale, base.y * scale);
            let extent = self.measure_content(node, tentative, parent_content_size);
            let pads = padding_edges(node, tentative);
            if node.automatic_size.has_x() {
                unscaled.x = base
                    .x
                    .max(((extent.x + pads.horizontal()) / safe_scale(scale)).ceil());
            }
            if node.automatic_size.has_y() {
                unscaled.y = base
                    .y
                    .max(((extent.y + pads.vertical()) / safe_scale(scale)).ceil());
            }
        }
        if node.automatic_size == AutomaticSize::None && (base.x == 0.0 || base.y == 0.0) {
            // An AutomaticSize ancestor sizes to its descendants, including a
            // full-scale child whose scale resolves against the ancestor's
            // still-zero tentative size. Use that child's content on the zero
            // axes, but not a fixed non-zero size, so a full-size column
            // participates in the parent's automatic height.
            let tentative = Vector2::new(base.x * scale, base.y * scale);
            let pads = padding_edges(node, tentative);
            let extent = self.measure_content(node, tentative, parent_content_size);
            if base.x == 0.0 {
                unscaled.x = unscaled
                    .x
                    .max(((extent.x + pads.horizontal()) / safe_scale(scale)).ceil());
            }
            if base.y == 0.0 {
                unscaled.y = unscaled
                    .y
                    .max(((extent.y + pads.vertical()) / safe_scale(scale)).ceil());
            }
        }
        let mut size = unscaled;
        if let Some(constraint) = size_constraint(node) {
            size = constraint.clamp(size);
        }
        if let Some(aspect) = aspect_constraint(node) {
            size = fit_aspect(size, parent_content_size, aspect);
        }
        Vector2::new((size.x * scale).max(0.0), (size.y * scale).max(0.0))
    }

    fn run_layout(
        &self,
        layout: &LayoutRef<'_>,
        origin: Vector2,
        size: Vector2,
        parent_abs: Vector2,
        items: &[ItemInput<'_>],
        measure: bool,
    ) -> LayoutRun {
        let content = Rect::new(origin, origin + size);
        match layout {
            LayoutRef::List(list) => run_list(list, content, items, measure),
            LayoutRef::Grid(grid) => run_grid(grid, content, parent_abs, items),
            LayoutRef::Page(page) => run_page(page, content, items),
            LayoutRef::Table(_) => LayoutRun::default(),
        }
    }

    fn resolve_table_children(
        &mut self,
        node: &'a ObjectNode,
        table: &'a TableLayout,
        context: TableContext,
    ) -> Vec<usize> {
        let groups_original = visible_objects(node);
        let cells_original: Vec<Vec<&'a ObjectNode>> = groups_original
            .iter()
            .map(|group| visible_objects(group))
            .collect();
        let sorted_groups = sort_objects(table.sort_order, &groups_original);
        let sorted_group_nodes: Vec<&ObjectNode> =
            sorted_groups.iter().map(|&i| groups_original[i]).collect();
        let mut sorted_cell_indices: Vec<Vec<usize>> = Vec::with_capacity(sorted_groups.len());
        let mut sorted_cell_nodes: Vec<Vec<&ObjectNode>> = Vec::with_capacity(sorted_groups.len());
        for &group_position in &sorted_groups {
            let sorted = sort_objects(table.sort_order, &cells_original[group_position]);
            sorted_cell_nodes.push(
                sorted
                    .iter()
                    .map(|&i| cells_original[group_position][i])
                    .collect(),
            );
            sorted_cell_indices.push(sorted);
        }
        let content = Rect::new(context.origin, context.origin + context.content_size);
        let build = table_build(
            table,
            &sorted_group_nodes,
            &sorted_cell_nodes,
            context.abs_size,
            content,
        );
        self.nodes[context.parent].layout_content_size = build.block;
        let mut resolved_groups: Vec<Option<usize>> = vec![None; groups_original.len()];
        let row_major = table.major_axis == TableMajorAxis::RowMajor;
        for (sorted_position, &group_position) in sorted_groups.iter().enumerate() {
            let (group_origin, group_size) = if row_major {
                let y = build.block_origin.y
                    + build.heights[..sorted_position].iter().sum::<f32>()
                    + build.pad.y * sorted_position as f32;
                (
                    Vector2::new(build.block_origin.x, y),
                    Vector2::new(build.block.x, build.heights[sorted_position]),
                )
            } else {
                let x = build.block_origin.x
                    + build.widths[..sorted_position].iter().sum::<f32>()
                    + build.pad.x * sorted_position as f32;
                (
                    Vector2::new(x, build.block_origin.y),
                    Vector2::new(build.widths[sorted_position], build.block.y),
                )
            };
            let group = groups_original[group_position];
            let group_scale = scale_product(group);
            let group_index = self.resolve_object(
                group,
                context.layer,
                Some(context.parent),
                Placement {
                    base_size: context.content_size,
                    origin_base: context.origin,
                    content_size: context.content_size,
                    rotation: context.rotation,
                    clip: context.clip,
                    parent_render_center: context.render_center,
                    parent_layout_center: context.layout_center,
                    slot: Some(Slot {
                        origin: group_origin,
                        size: Some(Vector2::new(
                            group_size.x / safe_scale(group_scale),
                            group_size.y / safe_scale(group_scale),
                        )),
                        page: None,
                    }),
                    canvas_offset: Vector2::ZERO,
                },
                true,
            );
            resolved_groups[group_position] = Some(group_index);
            let group_clip = self.push_clip(
                self.nodes[group_index].clip,
                group
                    .clips_descendants
                    .then(|| self.nodes[group_index].quad()),
            );
            let group_layout_center = self.nodes[group_index].absolute_position
                + self.nodes[group_index].absolute_size * 0.5;
            let group_render_center = self.nodes[group_index].render_center;
            let group_rotation = self.nodes[group_index].absolute_rotation;
            let sorted = &sorted_cell_indices[sorted_position];
            let mut resolved_cells: Vec<Option<usize>> =
                vec![None; cells_original[group_position].len()];
            for (cell_position, &cell_index) in sorted.iter().enumerate() {
                let (cell_origin, cell_size) = if row_major {
                    let x = build.block_origin.x
                        + build.widths[..cell_position].iter().sum::<f32>()
                        + build.pad.x * cell_position as f32;
                    (
                        Vector2::new(x, group_origin.y),
                        Vector2::new(build.widths[cell_position], build.heights[sorted_position]),
                    )
                } else {
                    let y = build.block_origin.y
                        + build.heights[..cell_position].iter().sum::<f32>()
                        + build.pad.y * cell_position as f32;
                    (
                        Vector2::new(group_origin.x, y),
                        Vector2::new(build.widths[sorted_position], build.heights[cell_position]),
                    )
                };
                let cell = cells_original[group_position][cell_index];
                let cell_scale = scale_product(cell);
                let resolved = self.resolve_object(
                    cell,
                    context.layer,
                    Some(group_index),
                    Placement {
                        base_size: cell_size,
                        origin_base: cell_origin,
                        content_size: cell_size,
                        rotation: group_rotation,
                        clip: group_clip,
                        parent_render_center: group_render_center,
                        parent_layout_center: group_layout_center,
                        slot: Some(Slot {
                            origin: cell_origin,
                            size: Some(Vector2::new(
                                cell_size.x / safe_scale(cell_scale),
                                cell_size.y / safe_scale(cell_scale),
                            )),
                            page: None,
                        }),
                        canvas_offset: Vector2::ZERO,
                    },
                    false,
                );
                resolved_cells[cell_index] = Some(resolved);
            }
            let mut cell_children: Vec<usize> = resolved_cells.into_iter().flatten().collect();
            // Invisible cells are not table items, but they are still
            // resolved against the row/column they belong to so their
            // absolute geometry stays observable.
            let group_content_size = self.nodes[group_index].content_size;
            for cell in &group.children {
                let Node::Object(cell) = cell else {
                    continue;
                };
                if cell.visible {
                    continue;
                }
                let resolved = self.resolve_object(
                    cell,
                    context.layer,
                    Some(group_index),
                    Placement {
                        base_size: group_content_size,
                        origin_base: self.nodes[group_index].content_origin,
                        content_size: group_content_size,
                        rotation: group_rotation,
                        clip: group_clip,
                        parent_render_center: group_render_center,
                        parent_layout_center: group_layout_center,
                        slot: None,
                        canvas_offset: Vector2::ZERO,
                    },
                    false,
                );
                cell_children.push(resolved);
            }
            self.nodes[group_index].children = cell_children;
        }
        let mut result = Vec::with_capacity(groups_original.len());
        for index in resolved_groups.into_iter().flatten() {
            result.push(index);
        }
        // A hidden table row/column is not a layout item, but its geometry is
        // still resolved against the table's content rectangle.
        for child in &node.children {
            let Node::Object(group) = child else {
                continue;
            };
            if group.visible {
                continue;
            }
            let resolved = self.resolve_object(
                group,
                context.layer,
                Some(context.parent),
                Placement {
                    base_size: context.content_size,
                    origin_base: context.origin,
                    content_size: context.content_size,
                    rotation: context.rotation,
                    clip: context.clip,
                    parent_render_center: context.render_center,
                    parent_layout_center: context.layout_center,
                    slot: None,
                    canvas_offset: Vector2::ZERO,
                },
                false,
            );
            result.push(resolved);
        }
        result
    }

    fn finish(mut self) -> GuiLayout {
        let paint_order: Vec<usize> = self
            .layers
            .iter()
            .flat_map(|layer| layer.paint.iter().copied())
            .collect();
        let mut draws = Vec::new();
        let mut ranges = Vec::with_capacity(self.layers.len());
        for layer in &self.layers {
            let start = draws.len();
            for &index in &layer.paint {
                let node = &self.nodes[index];
                let mut commands = Vec::new();
                self.object_draws(node, &mut commands);
                if !commands.is_empty() {
                    draws.push(DrawCommand::Clip(ClipCommand(node.clip)));
                    draws.extend(commands);
                }
            }
            ranges.push(start..draws.len());
        }
        for (layer, range) in self.layers.iter_mut().zip(ranges) {
            layer.draw_range = range;
        }
        GuiLayout {
            layers: self.layers,
            nodes: self.nodes,
            clips: self.clips,
            draws,
            paint_order,
        }
    }

    fn object_draws(&self, node: &ResolvedObject, commands: &mut Vec<DrawCommand>) {
        let quad = node.quad();
        let corner = node.corner.unwrap_or_default();
        let gradient = node.gradient.clone();
        let group = node.group_transparency;
        // A zero-sized object still draws its text: labels are allowed to be
        // shorter or narrower than their glyphs, and the text overflows.
        let has_area = node.absolute_size.x > 0.0 && node.absolute_size.y > 0.0;
        if has_area {
            self.shadow_draws(node, commands);
        }
        if has_area
            && let Some(background) = node.background
            && background.transparency < 1.0
        {
            {
                if let Some(paint) = &gradient {
                    commands.push(DrawCommand::Gradient(GradientDraw {
                        rect: quad,
                        corner,
                        paint: paint.clone(),
                        z_index: node.z_index,
                    }));
                } else {
                    commands.push(DrawCommand::Rect(RectDraw {
                        rect: quad,
                        color: background.color,
                        transparency: compose_alpha(background.transparency, group),
                        corner,
                        z_index: node.z_index,
                    }));
                }
            }
        }
        let text_contextual_stroke = node
            .kind
            .is_text()
            .then(|| {
                node.strokes
                    .iter()
                    .find(|stroke| stroke.apply_mode == crate::enums::ApplyStrokeMode::Contextual)
            })
            .flatten();
        if has_area
            && let Some(border) = node.border
            && border.size > 0.0
            && border.transparency < 1.0
        {
            let position = match border.mode {
                crate::enums::BorderMode::Outline => BorderStrokePosition::Outer,
                crate::enums::BorderMode::Middle => BorderStrokePosition::Center,
                crate::enums::BorderMode::Inset => BorderStrokePosition::Inner,
            };
            let geometry = StrokeGeometry::new(
                quad.center,
                node.absolute_size,
                node.absolute_rotation,
                border.size,
                position,
                0.0,
            );
            commands.push(DrawCommand::Stroke(StrokeDraw {
                outer: geometry.band_outer,
                inner: geometry.band_inner,
                color: border.color,
                transparency: compose_alpha(border.transparency, group),
                join: LineJoinMode::Miter,
                position,
                corner,
                gradient: None,
                z_index: node.z_index,
            }));
        }
        if has_area && let Some(image) = &node.image {
            for placement in &image.placements {
                commands.push(DrawCommand::Image(ImageDraw {
                    rect: quad.map_local(placement.dest),
                    clip: quad,
                    source: placement.source,
                    color: node.image_color,
                    transparency: compose_alpha(node.image_transparency, group),
                    corner,
                    resample: node.image_resample,
                    gradient: gradient.clone(),
                    z_index: node.z_index,
                }));
            }
        }
        let text_offset = node.render_center - (node.absolute_position + node.absolute_size * 0.5);
        if let Some(text) = &node.text {
            for selected in &text.selection {
                let min = node.content_origin + selected.rect.min() + text_offset;
                let max = node.content_origin + selected.rect.max() + text_offset;
                commands.push(DrawCommand::Rect(RectDraw {
                    rect: quad.map_local(Rect::new(
                        min - node.absolute_position,
                        max - node.absolute_position,
                    )),
                    color: selected.color,
                    transparency: compose_alpha(selected.transparency, group),
                    corner: CornerRadii::default(),
                    z_index: node.z_index,
                }));
            }
            let stroke = text_contextual_stroke.map(|stroke| TextStrokeStyle {
                color: stroke.color,
                transparency: stroke.transparency,
                thickness: stroke.thickness,
                join: stroke.join,
                sizing: stroke.sizing,
            });
            for line in &text.lines {
                let runs: Vec<PlacedRun> = line
                    .runs
                    .iter()
                    .map(|run| {
                        let mut style = run.style.clone();
                        style.transparency =
                            style.transparency.map(|value| compose_alpha(value, group));
                        if let Some(mark) = &mut style.mark {
                            mark.transparency = compose_alpha(mark.transparency, group);
                        }
                        if let Some(stroke) = &mut style.stroke {
                            stroke.transparency = compose_alpha(stroke.transparency, group);
                        }
                        PlacedRun {
                            text: run.text.clone(),
                            style,
                            position: node.content_origin + run.position + text_offset,
                            width: run.width,
                        }
                    })
                    .collect();
                if runs.is_empty() {
                    continue;
                }
                // Text is not clipped to the label's own rectangle: an
                // overflowing run bleeds over its neighbours exactly as the
                // reference does. Ancestor `ClipsDescendants`, the layer and
                // the draw list's `Clip` command still bound it, so the
                // element clip is only a large sentinel rectangle.
                let unclipped = Rect::new(
                    Vector2::new(-32768.0, -32768.0),
                    Vector2::new(32768.0, 32768.0),
                );
                commands.push(DrawCommand::Text(TextDraw {
                    runs,
                    gradient: gradient.clone(),
                    stroke,
                    rotation: node.absolute_rotation,
                    pivot: quad.center,
                    z_index: node.z_index,
                    clip: quad.map_local(unclipped),
                    corner,
                }));
            }
            if let Some(caret) = &text.caret {
                let min = node.content_origin + caret.position + text_offset;
                let max = min + Vector2::new(caret.width, caret.height);
                commands.push(DrawCommand::Rect(RectDraw {
                    rect: quad.map_local(Rect::new(
                        min - node.absolute_position,
                        max - node.absolute_position,
                    )),
                    color: caret.color,
                    transparency: compose_alpha(caret.transparency, group),
                    corner: CornerRadii::default(),
                    z_index: node.z_index,
                }));
            }
        }
        if !has_area {
            return;
        }
        for stroke in &node.strokes {
            if text_contextual_stroke.is_some_and(|contextual| contextual == stroke) {
                continue;
            }
            commands.push(DrawCommand::Stroke(StrokeDraw {
                outer: stroke.geometry.band_outer,
                inner: stroke.geometry.band_inner,
                color: stroke.color,
                transparency: compose_alpha(stroke.transparency, group),
                join: stroke.join,
                position: stroke.position,
                corner,
                gradient: stroke.gradient.clone(),
                z_index: node.z_index,
            }));
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct TableContext {
    layer: usize,
    parent: usize,
    abs_size: Vector2,
    content_size: Vector2,
    origin: Vector2,
    rotation: f32,
    clip: ClipId,
    layout_center: Vector2,
    render_center: Vector2,
}

enum LayoutRef<'n> {
    List(&'n ListLayout),
    Grid(&'n GridLayout),
    Page(&'n PageLayout),
    Table(&'n TableLayout),
}

fn child_layout(node: &ObjectNode) -> Option<LayoutRef<'_>> {
    for child in &node.children {
        match child {
            Node::ListLayout(layout) => return Some(LayoutRef::List(layout)),
            Node::GridLayout(layout) => return Some(LayoutRef::Grid(layout)),
            Node::TableLayout(layout) => return Some(LayoutRef::Table(layout)),
            Node::PageLayout(layout) => return Some(LayoutRef::Page(layout)),
            _ => {}
        }
    }
    None
}

fn visible_objects(node: &ObjectNode) -> Vec<&ObjectNode> {
    node.children
        .iter()
        .filter_map(|child| match child {
            Node::Object(object) if object.visible => Some(object),
            _ => None,
        })
        .collect()
}

fn sort_objects(order: SortOrder, nodes: &[&ObjectNode]) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..nodes.len()).collect();
    match order {
        SortOrder::LayoutOrder => indices.sort_by_key(|&index| nodes[index].layout_order),
        SortOrder::Name | SortOrder::Custom => {
            indices.sort_by(|&a, &b| natural_cmp(&nodes[a].name, &nodes[b].name));
        }
    }
    indices
}

fn sort_items(order: SortOrder, items: &[ItemInput<'_>]) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..items.len()).collect();
    match order {
        SortOrder::LayoutOrder => indices.sort_by_key(|&index| items[index].node.layout_order),
        SortOrder::Name | SortOrder::Custom => {
            indices.sort_by(|&a, &b| natural_cmp(&items[a].node.name, &items[b].node.name));
        }
    }
    indices
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Digits(u64),
    Text(String),
}

fn segments(value: &str) -> Vec<Segment> {
    let mut result = Vec::new();
    let mut characters = value.chars().peekable();
    while let Some(character) = characters.next() {
        if character.is_ascii_digit() {
            let mut digits = String::new();
            digits.push(character);
            while let Some(&next) = characters.peek() {
                if next.is_ascii_digit() {
                    digits.push(next);
                    characters.next();
                } else {
                    break;
                }
            }
            result.push(Segment::Digits(digits.parse().unwrap_or(u64::MAX)));
        } else {
            let mut text = String::new();
            text.push(character.to_ascii_lowercase());
            while let Some(&next) = characters.peek() {
                if next.is_ascii_digit() {
                    break;
                }
                text.push(next.to_ascii_lowercase());
                characters.next();
            }
            result.push(Segment::Text(text));
        }
    }
    result
}

fn natural_cmp(left: &str, right: &str) -> Ordering {
    let left = segments(left);
    let right = segments(right);
    for (a, b) in left.iter().zip(right.iter()) {
        let ordering = match (a, b) {
            (Segment::Digits(a), Segment::Digits(b)) => a.cmp(b),
            (Segment::Text(a), Segment::Text(b)) => a.cmp(b),
            (Segment::Digits(_), Segment::Text(_)) => Ordering::Less,
            (Segment::Text(_), Segment::Digits(_)) => Ordering::Greater,
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    left.len().cmp(&right.len())
}

fn flex_item_of(node: &ObjectNode) -> Option<&FlexItem> {
    node.children.iter().find_map(|child| match child {
        Node::FlexItem(item) => Some(item),
        _ => None,
    })
}

fn scale_product(node: &ObjectNode) -> f32 {
    let mut scale = 1.0;
    for child in &node.children {
        if let Node::Scale(scale_node) = child {
            scale *= scale_node.scale;
        }
    }
    scale.max(0.0)
}

fn safe_scale(scale: f32) -> f32 {
    if scale > 0.0 { scale } else { 1.0 }
}

fn rotate_vector(vector: Vector2, degrees: f32) -> Vector2 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    Vector2::new(
        vector.x * cos - vector.y * sin,
        vector.x * sin + vector.y * cos,
    )
}

fn rotated_quad(
    layout_rect: Rect,
    layout_center: Vector2,
    render_center: Vector2,
    rotation: f32,
) -> RotatedRect {
    RotatedRect {
        center: render_center
            + rotate_vector(
                (layout_rect.min() + layout_rect.max()) * 0.5 - layout_center,
                rotation,
            ),
        half_size: Vector2::new(layout_rect.width() * 0.5, layout_rect.height() * 0.5),
        rotation,
    }
}

fn rect_size(rect: Rect) -> Vector2 {
    Vector2::new(rect.width(), rect.height())
}

fn rect_contains(rect: Rect, point: Vector2) -> bool {
    point.x >= rect.min().x
        && point.y >= rect.min().y
        && point.x <= rect.max().x
        && point.y <= rect.max().y
}

fn resolve_udim(value: UDim, base: f32) -> f32 {
    value.scale * base + value.offset as f32
}

fn resolve_udim2(value: UDim2, base: Vector2) -> Vector2 {
    Vector2::new(resolve_udim(value.x, base.x), resolve_udim(value.y, base.y))
}

fn padding_edges(node: &ObjectNode, size: Vector2) -> Edges {
    let padding: Option<&Padding> = node.children.iter().find_map(|child| match child {
        Node::Padding(padding) => Some(padding),
        _ => None,
    });
    match padding {
        Some(padding) => Edges::new(
            resolve_udim(padding.left, size.x),
            resolve_udim(padding.top, size.y),
            resolve_udim(padding.right, size.x),
            resolve_udim(padding.bottom, size.y),
        ),
        None => Edges::default(),
    }
}

fn size_constraint(node: &ObjectNode) -> Option<&SizeConstraint> {
    node.children.iter().find_map(|child| match child {
        Node::SizeConstraint(constraint) => Some(constraint),
        _ => None,
    })
}

fn aspect_constraint(node: &ObjectNode) -> Option<&AspectRatioConstraint> {
    node.children.iter().find_map(|child| match child {
        Node::AspectRatioConstraint(constraint) => Some(constraint),
        _ => None,
    })
}

fn text_size_constraint(node: &ObjectNode) -> Option<TextSizeConstraint> {
    node.children.iter().find_map(|child| match child {
        Node::TextSizeConstraint(constraint) => Some(*constraint),
        _ => None,
    })
}

fn corner_node(node: &ObjectNode) -> Option<&Corner> {
    node.children.iter().find_map(|child| match child {
        Node::Corner(corner) => Some(corner),
        _ => None,
    })
}

fn node_gradient(node: &ObjectNode) -> Option<GradientPaint> {
    node.children.iter().find_map(|child| match child {
        Node::Gradient(gradient) if gradient.enabled => Some(GradientPaint::from(gradient)),
        _ => None,
    })
}

fn fit_aspect(
    size: Vector2,
    parent_content: Vector2,
    constraint: &AspectRatioConstraint,
) -> Vector2 {
    let ratio = constraint.ratio;
    if ratio <= 0.0 || ratio.is_nan() {
        return size;
    }
    let allowed = match constraint.aspect_type {
        crate::enums::AspectType::FitWithinMaxSize => size,
        crate::enums::AspectType::ScaleWithParentSize => parent_content,
    };
    let width_finite = allowed.x.is_finite();
    let height_finite = allowed.y.is_finite();
    if !width_finite && !height_finite {
        return size;
    }
    if !width_finite {
        let height = allowed.y.max(0.0);
        return Vector2::new(height * ratio, height);
    }
    if !height_finite {
        let width = allowed.x.max(0.0);
        return Vector2::new(width, width / ratio);
    }
    if allowed.y <= 0.0 {
        return Vector2::new(allowed.x.max(0.0), 0.0);
    }
    if allowed.x / allowed.y > ratio {
        Vector2::new(allowed.y * ratio, allowed.y)
    } else {
        Vector2::new(allowed.x, allowed.x / ratio)
    }
}

fn align_h(alignment: HorizontalAlignment, available: f32, extent: f32) -> f32 {
    match alignment {
        HorizontalAlignment::Left => 0.0,
        HorizontalAlignment::Center => (available - extent) * 0.5,
        HorizontalAlignment::Right => available - extent,
    }
}

fn align_v(alignment: VerticalAlignment, available: f32, extent: f32) -> f32 {
    match alignment {
        VerticalAlignment::Top => 0.0,
        VerticalAlignment::Center => (available - extent) * 0.5,
        VerticalAlignment::Bottom => available - extent,
    }
}

fn main_align(layout: &ListLayout, vertical: bool, available: f32, extent: f32) -> f32 {
    if vertical {
        align_v(layout.vertical_alignment, available, extent)
    } else {
        align_h(layout.horizontal_alignment, available, extent)
    }
}

fn cross_align(layout: &ListLayout, vertical: bool, available: f32, extent: f32) -> f32 {
    if vertical {
        align_h(layout.horizontal_alignment, available, extent)
    } else {
        align_v(layout.vertical_alignment, available, extent)
    }
}

fn axis(size: Vector2, vertical: bool) -> f32 {
    if vertical { size.y } else { size.x }
}

fn cross_axis(size: Vector2, vertical: bool) -> f32 {
    if vertical { size.x } else { size.y }
}

fn build_size(main: f32, cross: f32, vertical: bool) -> Vector2 {
    if vertical {
        Vector2::new(cross, main)
    } else {
        Vector2::new(main, cross)
    }
}

fn run_list(
    layout: &ListLayout,
    content: Rect,
    items: &[ItemInput<'_>],
    measure: bool,
) -> LayoutRun {
    let sorted = sort_items(layout.sort_order, items);
    if sorted.is_empty() {
        return LayoutRun::default();
    }
    let vertical = layout.fill_direction == FillDirection::Vertical;
    let main_length = if vertical {
        content.height()
    } else {
        content.width()
    };
    let padding = resolve_udim(layout.padding, main_length);
    let flex = layout.wraps
        || layout.horizontal_flex != UIFlexAlignment::None
        || layout.vertical_flex != UIFlexAlignment::None
        || layout.item_line_alignment != ItemLineAlignment::Automatic
        || sorted
            .iter()
            .any(|&index| flex_item_of(items[index].node).is_some());
    if flex {
        run_flex(layout, content, items, &sorted, padding, vertical, measure)
    } else {
        run_plain(layout, content, items, &sorted, padding, vertical)
    }
}

fn run_plain(
    layout: &ListLayout,
    content: Rect,
    items: &[ItemInput<'_>],
    sorted: &[usize],
    padding: f32,
    vertical: bool,
) -> LayoutRun {
    let mut total_main = 0.0;
    let mut max_cross: f32 = 0.0;
    for &index in sorted {
        total_main += axis(items[index].natural, vertical);
        max_cross = max_cross.max(cross_axis(items[index].natural, vertical));
    }
    total_main += padding * (sorted.len() - 1) as f32;
    let available_main = if vertical {
        content.height()
    } else {
        content.width()
    };
    let available_cross = if vertical {
        content.width()
    } else {
        content.height()
    };
    let start = main_align(layout, vertical, available_main, total_main);
    let mut cursor = 0.0;
    let mut slots = Vec::with_capacity(sorted.len());
    for &index in sorted {
        let size = items[index].natural;
        let cross = cross_align(
            layout,
            vertical,
            available_cross,
            cross_axis(size, vertical),
        );
        let origin = if vertical {
            Vector2::new(content.min().x + cross, content.min().y + start + cursor)
        } else {
            Vector2::new(content.min().x + start + cursor, content.min().y + cross)
        };
        slots.push((index, Slot::positioned(origin)));
        cursor += axis(size, vertical) + padding;
    }
    LayoutRun {
        content_size: build_size(total_main, max_cross, vertical),
        slots,
        ..LayoutRun::default()
    }
}

struct FlexLine {
    main_sizes: Vec<f32>,
    cross_sizes: Vec<f32>,
    leading: f32,
    gap: f32,
    cross_extent: f32,
}

fn item_alignment(
    layout: &ListLayout,
    node: &ObjectNode,
    cross_flex: UIFlexAlignment,
    vertical: bool,
) -> ItemLineAlignment {
    if cross_flex == UIFlexAlignment::Fill {
        return ItemLineAlignment::Stretch;
    }
    if let Some(flex) = flex_item_of(node)
        && flex.item_line_alignment != ItemLineAlignment::Automatic
    {
        return flex.item_line_alignment;
    }
    if layout.item_line_alignment != ItemLineAlignment::Automatic {
        return layout.item_line_alignment;
    }
    if vertical {
        match layout.horizontal_alignment {
            HorizontalAlignment::Left => ItemLineAlignment::Start,
            HorizontalAlignment::Center => ItemLineAlignment::Center,
            HorizontalAlignment::Right => ItemLineAlignment::End,
        }
    } else {
        match layout.vertical_alignment {
            VerticalAlignment::Top => ItemLineAlignment::Start,
            VerticalAlignment::Center => ItemLineAlignment::Center,
            VerticalAlignment::Bottom => ItemLineAlignment::End,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_flex(
    layout: &ListLayout,
    content: Rect,
    items: &[ItemInput<'_>],
    sorted: &[usize],
    padding: f32,
    vertical: bool,
    measure: bool,
) -> LayoutRun {
    let content_main = if vertical {
        content.height()
    } else {
        content.width()
    };
    let content_cross = if vertical {
        content.width()
    } else {
        content.height()
    };
    let main_flex = if vertical {
        layout.vertical_flex
    } else {
        layout.horizontal_flex
    };
    let cross_flex = if vertical {
        layout.horizontal_flex
    } else {
        layout.vertical_flex
    };

    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut current_line = Vec::new();
    let mut current_main = 0.0;
    for &index in sorted {
        let main = axis(items[index].natural, vertical);
        if layout.wraps
            && !current_line.is_empty()
            && current_main + padding + main > content_main + EPSILON
        {
            lines.push(std::mem::take(&mut current_line));
            current_main = 0.0;
        }
        current_main += if current_line.is_empty() {
            main
        } else {
            padding + main
        };
        current_line.push(index);
    }
    if !current_line.is_empty() {
        lines.push(current_line);
    }

    let mut results = Vec::with_capacity(lines.len());
    for line in &lines {
        let count = line.len();
        let available = content_main - padding * (count - 1) as f32;
        let basis_main: Vec<f32> = line
            .iter()
            .map(|&index| axis(items[index].natural, vertical))
            .collect();
        let basis_cross: Vec<f32> = line
            .iter()
            .map(|&index| cross_axis(items[index].natural, vertical))
            .collect();
        let mut main_sizes = basis_main.clone();
        let mut leading = 0.0;
        let mut gap = padding;
        if measure {
            // An automatic-size measurement uses each item's natural basis;
            // distributing free space against the tentative (often zero)
            // parent size would collapse `Fill` items and report a false
            // zero extent.
            let cross_extent = basis_cross.iter().copied().fold(0.0, f32::max);
            results.push(FlexLine {
                main_sizes: basis_main,
                cross_sizes: basis_cross,
                leading: 0.0,
                gap: padding,
                cross_extent,
            });
            continue;
        }
        if main_flex == UIFlexAlignment::Fill {
            let each = (available / count as f32).max(0.0);
            main_sizes = vec![each; count];
        } else if main_flex == UIFlexAlignment::None {
            let free = available - basis_main.iter().sum::<f32>();
            if free > 0.0 {
                let weights: Vec<f32> = line
                    .iter()
                    .map(|&index| {
                        flex_item_of(items[index].node)
                            .map(|item| item.weights().0)
                            .unwrap_or(0.0)
                    })
                    .collect();
                let total: f32 = weights.iter().sum();
                if total > 0.0 {
                    for (position, weight) in weights.iter().enumerate() {
                        main_sizes[position] = basis_main[position] + free * weight / total;
                    }
                }
            } else if free < 0.0 {
                let shrink: Vec<f32> = line
                    .iter()
                    .map(|&index| {
                        let weight = flex_item_of(items[index].node)
                            .map(|item| item.weights().1)
                            .unwrap_or(0.0);
                        weight * axis(items[index].natural, vertical)
                    })
                    .collect();
                let total: f32 = shrink.iter().sum();
                if total > 0.0 {
                    for (position, weight) in shrink.iter().enumerate() {
                        main_sizes[position] =
                            (basis_main[position] - (-free) * weight / total).max(0.0);
                    }
                }
            }
        } else {
            let free = available - basis_main.iter().sum::<f32>();
            match main_flex {
                UIFlexAlignment::SpaceAround => {
                    leading = free / (2.0 * count as f32);
                    gap = padding + free / count as f32;
                }
                UIFlexAlignment::SpaceBetween => {
                    if count > 1 {
                        gap = padding + free / (count - 1) as f32;
                    }
                }
                UIFlexAlignment::SpaceEvenly => {
                    let each = free / (count + 1) as f32;
                    leading = each;
                    gap = padding + each;
                }
                UIFlexAlignment::Fill | UIFlexAlignment::None => {}
            }
        }
        let mut cross_sizes = basis_cross.clone();
        let cross_extent;
        if cross_flex == UIFlexAlignment::Fill {
            cross_extent = content_cross;
            cross_sizes = vec![content_cross; count];
        } else {
            cross_extent = basis_cross.iter().copied().fold(0.0, f32::max);
            for (position, &index) in line.iter().enumerate() {
                if item_alignment(layout, items[index].node, cross_flex, vertical)
                    == ItemLineAlignment::Stretch
                {
                    cross_sizes[position] = cross_extent;
                }
            }
        }
        results.push(FlexLine {
            main_sizes,
            cross_sizes,
            leading,
            gap,
            cross_extent,
        });
    }

    let block_main = results
        .iter()
        .map(|line| {
            line.leading
                + line.main_sizes.iter().sum::<f32>()
                + line.gap * (line.main_sizes.len().saturating_sub(1)) as f32
        })
        .fold(0.0, f32::max);
    let block_cross = results.iter().map(|line| line.cross_extent).sum::<f32>()
        + padding * (results.len().saturating_sub(1)) as f32;
    let main_start = main_align(layout, vertical, content_main, block_main);
    let cross_start = cross_align(layout, vertical, content_cross, block_cross);

    let mut slots = Vec::new();
    let mut cross_cursor = cross_start;
    for (line, result) in lines.iter().zip(results.iter()) {
        let mut main_cursor = main_start + result.leading;
        for (position, &index) in line.iter().enumerate() {
            let alignment = item_alignment(layout, items[index].node, cross_flex, vertical);
            let cross_size = result.cross_sizes[position];
            let cross_offset = match alignment {
                ItemLineAlignment::Center => (result.cross_extent - cross_size) * 0.5,
                ItemLineAlignment::End => result.cross_extent - cross_size,
                ItemLineAlignment::Automatic
                | ItemLineAlignment::Start
                | ItemLineAlignment::Stretch => 0.0,
            };
            let origin = if vertical {
                Vector2::new(
                    content.min().x + cross_cursor + cross_offset,
                    content.min().y + main_cursor,
                )
            } else {
                Vector2::new(
                    content.min().x + main_cursor,
                    content.min().y + cross_cursor + cross_offset,
                )
            };
            let assigned_main = result.main_sizes[position];
            let assigned_cross = cross_size;
            let basis_main = axis(items[index].natural, vertical);
            let basis_cross = cross_axis(items[index].natural, vertical);
            let changed = (assigned_main - basis_main).abs() > EPSILON
                || (assigned_cross - basis_cross).abs() > EPSILON;
            let size = changed.then(|| {
                let scale = safe_scale(scale_product(items[index].node));
                build_size(assigned_main, assigned_cross, vertical) / scale
            });
            slots.push((
                index,
                Slot {
                    origin,
                    size,
                    page: None,
                },
            ));
            main_cursor += assigned_main + result.gap;
        }
        cross_cursor += result.cross_extent + padding;
    }

    LayoutRun {
        content_size: build_size(block_main, block_cross, vertical),
        slots,
        ..LayoutRun::default()
    }
}

fn run_grid(
    layout: &GridLayout,
    content: Rect,
    parent_abs: Vector2,
    items: &[ItemInput<'_>],
) -> LayoutRun {
    let sorted = sort_items(layout.sort_order, items);
    let cell = resolve_udim2(layout.cell_size, parent_abs);
    let padding = resolve_udim2(layout.cell_padding, parent_abs);
    let mut run = LayoutRun {
        cell_size: Some(cell),
        ..LayoutRun::default()
    };
    if sorted.is_empty() {
        run.cell_count = Some((0, 0));
        return run;
    }
    let horizontal = layout.fill_direction == FillDirection::Horizontal;
    let (cols, rows) = if horizontal {
        let mut max_cols = max_cells_along(content.width(), cell.x, padding.x);
        if layout.max_cells > 0 {
            max_cols = max_cols.min(layout.max_cells as usize);
        }
        max_cols = max_cols.max(1);
        let cols = sorted.len().min(max_cols).max(1);
        (cols, sorted.len().div_ceil(cols))
    } else {
        let mut max_rows = max_cells_along(content.height(), cell.y, padding.y);
        if layout.max_cells > 0 {
            max_rows = max_rows.min(layout.max_cells as usize);
        }
        max_rows = max_rows.max(1);
        let rows = sorted.len().min(max_rows).max(1);
        (sorted.len().div_ceil(rows), rows)
    };
    let block = Vector2::new(
        cols as f32 * cell.x + (cols.saturating_sub(1)) as f32 * padding.x,
        rows as f32 * cell.y + (rows.saturating_sub(1)) as f32 * padding.y,
    );
    let offset = Vector2::new(
        align_h(layout.horizontal_alignment, content.width(), block.x),
        align_v(layout.vertical_alignment, content.height(), block.y),
    );
    let block_origin = content.min() + offset;
    let mut slots = Vec::with_capacity(sorted.len());
    for (position, &index) in sorted.iter().enumerate() {
        let (column, row) = if horizontal {
            (position % cols, position / cols)
        } else {
            (position / rows, position % rows)
        };
        let x = if layout.start_corner.mirrors_x() {
            block_origin.x + block.x - (column + 1) as f32 * cell.x - column as f32 * padding.x
        } else {
            block_origin.x + column as f32 * (cell.x + padding.x)
        };
        let y = if layout.start_corner.mirrors_y() {
            block_origin.y + block.y - (row + 1) as f32 * cell.y - row as f32 * padding.y
        } else {
            block_origin.y + row as f32 * (cell.y + padding.y)
        };
        let scale = safe_scale(scale_product(items[index].node));
        slots.push((
            index,
            Slot {
                origin: Vector2::new(x, y),
                size: Some(cell / scale),
                page: None,
            },
        ));
    }
    run.slots = slots;
    run.content_size = block;
    run.cell_count = Some((cols as u32, rows as u32));
    run
}

fn max_cells_along(length: f32, cell: f32, padding: f32) -> usize {
    let denominator = cell + padding;
    if denominator <= 0.0 {
        1
    } else {
        (((length + padding) / denominator).floor() as usize).max(1)
    }
}

fn run_page(layout: &PageLayout, content: Rect, items: &[ItemInput<'_>]) -> LayoutRun {
    let sorted = sort_items(layout.sort_order, items);
    if sorted.is_empty() {
        return LayoutRun {
            content_size: rect_size(content),
            ..LayoutRun::default()
        };
    }
    let vertical = layout.fill_direction == FillDirection::Vertical;
    let main_length = if vertical {
        content.height()
    } else {
        content.width()
    };
    let padding = resolve_udim(layout.padding, main_length);
    let current = layout
        .current_page
        .and_then(|id| sorted.iter().position(|&index| items[index].node.id == id))
        .unwrap_or(0);
    // The page advance uses the larger content extent. Section 11.5 P2 pins
    // a vertical advance of 310 for a 300x200 parent with 10 padding, while
    // the literal `C.main` formula in section 6.7 would give 210; the vectors
    // are the acceptance contract.
    let advance = content.width().max(content.height()) + padding;
    let mut slots = Vec::with_capacity(sorted.len());
    for (page_index, &index) in sorted.iter().enumerate() {
        let delta = page_index as f32 - current as f32;
        let origin = if vertical {
            Vector2::new(content.min().x, content.min().y + delta * advance)
        } else {
            Vector2::new(content.min().x + delta * advance, content.min().y)
        };
        let scale = safe_scale(scale_product(items[index].node));
        slots.push((
            index,
            Slot {
                origin,
                size: Some(rect_size(content) / scale),
                page: Some((page_index, page_index == current)),
            },
        ));
    }
    LayoutRun {
        content_size: rect_size(content),
        slots,
        ..LayoutRun::default()
    }
}

#[derive(Debug, Clone, Default)]
struct TableBuild {
    block: Vector2,
    block_origin: Vector2,
    widths: Vec<f32>,
    heights: Vec<f32>,
    pad: Vector2,
}

fn table_build(
    layout: &TableLayout,
    groups: &[&ObjectNode],
    cells: &[Vec<&ObjectNode>],
    parent_abs: Vector2,
    content: Rect,
) -> TableBuild {
    let pad = resolve_udim2(layout.padding, parent_abs);
    let row_major = layout.major_axis == TableMajorAxis::RowMajor;
    let group_count = groups.len();
    let max_cells = cells.iter().map(Vec::len).max().unwrap_or(0);
    let (cols, rows) = if row_major {
        (max_cells, group_count)
    } else {
        (group_count, max_cells)
    };
    let mut widths = vec![0.0_f32; cols];
    let mut heights = vec![0.0_f32; rows];
    for (group_position, group) in cells.iter().enumerate() {
        for (cell_position, cell) in group.iter().enumerate() {
            let desired = resolve_udim2(cell.size, parent_abs);
            let mut desired = Vector2::new(desired.x.max(0.0), desired.y.max(0.0));
            if let Some(constraint) = size_constraint(cell) {
                desired = constraint.clamp(desired);
            }
            if row_major {
                if let Some(width) = widths.get_mut(cell_position) {
                    *width = width.max(desired.x);
                }
                if let Some(height) = heights.get_mut(group_position) {
                    *height = height.max(desired.y);
                }
            } else {
                if let Some(width) = widths.get_mut(group_position) {
                    *width = width.max(desired.x);
                }
                if let Some(height) = heights.get_mut(cell_position) {
                    *height = height.max(desired.y);
                }
            }
        }
    }
    if layout.fill_empty_space_columns {
        let count = cols as f32;
        let available = (content.width() - pad.x * (count - 1.0)).max(0.0);
        let each = if cols > 0 { available / count } else { 0.0 };
        widths.fill(each);
    }
    if layout.fill_empty_space_rows {
        let count = rows as f32;
        let available = (content.height() - pad.y * (count - 1.0)).max(0.0);
        let each = if rows > 0 { available / count } else { 0.0 };
        heights.fill(each);
    }
    let block = Vector2::new(
        widths.iter().sum::<f32>() + pad.x * (cols.saturating_sub(1)) as f32,
        heights.iter().sum::<f32>() + pad.y * (rows.saturating_sub(1)) as f32,
    );
    let offset = Vector2::new(
        align_h(layout.horizontal_alignment, content.width(), block.x),
        align_v(layout.vertical_alignment, content.height(), block.y),
    );
    TableBuild {
        block,
        block_origin: content.min() + offset,
        widths,
        heights,
        pad,
    }
}

/// The next page index for `Next`, wrapping only when `circular`.
pub fn next_page_index(current: usize, count: usize, circular: bool) -> Option<usize> {
    if count == 0 {
        return None;
    }
    if current + 1 < count {
        Some(current + 1)
    } else if circular {
        Some(0)
    } else {
        Some(count - 1)
    }
}

/// The previous page index for `Previous`, wrapping only when `circular`.
pub fn previous_page_index(current: usize, count: usize, circular: bool) -> Option<usize> {
    if count == 0 {
        return None;
    }
    if current > 0 {
        Some(current - 1)
    } else if circular {
        Some(count - 1)
    } else {
        Some(0)
    }
}

/// The clamped index used by `JumpToIndex`; out-of-range indices wrap modulo
/// `count`.
pub fn jump_page_index(index: i64, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let count_i64 = count as i64;
    Some(index.rem_euclid(count_i64) as usize)
}

/// The shortest signed page distance from `current` to `target`.
///
/// A circular transition uses the smaller of the forward and backward
/// distances; ties go forward.
pub fn shortest_page_delta(current: usize, target: usize, count: usize) -> i32 {
    if count == 0 {
        return 0;
    }
    let count_i = count as i32;
    let forward = (target as i32 - current as i32).rem_euclid(count_i);
    let backward = forward - count_i;
    if forward.abs() <= backward.abs() {
        forward
    } else {
        backward
    }
}
