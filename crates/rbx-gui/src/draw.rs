//! The flat, ordered draw list consumed by a renderer.
//!
//! Commands are emitted in paint order. [`DrawCommand::Clip`] sets the active
//! clip region for every following command, indexing [`crate::layout::GuiLayout::clips`];
//! an empty region clears the clip. A renderer composites each command in
//! list order. No GPU work happens here.

use rbx_math::{Color3, Rect, Vector2};

use crate::enums::{BorderStrokePosition, LineJoinMode, ResampleMode};
use crate::geometry::{ClipRegion, CornerRadii, RotatedRect};
use crate::gradient::GradientPaint;
use crate::rich_text::{TextStrokeStyle, TextStyle};

/// An index into [`crate::layout::GuiLayout::clips`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct ClipId(pub usize);

/// The active clip region for subsequent commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClipCommand(pub ClipId);

/// A solid rectangular fill.
#[derive(Debug, Clone, PartialEq)]
pub struct RectDraw {
    /// The rectangle, including its rotation.
    pub rect: RotatedRect,
    /// Fill colour.
    pub color: Color3,
    /// Fill transparency.
    pub transparency: f32,
    /// Rounded corners applied to the fill.
    pub corner: CornerRadii,
    /// The owning object's `ZIndex`, for diagnostics.
    pub z_index: i32,
}

/// A gradient-filled rectangle. Replaces a solid [`RectDraw`].
#[derive(Debug, Clone, PartialEq)]
pub struct GradientDraw {
    /// The rectangle, including its rotation.
    pub rect: RotatedRect,
    /// Rounded corners applied to the fill.
    pub corner: CornerRadii,
    /// The gradient parameters.
    pub paint: GradientPaint,
    /// The owning object's `ZIndex`, for diagnostics.
    pub z_index: i32,
}

/// One image draw.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageDraw {
    /// Destination rectangle, including rotation. It may extend past the
    /// element for `Crop` and partial tiles.
    pub rect: RotatedRect,
    /// The element rectangle the image is clipped to.
    pub clip: RotatedRect,
    /// Source rectangle in image pixels.
    pub source: Rect,
    /// Colour multiplier.
    pub color: Color3,
    /// Image transparency.
    pub transparency: f32,
    /// Rounded corners applied to the image.
    pub corner: CornerRadii,
    /// Texture sampling for this image.
    pub resample: ResampleMode,
    /// Per-node gradient applied to the image fill.
    pub gradient: Option<GradientPaint>,
    /// The owning object's `ZIndex`, for diagnostics.
    pub z_index: i32,
}

/// One positioned text run in layer coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedRun {
    /// The shaped text after case transforms.
    pub text: String,
    /// The run style.
    pub style: TextStyle,
    /// The run's top-left in layer pixels.
    pub position: Vector2,
    /// The run's advance width.
    pub width: f32,
}

/// Text runs belonging to one line, in layer coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct TextDraw {
    /// The line's draw runs.
    pub runs: Vec<PlacedRun>,
    /// A per-node gradient applied to the glyph fill.
    pub gradient: Option<GradientPaint>,
    /// A contextual stroke applied to every glyph in the line.
    pub stroke: Option<TextStrokeStyle>,
    /// The rotation applied to the whole line, in degrees.
    pub rotation: f32,
    /// The pivot the line rotates about, in layer pixels.
    pub pivot: Vector2,
    /// The owning object's `ZIndex`, for diagnostics.
    pub z_index: i32,
    /// The text's content rectangle in layer coordinates, clipped to the
    /// object. Glyphs outside it are not drawn.
    pub clip: RotatedRect,
    /// Rounded corners of the clip rectangle.
    pub corner: CornerRadii,
}

/// A stroke band between two rotated rectangles.
#[derive(Debug, Clone, PartialEq)]
pub struct StrokeDraw {
    /// The outer edge of the band.
    pub outer: RotatedRect,
    /// The inner edge of the band.
    pub inner: RotatedRect,
    /// Stroke colour.
    pub color: Color3,
    /// Stroke transparency.
    pub transparency: f32,
    /// Join style.
    pub join: LineJoinMode,
    /// Where the band sits relative to the border.
    pub position: BorderStrokePosition,
    /// Rounded corners followed by the band.
    pub corner: CornerRadii,
    /// Per-node gradient applied to the stroke.
    pub gradient: Option<GradientPaint>,
    /// Sibling stroke ordering key.
    pub z_index: i32,
}

/// One entry of the flat draw list.
#[derive(Debug, Clone, PartialEq)]
pub enum DrawCommand {
    /// Set the active clip region.
    Clip(ClipCommand),
    /// Draw a solid rectangle.
    Rect(RectDraw),
    /// Draw a gradient rectangle.
    Gradient(GradientDraw),
    /// Draw an image placement.
    Image(ImageDraw),
    /// Draw one line of text runs.
    Text(TextDraw),
    /// Draw a stroke band.
    Stroke(StrokeDraw),
}

/// The complete draw list of a laid-out GUI.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DrawList {
    /// Commands in paint order.
    pub commands: Vec<DrawCommand>,
    /// Clip regions referenced by [`DrawCommand::Clip`].
    pub clips: Vec<ClipRegion>,
}
