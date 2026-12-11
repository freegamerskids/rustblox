//! Renderer-side mirror of the ordered `rbx-gui` draw list.
//!
//! `rbx-render` and `rbx-gui` are independent peers, so this module repeats
//! the draw description with plain values instead of depending on the GUI
//! crate. The integration layer converts one command list into the other; the
//! conversion is a field-by-field copy plus an [`ImageHandle`] and a texture
//! size for image commands.
//!
//! Geometry is already resolved by `rbx-gui`: rotated rectangles, rounded
//! corners, stroke bands, nine-sliced or tiled image placements, and shaped
//! text runs. The renderer only paints them in list order.

use rbx_math::{Color3, ColorSequence, NumberSequence, Rect, Vector2};

/// An index into [`OverlayDrawList::clips`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct OverlayClipId(pub usize);

/// Sets the active clip region for every following command.
///
/// A region with no shapes clears the clip. Nested GUI clips are expressed by
/// the producer as one region containing every ancestor shape; a renderer-side
/// conversion therefore replaces the active region rather than maintaining a
/// separate stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayClipCommand(pub OverlayClipId);

/// A rectangle rotated clockwise about its centre by an angle in degrees.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct OverlayRotatedRect {
    /// The centre of the rectangle in layer pixels.
    pub center: Vector2,
    /// Half the unrotated width and height.
    pub half_size: Vector2,
    /// Clockwise rotation in degrees.
    pub rotation: f32,
}

impl OverlayRotatedRect {
    /// Builds a rotated rectangle from an axis-aligned rectangle.
    pub fn new(rect: Rect, rotation: f32) -> Self {
        Self {
            center: (rect.min() + rect.max()) * 0.5,
            half_size: Vector2::new(rect.width() * 0.5, rect.height() * 0.5),
            rotation,
        }
    }

    /// Builds an axis-aligned rectangle.
    pub fn axis_aligned(rect: Rect) -> Self {
        Self::new(rect, 0.0)
    }

    /// The unrotated rectangle.
    pub fn rect(self) -> Rect {
        Rect::new(self.center - self.half_size, self.center + self.half_size)
    }

    /// The unrotated size.
    pub fn size(self) -> Vector2 {
        self.half_size * 2.0
    }

    /// Maps a layer-space point into unrotated local space with the origin at
    /// the rectangle's top-left.
    pub fn to_local(self, point: Vector2) -> Vector2 {
        let delta = point - self.center;
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        Vector2::new(
            delta.x * cos + delta.y * sin,
            -delta.x * sin + delta.y * cos,
        ) + self.half_size
    }

    /// The axis-aligned bounding box of the rendered rectangle.
    pub fn aabb(self) -> Rect {
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        let half_x = self.half_size.x * cos.abs() + self.half_size.y * sin.abs();
        let half_y = self.half_size.x * sin.abs() + self.half_size.y * cos.abs();
        Rect::new(
            self.center - Vector2::new(half_x, half_y),
            self.center + Vector2::new(half_x, half_y),
        )
    }
}

/// The four resolved corner radii of a rounded rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct OverlayCornerRadii {
    /// Top-left radius in pixels.
    pub top_left: f32,
    /// Top-right radius in pixels.
    pub top_right: f32,
    /// Bottom-right radius in pixels.
    pub bottom_right: f32,
    /// Bottom-left radius in pixels.
    pub bottom_left: f32,
}

impl OverlayCornerRadii {
    /// Uniform radii.
    pub fn uniform(radius: f32) -> Self {
        Self {
            top_left: radius,
            top_right: radius,
            bottom_right: radius,
            bottom_left: radius,
        }
    }

    /// Whether every radius is zero.
    pub fn is_zero(self) -> bool {
        self.top_left == 0.0
            && self.top_right == 0.0
            && self.bottom_right == 0.0
            && self.bottom_left == 0.0
    }
}

/// One clip shape with optional rounded corners.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct OverlayClipShape {
    /// The clip rectangle in layer space.
    pub rect: OverlayRotatedRect,
    /// Rounded corners of the clip mask.
    pub corner: OverlayCornerRadii,
}

/// The intersection of every shape in [`OverlayClip::shapes`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OverlayClip {
    /// Shapes a point must be inside. An empty list clips nothing.
    pub shapes: Vec<OverlayClipShape>,
}

impl OverlayClip {
    /// Whether the region has no shapes and therefore does not clip.
    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }
}

/// The shape of a `UIGradient` ramp.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OverlayGradientKind {
    /// Linear ramp along a rotated axis.
    #[default]
    Linear,
    /// Radial ramp from the centre.
    Radial,
    /// Elliptical ramp from the centre.
    Elliptical,
    /// Conical sweep around the centre.
    Conical,
}

/// How gradient parameters outside `0..1` are resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OverlayTileMode {
    /// Clamp to the endpoints.
    #[default]
    Clamp,
    /// Repeat every unit.
    Repeat,
    /// Mirror at every integer boundary.
    Mirror,
}

/// A `UIStroke` join style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OverlayLineJoin {
    /// Rounded joins.
    #[default]
    Round,
    /// Bevel joins.
    Bevel,
    /// Mitred joins.
    Miter,
}

/// Where a stroke band sits relative to the border.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OverlayBorderStrokePosition {
    /// The band is outside the border.
    #[default]
    Outer,
    /// The band is inside the border.
    Inner,
    /// The band straddles the border.
    Center,
}

/// Thickness units for a contextual text stroke.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OverlayStrokeSizing {
    /// Thickness is in pixels.
    #[default]
    FixedSize,
    /// Thickness scales with the font size.
    ScaledSize,
}

/// Base text direction of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OverlayTextDirection {
    /// Use the first strong character.
    #[default]
    Auto,
    /// Force left-to-right.
    LeftToRight,
    /// Force right-to-left.
    RightToLeft,
}

/// A `UIGradient` parameter block.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayGradientPaint {
    /// Colour ramp.
    pub color: ColorSequence,
    /// Transparency ramp; `1` is invisible.
    pub transparency: NumberSequence,
    /// Gradient shape.
    pub kind: OverlayGradientKind,
    /// Clockwise rotation in degrees.
    pub rotation: f32,
    /// Centre translation as a fraction of the owning rectangle's size.
    pub offset: Vector2,
    /// Extent multiplier.
    pub scale: f32,
    /// Out-of-range parameter treatment.
    pub tile_mode: OverlayTileMode,
}

/// A solid rectangle fill.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayRect {
    /// The rectangle, including rotation.
    pub rect: OverlayRotatedRect,
    /// Fill colour.
    pub color: Color3,
    /// Fill transparency; `1` is invisible.
    pub transparency: f32,
    /// Rounded corners.
    pub corner: OverlayCornerRadii,
    /// The owning object's `ZIndex`, kept for diagnostics.
    pub z_index: i32,
}

/// A gradient-filled rectangle.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayGradient {
    /// The rectangle, including rotation.
    pub rect: OverlayRotatedRect,
    /// Rounded corners.
    pub corner: OverlayCornerRadii,
    /// The gradient parameters.
    pub paint: OverlayGradientPaint,
    /// The owning object's `ZIndex`, kept for diagnostics.
    pub z_index: i32,
}

/// A caller-owned image texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ImageHandle(pub u64);

/// Texture sampling for one image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OverlayResample {
    /// Smooth magnification and minification.
    #[default]
    Default,
    /// Nearest-neighbour sampling for pixel art.
    Pixelated,
}

/// One image placement.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayImage {
    /// Destination rectangle, including rotation. It may extend past the
    /// element for `Crop` and partial tiles.
    pub rect: OverlayRotatedRect,
    /// The element rectangle the image is clipped to.
    pub clip: OverlayRotatedRect,
    /// Source rectangle in image pixels.
    pub source: Rect,
    /// Full image size in pixels, used to normalise [`Self::source`].
    pub texture_size: Vector2,
    /// The RGBA texture supplied by the caller.
    pub texture: ImageHandle,
    /// Colour multiplier.
    pub color: Color3,
    /// Image transparency; `1` is invisible.
    pub transparency: f32,
    /// Rounded corners applied to the image.
    pub corner: OverlayCornerRadii,
    /// Texture sampling for this image.
    pub resample: OverlayResample,
    /// An optional gradient multiplied over the image.
    pub gradient: Option<OverlayGradientPaint>,
    /// The owning object's `ZIndex`, kept for diagnostics.
    pub z_index: i32,
}

/// An outline applied to every glyph in a text command.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayTextStroke {
    /// Outline colour.
    pub color: Color3,
    /// Outline transparency; `1` is invisible.
    pub transparency: f32,
    /// Outline thickness.
    pub thickness: f32,
    /// Join style.
    pub join: OverlayLineJoin,
    /// Thickness units.
    pub sizing: OverlayStrokeSizing,
}

impl Default for OverlayTextStroke {
    fn default() -> Self {
        Self {
            color: Color3::new(0.0, 0.0, 0.0),
            transparency: 1.0,
            thickness: 1.0,
            join: OverlayLineJoin::Round,
            sizing: OverlayStrokeSizing::FixedSize,
        }
    }
}

/// A background highlight behind one run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayMark {
    /// Highlight colour.
    pub color: Color3,
    /// Highlight transparency; `1` is invisible.
    pub transparency: f32,
}

impl Default for OverlayMark {
    fn default() -> Self {
        Self {
            color: Color3::new(1.0, 1.0, 0.0),
            transparency: 0.0,
        }
    }
}

/// The style of one positioned text run.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OverlayTextStyle {
    /// The font face request.
    pub font: crate::text::FontFace,
    /// A run-specific pixel size, or `None` for the label's default.
    pub size: Option<f32>,
    /// A run-specific glyph colour.
    pub color: Option<Color3>,
    /// A run-specific glyph transparency.
    pub transparency: Option<f32>,
    /// Underline the run.
    pub underline: bool,
    /// Strike through the run.
    pub strikethrough: bool,
    /// Render uppercase (already applied by the layout producer).
    pub uppercase: bool,
    /// Render lowercase as small capitals (already applied by the layout
    /// producer).
    pub smallcaps: bool,
    /// A run-specific outline.
    pub stroke: Option<OverlayTextStroke>,
    /// A background highlight.
    pub mark: Option<OverlayMark>,
    /// Base text direction.
    pub direction: OverlayTextDirection,
}

/// One positioned run in layer coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayTextRun {
    /// The shaped text after case transforms.
    pub text: String,
    /// The run style.
    pub style: OverlayTextStyle,
    /// The run's top-left in layer pixels.
    pub position: Vector2,
    /// The run's advance width.
    pub width: f32,
}

/// One line of text runs in layer coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayText {
    /// The line's draw runs.
    pub runs: Vec<OverlayTextRun>,
    /// A per-node gradient multiplied over the glyph fill.
    pub gradient: Option<OverlayGradientPaint>,
    /// A contextual stroke applied to every glyph in the line.
    pub stroke: Option<OverlayTextStroke>,
    /// Clockwise rotation of the whole line in degrees.
    pub rotation: f32,
    /// The pivot the line rotates about, in layer pixels.
    pub pivot: Vector2,
    /// The text's content rectangle in layer coordinates.
    pub clip: OverlayRotatedRect,
    /// Rounded corners of the clip rectangle.
    pub corner: OverlayCornerRadii,
    /// The owning object's `ZIndex`, kept for diagnostics.
    pub z_index: i32,
}

/// A stroke band between two rotated rectangles.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayStroke {
    /// The outer edge of the band.
    pub outer: OverlayRotatedRect,
    /// The inner edge of the band.
    pub inner: OverlayRotatedRect,
    /// Stroke colour.
    pub color: Color3,
    /// Stroke transparency; `1` is invisible.
    pub transparency: f32,
    /// Join style.
    pub join: OverlayLineJoin,
    /// Where the band sits relative to the border.
    pub position: OverlayBorderStrokePosition,
    /// Rounded corners followed by the band.
    pub corner: OverlayCornerRadii,
    /// An optional gradient multiplied over the stroke.
    pub gradient: Option<OverlayGradientPaint>,
    /// The owning object's `ZIndex`, kept for diagnostics.
    pub z_index: i32,
}

/// One entry of the flat overlay command list.
#[derive(Debug, Clone, PartialEq)]
pub enum OverlayCommand {
    /// Set the active clip region.
    Clip(OverlayClipCommand),
    /// Draw a solid rectangle.
    Rect(OverlayRect),
    /// Draw a gradient rectangle.
    Gradient(OverlayGradient),
    /// Draw an image placement.
    Image(OverlayImage),
    /// Draw one line of text runs.
    Text(OverlayText),
    /// Draw a stroke band.
    Stroke(OverlayStroke),
}

/// The complete 2D overlay command list in paint order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OverlayDrawList {
    /// Commands in paint order.
    pub commands: Vec<OverlayCommand>,
    /// Clip regions referenced by [`OverlayCommand::Clip`].
    pub clips: Vec<OverlayClip>,
}

impl OverlayDrawList {
    /// An empty list.
    pub fn new() -> Self {
        Self::default()
    }

    /// The region a clip command refers to.
    pub fn clip(&self, id: OverlayClipId) -> Option<&OverlayClip> {
        self.clips.get(id.0)
    }

    /// The number of commands.
    pub fn len(&self) -> usize {
        self.commands.len()
    }

    /// Whether the list has no commands.
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::{OverlayClipId, OverlayCornerRadii, OverlayRotatedRect};
    use rbx_math::{Rect, Vector2};

    #[test]
    fn rotated_local_coordinates_match_the_gui_contract() {
        let rect = OverlayRotatedRect::new(Rect::from_corners(0.0, 0.0, 100.0, 50.0), 90.0);
        let local = rect.to_local(Vector2::new(50.0, 25.0));
        assert!((local.x - 50.0).abs() <= 1e-4);
        assert!((local.y - 25.0).abs() <= 1e-4);
        let corner = rect.to_local(Vector2::new(25.0, -25.0));
        assert!((corner.x - 0.0).abs() <= 1e-3);
        assert!((corner.y - 50.0).abs() <= 1e-3);
    }

    #[test]
    fn rotated_aabb_contains_every_corner() {
        let rect = OverlayRotatedRect::new(Rect::from_corners(600.0, 300.0, 800.0, 400.0), 45.0);
        let bounds = rect.aabb();
        assert!((bounds.min().x - 593.934).abs() <= 1e-2);
        assert!((bounds.max().y - 456.066).abs() <= 1e-2);
    }

    #[test]
    fn clip_ids_index_regions() {
        let id = OverlayClipId(0);
        assert_eq!(id.0, 0);
        assert!(OverlayCornerRadii::uniform(4.0).top_left == 4.0);
    }
}
