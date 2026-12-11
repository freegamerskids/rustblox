//! Enumerations used by the GUI description types.
//!
//! The variants mirror the observable enum values listed in the class
//! reference. Defaults follow `docs/spec/gui-layout.md` section 4.4.

/// The class of a `GuiObject` node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum GuiKind {
    /// A `Frame`.
    #[default]
    Frame,
    /// A `TextLabel`.
    TextLabel,
    /// A `TextButton`.
    TextButton,
    /// A `TextBox`.
    TextBox,
    /// An `ImageLabel`.
    ImageLabel,
    /// An `ImageButton`.
    ImageButton,
    /// A `ScrollingFrame`.
    ScrollingFrame,
}

impl GuiKind {
    /// Whether the object renders text.
    pub fn is_text(self) -> bool {
        matches!(self, Self::TextLabel | Self::TextButton | Self::TextBox)
    }

    /// Whether the object renders an image.
    pub fn is_image(self) -> bool {
        matches!(self, Self::ImageLabel | Self::ImageButton)
    }

    /// Whether the object is a button.
    pub fn is_button(self) -> bool {
        matches!(self, Self::TextButton | Self::ImageButton)
    }

    /// Whether the object is a `TextBox`.
    pub fn is_text_box(self) -> bool {
        self == Self::TextBox
    }
}

/// `GuiObject.AutomaticSize`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AutomaticSize {
    /// The object keeps its resolved size.
    #[default]
    None,
    /// Grow to content on the X axis.
    X,
    /// Grow to content on the Y axis.
    Y,
    /// Grow to content on both axes.
    XY,
}

impl AutomaticSize {
    /// Whether the X axis grows to its content.
    pub fn has_x(self) -> bool {
        matches!(self, Self::X | Self::XY)
    }

    /// Whether the Y axis grows to its content.
    pub fn has_y(self) -> bool {
        matches!(self, Self::Y | Self::XY)
    }
}

/// `LayerCollector.ZIndexBehavior`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ZIndexBehavior {
    /// Children paint with their parent's subtree; `ZIndex` orders siblings.
    #[default]
    Sibling,
    /// Every visible descendant competes in one paint sequence.
    Global,
}

/// `ScreenGui.ScreenInsets`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ScreenInsets {
    /// Inset by the top bar and core UI safe area.
    #[default]
    CoreUISafeInsets,
    /// Inset only by device cutouts.
    DeviceSafeInsets,
    /// No inset at all.
    None,
}

/// `SurfaceGui.SizingMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SurfaceGuiSizingMode {
    /// The canvas is exactly `CanvasSize` logical pixels.
    #[default]
    FixedSize,
    /// The canvas is `face studs * PixelsPerStud` logical pixels.
    PixelsPerStud,
}

/// A layout's primary axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FillDirection {
    /// Items flow left to right.
    Horizontal,
    /// Items flow top to bottom.
    #[default]
    Vertical,
}

impl FillDirection {
    /// The opposite axis.
    pub fn cross(self) -> Self {
        match self {
            Self::Horizontal => Self::Vertical,
            Self::Vertical => Self::Horizontal,
        }
    }
}

/// `HorizontalAlignment`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HorizontalAlignment {
    /// Align to the left edge.
    #[default]
    Left,
    /// Centre in the available width.
    Center,
    /// Align to the right edge.
    Right,
}

/// `VerticalAlignment`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum VerticalAlignment {
    /// Align to the top edge.
    #[default]
    Top,
    /// Centre in the available height.
    Center,
    /// Align to the bottom edge.
    Bottom,
}

/// `UIGridStyleLayout.SortOrder`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SortOrder {
    /// Ascending `LayoutOrder`, ties by child insertion.
    #[default]
    LayoutOrder,
    /// Natural alphanumeric order of `Name`, ties by insertion.
    Name,
    /// The custom comparator when installed, otherwise `Name`.
    Custom,
}

/// `UIGridLayout.StartCorner`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StartCorner {
    /// Fill from the top-left.
    #[default]
    TopLeft,
    /// Fill from the top-right.
    TopRight,
    /// Fill from the bottom-left.
    BottomLeft,
    /// Fill from the bottom-right.
    BottomRight,
}

impl StartCorner {
    /// Whether the horizontal axis is mirrored.
    pub fn mirrors_x(self) -> bool {
        matches!(self, Self::TopRight | Self::BottomRight)
    }

    /// Whether the vertical axis is mirrored.
    pub fn mirrors_y(self) -> bool {
        matches!(self, Self::BottomLeft | Self::BottomRight)
    }
}

/// `UITableLayout.MajorAxis`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TableMajorAxis {
    /// Each direct sibling is a row and its children are cells.
    #[default]
    RowMajor,
    /// Each direct sibling is a column and its children are cells.
    ColumnMajor,
}

/// `UIFlexItem.FlexMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum UIFlexMode {
    /// The item keeps its size.
    #[default]
    None,
    /// The item grows into free space.
    Grow,
    /// The item shrinks when space is short.
    Shrink,
    /// The item grows and shrinks with equal weights.
    Fill,
    /// The item uses its explicit `GrowRatio` and `ShrinkRatio`.
    Custom,
}

/// `UIFlexAlignment`, also used for list layout flex modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum UIFlexAlignment {
    /// Sizes are respected and item grow/shrink factors apply.
    #[default]
    None,
    /// Every item gets an equal share of the line.
    Fill,
    /// Free space is split evenly with half shares at the ends.
    SpaceAround,
    /// Free space is placed between adjacent items only.
    SpaceBetween,
    /// Free space is split evenly before, between and after items.
    SpaceEvenly,
}

/// `ItemLineAlignment`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ItemLineAlignment {
    /// Use the layout's cross alignment.
    #[default]
    Automatic,
    /// Align to the start of the line's cross extent.
    Start,
    /// Centre in the line's cross extent.
    Center,
    /// Align to the end of the line's cross extent.
    End,
    /// Fill the line's cross extent.
    Stretch,
}

/// `UIAspectRatioConstraint.AspectType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AspectType {
    /// Fit within the object's own post-layout size.
    #[default]
    FitWithinMaxSize,
    /// Fit within the parent's content rectangle.
    ScaleWithParentSize,
}

/// `UIAspectRatioConstraint.DominantAxis`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DominantAxis {
    /// Keep the width when only one bound exists.
    #[default]
    Width,
    /// Keep the height when only one bound exists.
    Height,
}

/// `UIStroke.BorderStrokePosition`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BorderStrokePosition {
    /// The band sits outside the border.
    #[default]
    Outer,
    /// The band sits inside the border.
    Inner,
    /// The band straddles the border.
    Center,
}

/// `GuiObject.BorderMode`: where the legacy 1-pixel border is placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BorderMode {
    /// The border grows outward from the object's rectangle.
    #[default]
    Outline,
    /// The border straddles the edge.
    Middle,
    /// The border grows inward from the edge.
    Inset,
}

/// `UIStroke.StrokeSizingMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StrokeSizingMode {
    /// Thickness is measured in pixels.
    #[default]
    FixedSize,
    /// Thickness is relative to the object's shorter side or font size.
    ScaledSize,
}

/// `UIStroke.ApplyStrokeMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ApplyStrokeMode {
    /// Text glyphs on a text object, the border on other objects.
    #[default]
    Contextual,
    /// Always the object's border.
    Border,
}

/// `UIStroke.LineJoinMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LineJoinMode {
    /// Rounded joins.
    #[default]
    Round,
    /// Bevel joins.
    Bevel,
    /// Mitred joins.
    Miter,
}

/// `ImageLabel.ScaleType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ScaleType {
    /// Stretch the source to the element.
    #[default]
    Stretch,
    /// Nine-slice the source.
    Slice,
    /// Repeat the source at the tile size.
    Tile,
    /// Uniform fit inside the element.
    Fit,
    /// Uniform cover, clipped to the element.
    Crop,
}

/// `ImageLabel.ResampleMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ResampleMode {
    /// Smooth magnification and minification.
    #[default]
    Default,
    /// Nearest-neighbour sampling for pixel art.
    Pixelated,
}

/// `TextTruncate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TextTruncate {
    /// Clip overflowing text.
    #[default]
    None,
    /// Cut at the last fitting word boundary and append an ellipsis.
    AtEnd,
    /// Cut inside a word and append an ellipsis.
    SplitWord,
}

/// `TextXAlignment`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TextXAlignment {
    /// Align to the left edge.
    Left,
    /// Centre in the content box.
    #[default]
    Center,
    /// Align to the right edge.
    Right,
}

/// `TextYAlignment`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TextYAlignment {
    /// Align to the top edge.
    Top,
    /// Centre in the content box.
    #[default]
    Center,
    /// Align to the bottom edge.
    Bottom,
}

/// `TextDirection`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TextDirection {
    /// Use the first strong character.
    #[default]
    Auto,
    /// Force left-to-right base direction.
    LeftToRight,
    /// Force right-to-left base direction.
    RightToLeft,
}

/// `ScrollingFrame.ScrollingDirection` bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScrollingDirection {
    /// The X axis can scroll.
    pub x: bool,
    /// The Y axis can scroll.
    pub y: bool,
}

impl ScrollingDirection {
    /// Only the X axis scrolls.
    pub const X: Self = Self { x: true, y: false };
    /// Only the Y axis scrolls.
    pub const Y: Self = Self { x: false, y: true };
    /// Both axes scroll.
    pub const XY: Self = Self { x: true, y: true };

    /// Whether the axis can scroll.
    pub fn has_x(self) -> bool {
        self.x
    }

    /// Whether the axis can scroll.
    pub fn has_y(self) -> bool {
        self.y
    }
}

impl Default for ScrollingDirection {
    fn default() -> Self {
        Self::XY
    }
}

/// `ScrollingFrame` scrollbar inset behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ScrollBarInset {
    /// The scrollbar never reserves window space.
    #[default]
    None,
    /// Reserve space only while the bar is visible.
    ScrollBar,
    /// Always reserve space for the bar.
    Always,
}

/// `UIGradient.Type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum GradientType {
    /// Linear along a rotated axis.
    #[default]
    Linear,
    /// Radial distance from the centre.
    Radial,
    /// Elliptical distance normalised by the half extents.
    Elliptical,
    /// Angle around the centre.
    Conical,
}

/// `UIGradient.TileMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TileMode {
    /// Clamp the parameter to `0..1`.
    #[default]
    Clamp,
    /// Repeat every unit.
    Repeat,
    /// Mirror at every integer boundary.
    Mirror,
}

/// A text font weight.
///
/// The numeric value is the conventional CSS weight. Rich-text names
/// (`Thin` through `Heavy`) map onto the hundreds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FontWeight(pub u16);

impl FontWeight {
    /// Weight 100.
    pub const THIN: Self = Self(100);
    /// Weight 200.
    pub const EXTRA_LIGHT: Self = Self(200);
    /// Weight 300.
    pub const LIGHT: Self = Self(300);
    /// Weight 400.
    pub const REGULAR: Self = Self(400);
    /// Weight 500.
    pub const MEDIUM: Self = Self(500);
    /// Weight 600.
    pub const SEMI_BOLD: Self = Self(600);
    /// Weight 700.
    pub const BOLD: Self = Self(700);
    /// Weight 800.
    pub const EXTRA_BOLD: Self = Self(800);
    /// Weight 900.
    pub const HEAVY: Self = Self(900);

    /// Parses a rich-text weight name or a numeric `100..=900` step.
    ///
    /// Returns `None` for an unknown name or a number outside the nine
    /// conventional steps.
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        if let Ok(number) = value.parse::<u16>() {
            return Self::from_number(number);
        }
        let weight = match value.to_ascii_lowercase().as_str() {
            "thin" => Self::THIN,
            "extralight" | "extra-light" | "extra_light" => Self::EXTRA_LIGHT,
            "light" => Self::LIGHT,
            "regular" | "normal" => Self::REGULAR,
            "medium" => Self::MEDIUM,
            "semibold" | "semi-bold" | "semi_bold" | "demibold" | "demi-bold" => Self::SEMI_BOLD,
            "bold" => Self::BOLD,
            "extrabold" | "extra-bold" | "extra_bold" => Self::EXTRA_BOLD,
            "heavy" | "black" => Self::HEAVY,
            _ => return None,
        };
        Some(weight)
    }

    /// Returns the weight when `number` is one of the nine conventional steps.
    pub fn from_number(number: u16) -> Option<Self> {
        (1..=9)
            .contains(&number.div_ceil(100))
            .then_some(Self(number))
            .filter(|weight| weight.0 % 100 == 0 && weight.0 <= 900)
    }
}

impl Default for FontWeight {
    fn default() -> Self {
        Self::REGULAR
    }
}

/// A font family name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum FontFamily {
    /// The engine's default UI family.
    #[default]
    Default,
    /// A named family supplied by the platform font set.
    Named(String),
}

/// A font family, weight and italic style.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct FontFace {
    /// The family.
    pub family: FontFamily,
    /// The weight.
    pub weight: FontWeight,
    /// Whether the face is italic.
    pub italic: bool,
}

impl FontFace {
    /// Builds a regular face in the default family.
    pub fn new() -> Self {
        Self::default()
    }
}

#[cfg(test)]
mod tests {
    use super::{AutomaticSize, FontWeight, GuiKind, ScrollingDirection, StartCorner};

    #[test]
    fn automatic_size_axes() {
        assert!(!AutomaticSize::None.has_x());
        assert!(AutomaticSize::X.has_x());
        assert!(!AutomaticSize::X.has_y());
        assert!(AutomaticSize::XY.has_x());
        assert!(AutomaticSize::XY.has_y());
    }

    #[test]
    fn kinds_classify_objects() {
        assert!(GuiKind::TextButton.is_text());
        assert!(GuiKind::TextButton.is_button());
        assert!(!GuiKind::TextButton.is_text_box());
        assert!(GuiKind::ImageLabel.is_image());
        assert!(GuiKind::TextBox.is_text_box());
    }

    #[test]
    fn scrolling_direction_bits() {
        assert!(ScrollingDirection::XY.has_x());
        assert!(ScrollingDirection::XY.has_y());
        assert!(!ScrollingDirection::Y.has_x());
    }

    #[test]
    fn start_corner_mirrors() {
        assert!(!StartCorner::TopLeft.mirrors_x());
        assert!(StartCorner::BottomRight.mirrors_y());
        assert!(StartCorner::TopRight.mirrors_x());
    }

    #[test]
    fn font_weight_parses_names_and_numbers() {
        assert_eq!(FontWeight::parse("Bold"), Some(FontWeight::BOLD));
        assert_eq!(FontWeight::parse("700"), Some(FontWeight::BOLD));
        assert_eq!(FontWeight::parse("750"), None);
        assert_eq!(FontWeight::parse("nope"), None);
    }
}
