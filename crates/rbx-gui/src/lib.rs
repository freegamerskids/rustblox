//! 2D GUI layout, paint order and hit testing over plain node descriptions.
//!
//! The crate is independent of `rbx-dom`: a caller maps instances onto
//! [`node::Gui`], supplies a viewport and a [`text::FontMetrics`] provider,
//! and receives a flat, ordered [`draw::DrawCommand`] list plus the
//! reverse-paint-ordered hit list. The observable contract is
//! `docs/spec/gui-layout.md`.

pub mod draw;
pub mod enums;
pub mod font;
pub mod geometry;
pub mod gradient;
pub mod image;
pub mod layout;
pub mod node;
pub mod rich_text;
pub mod style;
pub mod text;
pub mod world;

pub use draw::{
    ClipCommand, ClipId, DrawCommand, DrawList, GradientDraw, ImageDraw, PlacedRun, RectDraw,
    StrokeDraw, TextDraw,
};
pub use enums::{
    ApplyStrokeMode, AspectType, AutomaticSize, BorderMode, BorderStrokePosition, DominantAxis,
    FillDirection, FontFace, FontFamily, FontWeight, GradientType, GuiKind, HorizontalAlignment,
    ItemLineAlignment, LineJoinMode, ResampleMode, ScaleType, ScreenInsets, ScrollBarInset,
    ScrollingDirection, SortOrder, StartCorner, StrokeSizingMode, SurfaceGuiSizingMode,
    TableMajorAxis, TextDirection, TextTruncate, TextXAlignment, TextYAlignment, TileMode,
    UIFlexAlignment, UIFlexMode, VerticalAlignment, ZIndexBehavior,
};
pub use font::{
    DEFAULT_FAMILY_STEM, FontError, FontFaceDef, FontFamilyDef, FontLoadStrategy, FontRegistry,
    FontSource, FontVerticalMetrics, RasterizedGlyph, ResolvedFaceInfo,
};
pub use geometry::{ClipRegion, CornerRadii, Edges, RotatedRect, StrokeGeometry};
pub use gradient::GradientPaint;
pub use image::{ImageLayout, ImagePlacement};
pub use layout::{
    GuiLayout, LayerClass, ResolvedLayer, ResolvedObject, ResolvedShadow, ResolvedStroke,
    jump_page_index,
    next_page_index, previous_page_index, shortest_page_delta,
};
pub use node::{
    AspectRatioConstraint, Background, BillboardGui, Border, Content, Corner, FlexItem, Gradient,
    GridLayout, Gui, ImageProps, Insets, Layer, ListLayout, Node, NodeId, ObjectNode, Padding,
    PageLayout, Scale, ScreenGui, ScrollingProps, Shadow, SizeConstraint, Stroke, SurfaceGui,
    TableLayout,
    TextBoxProps, TextProps, TextSizeConstraint, TextStroke, Viewport,
};
pub use rich_text::{
    MarkStyle, RichText, StyledCluster, TextStrokeStyle, TextStyle, parse as parse_rich_text,
};
pub use text::{
    FontMetrics, TextCaret, TextLayout, TextLine, TextLineOrigin, TextRun, TextSelection,
};
pub use world::{
    BillboardPlacement, BillboardRect, LayerWorld, ProjectedGuiPoint, SurfaceFace, SurfaceHit,
    SurfacePlacement, SurfacePointerHit, WorldCamera, face_normal, surface_face,
};
