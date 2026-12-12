//! Plain node descriptions for the GUI tree.
//!
//! A [`Gui`] owns every layer collector, each [`Layer`] owns a tree of
//! [`Node`] values, and every node carries a [`NodeId`]. The types are
//! deliberately independent of `rbx-dom`; a later integration maps instances
//! onto them. Modifier classes (`UIListLayout`, `UICorner` and so on) are
//! children of the object they affect, exactly as they are in the instance
//! tree, and they are never layout items or paint objects.

use rbx_math::{
    CFrame, Color3, ColorSequence, NormalId, NumberSequence, Rect, UDim, UDim2, Vector2, Vector3,
};

use crate::enums::{
    ApplyStrokeMode, AspectType, AutomaticSize, BorderMode, BorderStrokePosition, DominantAxis,
    FillDirection, FontFace, GradientType, HorizontalAlignment, ItemLineAlignment, LineJoinMode,
    ResampleMode, ScaleType, ScreenInsets, ScrollBarInset, ScrollingDirection, SortOrder,
    StartCorner, StrokeSizingMode, SurfaceGuiSizingMode, TableMajorAxis, TextDirection,
    TextTruncate, TextXAlignment, TextYAlignment, TileMode, UIFlexAlignment, UIFlexMode,
    VerticalAlignment, ZIndexBehavior,
};

/// An opaque, caller-assigned identity for one GUI node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct NodeId(pub u64);

/// One node of the GUI description tree.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum Node {
    /// A `GuiObject`.
    Object(ObjectNode),
    /// A `UIListLayout`.
    ListLayout(ListLayout),
    /// A `UIGridLayout`.
    GridLayout(GridLayout),
    /// A `UITableLayout`.
    TableLayout(TableLayout),
    /// A `UIPageLayout`.
    PageLayout(PageLayout),
    /// A `UIPadding`.
    Padding(Padding),
    /// A `UIScale`.
    Scale(Scale),
    /// A `UICorner`.
    Corner(Corner),
    /// A `UIStroke`.
    Stroke(Stroke),
    /// A `UIShadow`.
    Shadow(Shadow),
    /// A `UIGradient`.
    Gradient(Gradient),
    /// A `UIFlexItem`.
    FlexItem(FlexItem),
    /// A `UISizeConstraint`.
    SizeConstraint(SizeConstraint),
    /// A `UIAspectRatioConstraint`.
    AspectRatioConstraint(AspectRatioConstraint),
    /// A `UITextSizeConstraint`.
    TextSizeConstraint(TextSizeConstraint),
}

impl Node {
    /// The node's identity.
    pub fn id(&self) -> NodeId {
        match self {
            Self::Object(node) => node.id,
            Self::ListLayout(node) => node.id,
            Self::GridLayout(node) => node.id,
            Self::TableLayout(node) => node.id,
            Self::PageLayout(node) => node.id,
            Self::Padding(node) => node.id,
            Self::Scale(node) => node.id,
            Self::Corner(node) => node.id,
            Self::Stroke(node) => node.id,
            Self::Shadow(node) => node.id,
            Self::Gradient(node) => node.id,
            Self::FlexItem(node) => node.id,
            Self::SizeConstraint(node) => node.id,
            Self::AspectRatioConstraint(node) => node.id,
            Self::TextSizeConstraint(node) => node.id,
        }
    }

    /// The object when this node is a `GuiObject`.
    pub fn as_object(&self) -> Option<&ObjectNode> {
        match self {
            Self::Object(node) => Some(node),
            _ => None,
        }
    }
}

/// A solid background fill.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Background {
    /// Fill colour.
    pub color: Color3,
    /// Fill transparency, `0` opaque and `1` invisible.
    pub transparency: f32,
}

impl Default for Background {
    fn default() -> Self {
        Self {
            color: Color3::new(1.0, 1.0, 1.0),
            transparency: 0.0,
        }
    }
}

/// A rectangular border drawn inside the object's edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Border {
    /// Border colour.
    pub color: Color3,
    /// Border transparency.
    pub transparency: f32,
    /// Border width in logical pixels.
    pub size: f32,
    /// Where the band sits relative to the object's rectangle.
    pub mode: BorderMode,
}

impl Default for Border {
    fn default() -> Self {
        Self {
            color: Color3::new(0.0, 0.0, 0.0),
            transparency: 0.0,
            size: 1.0,
            mode: BorderMode::Outline,
        }
    }
}

/// The content a `GuiObject` renders beneath its children.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Content {
    /// No intrinsic content.
    #[default]
    None,
    /// Text content.
    Text(TextProps),
    /// Image content.
    Image(ImageProps),
    /// A scrollable canvas.
    Scrolling(ScrollingProps),
}

/// A `GuiObject` and its children.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectNode {
    /// Node identity.
    pub id: NodeId,
    /// The instance name, used by `SortOrder.Name`.
    pub name: String,
    /// The object class.
    pub kind: crate::enums::GuiKind,
    /// Whether the object and its subtree take part in layout and painting.
    pub visible: bool,
    /// Position relative to the parent's top-left, before layout overrides.
    pub position: UDim2,
    /// Size in the parent's coordinate space.
    pub size: UDim2,
    /// Anchor point, as a fraction of the object's own size.
    pub anchor_point: Vector2,
    /// Clockwise rotation in degrees about the object's centre.
    pub rotation: f32,
    /// Paint-order key. Default `1`.
    pub z_index: i32,
    /// Ordering key for sibling layouts. Default `0`.
    pub layout_order: i32,
    /// Axes that grow to fit content.
    pub automatic_size: AutomaticSize,
    /// Whether descendants are clipped to this object's rendered rectangle.
    pub clips_descendants: bool,
    /// The object's own `CanvasGroup.GroupTransparency`, when it is a
    /// `CanvasGroup`. The renderer flattens the subtree through this alpha.
    pub group_transparency: Option<f32>,
    /// The background fill, when the class draws one.
    pub background: Option<Background>,
    /// The border, when the class draws one.
    pub border: Option<Border>,
    /// Intrinsic text, image or scrolling content.
    pub content: Content,
    /// Children, including modifier classes.
    pub children: Vec<Node>,
}

impl ObjectNode {
    /// Builds an object with the canonical defaults: visible, zero size, no
    /// rotation, `ZIndex = 1`, `LayoutOrder = 0`, no automatic sizing and no
    /// content.
    pub fn new(id: NodeId, kind: crate::enums::GuiKind) -> Self {
        Self {
            id,
            name: String::new(),
            kind,
            visible: true,
            position: UDim2::default(),
            size: UDim2::default(),
            anchor_point: Vector2::ZERO,
            rotation: 0.0,
            z_index: 1,
            layout_order: 0,
            automatic_size: AutomaticSize::None,
            clips_descendants: false,
            group_transparency: None,
            background: None,
            border: None,
            content: Content::None,
            children: Vec::new(),
        }
    }

    /// Builds a `Frame` with an opaque white background.
    pub fn frame(id: NodeId) -> Self {
        let mut node = Self::new(id, crate::enums::GuiKind::Frame);
        node.background = Some(Background::default());
        node.border = Some(Border::default());
        node
    }

    /// Adds a child and returns the object for chaining.
    pub fn with_child(mut self, child: Node) -> Self {
        self.children.push(child);
        self
    }

    /// The effective text presented by the object.
    ///
    /// A `TextBox` shows its placeholder when the text is empty and the box
    /// is not focused.
    pub fn displayed_text(&self) -> Option<&str> {
        match &self.content {
            Content::Text(text) => Some(text.displayed_text()),
            _ => None,
        }
    }
}

/// Text properties shared by `TextLabel`, `TextButton` and `TextBox`.
#[derive(Debug, Clone, PartialEq)]
pub struct TextProps {
    /// The source string. `\n` is an explicit line break.
    pub text: String,
    /// Whether rich-text markup is parsed.
    pub rich_text: bool,
    /// The base font face.
    pub font: FontFace,
    /// Nominal line height in pixels. Default `8`.
    pub text_size: f32,
    /// Line spacing multiplier, clamped to `1.0..=3.0`. Default `1`.
    pub line_height: f32,
    /// Fit text to the content box by choosing the largest integer size.
    pub text_scaled: bool,
    /// Wrap at the content width.
    pub wrapped: bool,
    /// How overflowing lines are truncated.
    pub truncate: TextTruncate,
    /// Horizontal alignment inside the content box.
    pub x_alignment: TextXAlignment,
    /// Vertical alignment of the line block.
    pub y_alignment: TextYAlignment,
    /// Base glyph colour.
    pub color: Color3,
    /// Glyph fill transparency.
    pub transparency: f32,
    /// Glyph outline, when any.
    pub stroke: Option<TextStroke>,
    /// Maximum grapheme clusters drawn, or `-1` for all.
    pub max_visible_graphemes: i32,
    /// Base text direction.
    pub direction: TextDirection,
    /// Editing state for a `TextBox`.
    pub text_box: Option<TextBoxProps>,
}

impl Default for TextProps {
    fn default() -> Self {
        Self {
            text: String::new(),
            rich_text: false,
            font: FontFace::default(),
            text_size: 8.0,
            line_height: 1.0,
            text_scaled: false,
            wrapped: false,
            truncate: TextTruncate::None,
            x_alignment: TextXAlignment::Center,
            y_alignment: TextYAlignment::Center,
            color: Color3::new(0.0, 0.0, 0.0),
            transparency: 0.0,
            stroke: None,
            max_visible_graphemes: -1,
            direction: TextDirection::Auto,
            text_box: None,
        }
    }
}

impl TextProps {
    /// Builds text properties with the given string and default styling.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    /// The string presented by the object, accounting for placeholder text
    /// and focus.
    pub fn displayed_text(&self) -> &str {
        if let Some(text_box) = &self.text_box
            && self.text.is_empty()
            && !text_box.focused
        {
            return &text_box.placeholder_text;
        }
        &self.text
    }
}

/// A glyph outline drawn behind text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStroke {
    /// Outline colour.
    pub color: Color3,
    /// Outline transparency, `1` invisible.
    pub transparency: f32,
    /// Outline thickness in pixels.
    pub thickness: f32,
}

impl Default for TextStroke {
    fn default() -> Self {
        Self {
            color: Color3::new(0.0, 0.0, 0.0),
            transparency: 1.0,
            thickness: 1.0,
        }
    }
}

/// Editing state for a `TextBox`.
#[derive(Debug, Clone, PartialEq)]
pub struct TextBoxProps {
    /// Shown while the box is empty and unfocused.
    pub placeholder_text: String,
    /// Clear the text when the box gains focus.
    pub clear_text_on_focus: bool,
    /// Allow newline insertion.
    pub multiline: bool,
    /// Accept keyboard edits.
    pub editable: bool,
    /// Byte offset of the caret, or `-1` while unfocused.
    pub cursor_position: i32,
    /// Byte offset where the selection starts, or `-1` for no selection.
    pub selection_start: i32,
    /// Whether the box currently has keyboard focus.
    pub focused: bool,
}

impl Default for TextBoxProps {
    fn default() -> Self {
        Self {
            placeholder_text: String::new(),
            clear_text_on_focus: true,
            multiline: false,
            editable: true,
            cursor_position: -1,
            selection_start: -1,
            focused: false,
        }
    }
}

/// Image content rendered inside an `ImageLabel` or `ImageButton`.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageProps {
    /// Source image size in pixels. This is an environment input, not a
    /// property.
    pub image_size: Vector2,
    /// Pixel offset of the displayed source sub-rectangle.
    pub rect_offset: Vector2,
    /// Pixel size of the displayed source sub-rectangle; zero components use
    /// the whole image.
    pub rect_size: Vector2,
    /// How the source maps onto the element.
    pub scale_type: ScaleType,
    /// Nine-slice centre in source pixels.
    pub slice_center: Rect,
    /// Multiplier on the nine-slice edge sizes.
    pub slice_scale: f32,
    /// Tile size for `ScaleType::Tile`.
    pub tile_size: UDim2,
    /// Colour multiplier.
    pub color: Color3,
    /// Image transparency.
    pub transparency: f32,
    /// Texture sampling for magnification and minification.
    pub resample: ResampleMode,
}

impl Default for ImageProps {
    fn default() -> Self {
        Self {
            image_size: Vector2::ZERO,
            rect_offset: Vector2::ZERO,
            rect_size: Vector2::ZERO,
            scale_type: ScaleType::Stretch,
            slice_center: Rect::default(),
            slice_scale: 1.0,
            tile_size: UDim2::from_scale(1.0, 1.0),
            color: Color3::new(1.0, 1.0, 1.0),
            transparency: 0.0,
            resample: ResampleMode::Default,
        }
    }
}

impl ImageProps {
    /// The source sub-rectangle in image pixels.
    pub fn source_rect(&self) -> Rect {
        if self.rect_size.x > 0.0 && self.rect_size.y > 0.0 {
            Rect::new(self.rect_offset, self.rect_offset + self.rect_size)
        } else {
            Rect::new(Vector2::ZERO, self.image_size)
        }
    }
}

/// `ScrollingFrame` canvas properties.
#[derive(Debug, Clone, PartialEq)]
pub struct ScrollingProps {
    /// The canvas size, resolved against the frame's `AbsoluteSize`.
    pub canvas_size: UDim2,
    /// The canvas translation. The canonical value is clamped to the
    /// scrollable range on every layout pass.
    pub canvas_position: Vector2,
    /// Axes whose canvas grows to fit content.
    pub automatic_canvas_size: AutomaticSize,
    /// Axes that can scroll.
    pub scrolling_direction: ScrollingDirection,
    /// Vertical scrollbar gutter behaviour.
    pub vertical_scroll_bar_inset: ScrollBarInset,
    /// Horizontal scrollbar gutter behaviour.
    pub horizontal_scroll_bar_inset: ScrollBarInset,
    /// Scrollbar thickness in pixels.
    pub scroll_bar_thickness: f32,
    /// Whether user scrolling is enabled.
    pub scrolling_enabled: bool,
}

impl Default for ScrollingProps {
    fn default() -> Self {
        Self {
            canvas_size: UDim2::new(0.0, 0.0, 2.0, 0.0),
            canvas_position: Vector2::ZERO,
            automatic_canvas_size: AutomaticSize::None,
            scrolling_direction: ScrollingDirection::XY,
            vertical_scroll_bar_inset: ScrollBarInset::None,
            horizontal_scroll_bar_inset: ScrollBarInset::None,
            scroll_bar_thickness: 12.0,
            scrolling_enabled: true,
        }
    }
}

/// `UIListLayout` properties.
#[derive(Debug, Clone, PartialEq)]
pub struct ListLayout {
    /// Node identity.
    pub id: NodeId,
    /// The primary stacking axis.
    pub fill_direction: FillDirection,
    /// Gap between items, resolved against the content rectangle.
    pub padding: UDim,
    /// Cross-axis alignment for a vertical list.
    pub horizontal_alignment: HorizontalAlignment,
    /// Main-axis alignment for a vertical list.
    pub vertical_alignment: VerticalAlignment,
    /// Item sort order.
    pub sort_order: SortOrder,
    /// Insert line breaks when the main axis is exhausted.
    pub wraps: bool,
    /// Flex mode for a horizontal list.
    pub horizontal_flex: UIFlexAlignment,
    /// Flex mode for a vertical list.
    pub vertical_flex: UIFlexAlignment,
    /// Cross-axis alignment of items within each line.
    pub item_line_alignment: ItemLineAlignment,
}

impl ListLayout {
    /// Builds a vertical list with default properties.
    pub fn new(id: NodeId) -> Self {
        Self {
            id,
            fill_direction: FillDirection::Vertical,
            padding: UDim::default(),
            horizontal_alignment: HorizontalAlignment::Left,
            vertical_alignment: VerticalAlignment::Top,
            sort_order: SortOrder::LayoutOrder,
            wraps: false,
            horizontal_flex: UIFlexAlignment::None,
            vertical_flex: UIFlexAlignment::None,
            item_line_alignment: ItemLineAlignment::Automatic,
        }
    }
}

/// `UIGridLayout` properties.
#[derive(Debug, Clone, PartialEq)]
pub struct GridLayout {
    /// Node identity.
    pub id: NodeId,
    /// Cell size resolved against the parent's `AbsoluteSize`.
    pub cell_size: UDim2,
    /// Cell gap resolved against the parent's `AbsoluteSize`.
    pub cell_padding: UDim2,
    /// The fill axis.
    pub fill_direction: FillDirection,
    /// Caps the cell count on the fill axis; `0` means no cap.
    pub max_cells: u32,
    /// The direction the grid grows from.
    pub start_corner: StartCorner,
    /// Block alignment.
    pub horizontal_alignment: HorizontalAlignment,
    /// Block alignment.
    pub vertical_alignment: VerticalAlignment,
    /// Item sort order.
    pub sort_order: SortOrder,
}

impl GridLayout {
    /// Builds a horizontal grid with the canonical default cell and padding.
    pub fn new(id: NodeId) -> Self {
        Self {
            id,
            cell_size: UDim2::from_offset(100.0, 100.0),
            cell_padding: UDim2::from_offset(5.0, 5.0),
            fill_direction: FillDirection::Horizontal,
            max_cells: 0,
            start_corner: StartCorner::TopLeft,
            horizontal_alignment: HorizontalAlignment::Left,
            vertical_alignment: VerticalAlignment::Top,
            sort_order: SortOrder::LayoutOrder,
        }
    }
}

/// `UITableLayout` properties.
#[derive(Debug, Clone, PartialEq)]
pub struct TableLayout {
    /// Node identity.
    pub id: NodeId,
    /// Which grouping is the major axis.
    pub major_axis: TableMajorAxis,
    /// The cell flow direction; the major axis wins if they disagree.
    pub fill_direction: FillDirection,
    /// Gap between rows and columns, resolved against the parent's
    /// `AbsoluteSize`.
    pub padding: UDim2,
    /// Distribute the content width across the columns.
    pub fill_empty_space_columns: bool,
    /// Distribute the content height across the rows.
    pub fill_empty_space_rows: bool,
    /// Block alignment.
    pub horizontal_alignment: HorizontalAlignment,
    /// Block alignment.
    pub vertical_alignment: VerticalAlignment,
    /// Sort order for rows/columns and for cells within them.
    pub sort_order: SortOrder,
}

impl TableLayout {
    /// Builds a row-major table with no padding.
    pub fn new(id: NodeId) -> Self {
        Self {
            id,
            major_axis: TableMajorAxis::RowMajor,
            fill_direction: FillDirection::Vertical,
            padding: UDim2::default(),
            fill_empty_space_columns: false,
            fill_empty_space_rows: false,
            horizontal_alignment: HorizontalAlignment::Left,
            vertical_alignment: VerticalAlignment::Top,
            sort_order: SortOrder::LayoutOrder,
        }
    }
}

/// `UIPageLayout` properties.
#[derive(Debug, Clone, PartialEq)]
pub struct PageLayout {
    /// Node identity.
    pub id: NodeId,
    /// Page flow direction.
    pub fill_direction: FillDirection,
    /// Gap between pages.
    pub padding: UDim,
    /// The page that currently occupies the content rectangle.
    pub current_page: Option<NodeId>,
    /// Whether `Next`/`Previous` wrap around the ends.
    pub circular: bool,
    /// Whether transitions animate.
    pub animated: bool,
    /// Transition duration in seconds, clamped to at least `0.01` when used.
    pub tween_time: f32,
    /// Item sort order.
    pub sort_order: SortOrder,
}

impl PageLayout {
    /// Builds a horizontal page layout without a selected page.
    pub fn new(id: NodeId) -> Self {
        Self {
            id,
            fill_direction: FillDirection::Horizontal,
            padding: UDim::default(),
            current_page: None,
            circular: false,
            animated: true,
            tween_time: 1.0,
            sort_order: SortOrder::LayoutOrder,
        }
    }
}

/// `UIPadding` properties.
#[derive(Debug, Clone, PartialEq)]
pub struct Padding {
    /// Node identity.
    pub id: NodeId,
    /// Left inset.
    pub left: UDim,
    /// Right inset.
    pub right: UDim,
    /// Top inset.
    pub top: UDim,
    /// Bottom inset.
    pub bottom: UDim,
}

impl Padding {
    /// Builds zero padding.
    pub fn new(id: NodeId) -> Self {
        Self {
            id,
            left: UDim::default(),
            right: UDim::default(),
            top: UDim::default(),
            bottom: UDim::default(),
        }
    }
}

/// `UIScale` properties.
#[derive(Debug, Clone, PartialEq)]
pub struct Scale {
    /// Node identity.
    pub id: NodeId,
    /// Multiplier on the parent's absolute size and rendered content.
    pub scale: f32,
}

impl Scale {
    /// Builds a scale of one.
    pub fn new(id: NodeId) -> Self {
        Self { id, scale: 1.0 }
    }
}

/// `UICorner` properties.
#[derive(Debug, Clone, PartialEq)]
pub struct Corner {
    /// Node identity.
    pub id: NodeId,
    /// Top-left radius relative to the parent's shorter side.
    pub top_left: UDim,
    /// Top-right radius.
    pub top_right: UDim,
    /// Bottom-right radius.
    pub bottom_right: UDim,
    /// Bottom-left radius.
    pub bottom_left: UDim,
}

impl Corner {
    /// Builds a corner with the canonical `0, 8` uniform radius.
    pub fn new(id: NodeId) -> Self {
        Self {
            id,
            top_left: UDim::new(0.0, 8.0),
            top_right: UDim::new(0.0, 8.0),
            bottom_right: UDim::new(0.0, 8.0),
            bottom_left: UDim::new(0.0, 8.0),
        }
    }

    /// Builds a corner with the same radius on all four corners.
    pub fn uniform(id: NodeId, radius: UDim) -> Self {
        Self {
            id,
            top_left: radius,
            top_right: radius,
            bottom_right: radius,
            bottom_left: radius,
        }
    }
}

/// `UIStroke` properties.
#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    /// Node identity.
    pub id: NodeId,
    /// Outline thickness.
    pub thickness: f32,
    /// Outline colour.
    pub color: Color3,
    /// Outline transparency.
    pub transparency: f32,
    /// Whether the stroke targets text glyphs or the border.
    pub apply_mode: ApplyStrokeMode,
    /// Join style.
    pub line_join: LineJoinMode,
    /// Whether the stroke draws.
    pub enabled: bool,
    /// Where the band sits relative to the border.
    pub border_position: BorderStrokePosition,
    /// Path offset along both axes.
    pub border_offset: UDim,
    /// Whether thickness is measured in pixels or relative units.
    pub sizing_mode: StrokeSizingMode,
    /// Sibling stroke ordering key.
    pub z_index: i32,
    /// An optional gradient applied to the stroke path, equivalent to a
    /// `UIGradient` child of the stroke.
    pub gradient: Option<Gradient>,
}

impl Stroke {
    /// Builds a black, one-pixel outer stroke.
    pub fn new(id: NodeId) -> Self {
        Self {
            id,
            thickness: 1.0,
            color: Color3::new(0.0, 0.0, 0.0),
            transparency: 0.0,
            apply_mode: ApplyStrokeMode::Contextual,
            line_join: LineJoinMode::Round,
            enabled: true,
            border_position: BorderStrokePosition::Outer,
            border_offset: UDim::default(),
            sizing_mode: StrokeSizingMode::FixedSize,
            z_index: 0,
            gradient: None,
        }
    }
}

/// `UIShadow` properties.
///
/// A shadow is a soft silhouette drawn behind its owner. The GUI layout emits
/// concentric rounded rects that approximate the blur, so no offscreen pass is
/// needed for this effect.
#[derive(Debug, Clone, PartialEq)]
pub struct Shadow {
    /// Node identity.
    pub id: NodeId,
    /// Shadow colour.
    pub color: Color3,
    /// Shadow transparency at the silhouette's core.
    pub transparency: f32,
    /// Blur radius, resolved against the object's shorter side.
    pub blur: UDim,
    /// Spread as a per-axis inset (negative values shrink).
    pub spread: UDim2,
    /// Offset from the object's position.
    pub offset: UDim2,
    /// Paint-order key.
    pub z_index: i32,
    /// Whether the shadow draws.
    pub enabled: bool,
}

impl Shadow {
    /// A disabled shadow with the class defaults.
    pub fn new(id: NodeId) -> Self {
        Self {
            id,
            color: Color3::new(0.0, 0.0, 0.0),
            transparency: 0.0,
            blur: UDim::new(0.0, 0.0),
            spread: UDim2::default(),
            offset: UDim2::default(),
            z_index: 1,
            enabled: true,
        }
    }
}

/// `UIGradient` properties.
#[derive(Debug, Clone, PartialEq)]
pub struct Gradient {
    /// Node identity.
    pub id: NodeId,
    /// Colour ramp.
    pub color: ColorSequence,
    /// Transparency ramp.
    pub transparency: NumberSequence,
    /// Gradient shape.
    pub kind: GradientType,
    /// Clockwise rotation in degrees.
    pub rotation: f32,
    /// Translation from the centre, as a fraction of `(width, height)`.
    pub offset: Vector2,
    /// Gradient extent multiplier.
    pub scale: f32,
    /// How out-of-range parameters are resolved.
    pub tile_mode: TileMode,
    /// Whether the gradient is applied.
    pub enabled: bool,
}

impl Gradient {
    /// Builds a white-to-white linear gradient with no transparency.
    pub fn new(id: NodeId) -> Self {
        Self {
            id,
            color: ColorSequence::constant(Color3::new(1.0, 1.0, 1.0)).expect("white is in gamut"),
            transparency: NumberSequence::constant(0.0),
            kind: GradientType::Linear,
            rotation: 0.0,
            offset: Vector2::ZERO,
            scale: 1.0,
            tile_mode: TileMode::Clamp,
            enabled: true,
        }
    }

    /// Builds a two-stop linear colour gradient with no transparency.
    ///
    /// Out-of-gamut channels are clamped into `0..=1` so that arbitrary input
    /// cannot fail construction.
    pub fn linear(id: NodeId, start: Color3, end: Color3) -> Self {
        let clamp = |color: Color3| {
            Color3::new(
                color.r.clamp(0.0, 1.0),
                color.g.clamp(0.0, 1.0),
                color.b.clamp(0.0, 1.0),
            )
        };
        let color = match ColorSequence::linear(clamp(start), clamp(end)) {
            Ok(color) => color,
            Err(_) => return Self::new(id),
        };
        Self {
            color,
            ..Self::new(id)
        }
    }
}

/// `UIFlexItem` properties.
#[derive(Debug, Clone, PartialEq)]
pub struct FlexItem {
    /// Node identity.
    pub id: NodeId,
    /// Grow/shrink mode.
    pub flex_mode: UIFlexMode,
    /// Grow weight for `Custom`.
    pub grow_ratio: f32,
    /// Shrink weight for `Custom`.
    pub shrink_ratio: f32,
    /// Per-item cross-axis alignment in its flex line.
    pub item_line_alignment: ItemLineAlignment,
}

impl FlexItem {
    /// Builds a flex item that keeps its size.
    pub fn new(id: NodeId) -> Self {
        Self {
            id,
            flex_mode: UIFlexMode::None,
            grow_ratio: 0.0,
            shrink_ratio: 0.0,
            item_line_alignment: ItemLineAlignment::Automatic,
        }
    }

    /// The grow and shrink weights selected by the mode.
    pub fn weights(&self) -> (f32, f32) {
        match self.flex_mode {
            UIFlexMode::None => (0.0, 0.0),
            UIFlexMode::Grow => (1.0, 0.0),
            UIFlexMode::Shrink => (0.0, 1.0),
            UIFlexMode::Fill => (1.0, 1.0),
            UIFlexMode::Custom => (self.grow_ratio, self.shrink_ratio),
        }
    }
}

/// `UISizeConstraint` properties.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SizeConstraint {
    /// Node identity.
    pub id: NodeId,
    /// Minimum size.
    pub min_size: Vector2,
    /// Maximum size.
    pub max_size: Vector2,
}

impl SizeConstraint {
    /// Builds an unconstrained size range.
    pub fn new(id: NodeId) -> Self {
        Self {
            id,
            min_size: Vector2::ZERO,
            max_size: Vector2::new(f32::INFINITY, f32::INFINITY),
        }
    }

    /// Clamps a size, raising a maximum below its matching minimum.
    pub fn clamp(&self, size: Vector2) -> Vector2 {
        Vector2::new(
            size.x
                .clamp(self.min_size.x, self.max_size.x.max(self.min_size.x)),
            size.y
                .clamp(self.min_size.y, self.max_size.y.max(self.min_size.y)),
        )
    }
}

/// `UIAspectRatioConstraint` properties.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AspectRatioConstraint {
    /// Node identity.
    pub id: NodeId,
    /// Width divided by height.
    pub ratio: f32,
    /// The allowed box.
    pub aspect_type: AspectType,
    /// The axis kept when only one bound exists.
    pub dominant_axis: DominantAxis,
}

impl AspectRatioConstraint {
    /// Builds a `1:1` `FitWithinMaxSize` constraint.
    pub fn new(id: NodeId) -> Self {
        Self {
            id,
            ratio: 1.0,
            aspect_type: AspectType::FitWithinMaxSize,
            dominant_axis: DominantAxis::Width,
        }
    }
}

/// `UITextSizeConstraint` properties.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextSizeConstraint {
    /// Node identity.
    pub id: NodeId,
    /// Minimum integer font size.
    pub min_text_size: f32,
    /// Maximum integer font size.
    pub max_text_size: f32,
}

impl TextSizeConstraint {
    /// Builds the canonical `1..=100` range.
    pub fn new(id: NodeId) -> Self {
        Self {
            id,
            min_text_size: 1.0,
            max_text_size: 100.0,
        }
    }
}

/// A `ScreenGui` layer.
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenGui {
    /// Layer identity.
    pub id: NodeId,
    /// Whether the layer renders and hit-tests.
    pub enabled: bool,
    /// Use device safe insets instead of core UI insets.
    pub ignore_gui_inset: bool,
    /// Layer ordering key; higher paints in front.
    pub display_order: i32,
    /// Cross-screen paint band. Every screen with a higher band paints after
    /// every screen with a lower band, regardless of `DisplayOrder`.
    pub paint_layer: u8,
    /// Paint-order model for all descendants.
    pub z_index_behavior: ZIndexBehavior,
    /// Explicit inset source. `IgnoreGuiInset` overrides this to
    /// `DeviceSafeInsets` unless the value is `None`.
    pub screen_insets: ScreenInsets,
    /// Top-level `GuiObject` and modifier children.
    pub children: Vec<Node>,
}

impl ScreenGui {
    /// Builds an enabled default `ScreenGui`.
    pub fn new(id: NodeId) -> Self {
        Self {
            id,
            enabled: true,
            ignore_gui_inset: false,
            display_order: 0,
            paint_layer: 0,
            z_index_behavior: ZIndexBehavior::Sibling,
            screen_insets: ScreenInsets::CoreUISafeInsets,
            children: Vec::new(),
        }
    }

    /// The effective inset source after applying `IgnoreGuiInset`.
    pub fn effective_insets(&self) -> ScreenInsets {
        if self.ignore_gui_inset && self.screen_insets != ScreenInsets::None {
            ScreenInsets::DeviceSafeInsets
        } else {
            self.screen_insets
        }
    }
}

/// A `SurfaceGui` layer.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceGui {
    /// Layer identity.
    pub id: NodeId,
    /// Whether the layer renders and hit-tests.
    pub enabled: bool,
    /// The adorned face.
    pub face: NormalId,
    /// The adorned part's world frame. This is an environment input.
    pub adornee_cframe: CFrame,
    /// The adorned part's size in studs. This is an environment input.
    pub part_size: Vector3,
    /// How the logical canvas size is chosen.
    pub sizing_mode: SurfaceGuiSizingMode,
    /// Logical canvas size for `FixedSize`.
    pub canvas_size: Vector2,
    /// Logical pixels per stud for `PixelsPerStud`.
    pub pixels_per_stud: f32,
    /// Outward canvas offset in studs.
    pub z_offset: f32,
    /// Whether the layer can receive input.
    pub active: bool,
    /// Whether the canvas ignores scene depth.
    pub always_on_top: bool,
    /// Canvas colour multiplier.
    pub brightness: f32,
    /// Blend towards the world light factor.
    pub light_influence: f32,
    /// Maximum camera distance, or a non-positive value for no limit.
    pub max_distance: f32,
    /// Whether partial descendants are clipped for rendering.
    pub clips_descendants: bool,
    /// Children.
    pub children: Vec<Node>,
}

impl SurfaceGui {
    /// Builds an enabled default `SurfaceGui` on the front face of a
    /// `4 x 2 x 1` part.
    pub fn new(id: NodeId) -> Self {
        Self {
            id,
            enabled: true,
            face: NormalId::Front,
            adornee_cframe: CFrame::IDENTITY,
            part_size: Vector3::new(4.0, 2.0, 1.0),
            sizing_mode: SurfaceGuiSizingMode::FixedSize,
            canvas_size: Vector2::new(800.0, 600.0),
            pixels_per_stud: 50.0,
            z_offset: 0.0,
            active: true,
            always_on_top: false,
            brightness: 1.0,
            light_influence: 0.0,
            max_distance: 0.0,
            clips_descendants: false,
            children: Vec::new(),
        }
    }

    /// The face extent in studs, `(U, V)`, for a part size and face.
    pub fn face_extent(part_size: Vector3, face: NormalId) -> Vector2 {
        match face {
            NormalId::Front | NormalId::Back => Vector2::new(part_size.x, part_size.y),
            NormalId::Top | NormalId::Bottom => Vector2::new(part_size.x, part_size.z),
            NormalId::Left | NormalId::Right => Vector2::new(part_size.z, part_size.y),
        }
    }

    /// The logical canvas size in pixels.
    pub fn canvas_size(&self) -> Vector2 {
        match self.sizing_mode {
            SurfaceGuiSizingMode::FixedSize => self.canvas_size,
            SurfaceGuiSizingMode::PixelsPerStud => {
                Self::face_extent(self.part_size, self.face) * self.pixels_per_stud
            }
        }
    }

    /// The world-space placement of this layer.
    pub fn placement(&self) -> crate::world::SurfacePlacement {
        crate::world::SurfacePlacement {
            cframe: self.adornee_cframe,
            face: self.face,
            part_size: self.part_size,
            canvas_size: self.canvas_size(),
            z_offset: self.z_offset,
            active: self.active,
            always_on_top: self.always_on_top,
            brightness: self.brightness,
            light_influence: self.light_influence,
            max_distance: self.max_distance,
        }
    }
}

/// A `BillboardGui` layer.
#[derive(Debug, Clone, PartialEq)]
pub struct BillboardGui {
    /// Layer identity.
    pub id: NodeId,
    /// Whether the layer renders and hit-tests.
    pub enabled: bool,
    /// Scale in studs, offset in screen pixels.
    pub size: UDim2,
    /// A size-relative anchor offset converted to an `AnchorPoint`.
    pub size_offset: Vector2,
    /// Current camera distance pixels-per-stud conversion.
    pub pixels_per_stud: f32,
    /// World frame of the adorned part or attachment.
    pub adornee_cframe: CFrame,
    /// Adorned part size in studs; zero for an attachment.
    pub adornee_size: Vector3,
    /// Local-space offset in studs.
    pub studs_offset: Vector3,
    /// World-space offset in studs.
    pub studs_offset_world_space: Vector3,
    /// Offset scaled by the adornee's extents.
    pub extents_offset: Vector3,
    /// World-space offset from the adornee's extents.
    pub extents_offset_world_space: Vector3,
    /// Whether the layer can receive input.
    pub active: bool,
    /// Whether partial descendants are clipped for rendering.
    pub clips_descendants: bool,
    /// Whether the canvas draws in front of world geometry.
    pub always_on_top: bool,
    /// Layer depth hint.
    pub z_offset: f32,
    /// Canvas colour multiplier.
    pub brightness: f32,
    /// Blend towards the world light factor.
    pub light_influence: f32,
    /// Maximum camera distance, or a non-positive value for no limit.
    pub max_distance: f32,
    /// Rounds `CurrentDistance`.
    pub distance_step: f32,
    /// Lower `CurrentDistance` clamp; non-positive disables it.
    pub distance_lower_limit: f32,
    /// Upper `CurrentDistance` clamp; non-positive disables it.
    pub distance_upper_limit: f32,
    /// Children.
    pub children: Vec<Node>,
}

impl BillboardGui {
    /// Builds an enabled, zero-sized billboard.
    pub fn new(id: NodeId) -> Self {
        Self {
            id,
            enabled: true,
            size: UDim2::default(),
            size_offset: Vector2::ZERO,
            pixels_per_stud: 1.0,
            adornee_cframe: CFrame::IDENTITY,
            adornee_size: Vector3::ZERO,
            studs_offset: Vector3::ZERO,
            studs_offset_world_space: Vector3::ZERO,
            extents_offset: Vector3::ZERO,
            extents_offset_world_space: Vector3::ZERO,
            active: false,
            clips_descendants: false,
            always_on_top: false,
            z_offset: 0.0,
            brightness: 1.0,
            light_influence: 0.0,
            max_distance: f32::INFINITY,
            distance_step: 0.0,
            distance_lower_limit: 0.0,
            distance_upper_limit: -1.0,
            children: Vec::new(),
        }
    }

    /// The canvas size in logical pixels.
    pub fn canvas_size(&self) -> Vector2 {
        Vector2::new(
            self.size.x.offset as f32 + self.size.x.scale * self.pixels_per_stud,
            self.size.y.offset as f32 + self.size.y.scale * self.pixels_per_stud,
        )
    }

    /// The anchor point derived from `SizeOffset`.
    pub fn anchor_point(&self) -> Vector2 {
        Vector2::new(0.5 - self.size_offset.x, 0.5 + self.size_offset.y)
    }

    /// The world-space anchor after both studs and extents offsets.
    pub fn anchor(&self) -> Vector3 {
        let local = self.studs_offset + self.extents_offset * self.adornee_size;
        self.adornee_cframe * local
            + self.studs_offset_world_space
            + self.extents_offset_world_space
    }

    /// The world-space placement of this layer.
    pub fn placement(&self) -> crate::world::BillboardPlacement {
        crate::world::BillboardPlacement {
            anchor: self.anchor(),
            size: self.size,
            size_offset: self.size_offset,
            pixels_per_stud: self.pixels_per_stud,
            active: self.active,
            always_on_top: self.always_on_top,
            brightness: self.brightness,
            light_influence: self.light_influence,
            max_distance: self.max_distance,
            distance_lower_limit: self.distance_lower_limit,
            distance_upper_limit: self.distance_upper_limit,
            distance_step: self.distance_step,
        }
    }
}

/// One layer collector.
#[derive(Debug, Clone, PartialEq)]
pub enum Layer {
    /// A `ScreenGui`.
    Screen(ScreenGui),
    /// A `SurfaceGui`.
    Surface(SurfaceGui),
    /// A `BillboardGui`.
    Billboard(BillboardGui),
}

impl Layer {
    /// The layer identity.
    pub fn id(&self) -> NodeId {
        match self {
            Self::Screen(layer) => layer.id,
            Self::Surface(layer) => layer.id,
            Self::Billboard(layer) => layer.id,
        }
    }

    /// Whether the layer is enabled.
    pub fn enabled(&self) -> bool {
        match self {
            Self::Screen(layer) => layer.enabled,
            Self::Surface(layer) => layer.enabled,
            Self::Billboard(layer) => layer.enabled,
        }
    }

    /// The layer's children.
    pub fn children(&self) -> &[Node] {
        match self {
            Self::Screen(layer) => &layer.children,
            Self::Surface(layer) => &layer.children,
            Self::Billboard(layer) => &layer.children,
        }
    }
}

/// A complete GUI description: every layer collector in one tree.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Gui {
    /// The layers.
    pub layers: Vec<Layer>,
}

impl Gui {
    /// Builds an empty GUI.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a layer and returns the tree for chaining.
    pub fn with_layer(mut self, layer: Layer) -> Self {
        self.layers.push(layer);
        self
    }
}

/// The viewport and platform insets used to establish `ScreenGui` roots.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Viewport {
    /// The full window size in logical pixels.
    pub size: Vector2,
    /// Insets for `CoreUISafeInsets`.
    pub core_ui_inset: Insets,
    /// Insets for `DeviceSafeInsets`.
    pub device_safe_inset: Insets,
}

impl Viewport {
    /// Builds a viewport with the same values on both inset sources.
    pub fn new(size: Vector2, inset: Insets) -> Self {
        Self {
            size,
            core_ui_inset: inset,
            device_safe_inset: inset,
        }
    }

    /// Builds a viewport with a desktop-style top-left core UI inset.
    pub fn desktop(size: Vector2, top_left: Vector2) -> Self {
        Self {
            size,
            core_ui_inset: Insets {
                top_left,
                bottom_right: Vector2::ZERO,
            },
            device_safe_inset: Insets::default(),
        }
    }

    /// The root content rectangle for a `ScreenGui`.
    pub fn screen_rect(&self, layer: &ScreenGui) -> Rect {
        let insets = match layer.effective_insets() {
            ScreenInsets::CoreUISafeInsets => self.core_ui_inset,
            ScreenInsets::DeviceSafeInsets => self.device_safe_inset,
            ScreenInsets::None => Insets::default(),
        };
        let origin = insets.top_left;
        let size = Vector2::new(
            (self.size.x - insets.top_left.x - insets.bottom_right.x).max(0.0),
            (self.size.y - insets.top_left.y - insets.bottom_right.y).max(0.0),
        );
        Rect::new(origin, origin + size)
    }
}

/// A pair of top-left and bottom-right insets in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Insets {
    /// The top-left inset.
    pub top_left: Vector2,
    /// The bottom-right inset.
    pub bottom_right: Vector2,
}
